use crate::config::{ClientConfig, DeviceIdentity, LoggingLevel};
use crate::protocol::EnvironmentEnvelope;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StateError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("state is unavailable")]
    Poisoned,
}

/// Schema for the small, always-clean user configuration database.
/// Holds only `metadata` (config + identity). Never grows with upload cache.
const CONFIG_SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);";

/// Schema for the larger, rebuildable state cache database.
/// Holds sequence bookkeeping and upload delivery rows. This file may be
/// deleted and rebuilt at any time without losing user configuration.
const STATE_SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; CREATE TABLE IF NOT EXISTS sequences (device_id TEXT NOT NULL, data_type TEXT NOT NULL, value INTEGER NOT NULL, PRIMARY KEY(device_id, data_type)); CREATE TABLE IF NOT EXISTS upload_queue (id INTEGER PRIMARY KEY AUTOINCREMENT, envelope_json TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', created_at_ms INTEGER NOT NULL DEFAULT 0, UNIQUE(envelope_json)); CREATE INDEX IF NOT EXISTS idx_upload_queue_pending ON upload_queue(status, id); CREATE TABLE IF NOT EXISTS upload_deliveries (id INTEGER PRIMARY KEY AUTOINCREMENT, target_id TEXT NOT NULL, envelope_json TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', created_at_ms INTEGER NOT NULL DEFAULT 0, UNIQUE(target_id, envelope_json)); CREATE INDEX IF NOT EXISTS idx_upload_deliveries_pending ON upload_deliveries(target_id, status, id);";

/// Byte size above which the rebuildable cache is compacted (not cleared) at
/// startup. Trimming the backlog to the configured cap is what bounds growth;
/// this threshold only decides when a one-off `VACUUM` is worth its I/O.
const MAX_STATE_CACHE_BYTES: u64 = 64 * 1024 * 1024;

/// A single startup trim has to free at least this many rows before the cache
/// is compacted. Keeping the backlog under the cap evicts one row per event in
/// steady state, and that must never trigger a `VACUUM` on the open path.
const STATE_CACHE_COMPACTION_MIN_EVICTIONS: usize = 1_000;

/// Result of persisting one delivery for one target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnqueueOutcome {
    /// Whether the envelope was new (a duplicate is ignored).
    pub inserted: bool,
    /// How many stale pending rows the per-target backlog cap evicted.
    pub evicted: usize,
}

#[derive(Clone)]
pub struct StateStore {
    config: Arc<Mutex<Connection>>,
    state: Arc<Mutex<Connection>>,
    evicted: Arc<AtomicU64>,
}

impl StateStore {
    /// Opens the split databases. `config_path` is the small, clean user
    /// configuration database; `state_path` is the larger, rebuildable upload
    /// cache. If the state cache cannot be opened or repaired it is deleted and
    /// recreated so the client can keep running.
    pub fn open(
        config_path: impl AsRef<Path>,
        state_path: impl AsRef<Path>,
    ) -> Result<Self, StateError> {
        let config = Self::open_config(config_path.as_ref())?;
        let state_path = state_path.as_ref().to_path_buf();
        let state = Self::open_state(&state_path)?;
        let store = Self {
            config: Arc::new(Mutex::new(config)),
            state: Arc::new(Mutex::new(state)),
            evicted: Arc::new(AtomicU64::new(0)),
        };
        store.repair_state_cache(&state_path)?;
        Ok(store)
    }

    fn open_config(path: &Path) -> Result<Connection, StateError> {
        let connection = Connection::open(path)?;
        connection.execute_batch(CONFIG_SCHEMA)?;
        Ok(connection)
    }

    fn open_state(path: &Path) -> Result<Connection, StateError> {
        match Self::try_open_state(path) {
            Ok(connection) => Ok(connection),
            Err(error)
                if !matches!(&error, StateError::Database(rusqlite::Error::SqliteFailure(code, _))
                if matches!(code.code, rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)) =>
            {
                Err(error)
            }
            Err(error) => {
                eprintln!("state cache open failed, rebuilding from empty: {error}");
                Self::remove_sidecar(path, "-wal");
                Self::remove_sidecar(path, "-shm");
                let _ = std::fs::remove_file(path);
                let connection = Connection::open(path)?;
                connection.execute_batch(STATE_SCHEMA)?;
                Ok(connection)
            }
        }
    }

