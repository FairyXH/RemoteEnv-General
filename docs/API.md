# RemoteEnvCollector 协议与接口参考

本文件记录采集端与 **RemoteEnvServer** 之间的 WebSocket 协议、数据信封、ACK 语义与本地持久化结构。字段取自 `crates/core/src/protocol.rs`、`transport.rs`、`state.rs` 与 `docs/PROTOCOL.md`。

---

## 1. 连接与鉴权

### 1.1 端点

```text
ws://host:port/ws
wss://host/prefix/ws
```

- 帧格式：UTF-8 JSON 文本帧；
- 第一条帧必须是 `auth`；
- 成功：`auth_result` → `device_list`；
- 失败：`{"type":"error","code":...,"message":...,"retryable":...}`。

### 1.2 `auth`

```json
{
  "type": "auth",
  "role": "collector",
  "token": "<YOUR_TOKEN>",
  "device_id": "<YOUR_DEVICE_ID>",
  "device": {
    "name": "<YOUR_DEVICE_NAME>",
    "device_type": "generic",
    "capabilities": ["wifi", "bluetooth"]
  }
}
```

`capabilities` 由平台决定：

| 平台 | capabilities |
| --- | --- |
| Windows / 默认 | `wifi`、`bluetooth` |
| Android | `wifi`、`bluetooth`、`cell`、`gps`、`gnss` |

### 1.3 `auth_result`

```json
{ "type": "auth_result", "success": true }
```

`success != true` 时读取 `message` 作为失败原因。

### 1.4 `device_list`

认证成功后服务端返回设备列表；客户端只要求收到该帧，不解析具体设备。

### 1.5 心跳

- 客户端每 5 秒发送 `{"type":"ping"}`；
- 服务端可返回 JSON `{"type":"pong"}` 或 WebSocket Pong 控制帧；
- 60 秒未收到 pong 视为失活并重连；
- 认证完成本身不计为心跳成功。

---

## 2. 数据信封

```json
{
  "type": "environment_data",
  "version": 1,
  "device_id": "<YOUR_DEVICE_ID>",
  "data_type": "wifi",
  "timestamp": 1760000000000,
  "sequence": 1760000000123,
  "data": {}
}
```

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `type` | string | 固定 `environment_data` |
| `version` | int | 固定 `1` |
| `device_id` | string | 服务端绑定设备 |
| `data_type` | string | 匹配 `^[a-z][a-z0-9_.-]{0,63}$` |
| `timestamp` | int | Unix 毫秒 |
| `sequence` | u64 | 按 `(device_id, data_type)` 严格递增，且规范化为 epoch 毫秒 |
| `data` | object | 按 `data_type` 解释 |

### 2.1 ACK

```json
{
  "type": "data_result",
  "success": true,
  "device_id": "<YOUR_DEVICE_ID>",
  "data_type": "wifi",
  "sequence": 1760000000123
}
```

客户端用 `(device_id, data_type, sequence)` 三者匹配待确认投递。匹配成功后该目标投递标记 `completed`。

### 2.2 错误帧

```json
{
  "type": "error",
  "code": "sequence_rejected",
  "message": "...",
  "retryable": true
}
```

| code | 行为 |
| --- | --- |
| `sequence_rejected` | 可恢复：重新基线序列后重发（不能原样重发同一序列） |
| `rate_limited` | 可重试：退避后重发 |
| 其它 | 按 `retryable` 分类；不可重试则阻塞当前目标 |

服务端当前限制：**每设备每 60 秒最多 60 次上传**。

---

## 3. 数据结构

### 3.1 Wi-Fi（`data_type="wifi"`）

```json
{
  "interface": "wlan0",
  "is_connected": true,
  "gateway": "192.168.1.1",
  "dns_servers": ["192.168.1.1"],
  "ip_address": "192.168.1.50",
  "scan_started_at": 1760000000000,
  "scan_finished_at": 1760000000123,
  "networks": [
    {
      "ssid": "Example",
      "ssid_bytes_hex": null,
      "hidden": false,
      "bssid": "AA:BB:CC:DD:EE:FF",
      "rssi": -67,
      "signal_dbm": -67,
      "link_quality": 60,
      "channel": 6,
      "frequency_mhz": 2437,
      "band": "2_4ghz",
      "phy": "unknown",
      "privacy": true,
      "security": ["WPA2-PSK"],
      "timestamp": 1760000000100
    }
  ]
}
```

