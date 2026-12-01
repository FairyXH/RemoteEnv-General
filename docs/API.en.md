# RemoteEnvCollector Protocol and Interface Reference

This document records the WebSocket protocol between the collector and **RemoteEnvServer**, the data envelopes, ACK semantics and local persistence structures. Fields come from `crates/core/src/protocol.rs`, `transport.rs`, `state.rs` and `docs/PROTOCOL.md`.

---

## 1. Connection and authentication

### 1.1 Endpoint

```text
ws://host:port/ws
wss://host/prefix/ws
```

- Frame format: UTF-8 JSON text frames;
- The first frame must be `auth`;
- Success: `auth_result` → `device_list`;
- Failure: `{"type":"error","code":...,"message":...,"retryable":...}`.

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

`capabilities` depends on the platform:

| Platform | capabilities |
| --- | --- |
| Windows / default | `wifi`, `bluetooth` |
| Android | `wifi`, `bluetooth`, `cell`, `gps`, `gnss` |

### 1.3 `auth_result`

```json
{ "type": "auth_result", "success": true }
```

When `success != true`, `message` carries the failure reason.

### 1.4 `device_list`

The server returns a device list after successful auth; the client only requires the frame and does not parse individual devices.

### 1.5 Heartbeat

- The client sends `{"type":"ping"}` every 5 seconds;
- The server may reply with JSON `{"type":"pong"}` or a WebSocket Pong control frame;
- 60 seconds without a pong is treated as stale and triggers reconnect;
- Completing authentication does not count as a heartbeat success.

---

## 2. Data envelope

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

| Field | Type | Notes |
| --- | --- | --- |
| `type` | string | Always `environment_data` |
| `version` | int | Always `1` |
| `device_id` | string | Server-bound device |
| `data_type` | string | Matches `^[a-z][a-z0-9_.-]{0,63}$` |
| `timestamp` | int | Unix milliseconds |
| `sequence` | u64 | Strictly increasing per `(device_id, data_type)`, normalized to epoch milliseconds |
| `data` | object | Interpreted by `data_type` |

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

The client matches pending deliveries on all three of `(device_id, data_type, sequence)`. A match marks that target delivery `completed`.

### 2.2 Error frame

```json
{
  "type": "error",
  "code": "sequence_rejected",
  "message": "...",
  "retryable": true
}
```

| code | Behavior |
| --- | --- |
| `sequence_rejected` | Recoverable: rebase the sequence and resend (never resend the same sequence unchanged) |
| `rate_limited` | Retryable: back off and resend |
| Other | Classified by `retryable`; non-retryable blocks the current target |

Current server limit: **60 uploads per device per 60 seconds**.

---

## 3. Data structures

### 3.1 Wi-Fi (`data_type="wifi"`)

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

- `ssid` appears only when the bytes are valid UTF-8; invalid bytes use `ssid_bytes_hex`;
- `band`: `2_4ghz` / `5ghz` / `6ghz` / `unknown`;
- `security` is a string array such as `OPEN`, `WEP`, `WPA`, `WPA-PSK`, `WPA2`, `WPA2-PSK`, `WPA3`, `WPA3-ENT`, `WPA3-SAE`, `OWE`;
- When `is_connected=true`, the server requires `gateway`, `dns_servers` and `ip_address` together.

### 3.2 Bluetooth (`data_type="bluetooth"`)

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

- `technology` allows only `ble`, `bluetooth_classic`, `unknown`; the legacy value `bluetooth` is migrated to `unknown` before resend;
- `rawHex` / `rawLength` / `raw` carry the complete raw AD/scan-response bytes;
- Classic records do not fabricate RAW fields (`BLUETOOTH_DEVICE_INFO` exposes no advertisement bytes).

### 3.3 Cellular (`data_type="cell"`, Android)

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

### 3.4 GPS (`data_type="gps"`, Android)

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

### 3.5 GNSS (`data_type="gnss"`, Android)

```json
{
  "fix_at": 1760000000000,
  "constellation": "mixed",
  "satellites": [
    { "constellation": "gps", "svid": 3, "cn0_db_hz": 35.0, "used_in_fix": true }
  ]
}
```

Constellations: `gps`, `glonass`, `galileo`, `beidou`, `qzss`, `sbas`, `unknown`.

---

## 4. Local persistence

SQLite (WAL) core tables:

| Table | Purpose |
| --- | --- |
| `sequences` | `(device_id, data_type)` primary key with current `value` |
| `upload_queue` | Legacy single-target queue |
| `upload_deliveries` | Per-target delivery: `target_id`, `envelope_json`, `status`, `created_at_ms` |

`upload_deliveries.status`: `pending`, `in_flight`, `completed`, `cancelled`, `blocked`.

`claim_next_target` claims with one SQL statement:

```sql
UPDATE upload_deliveries SET status='in_flight'
 WHERE id=(SELECT id FROM upload_deliveries
            WHERE target_id=?1 AND status='pending' ORDER BY id LIMIT 1)
 RETURNING id,envelope_json
```

The queue is bounded per target by `max_queue_size`; overflow drops the oldest pending rows and increments `RuntimeStatus.dropped`.

---

## 5. Configuration model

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

- `ServerMode`: `single` / `multi`;
- Single mode delivers only to `active_server_id`; Multi mode delivers to every `enabled=true` profile;
- The same event uses identical `device_id`, `data_type`, `sequence` and `data` for every target;
- Tokens never enter status snapshots or logs; Windows protects the config file with DPAPI.
