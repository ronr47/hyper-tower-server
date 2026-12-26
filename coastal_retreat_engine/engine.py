"""Local-first orchestration and telemetry engine for a coastal eco-retreat."""

from __future__ import annotations

import argparse
import csv
import json
import sqlite3
from dataclasses import asdict, dataclass, field
from datetime import date, datetime, timedelta, timezone
from pathlib import Path
from typing import Any, Callable


@dataclass
class TaskItem:
    task_id: str
    phase: int
    title: str
    done: bool = False
    sla_days: int | None = None
    started_date: str | None = None
    price_lock_expires: str | None = None
    depends_on: list[str] = field(default_factory=list)


@dataclass
class TideRainObservation:
    obs_date: str
    tide_m: float
    rain_mm: float
    wind_kt: float = 0.0


@dataclass
class PourWindowScore:
    window_date: str
    score: int
    verdict: str  # "GO" | "CAUTION" | "NO_GO"
    tide_m: float
    rain_mm: float
    wind_kt: float
    reasons: list[str] = field(default_factory=list)


@dataclass
class RetreatState:
    project_name: str = "Coastal Eco-Retreat"
    phase1_budget: float = 120000.0
    actual_spend: float = 0.0
    liquidity_reserve: float = 85000.0
    monthly_burn_rate: float = 12000.0
    monthly_inflation_rate: float = 0.015
    variance_threshold: float = 0.05
    procurement_paused: bool = False
    pending_hitl: list[str] = field(default_factory=list)
    approved_hitl: list[str] = field(default_factory=list)
    alerts: list[str] = field(default_factory=list)
    tasks: list[TaskItem] = field(default_factory=list)
    pour_windows: list[PourWindowScore] = field(default_factory=list)
    locked_go_windows: dict[str, PourWindowScore] = field(default_factory=dict)
    updated_at: str = ""

    def __post_init__(self) -> None:
        if not self.updated_at:
            self.updated_at = datetime.now(timezone.utc).isoformat()
        if not self.tasks:
            self.tasks = default_tasks()


def default_tasks() -> list[TaskItem]:
    return [
        TaskItem("P1-1", 1, "Finalize formal boundary walk with clan elders for land survey.", sla_days=14, started_date="2026-12-01"),
        TaskItem("P1-2", 1, "Register entity with Investment Promotion Authority (IPA).", sla_days=21, started_date="2026-12-05", depends_on=["P1-1"]),
        TaskItem("P2-1", 2, "Submit bundle application for CEPA environmental clearance.", sla_days=45, depends_on=["P1-2"]),
        TaskItem("P2-2", 2, "File for ABG tax compliance.", sla_days=30, depends_on=["P1-2"]),
        TaskItem("P3-1", 3, "Secure municipal zoning approval for coastal site.", sla_days=30, depends_on=["P2-1"]),
        TaskItem("P3-2", 3, "Obtain coastal development permits.", sla_days=30, depends_on=["P2-1", "P3-1"]),
        TaskItem("P4-1", 4, "Establish Phase 1 budget and liquidity reserve.", sla_days=10, depends_on=["P1-2"]),
        TaskItem("P4-2", 4, "Finalize local supply contracts with price locks.", sla_days=20, price_lock_expires="2027-03-15", depends_on=["P4-1"]),
        TaskItem("P5-1", 5, "Source local timber and marine-grade hardware.", sla_days=25, price_lock_expires="2027-02-28", depends_on=["P4-2"]),
        TaskItem("P5-2", 5, "Construct elevated pier foundations for two bungalows.", sla_days=40, depends_on=["P3-2", "P5-1"]),
        TaskItem("P5-3", 5, "Install off-grid solar system.", sla_days=20, depends_on=["P5-2"]),
    ]


def _parse_obs_record(row: dict[str, Any]) -> TideRainObservation:
    raw_date = str(row.get("date") or row.get("obs_date") or "").strip()
    if not raw_date:
        raise ValueError("Missing observation date ('date' or 'obs_date')")
    iso_day = date.fromisoformat(raw_date).isoformat()

    if "tide_m" not in row or row["tide_m"] in (None, ""):
        raise ValueError(f"Missing 'tide_m' on {iso_day}")
    if "rain_mm" not in row or row["rain_mm"] in (None, ""):
        raise ValueError(f"Missing 'rain_mm' on {iso_day}")

    tide_m = float(row["tide_m"])
    rain_mm = float(row["rain_mm"])
    wind_raw = row.get("wind_kt", 0.0)
    wind_kt = float(wind_raw) if wind_raw not in (None, "") else 0.0

    if rain_mm < 0.0:
        raise ValueError(f"Negative 'rain_mm' on {iso_day}: {rain_mm}")
    if wind_kt < 0.0:
        raise ValueError(f"Negative 'wind_kt' on {iso_day}: {wind_kt}")

    return TideRainObservation(obs_date=iso_day, tide_m=tide_m, rain_mm=rain_mm, wind_kt=wind_kt)


