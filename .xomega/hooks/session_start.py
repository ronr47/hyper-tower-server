#!/usr/bin/env python3
import pathlib, subprocess, sys
sys.exit(subprocess.call([sys.executable, str(pathlib.Path(__file__).resolve().parents[1] / "bin" / "xo"), "hook", "session-start"]))
