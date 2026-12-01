<div align="center">
<h1>RemoteEnvCollector</h1>
<p>RemoteEnvServer 的跨平台无线环境采集端：Windows / Android 持续采集、SQLite 持久队列、多目标可靠上传</p>
<img alt="Rust" src="https://img.shields.io/badge/Rust-1.85%2B-000000?logo=rust&logoColor=white"> <img alt="Tauri" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white"> <img alt="React" src="https://img.shields.io/badge/UI-React%20%2B%20TypeScript-61DAFB?logo=react&logoColor=black"> <img alt="Platform" src="https://img.shields.io/badge/Platform-Windows%20%7C%20Android-555"> <img alt="Version" src="https://img.shields.io/badge/Version-0.2.5-blue"> <img alt="License" src="https://img.shields.io/badge/License-MIT-lightgrey">
</div>

<p align="center">
🇨🇳 <a href="./README.md">简体中文</a> | 🇺🇸 <a href="./README.en.md">English</a>
</p>

## 目录

- [简介](#简介)
- [特性](#特性)
- [环境要求](#环境要求)
- [安装](#安装)
- [快速开始](#快速开始)
- [使用说明](#使用说明)
- [工作原理](#工作原理)
- [API 参考](#api-参考)
- [配置](#配置)
- [项目结构](#项目结构)
- [常见问题](#常见问题)
- [贡献](#贡献)
- [许可证](#许可证)

## 简介

**RemoteEnvCollector** 是 **RemoteEnvServer** 的跨平台环境数据采集端。它持续采集设备附近的无线环境信息，通过 WebSocket 可靠上传，并在本地持久化配置、序列号和待确认投递。

当前代码版本为 **0.2.5**（`Cargo.toml` / `tauri.conf.json`），提供 Windows 桌面端与 Android 端：

- **Windows**：Wi-Fi、BLE、经典蓝牙；托盘常驻，关闭窗口不停止采集；
- **Android**：Wi-Fi、BLE/经典蓝牙、蜂窝网络、GPS 与 GNSS；真正运行主体是前台 `Service`，Tauri Activity 只承担配置界面，因此由开机广播或 Magisk/KernelSU 模块拉起时不会闪现窗口。

它与 [RemoteEnv-MCU](../RemoteEnv-MCU) 的关系：两者都是同一 RemoteEnvServer 的数据生产端（MCU 侧重 ESP8266/ESP32-C3，本仓库侧重 Windows/Android）；MCU 的 Client 则作为消费者读取服务端数据。

> [!WARNING]
> 采集内容包含周边 Wi-Fi/BLE、蜂窝、GPS/GNSS 等环境与位置元数据，属于敏感数据。请只在自有或明确授权的设备与网络中使用，并遵守当地关于无线电、定位与隐私的法规。Token 不写入日志或状态快照；Windows 配置使用 DPAPI 保护。

## 特性

| 模块 | 能力 |
| --- | --- |
| 采集 | Windows：Wi-Fi、BLE、经典蓝牙 |
| 采集 | Android：Wi-Fi、BLE/经典蓝牙、蜂窝、GPS、GNSS（按权限与硬件能力） |
| 传输 | WebSocket `ws://` / `wss://`，Token 鉴权，指数退避重连 |
| 可靠投递 | SQLite 持久化全局递增序列与目标级投递队列，断网/重启后续传 |
| 多服务器 | 单服务器 / 多服务器；每个目标独立连接、心跳、重连与 ACK 状态 |
| 序列 | 按 `(device_id, data_type)` 严格递增，持久化到 SQLite |
| Windows | 托盘常驻、NSIS 安装包与 Portable 目录包 |
| Android | 前台 Service、开机自启、电池优化引导、Root 加强、Device Owner、Dhizuku 兼容 |
| Root 模块 | Magisk/KernelSU 守护：启动服务、授权、Doze 白名单、OOM 优先级、无障碍状态 |
| 安全 | Token 不入日志/状态；Windows DPAPI；Android 应用私有目录 |

## 环境要求

| 场景 | 要求 |
| --- | --- |
| 运行（Windows） | Windows 10/11，WebView2；无需 Node.js/Rust |
| 运行（Android） | Android 8.0 / API 26+；按需授予位置、附近备、蓝牙、电话状态、通知权限 |
| 构建 | Rust 1.85+、Node.js 22+、npm |
| Windows 构建 | MSVC Build Tools、WebView2 |
| Android 构建 | JDK 17、Android SDK/NDK、Rust Android targets（默认 `arm64-v8a`） |

## 安装

<details>
<summary>使用发布包</summary>

| 文件 | 用途 |
| --- | --- |
| `RemoteEnvCollector-Setup.exe` | Windows 安装版 |
| `RemoteEnvCollector.exe` | Windows Portable 主程序 |
| `RemoteEnvCollector-Android-v<version>.apk` | 已签名 Android APK |
| `RemoteEnvCollector-Magisk-KernelSU.zip` | 可选 Root 守护模块 |

Windows 配置、SQLite 队列与日志通常位于 `%APPDATA%\com.remoteenv.collector\`，日志为 `logs\collector.log`。

Android 首次打开后按需授权；后台位置通常要在系统应用权限页单独选择「始终允许」。Root 设备先安装并配置 APK、确认至少一次正常连接，再刷入守护模块。

</details>

<details>
<summary>从源码构建</summary>

```powershell
npm --prefix app/ui ci
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
npm --prefix app/ui run build

pwsh -File scripts/build-windows.ps1
pwsh -File scripts/build-android.ps1 -ReleaseApk
pwsh -File scripts/build-root-module.ps1

# 一键构建当前主机支持的平台
pwsh -File scripts/build-all-platforms.ps1 -ReleaseAndroid
```

输出统一位于 `Release/<Platform>/`。桌面应用只能在对应原生系统上打包。签名 APK 需要与已安装版本相同的证书。

</details>

## 快速开始

1. 在 RemoteEnvServer 创建设备，取得 WebSocket 地址、设备 ID 与 Token；
2. 安装对应平台客户端并打开配置界面；
3. 新增服务器：名称、完整 `ws://` 或 `wss://` 地址、设备 ID、Token，保存并测试连接；
4. 启动采集，确认服务器状态为「已连接」；
5. 观察最近心跳、最近采集时间、成功计数与队列是否在 ACK 后下降。

WebSocket 地址通常为 `ws://host:port/ws` 或 `wss://host/prefix/ws`。设备 ID 必须与 Token 在服务端绑定的设备一致。

## 使用说明

### Windows

- 关闭主窗口缩到托盘，采集继续；必须使用托盘「退出」才会完全停止 Runtime；
- 托盘菜单可打开配置、启动/停止采集、查看状态与退出；
- 采集间隔由 `scan_interval_seconds` 控制；
- 支持单服务器与多服务器模式。

### Android

- `CollectorForegroundService` 直接初始化 Rust `HeadlessRuntime`、建立 WebSocket 并周期采集；
- 从开机广播、系统重启或 Root 模块启动时只启动 Service，不启动 Activity；
- Service 使用 `START_STICKY` 并显示低重要性常驻通知；
- UI 与服务共享应用数据目录，配置、设备 ID、Token、采集开关与间隔可直接读取；
- 某项权限/硬件/API 失败只影响对应数据类型，不终止整个采集周期；
- 厂商后台限制可能导致扫描频率下降或返回缓存结果。

### Root 模块

`RemoteEnvCollector-Magisk-KernelSU.zip` 每 30 秒：

- 检查 APK 并直接启动 `.nativecollector.CollectorForegroundService`；
- 授予当前 Android 版本支持的运行权限；
- 允许后台运行并加入 Doze 白名单；
- 对进程应用 `oom_score_adj=-1000`；
- 在 Root 层合并并维护无障碍服务列表，不覆盖其他服务。

临时停用可在模块目录创建 `disable` 文件，或在管理器中禁用模块。模块不包含 APK。

### Device Owner / Dhizuku

设备管理员不等于 Device/Profile Owner。完整 Owner 模式需要在符合条件的设备上执行界面给出的：

```text
adb shell dpm set-device-owner ...
```

成为 Owner 后，可显式启用 Dhizuku Server 兼容 Provider `com.remoteenv.collector.dhizuku_server.provider`；默认关闭，非 Owner 或关闭开关时不返回 Binder。

## 工作原理

```mermaid
graph TD
    A[React 配置 UI] -->|Tauri commands / events| B[Tauri Shell]
    B --> C[Rust Core：配置/SQLite/序列/调度]
    C --> D[UploadDispatcher / upload_deliveries]
    D --> E1[ServerWorker A]
    D --> E2[ServerWorker B]
    E1 --> F[RemoteEnvServer]
    E2 --> F
    C --> G[平台适配器]
    G --> H[Wi-Fi / Bluetooth]
    G --> I[Android Cell / GPS / GNSS]
    G --> J[Android 前台 Service / Kotlin]
```

> 架构示意（experimental），以 `crates/core` 与 `docs/ARCHITECTURE.md` 为准。

**采集到上传的链路**

1. 平台适配器持续扫描，产生规范化 `CollectorEvent`；
2. Core 为事件分配持久递增序列（按 `device_id + data_type`）；
3. `UploadDispatcher` 为每个目标服务器写入一条 `upload_deliveries`；
4. 每个 `ServerWorker` 独立建立 WebSocket、认证、心跳与重连；
5. 服务器返回 `data_result` ACK 后，对应投递标记完成；
6. 事件只有在所有目标完成或取消后才算完成。

**可靠性设计**

- 序列持久化在 SQLite，重启/重连后继续严格递增；
- 断线使用带抖动的指数退避重连；
- 单目标认证/协议错误只把该 worker 置为 `Blocked`，不影响其他目标；
- 队列按目标 `max_queue_size` 有界，溢出丢弃最旧的 pending 并累计 `dropped`；
- `claim_next_target` 用单条 SQL 完成 `pending → in_flight`，避免大 backlog 的全量反序列化。

**采集内容**

| 平台 | `data_type` | 主要内容 |
| --- | --- | --- |
| Windows | `wifi` | SSID/SSID 原始字节、BSSID、RSSI、link quality、信道、频率、band、PHY、安全位、接口 GUID |
| Windows | `bluetooth` | BLE 解析字段 + `rawHex`/`rawLength`/`raw`；经典蓝牙地址、名称、class、发现标志 |
| Android | `wifi` | 网络列表、连接状态、网关、DNS、IP |
| Android | `bluetooth` | BLE/经典蓝牙设备（含原始广播字节） |
| Android | `cell` | 网络类型、SIM、服务小区/邻区 |
| Android | `gps` | 定位点、精度、速度、方位、卫星数、mocked |
| Android | `gnss` | 星座、卫星列表 |

## API 参考

对外协议是 **WebSocket JSON**（`auth` / `auth_result` / `device_list` / `environment_data` / `data_result` / `error`）。完整字段、序列规则与 ACK 语义见 [`docs/API.md`](./docs/API.md)。

| 消息 | 方向 | 说明 |
| --- | --- | --- |
| `auth` | 客户端 → 服务端 | `role=collector`、Token、`device_id`、设备元数据 |
| `auth_result` | 服务端 → 客户端 | 认证结果 |
| `device_list` | 服务端 → 客户端 | 设备列表 |
| `environment_data` | 客户端 → 服务端 | 环境数据信封 |
| `data_result` | 服务端 → 客户端 | 上传 ACK（含 `device_id`/`data_type`/`sequence`） |
| `error` | 服务端 → 客户端 | `code`、`message`、`retryable` |

## 配置

配置模型（`ClientConfig`）：

| 字段 | 说明 |
| --- | --- |
| `servers[]` | `ServerProfile`：`id`、`name`、`url`、`token`、`enabled` |
| `mode` | `ServerMode::{Single, Multi}` |
| `active_server_id` | Single 模式选中的服务器 |
| `device_id` | 服务端绑定的设备 ID |
| `scan_interval_seconds` | 采集间隔 |
| `max_queue_size` | 每目标投递队列上限 |

- Token 保存在本地配置存储，但不会出现在状态快照或日志中；
- Windows 配置使用当前用户 DPAPI；
- Android 使用应用私有数据目录中的 SQLite 与配置；
- 修改服务器模式或禁用 profile 只影响未来事件；移除服务器会取消其 pending 投递。

## 项目结构

```text
RemoteEnvCollector/
├─ crates/
│  ├─ core/                 # 配置、协议、队列、Runtime、ServerWorker
│  ├─ platform-windows/     # Wi-Fi（WLAN API）与蓝牙（WinRT BLE + 经典询）
│  ├─ platform-android/     # Android 桥接与能力
│  ├─ platform-linux/       # 占位
│  └─ platform-macos/       # 占位
├─ app/
│  ├─ ui/                   # React + TypeScript 配置界面
│  └─ desktop/src-tauri/    # Tauri 桌面/移动壳
│     └─ gen/android/       # Android 原生工程、前台 Service、采集桥
├─ android/root-module/     # Magisk/KernelSU 守护模块源码
├─ scripts/                 # 各平台构建脚本
├─ docs/                    # 协议、架构、平台、开发与使用文档
└─ Release/                 # 构建输出（不入库）
```

## 常见问题

**Q：托盘/通知存在，但服务器一直「正在连接」？**
检查 URL 是否包含正确的 `/ws` 与反代前缀、设备 ID 与 Token 是否属于同一设备、DNS/网络与 TLS 证书。

**Q：服务在跑但没有采集？**
检查权限、系统位置总开关；Android 厂商可能限制后台扫描。查看 `Headless collection failed` 与 `logs\collector.log`。

**Q：重启后 Android 没有自动运行？**
确认前台服务与开机自启已启用；Root 模式检查模块是否启用、`disable` 文件是否存在。

**Q：多服务器时一个目标失败会影响其他吗？**
不会。每个 `ServerWorker` 独立连接、重连与 ACK；认证失败只阻塞该目标。

**Q：序列会重复吗？**
按 `(device_id, data_type)` 持久化并严格递增，重启/重连后继续；不会用小计数器重置。

**Q：APK 覆盖安装失败？**
同包名必须使用同一签名证书。

**Q：版本号为什么和旧 README 不一致？**
以 `Cargo.toml` 与 `tauri.conf.json` 的 `0.2.5` 为准；旧文档中的 `0.2.0` 已过时。

## 贡献

1. 平台适配器只产生规范化 `CollectorEvent`，不得直接操作 WebSocket；
2. 协议字段变更需同步 `crates/core`、平台序列化与 `docs/API.md`；
3. 提交前运行：

   ```powershell
   cargo fmt --check
   cargo check --workspace --all-targets
   cargo test --workspace --no-fail-fast
   npm --prefix app/ui run build
   ```

4. 不要提交 Token、抓包、设备标识或 `Release/` 产物。

## 许可证

`Cargo.toml` 声明 `license = "MIT"`，但仓库当前**未放置 LICENSE 文件**。对外分发前请补充标准 MIT 文本，并确认所有依赖的许可兼容性。