def load_tide_rain_observations(log_path: Path) -> list[TideRainObservation]:
    """Load and chronologically sort local CSV or JSON tidal/rainfall records."""
    if not log_path.exists():
        raise FileNotFoundError(f"Weather log not found: {log_path}")

    suffix = log_path.suffix.lower()
    records: list[TideRainObservation] = []

    if suffix == ".json":
        payload = json.loads(log_path.read_text(encoding="utf-8"))
        rows = payload.get("observations", []) if isinstance(payload, dict) else payload
        if not isinstance(rows, list):
            raise ValueError("JSON weather log must contain a list of observations")
        for item in rows:
            if not isinstance(item, dict):
                raise ValueError("Each weather observation must be a JSON object")
            records.append(_parse_obs_record(item))
    elif suffix == ".csv":
        with log_path.open("r", encoding="utf-8", newline="") as handle:
            reader = csv.DictReader(handle)
            if not reader.fieldnames:
                raise ValueError("CSV weather log is missing a header row")
            for row in reader:
                records.append(_parse_obs_record(row))
    else:
        raise ValueError(f"Unsupported weather log format '{suffix}' (expected .csv or .json)")

    records.sort(key=lambda r: r.obs_date)
    return records


def score_pier_pour_windows(
    observations: list[TideRainObservation],
    start_date: date,
    days: int = 14,
    max_tide_m: float = 1.6,
    max_rain_mm: float = 15.0,
    max_wind_kt: float = 22.0,
) -> list[PourWindowScore]:
    """Score a contiguous 14-day horizon for elevated coastal pier foundation pours."""
    if days <= 0:
        return []

    by_date = {obs.obs_date: obs for obs in observations}
    windows: list[PourWindowScore] = []

    for offset in range(days):
        iso_day = (start_date + timedelta(days=offset)).isoformat()
        obs = by_date.get(iso_day)

        if obs is None:
            windows.append(
                PourWindowScore(
                    window_date=iso_day,
                    score=25,
                    verdict="NO_GO",
                    tide_m=0.0,
                    rain_mm=0.0,
                    wind_kt=0.0,
                    reasons=["Missing local tide/rain observation for date"],
                )
            )
            continue

        score = 100
        reasons: list[str] = []
        hard_no_go = False

        if obs.tide_m > max_tide_m:
            over_m = obs.tide_m - max_tide_m
            score -= min(60, int(round(over_m * 45.0)) + 20)
            reasons.append(f"High tide {obs.tide_m:.2f}m exceeds {max_tide_m:.2f}m ceiling")
            if obs.tide_m >= max_tide_m + 0.35:
                hard_no_go = True
        elif obs.tide_m > max_tide_m * 0.85:
            score -= 12
            reasons.append(f"Elevated tide {obs.tide_m:.2f}m near {max_tide_m:.2f}m limit")

        if obs.rain_mm > max_rain_mm:
            over_mm = obs.rain_mm - max_rain_mm
            score -= min(65, int(round(over_mm * 2.2)) + 25)
            reasons.append(f"Rainfall {obs.rain_mm:.1f}mm exceeds {max_rain_mm:.1f}mm pour limit")
            if obs.rain_mm >= max_rain_mm * 1.5:
                hard_no_go = True
        elif obs.rain_mm > max_rain_mm * 0.5:
            score -= 15
            reasons.append(f"Moderate rain {obs.rain_mm:.1f}mm may affect curing/access")

        if obs.wind_kt > max_wind_kt:
            over_kt = obs.wind_kt - max_wind_kt
            score -= min(30, int(round(over_kt * 1.5)) + 10)
            reasons.append(f"Wind {obs.wind_kt:.1f}kt exceeds {max_wind_kt:.1f}kt safe limit")

        clamped_score = max(0, min(100, score))
        if hard_no_go or clamped_score < 50:
            verdict = "NO_GO"
        elif clamped_score < 75:
            verdict = "CAUTION"
        else:
            verdict = "GO"

        if not reasons:
            reasons.append("Tide, rainfall, and wind within safe pier pour window")

        windows.append(
            PourWindowScore(
                window_date=iso_day,
                score=clamped_score,
                verdict=verdict,
                tide_m=obs.tide_m,
                rain_mm=obs.rain_mm,
                wind_kt=obs.wind_kt,
                reasons=reasons,
            )
        )

    return windows


