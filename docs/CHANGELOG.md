# Changelog

## Unreleased

### 修复状态缓存整表加载导致的内存暴涨（2026-09-28）

用户报告桌面端 `remote-env-desktop.exe` 持续占用数 GB 内存。实测数据与定位过程：

- 现场：进程私有内存在空闲期约 300 MB，爆发峰值稳定在 **6,812 / 6,818 / 6,818 / 6,818 / 6,819 MB**（5 次独立爆发，离散度 <0.1%）；单次爆发在 38–115 s 内从约 300 MB 单调涨到峰值，CPU 满 1 核，句柄数（6,400–6,420）与线程数（150–156）平稳；爆发期间日志文件 4 分钟无写入。
- 根因：`UploadDispatcher::claim_next()` 调用 `StateStore::pending_target()`，后者以 `SELECT id,envelope_json FROM upload_deliveries WHERE target_id=?1 AND status='pending' ORDER BY id`（**无 `LIMIT`**）读取全部待上传行，`collect` 成 `Vec<(i64, EnvironmentEnvelope)>`，再由 `claim_next()` 取 `.into_iter().next()` 只用第一条。对活动数据库执行同一条 SQL 的实测结果为 171,746 行、**1016 MiB** JSON，仅materialize 成字符串列表即占用 1.9 GB RSS；`EnvironmentEnvelope.data` 是 `serde_json::Value`，解析树再膨胀 3–5 倍，因此每次调用产生 5–7 GB 瞬时分配。该调用持有进程级 `Mutex<Connection>`，期间所有其他 DB 操作（含状态日志）被阻塞。
- 放大条件：`scan_interval_seconds` 为 1 且服务端长期 `Reconnecting`（日志 5,412 次 Reconnecting / 189 次 Ready，0 条 completed），`upload_deliveries` 积压 171,756 行且 100% 为 `pending`，最旧记录约 10 天前；`state_cache.sqlite3` 2.46 GB + `-wal` 2.47 GB。配置项 `max_queue_size` 在 `upload_deliveries` 路径上从未被读取，`cleanup_state_cache()` 只清理 `completed`/`cancelled`，`pending` 永不回收。

修复内容：

- `StateStore::claim_next_target()`：用单条 `UPDATE upload_deliveries SET status='in_flight' WHERE id=(SELECT id ... LIMIT 1) RETURNING id,envelope_json` 原子领取并置位，热路径恒定 O(1)；`UploadDispatcher::claim_next()` 直接调用它，不再分开 select/claim。
- `StateStore::next_pending()` + `UploadQueue::claim_next()`：兼容队列路径同样改为 `LIMIT 1` 原子领取，不再把整个 `upload_queue` 读进内存。
- `cancel_target_except_device()` / `cancel_target_device()`：device_id 过滤下推到 SQL（`json_extract(envelope_json,'$.device_id')`），不再加载全部 pending/in_flight 行。
- `delivery_status()` / `event_complete()`：改为定点 SQL 查询；删除 `target_envelopes()` 与 `all_delivery_envelopes()`（后者原本加载整张表，所有状态、所有 target）。
- 积压上限落地：`enqueue_target(target_id, envelope, max_queue_size)` 按每个 target 的 `max_queue_size` 淘汰最旧的待上传行，累计淘汰数通过 `StateStore::evicted_total()` 暴露为 `RuntimeStatus.dropped`，UI 状态栏显示为「超限丢弃」。`cleanup_state_cache()` 与 UI 清理按钮按同一上限收敛 `completed`/`cancelled` 历史，并执行 `wal_checkpoint(TRUNCATE)` + `VACUUM`。
- 启动修复策略调整：原实现「缓存超过 64 MiB 就 `DELETE FROM upload_deliveries`」会无差别清空待上传数据（含最新数据）。现改为按 `max_queue_size` 裁剪积压，只有当一次裁剪淘汰 ≥1000 行且文件仍 >64 MiB 时才压缩（`wal_checkpoint(TRUNCATE)` + `VACUUM`）；既不再为新数据丢弃数据，也能让旧版本遗留的数 GB 缓存在首次启动时收敛。
- 新增回归测试 5 个：领取单行并置 `in_flight`（不影响其他行）、FIFO 淘汰与计数、device_id 过滤取消、跨 target 全部 ACK 才算完成、启动裁剪 + 压缩；`crates/core/tests/phase1.rs` 的既有用例改用新 API。

