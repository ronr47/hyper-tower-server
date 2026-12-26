import json, pathlib, shutil
p = pathlib.Path(".claude/settings.json"); p.parent.mkdir(parents=True, exist_ok=True)
s = json.loads(p.read_text()) if p.exists() else {}
if p.exists():
    shutil.copy(p, ".xomega/backup/settings.json")
h = s.setdefault("hooks", {})
def grp(cmd, matcher=None):
    g = {"hooks": [{"type": "command", "command": f"python3 .xomega/hooks/{cmd}.py"}]}
    if matcher:
        g["matcher"] = matcher
    return g
h.setdefault("PreToolUse", []).append(grp("pre_tool", "Write|Edit|MultiEdit|NotebookEdit"))
h.setdefault("PostToolUse", []).append(grp("post_tool"))
h.setdefault("Stop", []).append(grp("stop"))
h.setdefault("SessionStart", []).append(grp("session_start"))
p.write_text(json.dumps(s, indent=2, sort_keys=True) + "\n")
print("[PASS] settings.json merged")
