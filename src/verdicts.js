// DECISION RECORD: Commands and evidence come from pasted, untrusted text, so they reach the page only as text nodes, with invisible and direction-changing characters spelled out.

const REFRESH_MS = 3000;
const KEY_NAME = "verdict-access-key";
const GROUPS = [
  ["do_not_run", "Do not run"],
  ["needs_yes", "Needs your yes"],
  ["safe", "Safe"],
  ["unchecked", "Unchecked"]
];
const HIDDEN_CHARACTERS = /([^\P{C}\n]|[^\P{Z} ])/u;
const ALL = "all runs";

const find = (name) => document.querySelector(`[data-${name}]`);
let runs = [];
let selected = null; // null follows the newest run; otherwise ALL or a run id
let filter = "";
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
  return element("span", "verdict-subject verdict-command", ...words);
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

function timeAgo(utcText) {
  const seconds = (Date.now() - new Date(`${utcText.replace(" ", "T")}Z`)) / 1000;
  if (!(seconds >= 0 && seconds < 86400)) return localTime(utcText);
  if (seconds < 60) return "Just now";
  const [amount, unit] = seconds < 3600 ? [seconds / 60, "minute"] : [seconds / 3600, "hour"];
  return new Intl.RelativeTimeFormat(undefined, { numeric: "always" }).format(-Math.floor(amount), unit);
}

/** A time that stays correct while the page is open; see updateTimes. */
function timeLabel(utcText) {
  const label = element("time", "verdict-run-time", timeAgo(utcText));
  label.dataset.time = utcText;
  label.title = localTime(utcText);
  return label;
}

function updateTimes() {
  for (const label of document.querySelectorAll("[data-time]")) {
    const text = timeAgo(label.dataset.time);
    if (label.textContent !== text) label.textContent = text;
  }
}

function countByGroup(verdicts) {
  return GROUPS.map(([id, title]) => ({ id, title, count: verdicts.filter((verdict) => verdict.group === id).length }));
}

/** Decorative: the same numbers are always given in words next to it. */
function mixBar(counts) {
  const parts = counts.filter((group) => group.count).map((group) => {
    const part = element("span", "verdict-bar-part");
    part.dataset.group = group.id;
    part.style.flexGrow = group.count;
    return part;
  });
  const bar = element("div", "verdict-bar", ...parts);
  bar.setAttribute("aria-hidden", "true");
  return bar;
}

function copyButton(text) {
  const button = element("button", "verdict-copy", "Copy fix");
  button.type = "button";
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(text);
      button.textContent = "Copied";
    } catch {
      button.textContent = "Could not copy";
    }
    setTimeout(() => { button.textContent = "Copy fix"; }, 2000);
  });
  return button;
}

function suggestedFix(fix) {
  const shown = element("div", "", untrusted("span", "verdict-code", fix));
  // Instructions are not for pasting, and neither is text with characters you cannot see.
  if (!fix.startsWith("Replace ") && !HIDDEN_CHARACTERS.test(fix)) shown.append(copyButton(fix));
  return shown;
}

