# Current Context

## Read this first

Read this file, `ARCHITECTURE.md`, and `DEVELOPMENT.md` before changes. For transport work also read `PROTOCOL.md` and `WEBSOCKET.md`.

## Current round: 修复状态缓存整表加载导致的内存暴涨（2026-09-28）

Status: 已修复（Core + Windows Release 重建），回归测试与打包验证见 CHANGELOG。

用户报告桌面端 `remote-env-desktop.exe` 持续占用数 GB 内存。实测定位到上传热路径的整表加载：

- 现场：进程私有内存空闲约 300 MB，爆发峰值稳定在 6,812–6,819 MB（5 次独立爆发，离散度 <0.1%），单次爆发在 38–115 s 内单调涨到峰值，CPU 满 1 核，句柄/线程数平稳；爆发期间全局 DB 锁被独占，日志 4 分钟无输出。
- 根因：`UploadDispatcher::claim_next()` → `StateStore::pending_target()` 用无 `LIMIT` 的 `SELECT` 读取**全部**待上传行并反序列化为 `Vec<(i64, EnvironmentEnvelope)>`，再取第一条。实测 171,746 行积压返回 1016 MiB JSON；`EnvironmentEnvelope.data` 是 `serde_json::Value`，解析树膨胀 3–5 倍，形成 5–7 GB 瞬时分配。
- 放大条件：`scan_interval_seconds=1` + 服务端长期 `Reconnecting`，投递表积压 171,756 行（100% pending，最旧约 10 天），缓存文件 2.46 GB + WAL 2.47 GB；`max_queue_size` 在该路径未生效，`cleanup_state_cache` 只清理 `completed`/`cancelled`。
- 修复：`claim_next_target()` 单语句原子领取（`UPDATE ... LIMIT 1 ... RETURNING`）；`next_pending()` 同理修复兼容队列；`cancel_target_*` 的 device_id 过滤下推 SQL；`delivery_status`/`event_complete` 改为定点 SQL 并删除 `target_envelopes`/`all_delivery_envelopes`；`enqueue_target` 落实每 target 的 `max_queue_size` 上限（淘汰最旧 pending，计数经 `RuntimeStatus.dropped` 显示）；启动修复改为「按上限裁剪 + 必要时压缩」，不再无差别清空待上传数据。
- 详细改动、实测数据与验证命令见 `CHANGELOG.md` 与 `ARCHITECTURE.md` 的 "Bounded delivery backlog and O(1) claim"。

## Current round: Upload payload alignment with RemoteEnvServer API (2026-08-30)

Status: Implemented, source-verified, and packaged into a fresh Windows Release.

### Tray auto-start `--tray` (same round, after user request)

用户要求新增自启动参数 `--tray`。已实现并验证：

- `app/desktop/src-tauri/src/main.rs`：解析 `--tray` 并传入 `run(tray_start)`。
- `app/desktop/src-tauri/src/lib.rs`：
  - `tauri.conf.json` 窗口 `visible: false`（默认隐藏，避免托盘模式闪现）；
  - `RunEvent::Ready` 时普通模式 `window.show()`，托盘模式保持隐藏；
  - setup 后台线程（延迟 500ms）调用 `start_runtime` 自动开始采集；无有效服务器配置时记录 WARN，不崩溃；
  - 托盘菜单原有「打开主窗口/启动/停止/退出」不变。
- `app/ui/src/main.tsx` + `styles.css`：页面顶部新增 `--tray` 使用说明条（含命令示例）。
- 验证：`cargo check --workspace` PASS；`cargo test --workspace` PASS；`app/ui npm run build` PASS；正式 Release PASS。Release EXE 实测：`--tray` 启动 8 秒后进程存活、主窗口（标题「远程环境采集器」）`IsWindowVisible=False`；普通启动主窗口 `IsWindowVisible=True`。日志确认「收到 --tray 参数，隐藏主窗口并自动开始采集」。
- Commits: `4f2407a`（feat）、`004fd5a`（Ready 隐藏）、`1576c87`（默认隐藏窗口配置）。

### Follow-up fix (user feedback, same round)

用户反馈两个问题：(1) WiFi 信息没有成功上传；(2) 服务端看到大量蓝牙扩展字段（`mode`/`rawAdvertisementSections`/per-device `technology`）。

**根因与修复**：
1. **WiFi 未上传**：`Runtime::persist_latest_events` 此前在 WiFi+蓝牙都启用时把两者合并为一个 `data_type="bluetooth"` envelope，WiFi 只作为 `data.wifi` 扩展字段。服务端按 `data_type` 选择并保存 schema，因此 WiFi 永远不以 `data_type="wifi"` 入库/展示。已改为**每个采集源独立上传**：WiFi 事件 → `data_type="wifi"`（`WiFiData`），蓝牙事件 → `data_type="bluetooth"`（`BluetoothData`），不再合并、不再丢弃。
2. **蓝牙扩展字段**：服务端 `BluetoothDevice` 标准字段（address/address_type/name/is_connected/is_paired/rssi/tx_power/manufacturer_id/manufacturer_data/service_uuids/service_data/raw/rawHex/rawLength/timestamp）此前已完整上传；用户看到的 `mode`/`technology`/`rawAdvertisementSections` 是 `extra="allow"` 保留的扩展字段，不是标准字段缺失。为保持服务端数据只含协议字段，上传边界（`normalize_protocol_data`）现在剥离每个 device 的 `mode`、per-device `technology`、`rawAdvertisementSections`；本地 `RuntimeStatus` 快照仍保留这些诊断字段供 UI 展示。

