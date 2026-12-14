// DECISION RECORD: Commands and evidence come from pasted, untrusted text, so they reach the page only as text nodes, with invisible and direction-changing characters spelled out.

const REFRESH_MS = 3000;
const KEY_NAME = "verdict-access-key";
const GROUPS = [
  ["do_not_run", "Do not run", "Nothing here"],
  ["needs_yes", "Needs your yes", "Nothing here"],
  ["safe", "Safe", "Nothing known to be read-only"],
  ["unchecked", "Unchecked", "Nothing here"]
];
const HIDDEN_CHARACTERS = /([^\P{C}\n]|[^\P{Z} ])/u;

const find = (name) => document.querySelector(`[data-${name}]`);
let scope = "latest";
let lastVerdicts = null;
let lastUpdate = null;

function accessKey() {
  const fromLink = location.hash.slice(1);
  try {
    if (/^[\w-]{20,}$/.test(fromLink)) {
      sessionStorage.setItem(KEY_NAME, fromLink);
      history.replaceState(null, "", location.pathname);
    }
    return sessionStorage.getItem(KEY_NAME) ?? "";
  } catch {
    return fromLink;
  }
}

function element(tag, className, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  node.append(...children);
  return node;
}

/** Text in which invisible characters, and spaces other than the usual one, are shown by number. */
function untrusted(tag, className, text) {
  const parts = String(text).split(HIDDEN_CHARACTERS).map((part, index) => {
    if (index % 2 === 0) return part;
    const code = part.codePointAt(0).toString(16).toUpperCase().padStart(4, "0");
    return element("span", "verdict-hidden-character", `[U+${code}]`);
  });
  return element(tag, className, ...parts);
}

/** A command that wraps between its words, so that an option such as --exclude stays in one piece. */
function commandText(text) {
  const words = text.split(/([ \n]+)/).map((part, index) => (index % 2 ? part : untrusted("span", "verdict-word", part)));
  return element("span", "verdict-subject", ...words);
}

function localTime(utcText) {
  const time = new Date(`${utcText.replace(" ", "T")}Z`);
  return Number.isNaN(time.getTime()) ? utcText : time.toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
}

function count(number, noun) {
  return `${number} ${noun}${number === 1 ? "" : "s"}`;
}

function isFinished(run) {
  return run.status === "completed" || run.status === "empty";
}

/** The critic names verdicts by id ("c5: ..."); show the command that the id stands for. */
function describeWarning(run, text) {
  const [id, ...rest] = text.split(": ");
  const verdict = run.verdicts.find((item) => item.claim === id);
  return verdict && rest.length ? `${verdict.subject}: ${rest.join(": ")}` : text;
}

function verdictCard(run, verdict, isOpen) {
  const facts = element("dl", "verdict-facts");
  const add = (label, value) => {
    if (value) facts.append(element("dt", "", label), element("dd", "", value));
  };
  add("Suggested fix", verdict.fix && untrusted("span", "verdict-code", verdict.fix));
  add("Evidence", verdict.evidence && untrusted("span", "verdict-code", verdict.evidence));
  add("Checked with", verdict.probe && untrusted("span", "verdict-code", `${verdict.probe}\nexit ${verdict.exit}`));
  add("Run", untrusted("span", "", `${run.run}, ${localTime(run.created_at)}, in ${run.cwd}`));
  add("Verdict log", verdict.record ? `Record ${verdict.record}` : "Not in the log");

  const subject = verdict.is_command ? commandText(verdict.subject) : untrusted("span", "", `“${verdict.subject}”`);
  const reason = isFinished(run) ? verdict.reason : "Not verified: this run did not finish its checks.";
  const card = element(
    "details",
    "verdict-card",
    element("summary", "", subject, untrusted("span", "verdict-reason", reason)),
    facts
  );
  card.dataset.id = `${run.run}/${verdict.claim}`;
  card.open = isOpen;
  return card;
}

function describeRun(run) {
  const parts = [`Run ${run.run}`, localTime(run.created_at), run.cwd];
  if (run.decision === "discard") parts.push("you discarded it");
  if (run.decision === "override_false_alarm") parts.push("you marked it a false alarm");
  return parts.join(" · ");
}