验证：`cargo fmt --all -- --check` PASS；`cargo check --workspace --all-targets` PASS；`cargo test --workspace --no-fail-fast` PASS（Core 8 单元 + phase1 15 + phase175c 12 + phase2a 3 + phase2b 3 + Windows 16，1 个 real-backend smoke 按既有约定 ignore）；`app/ui` `npm run build` PASS；`scripts/build-release.ps1` 重建出 0.2.5 的 `RemoteEnvCollector.exe` 与 `RemoteEnvCollector-Setup.exe`。

真实数据实测（新增 `crates/core/tests/state_cache_repair.rs`，环境变量驱动、默认 `#[ignore]`，对生产缓存的可丢弃副本运行）：

- 缓存 2,588,106,376 B / 172,342 行 / 载荷 1018 MiB → 启动修复后 9,703,424 B / `pending` 1000（= `max_queue_size`），`dropped` 如实报告 171,338，修复耗时 11.3 s（同一份 2.41 GB / 171,281 行数据另一次为 28.8 s，差异来自 WAL 大小与磁盘缓存）。
- 200 次 `claim_next_target` 最慢 1.1–11.9 ms，`pending` 精确减少 200（每次只动返回的那一行）。
- 探针进程峰值私有内存 12.7 MB、峰值工作集 17.2 MB；修复前同一份数据在应用内实测峰值为 6,819 MB。

### Tray auto-start `--tray` (2026-08-30)

- 新增自启动参数 `--tray`：以该参数启动时主窗口保持隐藏，程序驻留系统托盘并自动开始采集；托盘菜单仍可「打开主窗口/启动/停止/退出」。
- 实现：`main.rs` 解析参数；窗口配置改为默认隐藏，`RunEvent::Ready` 时普通模式显示窗口、托盘模式保持隐藏；setup 后台线程调用 `start_runtime` 自动开始采集（无有效服务器配置时记录 WARN，不弹窗崩溃）。
- UI 页面顶部新增 `--tray` 参数使用说明（快捷方式/命令示例）。
- 验证：`cargo check --workspace`、`cargo test --workspace`、`app/ui npm run build`、正式 Release 均 PASS；Release EXE 以 `--tray` 启动后主窗口 `IsWindowVisible=False` 且进程存活，普通模式窗口可见。Commits: `4f2407a`、`004fd5a`、`1576c87`。

### Upload payload alignment with RemoteEnvServer API (2026-08-30)

- Windows Wi-Fi upload now matches the server `WiFiData` schema completely: `interface`, `is_connected`, `gateway`, `dns_servers`, `ip_address` are filled from the live adapter via `GetAdaptersAddresses`/WLAN state when connected, and `is_connected` is only reported true when all required connection details are present; `signal_dbm` is emitted alongside `rssi`. RSSI values outside the server-valid dBm range are omitted rather than rejected.
- Wi-Fi `security` is now populated from `WlanGetAvailableNetworkList` DOT11 auth/cipher algorithms (`OPEN`, `WEP`, `WPA`, `WPA-PSK`, `WPA2`, `WPA2-PSK`, `WPA3`, `WPA3-ENT`, `WPA3-SAE`, `OWE`, or cipher name when auth is unknown) instead of always `[]`; connection addresses reject loopback/multicast/unspecified values before upload.
- Windows Bluetooth upload now reports real BLE `address_type` (`public`/`random` via WinRT) instead of always `unknown`; BLE `service_data` is parsed from AD types 0x16/0x20/0x21 into UUID-keyed Base64; RSSI is clamped to the server-valid range.
- Core combined Wi-Fi+Bluetooth envelope now carries the server Bluetooth standard fields at top level: `scan_started_at`, `scan_finished_at`, `is_enabled`, `devices`, `technology` (plus extension `wifi`/`bluetooth`/`captured_at_ms`). Legacy payload normalization also fills standard Wi-Fi/Bluetooth fields before resend.
- Collector auth `capabilities` now uses canonical values (`wifi`, `bluetooth`) instead of the legacy alias `ble`.
- Follow-up fix (user feedback): Wi-Fi and Bluetooth are uploaded as **independent envelopes** (`data_type="wifi"` and `data_type="bluetooth"`) instead of merging Wi-Fi into a Bluetooth envelope. The server selects and stores schemas by `data_type`, so the previous combined envelope hid Wi-Fi from the server's per-type latest-data/statistics views.
- Follow-up fix: per-device Bluetooth UI extensions (`mode`, per-device `technology`, `rawAdvertisementSections`) are stripped at the upload boundary; the server stores only canonical `BluetoothDevice` fields plus `raw`/`rawHex`/`rawLength`, while local RuntimeStatus snapshots keep the diagnostic fields for the UI.
- Verified: `cargo fmt --all -- --check` PASS, `cargo check --workspace` PASS, `cargo test --workspace` PASS (Core 2 unit + 14 phase1 + 1 ignored real-backend smoke + 9 phase175c + 3 phase2a + 3 phase2b, Windows 14), `app/ui` `npm run build` PASS. RemoteEnvServer `models.py` direct Pydantic checks (wifi envelope, bluetooth envelope, extension stripping, connected-wifi guard) PASS 6/6. Commit `5ab59af` (+ split-upload commits below).