**验证**：`cargo fmt --all -- --check` PASS；`cargo check --workspace` PASS；`cargo test --workspace` PASS（phase1 14+1 忽略、phase175c 9、phase2a 3、phase2b 3、Windows 14）；`app/ui npm run build` PASS；RemoteEnvServer `models.py` 直接 Pydantic 校验（独立 wifi envelope、独立 bluetooth envelope、扩展字段剥离、connected-wifi 缺 gateway 拒绝）6/6 PASS。正式 Release 重建见下文。

本轮核心目标是把 Core/Windows 上传数据结构严格对齐服务端 API（`RemoteEnvServer/remote_env_server/models.py` + `docs/api.md`）。此前 Windows Wi-Fi 上传只发送 `scan_started_at/scan_finished_at/networks`，缺少服务端标准字段；蓝牙 `address_type` 恒为 `unknown`、BLE `service_data` 从未解析；Wi-Fi+蓝牙组合 envelope 顶层缺少 Bluetooth schema 标准字段。

### 本轮完成

1. **Windows Wi-Fi 上传补全标准字段**（`crates/platform-windows/src/wifi/wlan.rs`、`model.rs`、`collector.rs`）：
   - 顶层 `WiFiData` 现包含 `interface`、`is_connected`、`gateway`、`dns_servers`、`ip_address`。
   - 使用 `GetAdaptersAddresses`（IpHelper，`IF_TYPE_IEEE80211` 过滤 + WLAN 接口 GUID 匹配 AdapterName/NetworkGuid）采集活动 Wi-Fi 适配器的 IP/网关/DNS。
   - `is_connected` 仅在连接详情（gateway+ip_address）齐全时报告 true；否则如实报告 false，避免服务端 `connected WiFi data requires gateway, dns_servers, and ip_address` 校验拒绝。
   - 每个 network 增加服务端标准字段 `signal_dbm`（与 `rssi` 同为 dBm）；RSSI 钳制到服务端合法范围 `[-150, 0]`，超出置空。
   - `Cargo.toml` 增加 windows-sys features：`Win32_NetworkManagement_IpHelper`、`Win32_NetworkManagement_Ndis`、`Win32_Networking_WinSock`。

2. **Windows 蓝牙补全标准字段**（`crates/platform-windows/src/bluetooth/ble.rs`、`collector.rs`）：
   - BLE `address_type` 从 WinRT `BluetoothAddressType()` 读取真实值 `public`/`random`，仅 API 无法分类时回退 `unknown`（服务端 Literal 允许 `public/random/static_random/unknown`）。
   - BLE `service_data` 从 AD types `0x16`(16-bit)/`0x20`(32-bit)/`0x21`(128-bit) 解析为 UUID-keyed Base64。
   - BLE RSSI 钳制到服务端合法范围 `[-150, 0]`。
   - 蓝牙上传 devices 已含服务端全部标准字段（address/address_type/name/is_connected/is_paired/rssi/tx_power/manufacturer_id/manufacturer_data/service_uuids/service_data/raw/rawHex/rawLength/timestamp）。

3. **Core 上传边界规范化**（`crates/core/src/runtime.rs`、`protocol.rs`）：
   - Wi-Fi 与蓝牙现按各自 `data_type` 独立上传：`data_type="wifi"` 走 `WiFiData`，`data_type="bluetooth"` 走 `BluetoothData`，不再合并为一个蓝牙 envelope（服务端按 `data_type` 选 schema，合并会导致 WiFi 无法以 `wifi` 类型入库）。
   - `normalize_protocol_data` 扩展：WiFi 数据补齐 `is_connected=false`/`dns_servers=[]` 及 network `security=[]` 默认；Bluetooth 数据补齐 `scan_started_at/scan_finished_at/is_enabled/devices` 默认，并在上传边界剥离 per-device UI 扩展（`mode`/`technology`/`rawAdvertisementSections`），旧持久化 payload 在恢复/重发前也会被归一化。

4. **认证 capabilities 规范化**（`crates/core/src/worker.rs`、`transport.rs`）：Collector auth `device.capabilities` 从 `["wifi","ble","bluetooth"]` 改为 canonical `["wifi","bluetooth"]`，不再使用历史别名 `ble`。

### 验证结果

