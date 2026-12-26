import json
import os
import sys
import time

cfg_path = os.path.expanduser(sys.argv[1] if len(sys.argv) > 1 else "~/.config/opencode/opencode.json")
bak_path = f"{cfg_path}.bak.{time.strftime('%Y%m%d_%H%M%S')}"
tmp_path = f"{cfg_path}.tmp.{os.getpid()}"

with open(cfg_path, "r", encoding="utf-8") as fh:
    raw = fh.read()

with open(bak_path, "w", encoding="utf-8") as fh:
    fh.write(raw)
os.chmod(bak_path, 0o600)

data = json.loads(raw)
ro_perms = {
    "edit": "deny",
    "write": "deny",
    "patch": "deny",
    "multiedit": "deny",
    "bash": "deny",
    "execute": "deny",
    "task": "deny",
    "webfetch": "deny",
    "automation": "deny",
    "read": "allow",
    "grep": "allow",
    "glob": "allow",
}

agents = data.setdefault("agents", {})
for name in ("title", "compaction", "readonly"):
    entry = agents.get(name) if isinstance(agents.get(name), dict) else {}
    entry["permission"] = dict(ro_perms)
    agents[name] = entry

with open(tmp_path, "w", encoding="utf-8") as fh:
    json.dump(data, fh, indent=2)
    fh.write("\n")
os.chmod(tmp_path, 0o600)

os.replace(tmp_path, cfg_path)
print(f"BACKUP={bak_path}")
print(f"UPDATED={cfg_path}")