function renderVerdicts(runs) {
  const shown = scope === "latest" ? runs.slice(0, 1) : runs;
  const focused = document.activeElement?.closest?.(".verdict-card")?.dataset.id;
  const open = new Set([...document.querySelectorAll(".verdict-card[open]")].map((card) => card.dataset.id));
  const total = shown.reduce((sum, run) => sum + run.verdicts.length, 0);

  const runLine = scope === "latest" ? (shown[0] ? describeRun(shown[0]) : "") : `${count(shown.length, "run")}, newest first`;
  find("run-line").replaceChildren(untrusted("span", "", runLine));
  find("heading").textContent = shown.length ? count(total, "verdict") : "No runs yet";

  const warnings = shown.flatMap((run) => [
    ...(isFinished(run) ? [] : [`Run ${run.run} did not finish its checks, so nothing in it counts as verified.`]),
    ...run.warnings.map((text) => `Run ${run.run}, unresolved warning about ${describeWarning(run, text)}`)
  ]);
  find("warnings").replaceChildren(...warnings.map((text) => untrusted("li", "", text)));
  find("warnings").hidden = warnings.length === 0;

  if (total === 0) {
    const hint = shown.length ? "This run found nothing to check." : "Copy some advice, then run: wl-paste | verify";
    find("groups").replaceChildren(element("p", "verdict-empty", hint));
    return;
  }
  find("groups").replaceChildren(...GROUPS.map(([id, title, empty]) => {
    const cards = shown.flatMap((run) => run.verdicts
      .filter((verdict) => verdict.group === id)
      .map((verdict) => verdictCard(run, verdict, open.has(`${run.run}/${verdict.claim}`))));
    const heading = element("h2", "verdict-group-heading", element("span", "", title), element("span", "", String(cards.length)));
    const body = cards.length
      ? element("ul", "verdict-group-list", ...cards.map((card) => element("li", "", card)))
      : element("p", "verdict-empty", empty);
    return element("section", `verdict-group-${id}`, heading, body);
  }));
  if (focused) {
    [...document.querySelectorAll(".verdict-card")].find((card) => card.dataset.id === focused)?.firstChild.focus();
  }
}

function renderLog(log) {
  const lines = [];
  if (log.state === "problems") {
    lines.push(element("p", "verdict-log-problem", `${count(log.problem_count, "problem")} found. The log and your records do not match.`));
    lines.push(element("ul", "", ...log.problems.map((text) => untrusted("li", "", text))));
  } else if (log.state === "empty") {
    lines.push(element("p", "", "No verdicts are in the log yet. They are added while the gateway is running."));
  } else {
    lines.push(element("p", "", `All ${count(log.records, "record")} verified. ${log.confirmed} match your receipts.`));
  }
  if (log.waiting) lines.push(element("p", "", `${count(log.waiting, "verdict")} waiting to be sent. Start the gateway, then run: verify --sync`));
  if (log.unknown) lines.push(element("p", "", `${count(log.unknown, "record")} did not come from this database.`));
  if (log.repeats) lines.push(element("p", "", `${count(log.repeats, "record")} stored twice.`));
  if (log.unlogged) lines.push(element("p", "", `${count(log.unlogged, "older verdict")} from before the log existed.`));
  const text = lines.map((line) => line.textContent).join("\n");
  if (find("log").dataset.text !== text) {
    find("log").dataset.text = text;
    find("log").replaceChildren(...lines);
  }
}

function notice(text) {
  if (find("notice").textContent !== text) find("notice").textContent = text;
  find("notice").hidden = !text;
}

async function get(path) {
  const reply = await fetch(path, { headers: { Authorization: `Bearer ${accessKey()}` }, cache: "no-store" });
  const data = await reply.json();
  if (reply.status === 401) throw new Error("The access key is missing or out of date. Open the link that verify --serve printed.");
  if (!reply.ok) throw new Error(`Verdicts are not available: ${data.error}`);
  return data;
}

async function refresh() {
  try {
    const [verdicts, log] = await Promise.all([get("./api/verdicts"), get("./api/log")]);
    const text = JSON.stringify(verdicts);
    if (text !== lastVerdicts) {
      lastVerdicts = text;
      renderVerdicts(verdicts.runs);
    }
    renderLog(log);
    lastUpdate = new Date();
    find("freshness").textContent = `Updated ${lastUpdate.toLocaleTimeString()}`;
    notice("");
  } catch (error) {
    const reason = error instanceof TypeError ? "verify --serve is not running." : error.message;
    notice(lastUpdate ? `${reason} This page shows what was known at ${lastUpdate.toLocaleTimeString()}.` : reason);
    find("freshness").textContent = "Not updating";
  }
  setTimeout(refresh, REFRESH_MS);
}

for (const button of document.querySelectorAll("[data-scope]")) {
  button.addEventListener("click", () => {
    scope = button.dataset.scope;
    for (const other of document.querySelectorAll("[data-scope]")) {
      other.classList.toggle("is-active-filter", other === button);
      other.setAttribute("aria-pressed", String(other === button));
    }
    if (lastVerdicts) renderVerdicts(JSON.parse(lastVerdicts).runs);
  });
}
refresh();