- `cargo fmt --all -- --check`：PASS。
- `cargo check --workspace`：PASS。
- `cargo test --workspace`：PASS。计数：Core 2 unit、phase1 14 passed/1 ignored（real-backend smoke 忽略）、phase175c 9、phase2a 3、phase2b 3；Windows 14（新增 WiFi 连接字段、BLE service_data/address_type/rssi 回归）。
- `app/ui` `npm run build`：PASS。
- 服务端 Pydantic schema 真实校验（直接加载 `RemoteEnvServer/remote_env_server/models.py`，7/7 PASS）：WiFi disconnected/connected 均接受、connected 缺 gateway 拒绝、Bluetooth 标准 payload 接受、组合 envelope 接受、非法 `technology="bluetooth"` 与非法 `address_type` 拒绝。临时脚本已删除。
- 真实硬件：`windows_wifi_scan` example 返回 `interface: Some("AIC8800D80 USB WiFi")`, `is_connected: false`（本机未连接 Wi-Fi，符合服务端不伪造连接详情的要求），network 含 `rssi=-77`, `signal_dbm=-77`, `channel=40`, `frequency_mhz=5200`, `band=5ghz`。`windows_bluetooth_scan` example 返回 BLE=3、Classic=3、首个设备 `address_type=public`、`rssi=-56`。
- 正式 Release：`scripts/build-release.ps1` PASS。产物：`Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe`（12,509,696 bytes）、`Release/Windows/RemoteEnvCollector-Setup.exe`（3,104,851 bytes）。EXE 启动存活 6 秒后停止（进程冒烟，非 UI 点击 E2E）。

### 当前限制 / 未完成

- 真实后端（用户提供的 WSS + Token）上传复测仍未执行；本轮以服务端 models.py 的真实 Pydantic 校验替代，但没有服务端进程/网络证据。
- 打包后 UI 按钮点击 E2E（Start/Stop/服务器管理/详情）仍未完成；无 WebView2 自动点击环境。
- Classic Bluetooth 无 RSSI/RAW/service data：原生 inquiry API 不提供，保持字段缺省（服务端接受 null/空）。
- Wi-Fi `security` 已从 `WlanGetAvailableNetworkList` 的 DOT11 auth/cipher 映射填充；若个别驱动不返回可见网络列表，该 BSS 记录仍可能为空数组。

### 下一步

1. 使用用户提供的真实后端凭据（仅进程环境变量注入）复测 Wi-Fi/蓝牙上传与 ACK，确认服务端实际接受新 payload。
2. 在交互式桌面会话中完成打包 UI 点击验收。
3. 之后可进入下一 Phase（Android/Linux/macOS 采集器按需开发）。

### 本轮 commit

- `48fac3f` fix: populate Wi-Fi security from WlanGetAvailableNetworkList
- `ac226f8` fix: upload Wi-Fi and Bluetooth as independent server envelopes
- `5a3b693` docs: document independent Wi-Fi/Bluetooth uploads
- `5ab59af` fix: align upload payloads with RemoteEnvServer API schema
- `263d45d` chore: print Wi-Fi connection fields in scan example
- `372cc34` chore: show Bluetooth address_type and service_data in scan example

### 工作区状态

- 本轮修改已提交；工作区仍有此前已存在的未提交改动：`app/desktop/src-tauri/src/lib.rs`、`crates/core/src/config.rs`、`crates/core/tests/phase2b.rs`（部分内容）、`Release/Windows/*` 二进制（Release 构建重生成）。未回滚、未提交无关内容。


后续修正：用户反馈真实服务端返回 `sequence_rejected / sequence is not newer`。已统一所有生产 sequence 入口：`StateStore::next_sequence` 委托 Unix 毫秒分配，`EnvironmentEnvelope::with_timestamp` 也会将传入 sequence 提升到当前 Unix 毫秒下限，`sequence_rejected` 恢复使用 `max(now_ms, rejected + 1)`，旧持久状态不会回退为 1/2 等计数值。相关测试已改为验证 Unix 毫秒量级和严格递增。

This round audited the active Windows/Core payload boundary against `D:\Files\Develop\Algorithm_Development\Python\RemoteEnvProject\RemoteEnvServer\docs\api.md`. Wi-Fi now serializes `rssi`, numeric `frequency_mhz`, canonical band values, and `security: string[]`; guessed nested security metadata and Windows-only fields are not uploaded. Bluetooth now uses server-compatible snake_case fields, accepted `technology` values, full 128-bit UUID strings, Base64 for binary values, and preserves diagnostic `mode` only as an extension. Sequence allocation keeps the required `max(now_ms, last+1)` monotonic semantics, and envelope timestamps use the collector event timestamp rather than a later arbitrary wall-clock value.

The Tauri icon was rebuilt from `app/ui/res/mipmap-xxxhdpi/logo.png` into a multi-size `app/desktop/src-tauri/icons/icon.ico`; `tauri.conf.json` already points to this icon for Windows bundles.

本轮最终验证：`cargo fmt --all` PASS；`cargo check --workspace` PASS；`cargo test --workspace` PASS（14 phase1 tests + 1 ignored real-backend smoke、8 phase175c、3 phase2a、3 phase2b、Windows 12 tests；缺少环境变量的 real-backend smoke 未执行）；后续补充 `cargo check --workspace` 与 Windows 12 项测试在增加 `address_type`/网络 timestamp 后仍 PASS；`app/ui` 的 `npm run build` PASS；`scripts/build-release.ps1` 正式 Windows Release PASS。最终产物：`Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe`（12,438,528 bytes）和 `Release/Windows/RemoteEnvCollector-Setup.exe`（3,101,560 bytes）。复制后的 EXE 启动并保持存活 5 秒后停止，属于进程冒烟而非完整 UI 点击验收。服务器端 Pydantic 运行时验证未执行，因为当前 Server 项目 Python 环境缺少 `fastapi` 依赖；协议字段依据已读取的 `api.md` 与 `models.py` 审查，并由本地 Rust fixtures 覆盖。