- `ssid` 仅在 UTF-8 有效时出现；无效字节用 `ssid_bytes_hex`；
- `band` 取值：`2_4ghz` / `5ghz` / `6ghz` / `unknown`；
- `security` 为字符串数组，取值如 `OPEN`、`WEP`、`WPA`、`WPA-PSK`、`WPA2`、`WPA2-PSK`、`WPA3`、`WPA3-ENT`、`WPA3-SAE`、`OWE`；
- `is_connected=true` 时服务端要求 `gateway`、`dns_servers`、`ip_address` 三者齐全。

### 3.2 蓝牙（`data_type="bluetooth"`）

```json
{
  "scan_started_at": 1760000000000,
  "scan_finished_at": 1760000001234,
  "technology": "ble",
  "is_enabled": true,
  "devices": [
    {
      "address": "AA:BB:CC:DD:EE:FF",
      "address_type": "public",
      "name": "Beacon",
      "rssi": -55,
      "tx_power": -4,
      "manufacturer_id": 76,
      "manufacturer_data": "<BASE64>",
      "service_uuids": ["0000180f-0000-1000-8000-00805f9b34fb"],
      "service_data": { "0000180f-...": "<BASE64>" },
      "rawHex": "020106...",
      "rawLength": 31,
      "raw": "<BASE64>",
      "timestamp": 1760000000100
    }
  ]
}
```

- `technology` 只允许 `ble`、`bluetooth_classic`、`unknown`；旧值 `bluetooth` 会在重发前迁移为 `unknown`；
- `rawHex` / `rawLength` / `raw` 为完整原始 AD/scan-response 字节；
- 经典蓝牙记录不伪造 RAW 字段（`BLUETOOTH_DEVICE_INFO` 不提供广播字节）。

### 3.3 蜂窝（`data_type="cell"`，Android）

```json
{
  "observed_at": 1760000000000,
  "network_type": "lte",
  "sim_slot": 0,
  "is_connected": true,
  "registered": true,
  "serving": {},
  "neighbors": []
}
```

### 3.4 GPS（`data_type="gps"`，Android）

```json
{
  "fix_at": 1760000000000,
  "provider": "gps",
  "latitude": 24.0,
  "longitude": 118.0,
  "altitude_m": 30.0,
  "accuracy_m": 5.0,
  "speed_mps": 0.0,
  "bearing_deg": 0.0,
  "satellites": 8,
  "fix_quality": "gps",
  "mocked": false,
  "points": []
}
```

### 3.5 GNSS（`data_type="gnss"`，Android）

```json
{
  "fix_at": 1760000000000,
  "constellation": "mixed",
  "satellites": [
    { "constellation": "gps", "svid": 3, "cn0_db_hz": 35.0, "used_in_fix": true }
  ]
}
```

星座取值：`gps`、`glonass`、`galileo`、`beidou`、`qzss`、`sbas`、`unknown`。

---

## 4. 本地持久化

SQLite（WAL）核心表：

| 表 | 用途 |
| --- | --- |
| `sequences` | `(device_id, data_type)` 主键与当前 `value` |
| `upload_queue` | 兼容旧版单目标队列 |
| `upload_deliveries` | 每目标投递：`target_id`、`envelope_json`、`status`、`created_at_ms` |

`upload_deliveries.status` 取值：`pending`、`in_flight`、`completed`、`cancelled`、`blocked`。

`claim_next_target` 用一条 SQL 完成领取：

```sql
UPDATE upload_deliveries SET status='in_flight'
 WHERE id=(SELECT id FROM upload_deliveries
            WHERE target_id=?1 AND status='pending' ORDER BY id LIMIT 1)
 RETURNING id,envelope_json
```

队列按 target 的 `max_queue_size` 有界；溢出丢弃最旧 pending 并累计到 `RuntimeStatus.dropped`。

---

## 5. 配置模型

```json
{
  "mode": "single",
  "active_server_id": "<SERVER_PROFILE_ID>",
  "device_id": "<YOUR_DEVICE_ID>",
  "scan_interval_seconds": 30,
  "max_queue_size": 1000,
  "servers": [
    {
      "id": "<SERVER_PROFILE_ID>",
      "name": "<SERVER_NAME>",
      "url": "wss://host/prefix/ws",
      "token": "<YOUR_TOKEN>",
      "enabled": true
    }
  ]
}
```

- `ServerMode`：`single` / `multi`；
- Single 模式只投递 `active_server_id`；Multi 模式投递所有 `enabled=true` 的 profile；
- 同一事件对所有目标使用相同 `device_id`、`data_type`、`sequence` 与 `data`；
- Token 不进入状态快照或日志；Windows 使用 DPAPI 保护配置文件。