class SqliteCheckpointer:
    def __init__(self, db_path: Path) -> None:
        self.db_path = db_path
        self._init_db()

    def _init_db(self) -> None:
        with sqlite3.connect(self.db_path) as conn:
            conn.execute(
                """
                CREATE TABLE IF NOT EXISTS checkpoints (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    created_at TEXT NOT NULL,
                    payload_json TEXT NOT NULL
                )
                """
            )

    def save(self, state: RetreatState) -> None:
        payload = json.dumps(asdict(state), indent=2)
        with sqlite3.connect(self.db_path) as conn:
            conn.execute(
                "INSERT INTO checkpoints (created_at, payload_json) VALUES (?, ?)",
                (datetime.now(timezone.utc).isoformat(), payload),
            )


class SimpleStateGraph:
    """Deterministic ordered state runner for local node execution."""

    def __init__(self) -> None:
        self._nodes: list[tuple[str, Callable[[RetreatState], RetreatState]]] = []

    def add_node(self, name: str, fn: Callable[[RetreatState], RetreatState]) -> None:
        self._nodes.append((name, fn))

    def invoke(self, state: RetreatState) -> RetreatState:
        current = state
        for _, fn in self._nodes:
            current = fn(current)
        current.updated_at = datetime.now(timezone.utc).isoformat()
        return current


def telemetry_and_circuit_breaker(state: RetreatState, today: date | None = None) -> RetreatState:
    ref_date = today or date.today()
    state.alerts.clear()

    variance = (state.actual_spend - state.phase1_budget) / max(state.phase1_budget, 1.0)
    if variance > state.variance_threshold:
        state.procurement_paused = True
        gate = "HITL:VARIANCE_REALLOCATION_PLAN"
        if gate not in state.approved_hitl and gate not in state.pending_hitl:
            state.pending_hitl.append(gate)
        state.alerts.append(
            f"CIRCUIT BREAKER: Burn variance is {variance:.1%} (exceeds {state.variance_threshold:.0%}). Discretionary procurement paused."
        )

    for t in state.tasks:
        if t.started_date and not t.done and t.sla_days:
            elapsed = (ref_date - date.fromisoformat(t.started_date)).days
            if elapsed >= int(t.sla_days * 0.8):
                state.alerts.append(f"SLA WARNING: {t.task_id} elapsed {elapsed}/{t.sla_days}d ({t.title})")
        if t.price_lock_expires and not t.done:
            days_left = (date.fromisoformat(t.price_lock_expires) - ref_date).days
            if days_left <= 14:
                state.alerts.append(f"PRICE LOCK: {t.task_id} expires in {days_left}d ({t.price_lock_expires})")

    return state


def _clone_pour_window(win: PourWindowScore) -> PourWindowScore:
    return PourWindowScore(
        window_date=win.window_date,
        score=win.score,
        verdict=win.verdict,
        tide_m=win.tide_m,
        rain_mm=win.rain_mm,
        wind_kt=win.wind_kt,
        reasons=list(win.reasons),
    )


def lock_go_pour_window(state: RetreatState, window_date: str) -> PourWindowScore:
    """Immutably lock a scored GO pier pour window by ISO date."""
    existing = state.locked_go_windows.get(window_date)
    if existing is not None:
        raise ValueError(f"Pour window {window_date} is already locked and immutable")

    match = next((w for w in state.pour_windows if w.window_date == window_date), None)
    if match is None:
        raise KeyError(f"No scored pour window found for date {window_date}")
    if match.verdict != "GO":
        raise ValueError(f"Cannot lock pour window {window_date} with verdict '{match.verdict}' (requires 'GO')")

    locked = _clone_pour_window(match)
    state.locked_go_windows[window_date] = locked
    return _clone_pour_window(locked)