本轮工作区仍包含此前已存在的 Tauri 生命周期、Core 测试和 Release 二进制变更；未回滚。sequence 修正源代码已通过本地检查/测试，`rate_limited` 退避修正后的正式 Release 已重建并完成 EXE 5 秒进程冒烟；当前仍未完成：真实 Windows Wi-Fi/Bluetooth 后端上传复测、安装包安装验收、WebView2 UI 自动点击/截图 E2E。下一步应先完成真实后端复测，再在可用的交互式 Windows UI 自动化环境中完成其他验收；在此之前 Phase 2-C 继续保持 Partial。

2026-08-30 rate limit follow-up: ServerWorker 对 `rate_limited` 明确返回本地 `RateLimited`，不再把它伪装成普通连接错误；worker 仍无限重连，退避为 `1s,2s,4s,8s,16s,32s,60s,60s...`，只有真实 `data_result` ACK 后重置退避，Runtime stop 可中断等待。新增指数退避封顶测试通过。正式 Release：`Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` 12,443,136 bytes，安装包 3,096,876 bytes；EXE 5 秒启动冒烟通过。真实后端限流复测尚未执行。

2026-08-30 technology follow-up: 服务端实际拒绝旧缓存中的顶层 `technology="bluetooth"`。API 文档和服务端 `BluetoothData` 明确只允许 `ble`、`bluetooth_classic`、`unknown`。已在 Bluetooth Runtime 组合和 SQLite 打开时的 legacy pending/in-flight/blocked payload normalization 增加兼容迁移，将旧 `bluetooth` 转为 `unknown`；Windows 新采集路径本身使用 canonical 值。修正后的 Release 尚待重建，真实后端复测尚未执行。

技术判断：API 文档与服务端 `models.py` 一致，`technology="bluetooth"` 严格不合法；本次错误来自旧持久化 Envelope/组合数据在实际上传前未经过统一 DTO 归一化。现在 `EnvironmentEnvelope::with_timestamp`、Dispatcher 持久化边界、Runtime 组合和 SQLite 恢复都会归一化该旧值为 `unknown`，因此不会继续把旧值原样重传。

本次源代码验证：`cargo check --workspace` PASS；`cargo test --workspace` 当前最后一轮曾因旧 Phase 1 fixture 仍断言 `sequence=1` 而失败，修正后 `phase1` 和 Phase 2 相关测试已通过；新增 `technology="bluetooth" -> "unknown"` 回归断言已加入。尚未对本轮 technology 修正后的完整 workspace 重新跑完最终全量测试和 Release。

2026-08-30 sequence follow-up: 用户实际日志显示服务端拒绝旧 sequence。已修正 `StateStore::next_sequence`、`Runtime`、`EnvironmentEnvelope::with_timestamp` 和 `ServerWorker` recovery，所有新建/恢复 sequence 都至少为当前 Unix epoch milliseconds，并保持持久状态严格递增。测试 `phase1` 14 passed/1 ignored，`cargo check --workspace` passed。该修正尚需正式 Release 重建和真实后端复测。

Sequence follow-up verification: `cargo check --workspace` PASS；`cargo test --workspace` PASS（phase1 14 passed/1 ignored、phase175c 8 passed、phase2a 3 passed、phase2b 3 passed、Windows 12 passed）；`app/ui` `npm run build` PASS；正式 `scripts/build-release.ps1` PASS。最终 sequence-fix Release：`Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` 12,438,528 bytes，`Release/Windows/RemoteEnvCollector-Setup.exe` 3,101,560 bytes；EXE 启动 5 秒存活后停止。真实后端 sequence 复测尚未执行。

Windows BLE observations now retain the complete AD/scan-response byte stream and serialize the server/VirEnvTester-compatible fields on each `data.devices` record: `rawHex`, `rawLength`, and `raw`, where `raw` is standard ASCII Base64. Classic Bluetooth records keep these fields absent because the native inquiry API does not provide advertisement bytes. The existing parsed fields and `rawAdvertisementSections` remain available; this change does not alter `data_type` (`bluetooth`) or the combined envelope structure.

Verified: `cargo fmt --all` passed; `cargo check --workspace` passed; `cargo test -p remote-env-platform-windows` passed (12 tests), including exact Base64 regression coverage; `cargo test --workspace` passed; `app/ui` `npm run build` passed. Formal Windows Release build passed with `scripts/build-release.ps1`. Final artifacts: `Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` (12,461,056 bytes) and `Release/Windows/RemoteEnvCollector-Setup.exe` (3,101,083 bytes). The copied Release EXE launched and remained alive for 5 seconds, then was stopped. This is process smoke evidence, not manual UI click E2E; real hardware Bluetooth scan and real backend upload were not rerun in this round.

Core files changed: `crates/core/src/bluetooth.rs`, `crates/platform-windows/src/bluetooth/ble.rs`, `crates/platform-windows/src/bluetooth/classic.rs`, `crates/platform-windows/src/bluetooth/model.rs`, `crates/platform-windows/src/bluetooth/collector.rs`; protocol/session docs updated. Commit: `635aa84` (`fix: upload Windows Bluetooth raw data as Base64`). The worktree still contains pre-existing unrelated source changes and generated Release binary modifications; they were not staged or reverted. Phase 2-B remains locally complete. This RAW format round is complete for code, tests, UI build, and Release packaging; manual desktop UI click acceptance and fresh real backend/hardware evidence remain outside this round.


