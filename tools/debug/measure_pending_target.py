"""Measure the resident-memory cost of the exact query RemoteEnvCollector issues
in StateStore::pending_target() when it has no LIMIT clause."""
import os
import sqlite3
import time

try:
    import psutil
    proc = psutil.Process()
    rss = lambda: proc.memory_info().rss / 1048576
except ImportError:
    import ctypes
    from ctypes import wintypes
    psapi = ctypes.WinDLL("psapi")
    kernel32 = ctypes.WinDLL("kernel32")
    class PMC(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                    ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                    ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                    ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                    ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]
    def rss():
        c = PMC(); c.cb = ctypes.sizeof(c)
        psapi.GetProcessMemoryInfo(kernel32.GetCurrentProcess(), ctypes.byref(c), c.cb)
        return c.WorkingSetSize / 1048576

base = os.path.expandvars(r"%APPDATA%\com.remoteenv.collector")
db = os.path.join(base, "state_cache.sqlite3")
uri = "file:" + db.replace("\\", "/") + "?mode=ro"

print(f"baseline RSS: {rss():.1f} MB")
con = sqlite3.connect(uri, uri=True, timeout=10)
try:
    n = con.execute("SELECT COUNT(*) FROM upload_deliveries WHERE status='pending'").fetchone()[0]
except sqlite3.OperationalError as exc:
    print("live open failed (%s); falling back to immutable snapshot" % exc)
    con.close()
    con = sqlite3.connect(uri + "&immutable=1", uri=True, timeout=10)
    n = con.execute("SELECT COUNT(*) FROM upload_deliveries WHERE status='pending'").fetchone()[0]
print(f"pending rows: {n}")

target = con.execute("SELECT target_id FROM upload_deliveries LIMIT 1").fetchone()[0]
sql = "SELECT id,envelope_json FROM upload_deliveries WHERE target_id=? AND status='pending' ORDER BY id"

t0 = time.time()
rows = con.execute(sql, (target,)).fetchall()
elapsed = time.time() - t0
con.close()

total = sum(len(r[1]) for r in rows)
print(f"rows materialized : {len(rows)}")
print(f"json payload      : {total/1048576:.1f} MiB")
print(f"fetch wall time   : {elapsed:.1f} s")
print(f"RSS after fetch   : {rss():.1f} MB  (+{rss() - 0:.1f} MB total)")
print()
print("Rust additionally deserializes every row into EnvironmentEnvelope:")
print(f"  json bytes {total/1048576:.0f} MiB + struct overhead -> multi-GB transient allocation")