function verdictCard(run, verdict, isOpen) {
  const facts = element("dl", "verdict-facts");
  const add = (label, value) => {
    if (value) facts.append(element("div", "", element("dt", "", label), element("dd", "", value)));
  };
  add("Suggested fix", verdict.fix && suggestedFix(verdict.fix));
  add("Evidence", verdict.evidence && untrusted("span", "verdict-code", verdict.evidence));
  add("Checked with", verdict.probe && untrusted("span", "verdict-code", `${verdict.probe}\nexit ${verdict.exit}`));
  if (selected === ALL) add("Run", untrusted("span", "", `${run.run}, ${localTime(run.created_at)}, in ${run.cwd}`));
  add("Verdict log", verdict.record ? `Record ${verdict.record}` : "Not in the log");

  const subject = verdict.is_command ? commandText(verdict.subject) : untrusted("span", "verdict-subject", `“${verdict.subject}”`);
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

function shownRuns() {
  if (selected === ALL) return runs;
  const run = selected === null ? runs[0] : runs.find((item) => item.run === selected);
  return run ? [run] : runs.slice(0, 1);
}

function outcome(shown, counts) {
  const total = counts.reduce((sum, group) => sum + group.count, 0);
  if (!shown.length) return "No runs yet";
  if (selected === ALL) return `${count(total, "verdict")} from ${count(shown.length, "run")}`;
  if (!isFinished(shown[0])) return "Nothing was verified in this run";
  if (!total) return "Nothing to check in this run";
  const [stop, ask, safe, unchecked] = counts.map((group) => group.count);
  if (safe === total) return total === 1 ? "This command is safe" : `All ${total} are safe`;
  const parts = [];
  if (stop) parts.push(`${stop} not to run`);
  if (ask) parts.push(`${ask} ${ask === 1 ? "needs" : "need"} your yes`);
  if (!parts.length) parts.push(`${unchecked} could not be checked`);
  return parts.join(", ");
}

function describeRun(run) {
  const parts = [`Run ${run.run}`, localTime(run.created_at), run.cwd];
  if (run.decision === "discard") parts.push("you discarded it");
  if (run.decision === "override_false_alarm") parts.push("you marked it a false alarm");
  return parts.join(" · ");
}

function runButton(id, name, detail, counts, isCurrent) {
  const summary = counts.filter((group) => group.count).map((group) => `${group.count} ${group.title}`).join(", ") || "no verdicts";
  const button = element("button", "verdict-run", untrusted("span", "verdict-run-name", name), detail, mixBar(counts));
  button.type = "button";
  button.dataset.run = id;
  button.title = summary;
  button.append(element("span", "visually-hidden", summary));
  if (isCurrent) button.setAttribute("aria-current", "true");
  button.addEventListener("click", () => {
    selected = id === runs[0]?.run ? null : id;
    withTransition(() => {
      render();
      find("runs").querySelector("[aria-current]")?.scrollIntoView({ block: "nearest", inline: "nearest" });
    });
  });
  return element("li", "", button);
}

function renderRail(shown) {
  const focused = document.activeElement?.dataset?.run;
  const buttons = runs.map((run, index) => {
    const folder = run.cwd.split("/").filter(Boolean).at(-1) ?? "/";
    const name = index === 0 ? `Latest: ${folder}` : folder;
    return runButton(run.run, name, timeLabel(run.created_at), countByGroup(run.verdicts), selected !== ALL && run === shown[0]);
  });
  if (runs.length > 1) {
    const detail = element("span", "verdict-run-time", count(runs.length, "run"));
    buttons.push(runButton(ALL, "All runs", detail, countByGroup(runs.flatMap((run) => run.verdicts)), selected === ALL));
  }
  find("runs").replaceChildren(...buttons);
  if (focused) [...find("runs").querySelectorAll("button")].find((button) => button.dataset.run === focused)?.focus();
}

function renderGroups(shown) {
  const focused = document.activeElement?.closest?.(".verdict-card")?.dataset.id;
  const open = new Set([...document.querySelectorAll(".verdict-card[open]")].map((card) => card.dataset.id));
  const wanted = filter.toLowerCase();
  const matches = (verdict) => `${verdict.subject}\n${verdict.reason}\n${verdict.evidence}`.toLowerCase().includes(wanted);

  const sections = GROUPS.flatMap(([id, title]) => {
    const cards = shown.flatMap((run) => run.verdicts
      .filter((verdict) => verdict.group === id && matches(verdict))
      .map((verdict) => verdictCard(run, verdict, open.has(`${run.run}/${verdict.claim}`))));
    if (!cards.length) return [];
    const heading = element("h2", "verdict-group-heading", element("span", "", title), element("span", "", String(cards.length)));
    const section = element("section", "", heading, element("ul", "verdict-group-list", ...cards.map((card) => element("li", "", card))));
    section.dataset.group = id;
    return [section];
  });
  if (sections.length) {
    find("groups").replaceChildren(...sections);
  } else if (!runs.length) {
    find("groups").replaceChildren(element("p", "verdict-empty", "Copy some advice, then run ", element("code", "", "wl-paste | verify")));
  } else {
    find("groups").replaceChildren(element("p", "verdict-empty", filter ? "Nothing matches the filter." : "This run found no commands or claims."));
  }
  if (focused) {
    [...document.querySelectorAll(".verdict-card")].find((card) => card.dataset.id === focused)?.firstChild.focus();
  }
}

function render() {
  const shown = shownRuns();
  const counts = countByGroup(shown.flatMap((run) => run.verdicts));
  const total = counts.reduce((sum, group) => sum + group.count, 0);

  find("heading").textContent = outcome(shown, counts);
  const line = selected === ALL || !shown[0] ? "" : describeRun(shown[0]);
  find("run-line").replaceChildren(untrusted("span", "", line));
  find("filter-label").hidden = total < 2 && !filter;
  find("mix").hidden = total === 0;
  find("mix").replaceChildren(mixBar(counts), element("ul", "verdict-legend", ...counts.map((group) => {
    const item = element("li", "", `${group.title} ${group.count}`);
    item.dataset.group = group.id;
    return item;
  })));

  const about = (run) => (selected === ALL ? `Run ${run.run}: ` : "");
  const warnings = shown.flatMap((run) => [
    ...(isFinished(run) ? [] : [`${about(run)}The checks did not finish, so nothing here counts as verified.`]),
    ...run.warnings.map((text) => `${about(run)}Unresolved warning about ${describeWarning(run, text)}`)
  ]);
  find("warnings").replaceChildren(...warnings.map((text) => untrusted("li", "", text)));
  find("warnings").hidden = warnings.length === 0;

  renderRail(shown);
  renderGroups(shown);
}

function withTransition(update) {
  if (document.startViewTransition && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    document.startViewTransition(update);
  } else {
    update();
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
  const link = find("log-link");
  link.dataset.state = log.state === "verified" && log.waiting ? "waiting" : log.state;
  link.textContent = {
    problems: `Log: ${count(log.problem_count, "problem")} found`,
    empty: "Log: nothing in it yet",
    verified: `Log verified, ${count(log.records, "record")}`
  }[log.state] + (log.waiting ? `, ${log.waiting} waiting` : "");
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
      runs = verdicts.runs;
      render();
    }
    renderLog(log);
    updateTimes();
    lastUpdate = new Date();
    find("freshness").textContent = `Updated ${lastUpdate.toLocaleTimeString()}`;
    notice("");
  } catch (error) {
    const reason = error instanceof TypeError ? "verify --serve is not running." : error.message;
    notice(lastUpdate ? `${reason} This page shows what was known at ${lastUpdate.toLocaleTimeString()}.` : reason);
    if (!lastUpdate) find("heading").textContent = "No verdicts to show";
    find("freshness").textContent = "Not updating";
  }
  setTimeout(refresh, REFRESH_MS);
}

find("filter").addEventListener("input", (event) => {
  filter = event.target.value.trim();
  renderGroups(shownRuns());
});
document.addEventListener("keydown", (event) => {
  const isTyping = event.target.matches?.("input");
  if (event.key === "/" && !isTyping && !event.ctrlKey && !event.metaKey && !event.altKey && !find("filter-label").hidden) {
    event.preventDefault();
    find("filter").focus();
  }
});
refresh();
