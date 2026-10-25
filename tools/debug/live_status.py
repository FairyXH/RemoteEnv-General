import os
import sqlite3

base = os.path.expandvars(r"%APPDATA%\com.remoteenv.collector")
db = os.path.join(base, "state_cache.sqlite3")
uri = "file:" + db.replace("\\", "/") + "?mode=ro"
con = sqlite3.connect(uri, uri=True, timeout=10)
print("--- live status breakdown (includes WAL) ---")
for row in con.execute(
    "SELECT status, COUNT(*), SUM(LENGTH(envelope_json)) FROM upload_deliveries GROUP BY status"
):
    print("  status=%s rows=%d bytes=%.1f MiB" % (row[0], row[1], (row[2] or 0) / 1048576))
print("--- distinct target_id / device_id in envelopes ---")
for row in con.execute(
    "SELECT target_id, json_extract(envelope_json,'$.device_id'), COUNT(*) "
    "FROM upload_deliveries GROUP BY target_id, 2"
):
    print("  target_id=%s envelope_device_id=%s rows=%d" % row)
print("--- oldest / newest created_at ---")
for row in con.execute("SELECT MIN(created_at_ms), MAX(created_at_ms), COUNT(*) FROM upload_deliveries"):
    print("  %s .. %s (%d rows)" % row)
print("--- sequences table ---")
for row in con.execute("SELECT * FROM sequences"):
    print("  ", row)
con.close()