def lock_go_pour_windows(state: RetreatState, window_dates: list[str] | None = None) -> list[PourWindowScore]:
    """Lock one or all current GO windows; rejects duplicates or non-GO windows."""
    targets = window_dates if window_dates is not None else [w.window_date for w in state.pour_windows if w.verdict == "GO"]
    locked_items: list[PourWindowScore] = []
    for day in targets:
        locked_items.append(lock_go_pour_window(state, day))
    return locked_items

def predictive_forecaster(
    state: RetreatState,
    forecast_date: date | None = None,
    observations: list[TideRainObservation] | None = None,
) -> RetreatState:
    target_day = forecast_date or date.today()
    horizon_months = {target_day.month, (target_day.month % 12) + 1}
    if 7 in horizon_months:
        state.alerts.append(
            "SEASONAL RISK (14d horizon): Approaching peak rainfall and coastal tidal shifts; schedule pier foundation pours outside high-tide/heavy-rain windows."
        )

    if observations:
        windows = score_pier_pour_windows(observations, start_date=target_day, days=14)
        state.pour_windows = windows
        go_days = [w.window_date for w in windows if w.verdict == "GO"]
        best = max(windows, key=lambda w: w.score)
        state.alerts.append(
            f"PIER POUR WINDOW (14d): {len(go_days)} GO days; best slot {best.window_date} (score={best.score}, {best.verdict}, tide={best.tide_m:.2f}m, rain={best.rain_mm:.1f}mm)."
        )

    reserve = state.liquidity_reserve
    months = 0
    burn = state.monthly_burn_rate
    while reserve >= burn and months < 120:
        reserve -= burn
        burn *= 1.0 + state.monthly_inflation_rate
        months += 1
    state.alerts.append(f"RUNWAY ESTIMATE: ~{months} months at current burn and {state.monthly_inflation_rate:.1%}/mo inflation.")
    return state


def phase_gate_workflow(state: RetreatState, workspace_dir: Path) -> RetreatState:
    phase1_complete = all(t.done for t in state.tasks if t.phase == 1)
    if phase1_complete:
        draft_path = workspace_dir / "PHASE2_REGULATORY_FILING_DRAFT.md"
        if not draft_path.exists():
            draft_path.write_text(
                "# Phase 2 Auto-Generated Filing Draft\n\n"
                "- **CEPA Environmental Clearance Bundle**: Attach clan boundary survey & coastal site baseline.\n"
                "- **ABG Tax Compliance**: Attach IPA entity registration & Phase 1 reserve summary.\n"
                "- **HITL Gate**: Requires explicit human approval before external submission.\n",
                encoding="utf-8",
            )
        hitl_key = "HITL:SUBMIT_PHASE2_REGULATORY_FILINGS"
        if hitl_key not in state.approved_hitl and hitl_key not in state.pending_hitl:
            state.pending_hitl.append(hitl_key)
    return state


def build_graph(
    workspace_dir: Path,
    ref_date: date | None = None,
    observations: list[TideRainObservation] | None = None,
) -> SimpleStateGraph:
    g = SimpleStateGraph()
    g.add_node("telemetry", lambda s: telemetry_and_circuit_breaker(s, today=ref_date))
    g.add_node("forecast", lambda s: predictive_forecaster(s, forecast_date=ref_date, observations=observations))
    g.add_node("phase_gates", lambda s: phase_gate_workflow(s, workspace_dir=workspace_dir))
    return g


def save_state(state_path: Path, state: RetreatState, checkpointer: SqliteCheckpointer | None = None) -> None:
    state_path.write_text(json.dumps(asdict(state), indent=2), encoding="utf-8")
    if checkpointer is not None:
        checkpointer.save(state)


def load_state(state_path: Path) -> RetreatState:
    if not state_path.exists():
        return RetreatState()
    raw: dict[str, Any] = json.loads(state_path.read_text(encoding="utf-8"))
    tasks = [TaskItem(**item) for item in raw.get("tasks", [])]
    pour_windows = [PourWindowScore(**item) for item in raw.get("pour_windows", [])]
    raw_locked = raw.get("locked_go_windows", {})
    locked_go_windows: dict[str, PourWindowScore] = {}
    if isinstance(raw_locked, dict):
        for day, item in raw_locked.items():
            if isinstance(item, dict):
                win = PourWindowScore(**item)
                locked_go_windows[str(day)] = win
    return RetreatState(
        project_name=raw.get("project_name", "Coastal Eco-Retreat"),
        phase1_budget=float(raw.get("phase1_budget", 120000.0)),
        actual_spend=float(raw.get("actual_spend", 0.0)),
        liquidity_reserve=float(raw.get("liquidity_reserve", 85000.0)),
        monthly_burn_rate=float(raw.get("monthly_burn_rate", 12000.0)),
        monthly_inflation_rate=float(raw.get("monthly_inflation_rate", 0.015)),
        variance_threshold=float(raw.get("variance_threshold", 0.05)),
        procurement_paused=bool(raw.get("procurement_paused", False)),
        pending_hitl=list(raw.get("pending_hitl", [])),
        approved_hitl=list(raw.get("approved_hitl", [])),
        alerts=list(raw.get("alerts", [])),
        tasks=tasks,
        pour_windows=pour_windows,
        locked_go_windows=locked_go_windows,
        updated_at=raw.get("updated_at", ""),
    )


