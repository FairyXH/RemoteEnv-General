import os, sqlite3, json

base = os.path.expandvars(r"%APPDATA%\com.remoteenv.collector")
p = os.path.join(base, "state.sqlite3")
uri = "file:" + p.replace("\\", "/") + "?mode=ro&immutable=1"
con = sqlite3.connect(uri, uri=True)
print("--- metadata (config db) ---")
for k, v in con.execute("SELECT key, value FROM metadata"):
    print(f"[{k}]")
    try:
        print(json.dumps(json.loads(v), indent=2, ensure_ascii=False))
    except Exception:
        print(v)
print("--- sequences ---")
for row in con.execute("SELECT * FROM sequences"):
    print(row)
con.close()
