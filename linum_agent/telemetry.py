"""Host telemetry from /proc and sysfs. Anything not directly readable is reported UNKNOWN."""

from __future__ import annotations

import time
from pathlib import Path
from typing import Dict, Optional, Tuple

UNKNOWN = "UNKNOWN"


def _read(path: Path) -> Optional[str]:
    try:
        return path.read_text(encoding="utf-8").strip()
    except OSError:
        return None


def _cpu_ticks() -> Optional[Tuple[int, int]]:
    line = _read(Path("/proc/stat"))
    if not line:
        return None
    parts = line.splitlines()[0].split()
    if parts[0] != "cpu":
        return None
    vals = [int(x) for x in parts[1:]]
    idle = vals[3] + (vals[4] if len(vals) > 4 else 0)
    return idle, sum(vals)


class Telemetry:
    def __init__(self) -> None:
        self._last = _cpu_ticks()
        self._last_t = time.monotonic()

    def cpu_percent(self) -> str:
        now = _cpu_ticks()
        prev, self._last = self._last, now
        if not now or not prev or now[1] <= prev[1]:
            return UNKNOWN
        busy = 1.0 - (now[0] - prev[0]) / (now[1] - prev[1])
        return f"{busy * 100:.0f}%"

    @staticmethod
    def ram() -> str:
        text = _read(Path("/proc/meminfo"))
        if not text:
            return UNKNOWN
        mem: Dict[str, int] = {}
        for line in text.splitlines():
            k, _, v = line.partition(":")
            if v.strip():
                mem[k] = int(v.split()[0])
        if "MemTotal" not in mem or "MemAvailable" not in mem:
            return UNKNOWN
        used = (mem["MemTotal"] - mem["MemAvailable"]) / 1048576
        return f"{used:.1f}/{mem['MemTotal'] / 1048576:.1f} GiB"

    @staticmethod
    def gpu() -> str:
        """Intel xe exposes GT frequency; utilization is not exposed here, so it stays UNKNOWN."""
        for card in sorted(Path("/sys/class/drm").glob("card[0-9]")):
            freq = card / "device" / "tile0" / "gt0" / "freq0"
            act, mx = _read(freq / "act_freq"), _read(freq / "max_freq")
            if act and mx:
                return f"{card.name} gt0 {act}/{mx} MHz util={UNKNOWN}"
            legacy = _read(card / "gt_act_freq_mhz")
            if legacy:
                return f"{card.name} {legacy} MHz util={UNKNOWN}"
        return UNKNOWN

    def snapshot(self) -> Dict[str, str]:
        return {"cpu": self.cpu_percent(), "ram": self.ram(), "gpu": self.gpu()}