def render_markdown(state: RetreatState) -> str:
    lines = [f"# {state.project_name} — Status Report", ""]
    lines.append(f"- **Procurement Paused:** `{state.procurement_paused}`")
    lines.append(f"- **Phase 1 Spend / Budget:** `${state.actual_spend:,.2f}` / `${state.phase1_budget:,.2f}`")
    lines.append(f"- **Pending HITL Gates:** `{', '.join(state.pending_hitl) if state.pending_hitl else 'none'}`")
    lines.append("")
    lines.append("## Checklist")
    for t in state.tasks:
        mark = "x" if t.done else " "
        lines.append(f"- [{mark}] **Phase {t.phase} (`{t.task_id}`):** {t.title}")
    if state.pour_windows:
        lines.append("")
        lines.append("## 14-Day Pier Pour Windows")
        for w in state.pour_windows:
            reason_str = "; ".join(w.reasons)
            lines.append(
                f"- `{w.window_date}` — **{w.verdict}** (score `{w.score}/100`, tide `{w.tide_m:.2f}m`, rain `{w.rain_mm:.1f}mm`): {reason_str}"
            )
    if state.locked_go_windows:
        lines.append("")
        lines.append("## Locked GO Pour Windows")
        for day in sorted(state.locked_go_windows):
            lw = state.locked_go_windows[day]
            lines.append(
                f"- `{lw.window_date}` — **LOCKED {lw.verdict}** (score `{lw.score}/100`, tide `{lw.tide_m:.2f}m`, rain `{lw.rain_mm:.1f}mm`)"
            )
    if state.alerts:
        lines.append("")
        lines.append("## Alerts & Forecasts")
        for a in state.alerts:
            lines.append(f"- {a}")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Coastal eco-retreat autonomous engine")
    parser.add_argument("--ws", type=Path, default=Path("coastal_retreat_state"), help="Workspace directory")
    parser.add_argument("--complete", type=str, help="Task ID to mark completed (e.g. P1-1)")
    parser.add_argument("--spend", type=float, help="Set cumulative actual spend")
    parser.add_argument("--approve", type=str, help="Approve a pending HITL gate key")
    parser.add_argument("--weather-log", type=Path, help="Local CSV or JSON tidal/rainfall log file")
    parser.add_argument("--lock-go-window", action="append", default=[], metavar="YYYY-MM-DD", help="Immutably lock a scored GO pier pour window date (repeatable)")
    args = parser.parse_args(argv)

    args.ws.mkdir(parents=True, exist_ok=True)
    state_path = args.ws / "project_state.json"
    md_path = args.ws / "MASTER_CHECKLIST.md"
    ckpt = SqliteCheckpointer(args.ws / "retreat_engine.db")

    state = load_state(state_path)
    if args.complete:
        for t in state.tasks:
            if t.task_id == args.complete:
                t.done = True
    if args.spend is not None:
        state.actual_spend = args.spend
    if args.approve and args.approve in state.pending_hitl:
        state.pending_hitl.remove(args.approve)
        if args.approve not in state.approved_hitl:
            state.approved_hitl.append(args.approve)
        if args.approve == "HITL:VARIANCE_REALLOCATION_PLAN":
            state.procurement_paused = False

    observations = load_tide_rain_observations(args.weather_log) if args.weather_log else None
    state = build_graph(args.ws, observations=observations).invoke(state)
    for day in args.lock_go_window:
        lock_go_pour_window(state, day)
    save_state(state_path, state, ckpt)
    md_path.write_text(render_markdown(state), encoding="utf-8")
    print(f"Updated {state_path} and {md_path} (alerts={len(state.alerts)}, pending_hitl={len(state.pending_hitl)})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
