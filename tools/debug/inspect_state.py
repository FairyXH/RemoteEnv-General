import os, sqlite3, time

base = os.path.expandvars(r"%APPDATA%\com.remoteenv.collector")
for name in ("state.sqlite3", "state_cache.sqlite3"):
    p = os.path.join(base, name)
    uri = "file:" + p.replace("\\", "/") + "?mode=ro&immutable=1"
    print("=" * 60)
    print(name, os.path.getsize(p), "bytes")
    try:
        con = sqlite3.connect(uri, uri=True, timeout=5)
    except Exception as e:
        print("  open failed:", e)
        continue
    try:
        for (t,) in con.execute(
            "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name"
        ):
            try:
                n = con.execute(f"SELECT COUNT(*) FROM [{t}]").fetchone()[0]
            except Exception as e:
                n = f"err {e}"
            print(f"  table {t}: rows={n}")
        print("  page_count", con.execute("PRAGMA page_count").fetchone())
        print("  page_size", con.execute("PRAGMA page_size").fetchone())
        print("  freelist", con.execute("PRAGMA freelist_count").fetchone())
        try:
            tot = con.execute("SELECT SUM(LENGTH(envelope_json)) FROM upload_deliveries").fetchone()[0]
            print("  sum(delivery json bytes):", tot)
        except Exception as e:
            print("  sum failed:", e)
        try:
            rows = con.execute(
                "SELECT status, COUNT(*), SUM(LENGTH(envelope_json)) FROM upload_deliveries GROUP BY status"
            ).fetchall()
            print("  by status:", rows)
        except Exception as e:
            print("  group failed:", e)
        try:
            print(
                "  oldest/newest created_at_ms:",
                con.execute(
                    "SELECT MIN(created_at_ms), MAX(created_at_ms) FROM upload_deliveries"
                ).fetchone(),
            )
        except Exception as e:
            print("  ts failed:", e)
    finally:
        con.close()

env = os.path.expandvars(r"%APPDATA%\com.remoteenv.collector\logs\collector.log")
print("=" * 60)
print("collector.log size", os.path.getsize(env), "mtime", time.ctime(os.path.getmtime(env)))
