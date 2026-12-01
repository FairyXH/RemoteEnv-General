<div align="center">
<h1>RemoteEnvCollector</h1>
<p>Cross-platform wireless environment collector for RemoteEnvServer: continuous Windows / Android collection, durable SQLite queue, reliable multi-target upload</p>
<img alt="Rust" src="https://img.shields.io/badge/Rust-1.85%2B-000000?logo=rust&logoColor=white"> <img alt="Tauri" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white"> <img alt="React" src="https://img.shields.io/badge/UI-React%20%2B%20TypeScript-61DAFB?logo=react&logoColor=black"> <img alt="Platform" src="https://img.shields.io/badge/Platform-Windows%20%7C%20Android-555"> <img alt="Version" src="https://img.shields.io/badge/Version-0.2.5-blue"> <img alt="License" src="https://img.shields.io/badge/License-MIT-lightgrey">
</div>

<p align="center">
🇨🇳 <a href="./README.md">简体中文</a> | 🇺🇸 <a href="./README.en.md">English</a>
</p>

## Table of Contents

- [Introduction](#introduction)
- [Features](#features)
- [Requirements](#requirements)
- [Installation](#installation)
- [Quick Start](#quick-start)
- [Usage](#usage)
- [How It Works](#how-it-works)
- [API Reference](#api-reference)
- [Configuration](#configuration)
- [Project Structure](#project-structure)
- [FAQ](#faq)
- [Contributing](#contributing)
- [License](#license)

## Introduction

**RemoteEnvCollector** is the cross-platform environment data collector for **RemoteEnvServer**. It continuously collects nearby wireless environment information, uploads it reliably over WebSocket, and persists configuration, sequence numbers and unacknowledged deliveries locally.

The current code version is **0.2.5** (`Cargo.toml` / `tauri.conf.json`). It provides a Windows desktop client and an Android client:

- **Windows**: Wi-Fi, BLE and classic Bluetooth; tray-resident, closing the window does not stop collection;
- **Android**: Wi-Fi, BLE/classic Bluetooth, cellular, GPS and GNSS. The real runtime is the foreground `Service`; the Tauri Activity only hosts the configuration UI, so boot broadcasts or Magisk/KernelSU modules never flash a window.

Relationship to [RemoteEnv-MCU](../RemoteEnv-MCU): both are data producers for the same RemoteEnvServer (MCU targets ESP8266/ESP32-C3; this repository targets Windows/Android). The MCU Client acts as a consumer of server data.

> [!WARNING]
> Collected data includes nearby Wi-Fi/BLE, cellular, GPS/GNSS and other environment/location metadata, which is sensitive. Use it only on devices and networks you own or are explicitly authorized to use, and comply with local radio, location and privacy regulations. Tokens never appear in logs or status snapshots; Windows configuration is DPAPI-protected.

## Features

| Module | Capability |
| --- | --- |
| Collection | Windows: Wi-Fi, BLE, classic Bluetooth |
| Collection | Android: Wi-Fi, BLE/classic Bluetooth, cellular, GPS, GNSS (per permissions and hardware) |
| Transport | WebSocket `ws://` / `wss://`, token auth, exponential backoff reconnect |
| Reliable delivery | SQLite-persisted global sequence and per-target delivery queue; survives network loss and restarts |
| Multi-server | Single or multi-server; each target has independent connection, heartbeat, reconnect and ACK state |
| Sequence | Strictly increasing per `(device_id, data_type)`, persisted in SQLite |
| Windows | Tray resident; NSIS installer and portable directory package |
| Android | Foreground service, boot auto-start, battery-optimization guidance, root hardening, Device Owner, Dhizuku compatibility |
| Root module | Magisk/KernelSU guard: start service, grant permissions, Doze allowlist, OOM priority, accessibility state |
| Security | Tokens excluded from logs/status; Windows DPAPI; Android app-private storage |

## Requirements

| Scenario | Requirement |
| --- | --- |
| Run (Windows) | Windows 10/11, WebView2; no Node.js/Rust needed |
| Run (Android) | Android 8.0 / API 26+; grant location, nearby devices, Bluetooth, phone state and notification permissions as needed |
| Build | Rust 1.85+, Node.js 22+, npm |
| Windows build | MSVC Build Tools, WebView2 |
| Android build | JDK 17, Android SDK/NDK, Rust Android targets (default `arm64-v8a`) |

## Installation

<details>
<summary>Release packages</summary>

| File | Purpose |
| --- | --- |
| `RemoteEnvCollector-Setup.exe` | Windows installer |
| `RemoteEnvCollector.exe` | Windows portable main program |
| `RemoteEnvCollector-Android-v<version>.apk` | Signed Android APK |
| `RemoteEnvCollector-Magisk-KernelSU.zip` | Optional root guard module |

Windows configuration, SQLite queue and logs usually live under `%APPDATA%\com.remoteenv.collector\`, with logs at `logs\collector.log`.

On Android, grant permissions on first launch; background location usually must be set to “Always allow” separately in system app permissions. On rooted devices, install and configure the APK, confirm at least one successful connection, then flash the guard module.

</details>

<details>
<summary>Build from source</summary>

```powershell
npm --prefix app/ui ci
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
npm --prefix app/ui run build

pwsh -File scripts/build-windows.ps1
pwsh -File scripts/build-android.ps1 -ReleaseApk
pwsh -File scripts/build-root-module.ps1

# Build every platform supported by the current host
pwsh -File scripts/build-all-platforms.ps1 -ReleaseAndroid
```

Outputs go to `Release/<Platform>/`. Desktop apps can only be packaged on their native OS. A signed APK must use the same certificate as the installed version.

</details>

## Quick Start

1. Create a device in RemoteEnvServer and obtain the WebSocket URL, device ID and token;
2. Install the platform client and open the configuration UI;
3. Add a server: name, full `ws://` or `wss://` URL, device ID, token; save and test the connection;
4. Start collection and confirm the server state is “connected”;
5. Watch the last heartbeat, last collection time, success count and whether the queue drains after ACKs.

The WebSocket URL is usually `ws://host:port/ws` or `wss://host/prefix/ws`. The device ID must match the device bound to the token on the server.

## Usage

### Windows

- Closing the main window minimizes to the tray; collection continues. Use the tray “Exit” to fully stop the runtime;
- The tray menu opens configuration, starts/stops collection, shows status and exits;
- The collection interval is controlled by `scan_interval_seconds`;
- Single-server and multi-server modes are supported.

### Android

- `CollectorForegroundService` directly initializes the Rust `HeadlessRuntime`, opens WebSocket connections and collects periodically;
- Boot broadcasts, system restarts and root modules start only the service, never an activity;
- The service uses `START_STICKY` and shows a low-importance persistent notification;
- UI and service share the app data directory, so configuration, device ID, token, collection switch and interval are read directly;
- A failed permission/hardware/API only affects that data type, not the whole collection cycle;
- Vendor background limits may reduce scan frequency or return cached results.

### Root module

`RemoteEnvCollector-Magisk-KernelSU.zip` runs every 30 seconds:

- Checks the APK and starts `.nativecollector.CollectorForegroundService` directly;
- Grants runtime permissions supported by the current Android version;
- Allows background execution and adds the app to the Doze allowlist;
- Applies `oom_score_adj=-1000` to the process;
- Merges and maintains accessibility services at the root layer without overwriting others.

Temporarily disable it by creating a `disable` file in the module directory or disabling the module in the manager. The module does not bundle the APK.

### Device Owner / Dhizuku

Device administrator is not Device/Profile Owner. Full Owner mode requires running the command shown in the UI on an eligible device:

```text
adb shell dpm set-device-owner ...
```

After becoming Owner, you may explicitly enable the Dhizuku Server compatible provider `com.remoteenv.collector.dhizuku_server.provider`; it is off by default and returns no Binder when the app is not Owner or the switch is off.

## How It Works

```mermaid
graph TD
    A[React config UI] -->|Tauri commands / events| B[Tauri shell]
    B --> C[Rust Core: config/SQLite/sequence/scheduling]
    C --> D[UploadDispatcher / upload_deliveries]
    D --> E1[ServerWorker A]
    D --> E2[ServerWorker B]
    E1 --> F[RemoteEnvServer]
    E2 --> F
    C --> G[Platform adapters]
    G --> H[Wi-Fi / Bluetooth]
    G --> I[Android cell / GPS / GNSS]
    G --> J[Android foreground service / Kotlin]
```

> Architecture diagram (experimental); `crates/core` and `docs/ARCHITECTURE.md` are authoritative.

**Collection-to-upload path**

1. Platform adapters scan continuously and emit normalized `CollectorEvent`s;
2. Core allocates a durable increasing sequence per `device_id + data_type`;
3. `UploadDispatcher` writes one `upload_deliveries` row per target server;
4. Each `ServerWorker` independently opens WebSocket, authenticates, heartbeats and reconnects;
5. A server `data_result` ACK marks the corresponding delivery complete;
6. An event completes only when every target is complete or cancelled.

**Reliability design**

- Sequences persist in SQLite and remain strictly increasing across restarts/reconnects;
- Reconnects use capped exponential backoff with jitter;
- An auth/protocol error blocks only that worker, not other targets;
- The queue is bounded per target by `max_queue_size`; overflow drops the oldest pending rows and increments `dropped`;
- `claim_next_target` performs the `pending → in_flight` transition in one SQL statement, avoiding full deserialization of a large backlog.

**Collected data**

| Platform | `data_type` | Main content |
| --- | --- | --- |
| Windows | `wifi` | SSID/raw SSID bytes, BSSID, RSSI, link quality, channel, frequency, band, PHY, security bit, interface GUID |
| Windows | `bluetooth` | Parsed BLE fields + `rawHex`/`rawLength`/`raw`; classic address, name, class, discovery flags |
| Android | `wifi` | Network list, connection state, gateway, DNS, IP |
| Android | `bluetooth` | BLE/classic devices (including raw advertisement bytes) |
| Android | `cell` | Network type, SIM, serving/neighbor cells |
| Android | `gps` | Fix points, accuracy, speed, bearing, satellite count, mocked |
| Android | `gnss` | Constellation, satellite list |

## API Reference

The external protocol is **WebSocket JSON** (`auth` / `auth_result` / `device_list` / `environment_data` / `data_result` / `error`). Full fields, sequence rules and ACK semantics are in [`docs/API.en.md`](./docs/API.en.md).

| Message | Direction | Notes |
| --- | --- | --- |
| `auth` | client → server | `role=collector`, token, `device_id`, device metadata |
| `auth_result` | server → client | Authentication result |
| `device_list` | server → client | Device list |
| `environment_data` | client → server | Environment envelope |
| `data_result` | server → client | Upload ACK (includes `device_id`/`data_type`/`sequence`) |
| `error` | server → client | `code`, `message`, `retryable` |

## Configuration

Configuration model (`ClientConfig`):

| Field | Notes |
| --- | --- |
| `servers[]` | `ServerProfile`: `id`, `name`, `url`, `token`, `enabled` |
| `mode` | `ServerMode::{Single, Multi}` |
| `active_server_id` | Selected server in Single mode |
| `device_id` | Device ID bound on the server |
| `scan_interval_seconds` | Collection interval |
| `max_queue_size` | Per-target delivery queue cap |

- Tokens are stored locally but never appear in status snapshots or logs;
- Windows configuration uses current-user DPAPI;
- Android uses SQLite and configuration in the app-private data directory;
- Changing server mode or disabling a profile affects only future events; removing a server cancels its pending deliveries.

## Project Structure

```text
RemoteEnvCollector/
├─ crates/
│  ├─ core/                 # Config, protocol, queue, runtime, ServerWorker
│  ├─ platform-windows/     # Wi-Fi (WLAN API) and Bluetooth (WinRT BLE + classic inquiry)
│  ├─ platform-android/     # Android bridge and capabilities
│  ├─ platform-linux/       # Placeholder
│  └─ platform-macos/       # Placeholder
├─ app/
│  ├─ ui/                   # React + TypeScript configuration UI
│  └─ desktop/src-tauri/    # Tauri desktop/mobile shell
│     └─ gen/android/       # Android native project, foreground service, collection bridge
├─ android/root-module/     # Magisk/KernelSU guard module sources
├─ scripts/                 # Per-platform build scripts
├─ docs/                    # Protocol, architecture, platform, development and usage docs
└─ Release/                 # Build outputs (not committed)
```

## FAQ

**Q: The tray/notification exists but the server stays “connecting”.**
Check that the URL includes the correct `/ws` and reverse-proxy prefix, that the device ID and token belong to the same device, and the DNS/network/TLS certificate.

**Q: The service runs but no data is collected.**
Check permissions and the system location master switch; Android vendors may throttle background scans. Look for `Headless collection failed` and `logs\collector.log`.

**Q: Android does not auto-start after reboot.**
Confirm the foreground service and boot auto-start are enabled; in root mode check that the module is enabled and no `disable` file exists.

**Q: Does one failed target affect the others in multi-server mode?**
No. Each `ServerWorker` has independent connection, reconnect and ACK handling; authentication failure blocks only that target.

**Q: Can sequences repeat?**
They persist per `(device_id, data_type)` and strictly increase across restarts and reconnects; they are never reset to a small counter.

**Q: APK update fails.**
The same package name must use the same signing certificate.

**Q: Why does the version differ from the old README?**
Use `0.2.5` from `Cargo.toml` and `tauri.conf.json`; the old `0.2.0` text is outdated.

## Contributing

1. Platform adapters only emit normalized `CollectorEvent`s and must not call WebSocket APIs directly;
2. Protocol field changes must update `crates/core`, platform serializers and `docs/API.md`;
3. Before committing:

   ```powershell
   cargo fmt --check
   cargo check --workspace --all-targets
   cargo test --workspace --no-fail-fast
   npm --prefix app/ui run build
   ```

4. Never commit tokens, captures, device identifiers or `Release/` outputs.

## License

`Cargo.toml` declares `license = "MIT"`, but the repository currently **has no LICENSE file**. Add the standard MIT text before public distribution and confirm that all dependency licenses are compatible.