    fn try_open_state(path: &Path) -> Result<Connection, StateError> {
        let connection = Connection::open(path)?;
        connection.execute_batch(STATE_SCHEMA)?;
        // Force a trivial read so a corrupt page is surfaced here, not later.
        connection.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))?;
        if connection.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? < 1 {
            let transaction = connection.unchecked_transaction()?;
            Self::normalize_legacy_sequences(&transaction)?;
            transaction.pragma_update(None, "user_version", 1)?;
            transaction.commit()?;
        }
        Ok(connection)
    }

    fn remove_sidecar(base: &Path, suffix: &str) {
        if let Some(name) = base.file_name().and_then(|name| name.to_str()) {
            let sidecar = base.with_file_name(format!("{name}{suffix}"));
            let _ = std::fs::remove_file(sidecar);
        }
    }

    fn state_cache_size(path: &Path) -> u64 {
        ["", "-wal", "-shm"]
            .into_iter()
            .filter_map(|suffix| {
                let file = if suffix.is_empty() {
                    path.to_path_buf()
                } else {
                    let name = path.file_name()?.to_str()?;
                    path.with_file_name(format!("{name}{suffix}"))
                };
                std::fs::metadata(file).ok().map(|metadata| metadata.len())
            })
            .sum()
    }

    /// Startup repair for the rebuildable cache. Trims every target's pending
    /// backlog down to the configured `max_queue_size` and, when that freed a
    /// large number of rows from an oversized file, compacts it once.
    ///
    /// This never deletes the newest data to shrink the file: the only rows
    fn repair_state_cache(&self, state_path: &Path) -> Result<(), StateError> {
        let max_pending = {
            let config = self.lock_config()?;
            Self::configured_max_queue_size(&config)
        };
        let state = self.lock_state()?;
        let mut evicted = 0usize;
        for target_id in Self::target_ids(&state)? {
            evicted =
                evicted.saturating_add(Self::trim_target_backlog(&state, &target_id, max_pending)?);
        }
        if evicted > 0 {
            // Startup trimming is backlog overflow like any other, so it must
            // show up in the same `dropped` counter the UI reads.
            self.evicted.fetch_add(evicted as u64, Ordering::Relaxed);
        }
        if evicted >= STATE_CACHE_COMPACTION_MIN_EVICTIONS
            && Self::state_cache_size(state_path) > MAX_STATE_CACHE_BYTES
        {
            eprintln!(
                "state cache held {evicted} stale pending rows; compacting the rebuildable cache"
            );
            state.execute_batch(
                "PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
            )?;
        }
        Ok(())
    }

    fn configured_max_queue_size(config: &Connection) -> usize {
        config
            .query_row("SELECT value FROM metadata WHERE key='config'", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<ClientConfig>(&raw).ok())
            .map(|config| usize::try_from(config.max_queue_size).unwrap_or(usize::MAX))
            .unwrap_or_else(|| ClientConfig::default().max_queue_size as usize)
    }

    fn target_ids(connection: &Connection) -> Result<Vec<String>, StateError> {
        let mut statement =
            connection.prepare("SELECT DISTINCT target_id FROM upload_deliveries")?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Keeps at most `max_pending` pending rows per target, dropping the oldest
    /// overflow first. Bounding the backlog is what keeps both the cache file
    /// and the claim path finite while a server is unreachable.
    fn trim_target_backlog(
        connection: &Connection,
        target_id: &str,
        max_pending: usize,
    ) -> Result<usize, StateError> {
        let limit = i64::try_from(max_pending).unwrap_or(i64::MAX);
        Ok(connection.execute(
            "DELETE FROM upload_deliveries WHERE target_id=?1 AND status='pending' \
             AND id <= (SELECT id FROM upload_deliveries WHERE target_id=?1 AND status='pending' \
             ORDER BY id DESC LIMIT 1 OFFSET ?2)",
            params![target_id, limit],
        )?)
    }

    /// Keeps at most `max_acknowledged` completed/cancelled rows per target so
    /// long-running, successfully-uploading clients do not accumulate history.
    fn trim_acknowledged_backlog(
        connection: &Connection,
        target_id: &str,
        max_acknowledged: usize,
    ) -> Result<usize, StateError> {
        let limit = i64::try_from(max_acknowledged).unwrap_or(i64::MAX);
        Ok(connection.execute(
            "DELETE FROM upload_deliveries WHERE target_id=?1 AND status IN ('completed','cancelled') \
             AND id <= (SELECT id FROM upload_deliveries WHERE target_id=?1 AND status IN ('completed','cancelled') \
             ORDER BY id DESC LIMIT 1 OFFSET ?2)",
            params![target_id, limit],
        )?)
    }

    /// Cumulative count of pending deliveries evicted by the backlog cap.
    pub fn evicted_total(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }

    fn lock_config(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StateError> {
        self.config.lock().map_err(|_| StateError::Poisoned)
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StateError> {
        self.state.lock().map_err(|_| StateError::Poisoned)
    }

    pub fn next_sequence(&self, device_id: &str, data_type: &str) -> Result<u64, StateError> {
        self.next_timestamp_sequence(device_id, data_type)
    }

    pub fn get_sequence(
        &self,
        device_id: &str,
        data_type: &str,
    ) -> Result<Option<u64>, StateError> {
        let connection = self.lock_state()?;
        Ok(connection
            .query_row(
                "SELECT value FROM sequences WHERE device_id=?1 AND data_type=?2",
                params![device_id, data_type],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|v| v as u64))
    }

    pub fn latest_sequence(&self, device_id: &str, data_type: &str) -> Result<u64, StateError> {
        let connection = self.lock_state()?;
        let sequence = connection
            .query_row(
                "SELECT MAX(CAST(json_extract(envelope_json, '$.sequence') AS INTEGER)) FROM upload_deliveries WHERE json_extract(envelope_json, '$.device_id')=?1 AND json_extract(envelope_json, '$.data_type')=?2",
                params![device_id, data_type],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .unwrap_or(0);
        let sequence_state = connection
            .query_row(
                "SELECT value FROM sequences WHERE device_id=?1 AND data_type=?2",
                params![device_id, data_type],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(sequence.max(sequence_state) as u64)
    }

    pub fn next_timestamp_sequence(
        &self,
        device_id: &str,
        data_type: &str,
    ) -> Result<u64, StateError> {
        let timestamp = Self::now_ms();
        let connection = self.lock_state()?;
        let current: Option<i64> = connection
            .query_row(
                "SELECT value FROM sequences WHERE device_id=?1 AND data_type=?2",
                params![device_id, data_type],
                |row| row.get(0),
            )
            .optional()?;
        let latest = current.unwrap_or(0).saturating_add(1).max(timestamp as i64);
        connection.execute("INSERT INTO sequences(device_id,data_type,value) VALUES(?1,?2,?3) ON CONFLICT(device_id,data_type) DO UPDATE SET value=excluded.value", params![device_id, data_type, latest])?;
        Ok(latest as u64)
    }

    pub fn rebase_target_sequences(
        &self,
        target_id: &str,
        device_id: &str,
        data_type: &str,
        minimum: u64,
    ) -> Result<(), StateError> {
        let c = self.lock_state()?;
        let mut stmt = c.prepare("SELECT id,envelope_json FROM upload_deliveries WHERE target_id=?1 AND status IN ('pending','in_flight','blocked')")?;
        let rows = stmt
            .query_map(params![target_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut next = minimum.max(Self::now_ms());
        for (id, raw) in rows {
            let mut envelope: EnvironmentEnvelope = serde_json::from_str(&raw)?;
            if envelope.device_id == device_id
                && envelope.data_type == data_type
                && envelope.sequence < next
            {
                envelope.sequence = next;
                next = next.saturating_add(1);
                c.execute("UPDATE upload_deliveries SET status='pending', envelope_json=?1 WHERE target_id=?2 AND id=?3", params![serde_json::to_string(&envelope)?, target_id, id])?;
            }
        }
        c.execute("INSERT INTO sequences(device_id,data_type,value) VALUES(?1,?2,?3) ON CONFLICT(device_id,data_type) DO UPDATE SET value=MAX(value, excluded.value)", params![device_id, data_type, next as i64])?;
        Ok(())
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    fn normalize_legacy_sequences(connection: &Connection) -> Result<(), StateError> {
        let floor = Self::now_ms();
        for table in ["upload_queue", "upload_deliveries"] {
            let query = format!(
                "SELECT id,envelope_json FROM {table} WHERE status IN ('pending','in_flight','blocked')"
            );
            let mut stmt = connection.prepare(&query)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            for (id, raw) in rows {
                let mut envelope: EnvironmentEnvelope = serde_json::from_str(&raw)?;
                let original_payload = envelope.data.clone();
                envelope.normalize_for_transport();
                let payload_changed = envelope.data != original_payload;
                // Timestamp sequences already in use must retain their ACK identity.
                let sequence_changed = envelope.sequence < 1_000_000_000_000;
                if sequence_changed {
                    envelope.sequence = floor.saturating_add(id as u64);
                }
                if payload_changed || sequence_changed {
                    let update = format!(
                        "UPDATE {table} SET envelope_json=?1, status='pending' WHERE id=?2"
                    );
                    connection.execute(&update, params![serde_json::to_string(&envelope)?, id])?;
                }
                connection.execute(
                    "INSERT INTO sequences(device_id,data_type,value) VALUES(?1,?2,?3) ON CONFLICT(device_id,data_type) DO UPDATE SET value=MAX(value, excluded.value)",
                    params![envelope.device_id, envelope.data_type, envelope.sequence as i64],
                )?;
            }
        }
        Ok(())
    }

    pub fn load_or_create_identity(
        &self,
        name: &str,
        platform: &str,
        version: &str,
    ) -> Result<DeviceIdentity, StateError> {
        let connection = self.lock_config()?;
        if let Some(raw) = connection
            .query_row("SELECT value FROM metadata WHERE key='identity'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            return Ok(serde_json::from_str(&raw)?);
        }
        let identity = DeviceIdentity {
            device_id: uuid::Uuid::new_v4().to_string(),
            device_name: name.into(),
            platform: platform.into(),
            platform_version: version.into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            hardware: None,
        };
        connection.execute(
            "INSERT INTO metadata(key,value) VALUES('identity',?1)",
            params![serde_json::to_string(&identity)?],
        )?;
        Ok(identity)
    }

    pub fn save_config(&self, config: &ClientConfig) -> Result<(), StateError> {
        let connection = self.lock_config()?;
        connection.execute("INSERT INTO metadata(key,value) VALUES('config',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![serde_json::to_string(config)?])?;
        Ok(())
    }

    pub fn load_config(&self) -> Result<Option<ClientConfig>, StateError> {
        let connection = self.lock_config()?;
        Ok(connection
            .query_row("SELECT value FROM metadata WHERE key='config'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|v| serde_json::from_str(&v))
            .transpose()?)
    }

    pub fn enqueue(&self, envelope: &EnvironmentEnvelope) -> Result<bool, StateError> {
        let connection = self.lock_state()?;
        let inserted = connection.execute(
            "INSERT OR IGNORE INTO upload_queue(envelope_json,status,created_at_ms) VALUES(?1,'pending',?2)",
            params![serde_json::to_string(envelope)?, Self::now_ms() as i64],
        )?;
        Ok(inserted == 1)
    }

    /// Claims the oldest pending legacy queue row and marks it `in_flight` in
    /// one statement. Like the delivery path, this must never materialise the
    /// whole queue to take its first element.
    pub fn next_pending(&self) -> Result<Option<(i64, EnvironmentEnvelope)>, StateError> {
        let connection = self.lock_state()?;
        let row = connection
            .query_row(
                "UPDATE upload_queue SET status='in_flight' WHERE id=\
                 (SELECT id FROM upload_queue WHERE status='pending' ORDER BY id LIMIT 1) \
                 RETURNING id,envelope_json",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        match row {
            Some((id, raw)) => Ok(Some((id, serde_json::from_str(&raw)?))),
            None => Ok(None),
        }
    }

    pub fn claim(&self, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_queue SET status='in_flight' WHERE id=?1 AND status='pending'",
            params![id],
        )?;
        Ok(())
    }

    pub fn acknowledge(&self, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute("DELETE FROM upload_queue WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn recover_in_flight(&self) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_queue SET status='pending' WHERE status='in_flight'",
            [],
        )?;
        Ok(())
    }

    pub fn block(&self, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_queue SET status='blocked' WHERE id=?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn count_pending(&self) -> Result<usize, StateError> {
        let c = self.lock_state()?;
        Ok(c.query_row(
            "SELECT COUNT(*) FROM upload_queue WHERE status IN ('pending','in_flight')",
            [],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    pub fn count_status(&self, status: &str) -> Result<usize, StateError> {
        let c = self.lock_state()?;
        Ok(c.query_row(
            "SELECT COUNT(*) FROM upload_queue WHERE status=?1",
            params![status],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    pub fn recover_sequence(
        &self,
        device_id: &str,
        data_type: &str,
        minimum: u64,
    ) -> Result<(), StateError> {
        let minimum = minimum.max(Self::now_ms());
        let c = self.lock_state()?;
        c.execute(
            "INSERT INTO sequences(device_id,data_type,value) VALUES(?1,?2,?3) ON CONFLICT(device_id,data_type) DO UPDATE SET value=MAX(value, excluded.value)",
            params![device_id, data_type, minimum as i64],
        )?;
        Ok(())
    }

    /// Persists one delivery for `target_id` and enforces the per-target
    /// pending backlog cap (`max_queue_size`). The oldest pending rows are
    /// evicted first, so an unreachable server can no longer grow the cache,
    /// the WAL, or the claim path without bound.
    pub fn enqueue_target(
        &self,
        target_id: &str,
        envelope: &EnvironmentEnvelope,
        max_pending: usize,
    ) -> Result<EnqueueOutcome, StateError> {
        let c = self.lock_state()?;
        let inserted = c.execute(
            "INSERT OR IGNORE INTO upload_deliveries(target_id,envelope_json,status,created_at_ms) VALUES(?1,?2,'pending',?3)",
            params![target_id, serde_json::to_string(envelope)?, Self::now_ms() as i64],
        )?;
        let evicted = Self::trim_target_backlog(&c, target_id, max_pending)?;
        if evicted > 0 {
            self.evicted.fetch_add(evicted as u64, Ordering::Relaxed);
        }
        Ok(EnqueueOutcome {
            inserted: inserted == 1,
            evicted,
        })
    }

    pub fn count_target_status(&self, target_id: &str, status: &str) -> Result<usize, StateError> {
        let c = self.lock_state()?;
        Ok(c.query_row(
            "SELECT COUNT(*) FROM upload_deliveries WHERE target_id=?1 AND status=?2",
            params![target_id, status],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    /// Claims the oldest pending delivery for `target_id` and marks it
    /// `in_flight` in the same statement.
    ///
    /// This is the upload hot path, so it stays O(1). It previously selected
    /// every pending row into a `Vec<(i64, EnvironmentEnvelope)>` and took only
    /// the first one, which meant materialising the whole backlog — ~1 GiB of
    /// JSON and a multi-GB `serde_json::Value` tree — per delivery poll.
    pub fn claim_next_target(
        &self,
        target_id: &str,
    ) -> Result<Option<(i64, EnvironmentEnvelope)>, StateError> {
        let c = self.lock_state()?;
        let row = c
            .query_row(
                "UPDATE upload_deliveries SET status='in_flight' WHERE id=\
                 (SELECT id FROM upload_deliveries WHERE target_id=?1 AND status='pending' \
                 ORDER BY id LIMIT 1) RETURNING id,envelope_json",
                params![target_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        match row {
            Some((id, raw)) => Ok(Some((id, serde_json::from_str(&raw)?))),
            None => Ok(None),
        }
    }

    pub fn claim_target(&self, target_id: &str, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute("UPDATE upload_deliveries SET status='in_flight' WHERE target_id=?1 AND id=?2 AND status='pending'", params![target_id, id])?;
        Ok(())
    }

    pub fn acknowledge_target(&self, target_id: &str, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_deliveries SET status='completed' WHERE target_id=?1 AND id=?2 AND status='in_flight'",
            params![target_id, id],
        )?;
        Ok(())
    }

    pub fn delivery_status(
        &self,
        target_id: &str,
        device_id: &str,
        data_type: &str,
        sequence: u64,
    ) -> Result<Option<String>, StateError> {
        let c = self.lock_state()?;
        Ok(c.query_row(
            "SELECT status FROM upload_deliveries WHERE target_id=?1 \
             AND COALESCE(json_extract(envelope_json,'$.device_id'),'')=?2 \
             AND COALESCE(json_extract(envelope_json,'$.data_type'),'')=?3 \
             AND COALESCE(json_extract(envelope_json,'$.sequence'),-1)=?4 \
             ORDER BY id LIMIT 1",
            params![target_id, device_id, data_type, sequence as i64],
            |r| r.get::<_, String>(0),
        )
        .optional()?)
    }

    pub fn event_complete(
        &self,
        device_id: &str,
        data_type: &str,
        sequence: u64,
    ) -> Result<bool, StateError> {
        let c = self.lock_state()?;
        let (total, acknowledged): (i64, i64) = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN status IN ('completed','cancelled') THEN 1 ELSE 0 END),0) \
             FROM upload_deliveries \
             WHERE COALESCE(json_extract(envelope_json,'$.device_id'),'')=?1 \
             AND COALESCE(json_extract(envelope_json,'$.data_type'),'')=?2 \
             AND COALESCE(json_extract(envelope_json,'$.sequence'),-1)=?3",
            params![device_id, data_type, sequence as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(total > 0 && total == acknowledged)
    }

    pub fn recover_target(&self, target_id: &str) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute("UPDATE upload_deliveries SET status='pending' WHERE target_id=?1 AND status='in_flight'", params![target_id])?;
        Ok(())
    }

    pub fn block_target(&self, target_id: &str, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_deliveries SET status='blocked' WHERE target_id=?1 AND id=?2",
            params![target_id, id],
        )?;
        Ok(())
    }

    pub fn cancel_target_delivery(&self, target_id: &str, id: i64) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_deliveries SET status='cancelled' WHERE target_id=?1 AND id=?2 AND status IN ('pending','in_flight','blocked')",
            params![target_id, id],
        )?;
        Ok(())
    }

    pub fn unblock_target(&self, target_id: &str) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_deliveries SET status='pending' WHERE target_id=?1 AND status='blocked'",
            params![target_id],
        )?;
        Ok(())
    }

    pub fn cancel_target_except_device(
        &self,
        target_id: &str,
        device_id: &str,
    ) -> Result<usize, StateError> {
        let c = self.lock_state()?;
        Ok(c.execute(
            "UPDATE upload_deliveries SET status='cancelled' WHERE target_id=?1 \
             AND status IN ('pending','in_flight') \
             AND COALESCE(json_extract(envelope_json,'$.device_id'),'') <> ?2",
            params![target_id, device_id],
        )?)
    }

    pub fn cancel_target_device(
        &self,
        target_id: &str,
        device_id: &str,
    ) -> Result<usize, StateError> {
        let c = self.lock_state()?;
        Ok(c.execute(
            "UPDATE upload_deliveries SET status='cancelled' WHERE target_id=?1 \
             AND status IN ('pending','in_flight') \
             AND COALESCE(json_extract(envelope_json,'$.device_id'),'') = ?2",
            params![target_id, device_id],
        )?)
    }

    pub fn cancel_target(&self, target_id: &str) -> Result<(), StateError> {
        let c = self.lock_state()?;
        c.execute(
            "UPDATE upload_deliveries SET status='cancelled' WHERE target_id=?1 AND status IN ('pending','in_flight')",
            params![target_id],
        )?;
        Ok(())
    }

    /// Prunes acknowledged delivery rows and caps the retained history. This
    /// keeps the rebuildable cache small even under long-running,
    /// high-frequency upload.
    pub fn cleanup_state_cache(
        &self,
        older_than: Duration,
        max_acknowledged: usize,
    ) -> Result<u64, StateError> {
        let cutoff = (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64)
            .saturating_sub(older_than.as_millis() as i64);
        let c = self.lock_state()?;
        let removed = c.execute(
            "DELETE FROM upload_deliveries WHERE status IN ('completed','cancelled') AND created_at_ms < ?1",
            params![cutoff],
        )? as u64;
        let _ = c.execute(
            "DELETE FROM upload_queue WHERE status IN ('completed','cancelled') AND created_at_ms < ?1",
            params![cutoff],
        );
        for target_id in Self::target_ids(&c)? {
            let _ = Self::trim_acknowledged_backlog(&c, &target_id, max_acknowledged);
        }
        let _ = c.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        );
        Ok(removed)
    }
}

#[allow(dead_code)]
fn _logging_level(_: LoggingLevel) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// `EnvironmentEnvelope::with_timestamp` raises the sequence to the current
    /// epoch, so these tests identify rows by their payload marker instead of by
    /// the sequence value they asked for.
    fn test_envelope(device_id: &str, marker: u64) -> EnvironmentEnvelope {
        EnvironmentEnvelope::with_timestamp(
            device_id,
            "wifi",
            1_700_000_000_000 + marker as i64,
            marker,
            serde_json::json!({ "marker": marker }),
        )
    }

    fn marker(envelope: &EnvironmentEnvelope) -> u64 {
        envelope.data["marker"].as_u64().unwrap()
    }

    #[test]
    fn oversized_cache_backlog_is_trimmed_and_compacted_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("state.sqlite3");
        let cache_path = dir.path().join("state_cache.sqlite3");
        let cap = ClientConfig::default().max_queue_size as usize;
        let inserted = cap + STATE_CACHE_COMPACTION_MIN_EVICTIONS + 1;
        // Payloads are padded so the cache genuinely exceeds the compaction
        // threshold without needing a production-sized backlog.
        let filler = "x".repeat(40_000);
        let mut connection = Connection::open(&cache_path).unwrap();
        connection.execute_batch(STATE_SCHEMA).unwrap();
        connection
            .execute(
                "INSERT INTO sequences(device_id,data_type,value) VALUES('device','wifi',42)",
                [],
            )
            .unwrap();
        let transaction = connection.transaction().unwrap();
        for index in 0..inserted {
            let distinct = serde_json::json!({
                "type": "environment_data",
                "version": 1,
                "device_id": "device",
                "data_type": "wifi",
                "timestamp": 1_700_000_000_000i64,
                "sequence": 1,
                "data": { "marker": index, "filler": filler },
            })
            .to_string();
            transaction
                .execute(
                    "INSERT INTO upload_deliveries(target_id,envelope_json,status,created_at_ms) \
                     VALUES('target',?1,'pending',0)",
                    params![distinct],
                )
                .unwrap();
        }
        transaction.commit().unwrap();
        drop(connection);
        let size_before = StateStore::state_cache_size(&cache_path);
        assert!(size_before > MAX_STATE_CACHE_BYTES);

        let store = StateStore::open(&config_path, &cache_path).unwrap();

        // The configured cap is enforced, and it is the newest rows that survive.
        assert_eq!(store.count_target_status("target", "pending").unwrap(), cap);
        // Startup trimming is reported through the same counter as runtime overflow.
        assert_eq!(store.evicted_total(), (inserted - cap) as u64);
        let (_, oldest_kept) = store.claim_next_target("target").unwrap().unwrap();
        assert_eq!(marker(&oldest_kept), (inserted - cap) as u64);
        // A large trim compacts the rebuildable cache instead of emptying it.
        assert!(StateStore::state_cache_size(&cache_path) < size_before);
        // Sequence bookkeeping is configuration-adjacent and is never trimmed.
        assert!(store.get_sequence("device", "wifi").unwrap().is_some());
    }

    #[test]
    fn claim_next_target_takes_one_row_and_marks_it_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::open(
            dir.path().join("state.sqlite3"),
            dir.path().join("state_cache.sqlite3"),
        )
        .unwrap();
        for index in 1..=3u64 {
            store
                .enqueue_target("target", &test_envelope("device", index), 100)
                .unwrap();
        }

        let (id, first) = store.claim_next_target("target").unwrap().unwrap();
        assert_eq!(marker(&first), 1);
        assert_eq!(
            store
                .delivery_status("target", "device", "wifi", first.sequence)
                .unwrap()
                .as_deref(),
            Some("in_flight")
        );
        // A claim must not touch any other pending row.
        assert_eq!(store.count_target_status("target", "pending").unwrap(), 2);
        store.block_target("target", id).unwrap();
        let (_, second) = store.claim_next_target("target").unwrap().unwrap();
        assert_eq!(marker(&second), 2);
    }

    #[test]
    fn pending_backlog_cap_evicts_the_oldest_rows_and_counts_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::open(
            dir.path().join("state.sqlite3"),
            dir.path().join("state_cache.sqlite3"),
        )
        .unwrap();
        for index in 1..=10u64 {
            store
                .enqueue_target("target", &test_envelope("device", index), 3)
                .unwrap();
        }

        assert_eq!(store.count_target_status("target", "pending").unwrap(), 3);
        assert_eq!(store.evicted_total(), 7);
        // The newest three survive in FIFO order.
        let first = store.claim_next_target("target").unwrap().unwrap().1;
        assert_eq!(marker(&first), 8);
    }

    #[test]
    fn cancel_target_except_device_filters_without_loading_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::open(
            dir.path().join("state.sqlite3"),
            dir.path().join("state_cache.sqlite3"),
        )
        .unwrap();
        for (device_id, index) in [("mine", 1u64), ("theirs", 2u64), ("theirs", 3u64)] {
            store
                .enqueue_target("target", &test_envelope(device_id, index), 100)
                .unwrap();
        }

        assert_eq!(
            store.cancel_target_except_device("target", "mine").unwrap(),
            2
        );
        assert_eq!(store.count_target_status("target", "pending").unwrap(), 1);
        assert_eq!(store.count_target_status("target", "cancelled").unwrap(), 2);
    }

    #[test]
    fn event_complete_requires_every_target_to_acknowledge() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::open(
            dir.path().join("state.sqlite3"),
            dir.path().join("state_cache.sqlite3"),
        )
        .unwrap();
        let envelope = EnvironmentEnvelope::with_timestamp(
            "device",
            "wifi",
            1_700_000_000_000,
            1_700_000_000_000,
            serde_json::json!({"mock": true}),
        );
        store.enqueue_target("a", &envelope, 100).unwrap();
        store.enqueue_target("b", &envelope, 100).unwrap();
        assert!(
            !store
                .event_complete("device", "wifi", envelope.sequence)
                .unwrap()
        );

        let (id, _) = store.claim_next_target("a").unwrap().unwrap();
        store.acknowledge_target("a", id).unwrap();
        assert!(
            !store
                .event_complete("device", "wifi", envelope.sequence)
                .unwrap()
        );

        let (id, _) = store.claim_next_target("b").unwrap().unwrap();
        store.acknowledge_target("b", id).unwrap();
        assert!(
            store
                .event_complete("device", "wifi", envelope.sequence)
                .unwrap()
        );
        assert!(
            !store
                .event_complete("device", "wifi", envelope.sequence + 1)
                .unwrap()
        );
    }
}