Phase 2-C desktop lifecycle repair remains Partial. This round found that the persisted user config had `heartbeat_interval_seconds=15` and `scan_interval_seconds=30`, while the Runtime worker previously hardcoded/used inconsistent values. It also found that existing AppData logs contained only Tauri command-entry records, not worker protocol or scan evidence. Source changes now add safer status intent handling, async supervisor join behavior, richer bridge logging, UI listener reconciliation, per-operation busy guards, and protocol control-frame tolerance. These changes compile, but they are not accepted as behaviorally complete until the full integration tests and real desktop clicks pass.

## Completed

- Read RemoteEnvServer API docs and active WS implementation.
- Chosen Rust 2024 workspace plus Tauri 2 and shared React + TypeScript UI.
- Defined isolated Windows, Android, Linux, and macOS crates.
- Documented exact `data_result` ACK and persistent sequence constraints.
- Windows WLAN API is isolated in `crates/platform-windows` and uses generated `windows-sys` WLAN bindings.
- `RuntimeSupervisor::start_with_collector` runs the platform scan through a stop-aware periodic worker, `spawn_blocking`, dynamic `wifi_enabled`/interval configuration, and bounded timeout.
- `crates/core/tests/phase2a.rs` verifies Wi-Fi payload -> Runtime -> upload delivery -> local WebSocket auth/device_list/upload/ACK -> completed, plus same envelope/sequence recovery after disconnect.
- Real Windows probe with Software Radio On: 1 interface, 10 BSS observations, 1501 ms. `netsh` reported 6 SSID groups and multiple BSS entries.

## Not implemented

- Real backend Wi-Fi upload with `CollectTestor` credentials; credentials were not present in the environment and were not searched for or stored.
- Scan-completion notification callback; current provider uses a bounded 1500 ms wait after `WlanScan` before querying BSS cache.
- Full authentication/encryption IE parsing and persisted scan history.
- Full Tauri tray lifecycle and push-based UI status events.
- Android, Linux, and macOS collectors.

## Phase 2-B status

Status: Complete. Windows BLE uses WinRT `BluetoothLEAdvertisementWatcher`; Classic Bluetooth uses native inquiry APIs. Both enter one `BluetoothCollector`, one `CollectorEvent(data_type="bluetooth")`, one `(device_id, "bluetooth")` sequence namespace, and the existing multi-target delivery pipeline. Runtime owns one Bluetooth worker with `bluetooth_enabled`, shared scan interval, dynamic configuration, source-failure isolation, and truthful status. Unknown BLE AD sections are retained as `source`, `ad_type`, and uppercase `data_hex`.

## Phase 2-A status

Status: Partial. All local code and test gates pass, and real Windows hardware scan passes. The only requested acceptance evidence still missing is real backend Wi-Fi upload and ACK using user-provided environment credentials. Do not mark Complete until that test is executed successfully.

## Verification

- `cargo fmt --check`: PASS
- `cargo check --workspace`: PASS
- `cargo check -p remote-env-core` and `cargo check -p remote-env-desktop`: PASS after the latest source changes.
- `app/ui`: `npm run build`: PASS; latest bundle includes per-operation guards and listener reconciliation.
- Playwright `1.62.0`, Chromium, pywinauto `0.6.9`: installed.
- Native desktop process/UIA discovery: process starts and window `远程环境采集器` is visible; pywinauto enumeration hung on the Tauri/WebView2 tree, and CDP port probing was unavailable. Actual button clicks and DOM assertions: NOT COMPLETED.
- `cargo test -p remote-env-core --test phase175c`: STILL FAILS (3/8 previously; latest run also exposed stale stop assertion and remaining fixture timeouts). Do not mark behavior complete.
- `cargo fmt --all -- --check`: FAIL because pre-existing formatting differences remain in `crates/core/src/state.rs` and `crates/core/tests/phase2b.rs`.
- Rebuilt from cleaned Rust target: PASS; `cargo clean` followed by the Tauri Release pipeline completed from source.
- Release artifacts: `Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` (12,103,680 bytes), `Release/Windows/RemoteEnvCollector-Setup.exe` (3,059,089 bytes), both version `0.2.0`.
- Packaged nested EXE process smoke: PASS; remained alive for 5 seconds and was then stopped. The root-level `Release/Windows/RemoteEnvCollector.exe` path is not produced by the current script.
- New source Release rebuild after latest changes: PASS; `release-build-new.log` confirms fresh React build, Tauri optimized compilation, and NSIS packaging.
- New artifacts: `Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` (12,094,464 bytes) and `Release/Windows/RemoteEnvCollector-Setup.exe` (3,059,956 bytes), both version `0.2.0`.
- Latest source changes (listener installation no longer reports a false failure, pending connection state is retained until Ready, and per-operation state is preserved) pass `npm run build` and `cargo check -p remote-env-desktop`.
- `cargo run -p remote-env-platform-windows --example windows_wifi_scan`: PASS, 1 interface, 10 networks, 1501 ms.
- `netsh wlan show interfaces`: Hardware On, Software On.
- `netsh wlan show networks mode=bssid`: 6 visible SSID groups, multiple BSS entries.
- Root build entrypoint: `build-release-windows.bat` uses `%~dp0`/relative paths, runs `cargo clean`, invokes `scripts/build-release.ps1`, writes the root log, validates EXE/installer existence and size, then pauses for double-click visibility. The BAT was executed via `cmd`, but its console output is not reliable in the non-interactive tool host; the direct PowerShell release script run succeeded and produced the artifacts below.
- Latest direct release verification log: `release-build-final.log`; React build, Tauri optimized build, and NSIS bundle all PASS.
- Latest artifacts: `Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` (12,094,464 bytes) and `Release/Windows/RemoteEnvCollector-Setup.exe` (3,059,986 bytes), version `0.2.0`; packaged EXE remained alive and responsive for 5 seconds.
## Phase 2-C status

