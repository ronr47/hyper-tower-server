#!/bin/bash

# Change to the project directory
cd /home/ron/src/linum/hyper-tower-server || exit

# Generate a weather log file using Python
python3 - <<'PY'
from datetime import date, timedelta
from pathlib import Path

start = date.today()
lines = ["date,tide_m,rain_mm,wind_kt"]
for i in range(14):
    d = (start + timedelta(days=i)).isoformat()
    if i == 2:
        lines.append(f"{d},1.05,2.0,8.0")
    elif i == 5:
        lines.append(f"{d},2.15,28.0,26.0")
    else:
        lines.append(f"{d},1.30,6.0,12.0")
Path("/tmp/site_log.csv").write_text("\n".join(lines) + "\n", encoding="utf-8")
PY

# Run the Python script from the coastal_retreat_engine package
python3 -m coastal_retreat_engine.engine --ws /tmp/retreat_ws --weather-log /tmp/site_log.csv

# Extract relevant parts of the markdown file
sed -n '/## 14-Day Pier Pour Windows/,/## Alerts & Forecasts/p' /tmp/retreat_ws/MASTER_CHECKLIST.md

# Perform git operations
echo "--- git status -s ---"
git status -s

echo "--- staged diff (--cached --stat) ---"
git diff --cached --stat

echo "--- unstaged diff (--stat) ---"
git diff --stat

# Check for Valkun and execute it, otherwise check the repo scripts
echo "--- valkun & local LLM ---"
if command -v valkun &> /dev/null
then
    valkun
else
    echo "valkun not in PATH; checking repo scripts"
    ./bin/llama-9931.sh
fi
