//! Verification harness for the rebuildable state cache against a real,
//! pathological cache (the kind produced by an unreachable server plus a short
//! scan interval).
//!
//! It is ignored by default because it mutates the database it is pointed at,
//! and it needs a disposable copy of a production cache:
//!
//! ```text
//! REMOTE_ENV_CACHE_REPAIR_TEST=D:\Temp\cache-copy cargo test -p remote-env-core \
//!     --test state_cache_repair -- --ignored --nocapture
//! ```
//!
//! Evidence it produces on the reference cache (171,746 pending rows, 2.4 GB
//! file) after the O(1) claim fix: the startup repair trims the backlog to the
//! configured cap and each claim stays sub-millisecond, while the previous
//! whole-table claim took ~1.4 s and a multi-GB transient allocation.

use remote_env_core::config::ClientConfig;
use remote_env_core::state::StateStore;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn snapshot(cache: &Path) -> (i64, i64, i64) {
    let connection = Connection::open(cache).expect("open cache for inspection");
    let total = connection
        .query_row("SELECT COUNT(*) FROM upload_deliveries", [], |row| {
            row.get::<_, i64>(0)
        })
        .expect("count rows");
    let pending = connection
        .query_row(
            "SELECT COUNT(*) FROM upload_deliveries WHERE status='pending'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("count pending rows");
    let payload = connection
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(envelope_json)),0) FROM upload_deliveries",
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("sum payload");
    (total, pending, payload)
}

fn targets(cache: &Path) -> Vec<String> {
    let connection = Connection::open(cache).expect("open cache for inspection");
    let mut statement = connection
        .prepare("SELECT DISTINCT target_id FROM upload_deliveries")
        .expect("prepare target query");
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query targets")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect targets");
    ids
}

fn cache_size(cache: &Path) -> u64 {
    ["", "-wal", "-shm"]
        .into_iter()
        .filter_map(|suffix| {
            let file: PathBuf = if suffix.is_empty() {
                cache.to_path_buf()
            } else {
                PathBuf::from(format!("{}{suffix}", cache.display()))
            };
            std::fs::metadata(file).ok().map(|metadata| metadata.len())
        })
        .sum()
}

#[test]
#[ignore = "needs REMOTE_ENV_CACHE_REPAIR_TEST pointing at a disposable state cache copy"]
fn repairs_a_real_oversized_cache_and_keeps_claims_constant_time() {
    let Ok(directory) = std::env::var("REMOTE_ENV_CACHE_REPAIR_TEST") else {
        eprintln!("skipped: REMOTE_ENV_CACHE_REPAIR_TEST is not set");
        return;
    };
    let directory = PathBuf::from(directory);
    let config_path = directory.join("state.sqlite3");
    let cache_path = directory.join("state_cache.sqlite3");
    assert!(
        cache_path.exists(),
        "missing cache copy at {}",
        cache_path.display()
    );

    let size_before = cache_size(&cache_path);
    let (rows_before, pending_before, payload_before) = snapshot(&cache_path);
    let targets = targets(&cache_path);
    println!(
        "BEFORE cache={size_before} bytes rows={rows_before} pending={pending_before} \
         payload={payload_before} bytes targets={}",
        targets.len()
    );

    let started = Instant::now();
    let store = StateStore::open(&config_path, &cache_path).expect("state cache must open");
    let repair = started.elapsed();

    let cap = store
        .load_config()
        .expect("read config")
        .unwrap_or_default()
        .max_queue_size;
    let size_after = cache_size(&cache_path);
    let (rows_after, pending_after, payload_after) = snapshot(&cache_path);
    let evicted = store.evicted_total();
    println!(
        "AFTER  cache={size_after} bytes rows={rows_after} pending={pending_after} \
         payload={payload_after} bytes evicted={evicted}"
    );
    println!("REPAIR took {:?} (configured max_queue_size={cap})", repair);

    assert!(
        pending_after <= cap as i64,
        "pending backlog {pending_after} must respect the cap {cap}"
    );
    assert!(
        pending_after < pending_before,
        "a pathological backlog must be trimmed on open"
    );
    assert!(
        size_after < size_before,
        "a large trim must compact the cache"
    );

    // Each claim must stay O(1): the previous implementation materialised the
    // whole backlog (~1.4 s and a multi-GB allocation) for every single claim.
    let mut claimed = 0usize;
    let mut slowest = Duration::ZERO;
    for _ in 0..200 {
        for target in &targets {
            let started = Instant::now();
            if store
                .claim_next_target(target)
                .expect("claim must not fail")
                .is_some()
            {
                claimed += 1;
            }
            slowest = slowest.max(started.elapsed());
        }
    }
    println!(
        "CLAIM  claimed={claimed} slowest={slowest:?} of {} calls",
        200 * targets.len()
    );
    assert!(claimed > 0, "the trimmed backlog must still be claimable");
    assert!(
        slowest < Duration::from_millis(100),
        "slowest claim {slowest:?} indicates the backlog is still being scanned"
    );

    // Each claim moves exactly one row from pending to in_flight.
    let (_, pending_after_claims, _) = snapshot(&cache_path);
    println!("POST   pending={pending_after_claims}");
    assert_eq!(
        pending_after_claims,
        pending_after - claimed as i64,
        "claims must only touch the rows they return"
    );
    assert_eq!(ClientConfig::default().max_queue_size, cap);
}