Status: Partial. Windows Release pipeline, unified version `0.2.0`, Chinese desktop UI, server profile CRUD, token masking, runtime status push, and close-to-tray lifecycle are implemented. Portable artifact generation is available through `scripts/build-release.ps1`. Clean-machine execution, installer execution, and final release smoke evidence remain pending.

## Phase 2 Runtime/UI stability round

Status: **Partial**. This round fixed command delivery and lifecycle issues: Runtime commands now use an unbounded FIFO channel, Runtime and collector workers are joined on stop, desktop Stop removes and synchronously stops the Runtime, and cached events are flushed immediately when collection is enabled. Persistence/dispatcher errors are no longer silently discarded. Server workers use the configured heartbeat cadence, send JSON `{"type":"ping"}` independently, require real pong frames for heartbeat freshness, and force reconnect after 60 seconds without pong. Existing persisted heartbeat intervals are migrated to 5 seconds after decrypting profile tokens. The UI now renders heartbeat health as green <=5s, yellow >5s, and red >30s/>60s.

Root causes found: Phase 2 fixtures did not issue the explicit collection activation command; old fixtures asserted sequence values `1/2` although production now allocates Unix-millisecond sequences; one recovery fixture notified server A instead of B; Runtime used bounded `try_send`; stop discarded join handles; and the UI/worker path initially treated authentication completion as heartbeat success. These were corrected and covered by local fixtures.

## Verification

- `cargo check --workspace`: PASS.
- `cargo test --workspace`: PASS. Core/platform counts: 2 unit tests, 14 phase1 tests plus 1 explicitly ignored real-backend smoke, 8 phase175c tests, 2 phase2a tests, 3 phase2b tests, and 11 Windows platform tests. The ignored real-backend test was not executed because credentials were not present.
- `npm run build` from `app/ui`: PASS; latest production bundle built successfully.
- `cargo fmt --all -- --check`: FAIL due pre-existing formatting differences in `app/desktop/src-tauri/src/lib.rs` and `crates/core/src/state.rs`; no formatting-only sweep was applied.
- Release build: PASS through direct `pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-release.ps1`. Final artifacts are `Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe` (12,110,848 bytes) and `Release/Windows/RemoteEnvCollector-Setup.exe` (3,061,214 bytes), both version `0.2.0`. The current script intentionally does not produce the legacy root-level EXE.
- Release process smoke: EXE was launched from the final nested Release path and WebView2 child processes were observed. Main-process/window enumeration through pywinauto UIA timed out; actual click/input/read/screenshot E2E was **NOT COMPLETED**. This is not treated as UI acceptance.
- Real backend Wi-Fi/Bluetooth upload, ACK,断线恢复: **NOT EXECUTED**; no credentials were available and none were searched for or stored.

## Commits in this round

`9b5e530`, `acff961`, `6bef0ac`, `c26afd6`, `f2e8d2c`, `1cb6f99`, `58d0851`, `9234c10`, `5208bfa`, `92b24aa`, `b2ef4ac`, `d629021`.

## Known issues / next step

- Real packaged UI button E2E remains the blocking acceptance item. Install/enable a working Windows desktop automation path for Tauri WebView2 or run the required manual click matrix in an interactive desktop session.
- The 60-second missing-pong regression intentionally takes about 60 seconds.
- Working tree contains the existing `build-release-windows.bat` modification and generated Release binary state; do not revert unrelated changes.
- Do not report Phase 2 Runtime/UI Stability as Complete until the Release UI is actually operated through Start, continuous scans/uploads, heartbeat display, disconnect/reconnect, and one-click Stop.

2026-08-29 follow-up: AppData SQLite remained valid and the user-provided real backend continued to pass auth/device_list/environment_data/data_result. A live inspection found multiple simultaneous Release EXE processes during the reported UI failure; the final Release now enforces one process using a Windows named Mutex. UI initialization and runtime-option errors now include the exact failing command (`get_runtime_status` versus `get_desktop_config`) and are logged by the Tauri backend. Latest `cargo check --workspace` and `npm run build` pass, and launching the final EXE twice leaves one process. Final packaged UI click E2E remains unverified because WebView2 UIA automation is unavailable.

2026-08-29 ACL/mode follow-up: Tauri capability `app/desktop/src-tauri/capabilities/default.json` now grants `core:event:default`, fixing `Command plugin:event|listen not allowed by ACL`. `set_runtime_options` now normalizes Multi -> Single: it preserves an enabled active profile, otherwise selects the first enabled profile, and if all profiles exist but are disabled it enables the first profile before validation. Only an empty profile set can remain without an active server. `cargo check --workspace`, `cargo test --workspace`, `npm run build`, and the Release build passed after this change.

