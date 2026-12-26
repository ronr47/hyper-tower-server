import json
import tempfile
import unittest
from datetime import date, timedelta
from pathlib import Path

from coastal_retreat_engine.engine import (
    build_graph,
    load_state,
    load_tide_rain_observations,
    predictive_forecaster,
    render_markdown,
    save_state,
    lock_go_pour_window,
    TideRainObservation,
    score_pier_pour_windows,
    telemetry_and_circuit_breaker,
)


class RetreatEngineTests(unittest.TestCase):
    def test_circuit_breaker_and_hitl_approval(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            state = load_state(ws / "project_state.json")
            state.actual_spend = 130000.0
            state = build_graph(ws, ref_date=date(2026, 12, 22)).invoke(state)
            self.assertTrue(state.procurement_paused)
            self.assertIn("HITL:VARIANCE_REALLOCATION_PLAN", state.pending_hitl)
            save_state(ws / "project_state.json", state)
            reloaded = load_state(ws / "project_state.json")
            self.assertTrue(reloaded.procurement_paused)

    def test_phase1_completion_generates_phase2_draft(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            state = load_state(ws / "project_state.json")
            for t in state.tasks:
                if t.phase == 1:
                    t.done = True
            state = build_graph(ws, ref_date=date(2026, 12, 22)).invoke(state)
            self.assertTrue((ws / "PHASE2_REGULATORY_FILING_DRAFT.md").exists())
            self.assertIn("HITL:SUBMIT_PHASE2_REGULATORY_FILINGS", state.pending_hitl)

    def test_july_forecast_and_sla_warning(self) -> None:
        state = load_state(Path("/nonexistent/path/state.json"))
        state = telemetry_and_circuit_breaker(state, today=date(2026, 12, 22))
        state = predictive_forecaster(state, forecast_date=date(2026, 6, 25))
        joined = "\n".join(state.alerts)
        self.assertIn("SLA WARNING", joined)
        self.assertIn("SEASONAL RISK", joined)

    def test_csv_and_json_weather_importer_and_14d_scorer(self) -> None:
        start = date(2026, 12, 23)
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            csv_path = ws / "site_log.csv"
            lines = ["date,tide_m,rain_mm,wind_kt"]
            for i in range(14):
                d = (start + timedelta(days=i)).isoformat()
                if i == 2:
                    lines.append(f"{d},1.05,2.0,8.0")
                elif i == 5:
                    lines.append(f"{d},2.15,28.0,26.0")
                else:
                    lines.append(f"{d},1.30,6.0,12.0")
            csv_path.write_text("\n".join(lines) + "\n", encoding="utf-8")

            obs_csv = load_tide_rain_observations(csv_path)
            self.assertEqual(len(obs_csv), 14)

            json_path = ws / "site_log.json"
            json_path.write_text(
                json.dumps({"observations": [o.__dict__ for o in obs_csv]}),
                encoding="utf-8",
            )
            obs_json = load_tide_rain_observations(json_path)
            self.assertEqual(obs_csv, obs_json)

            windows = score_pier_pour_windows(obs_json, start_date=start, days=14)
            self.assertEqual(len(windows), 14)
            self.assertEqual(windows[2].verdict, "GO")
            self.assertEqual(windows[5].verdict, "NO_GO")

            state = load_state(ws / "project_state.json")
            state = predictive_forecaster(state, forecast_date=start, observations=obs_json)
            self.assertTrue(any("PIER POUR WINDOW (14d)" in a for a in state.alerts))
            md = render_markdown(state)
            self.assertIn("## 14-Day Pier Pour Windows", md)


    def test_locked_go_windows_immutability_and_serialization(self) -> None:
        start = date(2026, 12, 23)
        obs = [
            TideRainObservation(obs_date=start.isoformat(), tide_m=1.0, rain_mm=1.0, wind_kt=5.0),
            TideRainObservation(obs_date=(start + timedelta(days=1)).isoformat(), tide_m=2.2, rain_mm=30.0, wind_kt=25.0),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            state = load_state(ws / "project_state.json")
            state = predictive_forecaster(state, forecast_date=start, observations=obs)

            go_day = start.isoformat()
            nogo_day = (start + timedelta(days=1)).isoformat()

            with self.assertRaises(ValueError):
                lock_go_pour_window(state, nogo_day)

            locked = lock_go_pour_window(state, go_day)
            self.assertEqual(locked.verdict, "GO")

            # Mutating returned copy or underlying pour_windows must not alter locked record
            locked.score = 0
            state.pour_windows[0].score = 10
            self.assertNotEqual(state.locked_go_windows[go_day].score, 0)
            self.assertNotEqual(state.locked_go_windows[go_day].score, 10)

            # Re-locking an already-locked window must fail
            with self.assertRaises(ValueError):
                lock_go_pour_window(state, go_day)

            state_file = ws / "project_state.json"
            save_state(state_file, state)
            reloaded = load_state(state_file)
            self.assertIn(go_day, reloaded.locked_go_windows)
            self.assertEqual(reloaded.locked_go_windows[go_day].verdict, "GO")
            with self.assertRaises(ValueError):
                lock_go_pour_window(reloaded, go_day)

    def test_cli_lock_go_window(self) -> None:
        from coastal_retreat_engine.engine import main as engine_main

        start = date(2026, 12, 23)
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            weather_path = ws / "obs.json"
            obs = [
                {
                    "obs_date": (start + timedelta(days=i)).isoformat(),
                    "tide_m": 1.1,
                    "rain_mm": 2.0,
                    "wind_kt": 8.0,
                }
                for i in range(3)
            ]
            weather_path.write_text(json.dumps({"observations": obs}), encoding="utf-8")
            go_day = start.isoformat()
            rc = engine_main(["--ws", str(ws), "--weather-log", str(weather_path), "--lock-go-window", go_day])
            self.assertEqual(rc, 0)
            reloaded = load_state(ws / "project_state.json")
            self.assertIn(go_day, reloaded.locked_go_windows)
            self.assertEqual(reloaded.locked_go_windows[go_day].verdict, "GO")
            md = (ws / "MASTER_CHECKLIST.md").read_text(encoding="utf-8")
            self.assertIn("## Locked GO Pour Windows", md)
            with self.assertRaises(ValueError):
                engine_main(["--ws", str(ws), "--lock-go-window", go_day])

if __name__ == "__main__":
    unittest.main()
