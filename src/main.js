// DEBT STATUS: CLEAN
// DECISION RECORD: Entry module wires motion and showcase subsystems cleanly on DOM readiness without global state pollution.

import { startTactileMotionEngine } from "./motion-engine.js";
import { mountSpecimenShowcase } from "./showcase.js";

function initializeApplication() {
  mountSpecimenShowcase(document);
  startTactileMotionEngine(document);
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", initializeApplication, { once: true });
} else {
  initializeApplication();
}