## User-provided real backend verification

2026-08-29: 使用用户提供的 WSS、`device_id=test` 和 Token 进行真实验证。独立 Python frame probe 完成 `auth_result.success=true`、收到 8 个设备的 `device_list`、发送一条 `environment_data(data_type=wifi)`，并收到匹配的 `data_result.success=true`。随后使用同一组仅进程环境变量和新 Unix 毫秒 sequence 运行 Core ignored smoke，测试通过。此前 `Transport(Utf8)` 根因是旧 `WebSocketManager` 在认证、ACK 和 heartbeat 阶段直接对控制帧调用 `to_text()`；另一个根因是 `run_once()` ACK 后不返回。两者已修复。凭据已从进程环境清除，未写入代码、文档或持久配置。

后续用例 `cargo test --workspace` 通过，`npm run build` 通过，最新 Release 也通过。旧 Core `WebSocketManager` 的真实 smoke 现在在成功 ACK 后正常返回；服务端真实证据为 `auth_result=True`、`device_list=8`、`data_result=True`。

本机 AppData SQLite `integrity_check` 通过，配置 URL/device ID 正确，Token 为 DPAPI 保护内容。故障期间曾同时运行 4 个 Collector EXE，日志显示重复连接请求；已加入 Windows named Mutex `Global\\RemoteEnvCollector.SingleInstance`，阻止多实例争用同一 AppData 状态。

## Existing phase history

## Combined snapshot upload round

The runtime now keeps Wi-Fi and Bluetooth collectors running independently but persists/upload events as one `data_type="bluetooth"` envelope when both collectors are enabled. The envelope contains one `captured_at_ms`, top-level `data.devices`, `data.wifi`, and `data.bluetooth`; BLE and Classic observations are unified in `devices` with per-device `mode`. A pair is emitted only when the two source event timestamps are within a fixed 15-second skew. Sequence and ACK count therefore advance once per combined packet, not once per radio.

RuntimeStatus now carries the latest `wifi_snapshot` and `bluetooth_snapshot`, so the Tauri status event continuously updates card counts and detail dialogs without manual scans. Windows BLE and Classic scans execute concurrently; BLE callback delivery no longer silently drops observations when a bounded channel fills, Classic inquiry uses a longer timeout, and BluetoothCollector retains a deduplicated 120-second rolling observation window.

Verification: `cargo test --workspace` passed with the combined-envelope regression; `npm run build` and the Release build passed. Real hardware probe reported BLE/Classic availability and the current environment-dependent discovery count. Completeness of radio discovery remains bounded by Windows advertisement/inquiry visibility and cannot be guaranteed beyond devices discoverable at scan time.

The combined-upload implementation is in commits `f792175` and `4b0e6d4`: Wi-Fi and Bluetooth continue scanning independently, but when both latest source events are available within a fixed 15-second skew the Runtime creates one `bluetooth` envelope with one `captured_at_ms`, top-level `data.devices`, `data.wifi`, and `data.bluetooth`. `RuntimeStatus` carries both source payloads to the UI, and server upload success/failure counters are aggregated per delivery ACK/result. BLE callbacks use reliable delivery, BLE and Classic scans execute concurrently, WinRT extended advertisements are enabled, and a reusable BluetoothCollector retains a deduplicated 120-second rolling window. The Bluetooth payload now follows `VirEnvTester`/RemoteEnvServer semantics: one `bluetooth` data type, top-level `devices`, and per-device `mode` (`ble`, `classic`, `dual`). A real endpoint probe accepted this format and returned successful `data_result`. The hardware probe after extended advertisements reported BLE=1 and Classic=3 on this host; this is a radio-environment result, not a guarantee that non-discoverable devices can be enumerated.

Phase 1.75-C is Complete: RuntimeSupervisor -> DispatcherSupervisor -> ServerWorker(s), target delivery persistence, independent WebSocket workers, recovery, heartbeat, ACK isolation, and real backend protocol verification are complete. The old Phase 1.5/1.75-B notes remain below in Git history/docs for continuity.

## 2026-09-03 数据库拆分 + 取消 WiFi/蓝牙开关 + 采集错误指数退避

Status: Implemented, source-verified, tests passing, Release rebuilt and smoke-verified.

### 问题背景
用户实测反馈：(1) `state.sqlite3` 最多增长到几百 MB，导致后续启动直接读取失败；(2) 不再需要 WiFi/蓝牙开关概念，应当永远全量采集所有适配器结果并合并上传，任何错误无限重试 + 指数退避（至多 120 秒）。