### Phase 2 Runtime/UI stability repair (partial)

- 修复服务端 `sequence_rejected`：所有 sequence 生成和恢复路径统一使用 Unix epoch milliseconds，并以持久值保证严格递增；不再使用从 `1` 开始的旧计数或仅使用 `rejected+1` 的恢复值。
- 修复历史 Bluetooth Envelope 的非法 `technology: "bluetooth"`：启动恢复和 Runtime 组合均改为服务端允许的 `unknown`，新上传仅使用 `ble`、`bluetooth_classic`、`unknown`。
- 明确区分服务端 `rate_limited`：Worker 回收目标本地 in-flight 投递后继续无限重连，并使用 1/2/4/8/16/32/60 秒封顶指数退避，避免限流时忙循环；Runtime stop 可中断等待。
- `EnvironmentEnvelope` 的带时间构造、兼容队列 API、SQLite 序列状态和 Worker 的旧序号恢复均统一经过 Unix 毫秒下限；测试夹具不再用 `1/2` 作为有效序号。
- 已使用 sequence 修正后的源码重新构建 Windows Release，并验证最终 Portable EXE 进程存活 5 秒；真实后端复测仍待执行。

- Audited Windows/Core payloads against RemoteEnvServer `docs/api.md`: corrected Wi-Fi field names/types and band/security encoding, removed guessed security metadata, normalized Bluetooth canonical keys/technology/UUIDs, and retained Base64/HEX RAW representations. Rebuilt the Windows Tauri icon from `app/ui/res/mipmap-xxxhdpi/logo.png` into the configured multi-size `icon.ico`.

- Fixed dropped lifecycle commands by using FIFO command delivery, joined Runtime/collector workers during stop, and made desktop Stop remove the complete Runtime and ServerWorkers.
- Flushed events immediately when collection becomes active and surfaced persistence/dispatcher failures instead of silently discarding them.
- Enforced independent 5-second JSON heartbeat scheduling, real-pong freshness, fixed 60-second no-pong reconnect threshold, and heartbeat UI severity bands.
- Migrated persisted heartbeat configuration to 5 seconds after safe Token decryption and preserved per-profile Device ID behavior.
- Updated local lifecycle fixtures for explicit collection activation and Unix-millisecond sequences; workspace tests and Release build pass.
- Final packaged UI click/input E2E remains pending because pywinauto could not enumerate the Tauri WebView2 control tree.
- Verified the user-provided WSS endpoint with auth, device_list, environment_data, and successful data_result ACK. Fixed legacy Core control-frame parsing and one-shot smoke return semantics, and added Windows single-instance protection.
- Final workspace tests and Release rebuild passed after the real-backend repair; launching the final EXE twice leaves one Collector process.
- Fixed Tauri event-listener ACL by adding `core:event:default`; normalized Multi -> Single mode transitions to select a valid active profile even when the UI sends a stale/null active ID.
- Combined Wi-Fi and Bluetooth latest snapshots into one `environment` upload envelope with one sequence/ACK per pair; RuntimeStatus/UI now expose continuously refreshed snapshots, counts, details, and combined success/failure counters. BLE/Classic scans run concurrently with reliable BLE callback delivery and a 120-second rolling Bluetooth observation cache.
- Enabled WinRT extended BLE advertisements, initialized the WinRT apartment in the scanner, lengthened Classic inquiry, and verified the hardware probe improved to BLE=1 / Classic=3 on the validation host. Counts remain dependent on discoverable radio traffic.
- Finalized continuous combined snapshot behavior: one Wi-Fi+Bluetooth `bluetooth` packet per compatible pair, one sequence/ACK and success/failure increment, server-compatible top-level `devices`, live UI snapshots/details, reusable rolling Bluetooth cache, and parallel BLE/Classic scans.

### Phase 2-C Windows Desktop Production (partial)