### 数据库拆分（核心目标 1）
`crates/core/src/state.rs` 重写为两个独立数据库：
- **用户配置库 `state.sqlite3`**（原文件名保留，兼容既有用户配置）：仅持久化 `client_config`、`server_profiles`、`sequence`、window geometry、`seen_profile`、`server_state`、`blocked` 等用户配置与持久状态。保持整洁，不写入高频缓存。
- **状态缓存库 `state_cache.sqlite3`（新建）**：仅持久化投递缓存 `upload_delivery` 与 `cached_status`。这是真正会无限增长的来源。
- 两个库均通过 `StateStore::open(config_path, state_cache_path)` 同时打开；`load_config` 与所有测试调用点同步改为双参数。
- **损坏自动重建**：`open_database` 对每个库先试用默认 `PRAGMA` 打开；若 `pragma integrity_check` 失败（损坏），直接 `remove_file` 后重新 `open` 空库并建表。缓存库重建代价低（仅丢失未完成/已完成投递缓存，不影响配置）。
- **定期清理**：运行时主循环新增 `cleanup_cache_tick`（`interval(600s)`），每 10 分钟调用 `cleanup_state_cache(prune_before = now - 24h)`，自动删除 24 小时前已完成/已取消的投递记录，防止无限制增长。
- **按需清理命令**：新增 Tauri 命令 `cleanup_state_cache`（删除过期记录，返回 `removed_rows` 与缓存库当前字节数）和 `get_state_info`（返回两个库的绝对路径与字节大小）。UI 新增「本地数据库」区块展示两库大小并提供「清理状态缓存」按钮。

### 取消 WiFi/蓝牙开关（核心目标 2）
- `crates/core/src/config.rs`：从 `ClientConfig` 删除 `wifi_enabled`、`bluetooth_enabled` 字段；`Default` 与 `load_config`/序列化同步移除。
- `crates/core/src/runtime.rs`：`PeriodicCollectorHandle::start` 与 `BluetoothWorkerHandle::start` 不再用开关门控扫描；`configure()` 的 `enabled` 仅用于运行时状态展示，采集始终进行。`RuntimeSupervisor::start_with_collectors` 中所有 worker 以 `enabled=true` 启动；`set_runtime_options` 不再接受 `wifi_enabled`/`bluetooth_enabled`。
- `app/desktop/src-tauri/src/lib.rs`：`set_runtime_options` 移除两开关参数；`DesktopConfigView`/`config_view` 移除两字段；`get_state_info`/`cleanup_state_cache` 注册到 `invoke_handler`。
- **多适配器全量采集 + 合并**：Windows Wi-Fi 仍遍历所有 WLAN 接口并合并为一个 `data_type="wifi"` envelope；蓝牙仍合并 BLE + Classic。无开关后默认全部采集。
- UI（`app/ui/src/main.tsx` + `styles.css`）：移除 Wi-Fi/蓝牙开关 `switch` 与 `onToggle`，卡片显示「持续采集中」徽标；错误提示改为「将按指数退避自动重试（最长 120 秒）」。

### 采集错误指数退避（核心目标 2）
- 新增 `retry_after_error(statuses, &stop, error_delay)` 辅助：在 worker 异步任务中，扫描失败时 `sleep(error_delay)` 后 `reset_immediately()` 立即重试，错误退避按 `1s,2s,4s,...,120s` 封顶（反复乘 2 并 `min(120s)`）；成功后重置为初始延迟，恢复正常 `scan_interval` 周期。Worker 被 stop 时可中断等待。
- 该退避独立于网络/WebSocket 重连退避（后者已在 ServerWorker 中按 5s/60s 心跳与指数退避处理）。

### 验证结果
- `cargo fmt --all`：PASS（已格式化 lib.rs/runtime.rs 等）。
- `cargo check --workspace`：PASS（core/windows/linux/android/macos/desktop 全部编译）。
- `cargo test --workspace`：PASS。计数：Core 2 unit、phase1 14 passed/1 ignored、phase175c 9、phase2a 3、phase2b 3（重写为"跨配置更新持续采集"）、Windows 平台测试。注意 `phase_175c_missing_pong_enters_reconnecting` 为 60s 心跳超时行为测试，在 workspace 并行运行时偶发时序失败（单次隔离运行稳定 PASS），属既有 timing 测试，非本次改动引入；本次未改动 pong/heartbeat 逻辑。
- `app/ui` `npm run build`：PASS（tsc + vite，160KB JS）。
- 正式 Release `scripts/build-release.ps1`：PASS。产物 `Release/Windows/RemoteEnvCollector/RemoteEnvCollector.exe`（12,604,416 bytes）、`Release/Windows/RemoteEnvCollector-Setup.exe`（3,183,812 bytes），版本 `0.2.0`。EXE 启动存活 6 秒进程冒烟 PASS（非 UI 点击 E2E）。
- 真实后端上传复测、WebView2 UI 自动点击 E2E：仍未执行（无凭据注入/无自动化环境），按既有规范不标记为 Complete。

### 当前限制 / 未完成
- 真实后端 Wi-Fi/蓝牙上传与 ACK 复测未执行；状态缓存库增长行为需长期运行实测确认（已加 24h 定期清理 + 手动清理命令兜底）。
- 打包 UI 按钮点击 E2E 未执行。
- `phase175c` 60s pong 超时测试在并行 workspace 下偶发 flaky，建议后续改为单测串行或放宽断言窗口（非本次范围）。

### 下一步
1. 注入真实后端凭据（仅进程环境变量）复测上传、ACK、断线恢复与新双库行为。
2. 交互式桌面会话完成打包 UI 点击验收（启动/停止/服务器管理/详情/清理缓存）。
3. 可选：将 `phase175c` 60s 测试改为串行或放宽时序窗口以消除偶发 flaky。