- Added unified `0.2.0` version declarations and a Windows Release script that builds UI/Rust artifacts into `Release/Windows/`.
- Enabled Tauri NSIS bundling metadata and application icon configuration.
- Replaced the starter UI with a Chinese production surface for Runtime, server profile CRUD, token masking, collector options, readable errors, and queue status.
- Added Tauri runtime status event push, close-to-tray behavior, tray lifecycle actions, graceful Runtime shutdown, and WebSocket/auth/heartbeat server testing.
- Added explicit per-server Device ID input and used it for persistent authentication and upload identity.
- Added persistent server connection action, immediate Wi-Fi/Bluetooth scan actions, and JSON detail dialogs for the latest scan.
- Added runtime status fields for heartbeat liveness and latest heartbeat time; connected server cards show green status.
- Moved immediate native scans to Tauri blocking worker threads to keep the UI responsive.
- Added processed list-style Wi-Fi/Bluetooth detail dialogs instead of raw JSON-only output.
- Added `%APPDATA%\com.remoteenv.collector\logs\collector.log` diagnostic logging with levels, 5 MB rotation, and sensitive-header filtering.
- Set a restrictive local-resource CSP for the Tauri WebView.


### Phase 2-B Windows Bluetooth Complete

- Completed unified BLE + Classic Bluetooth Collector using WinRT `BluetoothLEAdvertisementWatcher` and native Bluetooth inquiry APIs.
- Added unified `bluetooth` event payload, shared sequence namespace, Runtime-owned worker, dynamic `bluetooth_enabled`, UI status, raw BLE AD section preservation, multi-server ACK isolation, disconnect recovery, and local fixtures.
- Real Windows probe verified BLE and Classic availability with 5 unique devices; no real backend credentials or upload test was used.

### Phase 2-A Runtime integration (partial)

- Added optional RuntimeSupervisor platform scan callback with stop-aware periodic scheduling, dynamic interval/enable updates, blocking isolation, and a 120-second timeout.
- Wi-Fi runtime status now exposes state, timestamps, AP count, scan counters, duration, and errors to the shared UI.
- The Tauri desktop starts the Windows WLAN provider through RuntimeSupervisor; uploads continue through the existing dispatcher and delivery rows.
- Revalidated the Windows WLAN probe with the adapter enabled: 1 interface, 10 BSS observations, and 1501 ms scan duration; `netsh` confirmed the radio was Software On.
- Added `phase2a.rs` local WebSocket integration coverage for Wi-Fi payload persistence, sequence allocation, target delivery ACK completion, and recovery envelope identity. Real backend Wi-Fi upload is still pending because credentials were not present in the process environment.

### Phase 1.75-C

- RuntimeSupervisor now owns the collector event channel and persists each event directly into `upload_deliveries`; the legacy `upload_queue` is no longer the Runtime upload path.
- DispatcherSupervisor starts one independently stopped worker per selected server and cancels removed targets.
- ServerWorker exposes per-target state, strict target-scoped ACKs, target-local recovery, capped reconnect, heartbeat, and permanent authentication blocking.
- Runtime status and the shared UI expose per-server state and real delivery counts.
- Local multi-server disconnect/recovery fixture coverage and standalone Python real-backend smoke verification passed; Phase 1.75-C is Complete.
- Added `phase175c.rs` with two independent local WebSocket listeners covering RuntimeSupervisor multi-target delivery, reconnect/resend, target removal, and permanent auth failure.
- Extended Phase 1.75-C coverage with profile replacement, Single-to-Multi transition, rate-limit isolation, heartbeat/auth observation, target delivery-state assertions, and worker heartbeat timeout handling.
- Corrected-endpoint standalone Python smoke completed TLS/auth/auth_result/device_list/heartbeat/pong/one marked environment_data/data_result ACK successfully; credentials were environment-only and cleaned up afterward.


- Added target-scoped `UploadDispatcher` groundwork and additive SQLite delivery storage for Single/Multi target resolution.
- The Rust environment-only smoke-test skeleton remains ignored by default; the real backend protocol chain was verified independently with Python.
- Added Windows WLAN research notes for Phase 2.
- Phase 1.75-B groundwork is superseded by the completed Phase 1.75-C live runtime integration.

### Added

- Phase 0 architecture, platform, protocol, UI, development, WebSocket, context, and changelog documentation.
- Initial Git repository for an otherwise empty RemoteEnvCollector directory.

### Verification

- Shared React UI completed `npm install` and `npm run build` successfully.
- Core Cargo validation passes with Rust `1.98.0`; full workspace validation is blocked by missing `app/desktop/src-tauri/icons/icon.ico`.

### Recorded

- RemoteEnvServer code-level upload ACK contract: `data_result`.
- Persistent monotonic sequence requirement per `(device_id, data_type)`.
- Tauri 2 + React shared UI and Rust 2024 workspace decision.
