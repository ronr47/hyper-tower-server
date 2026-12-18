//! The decision for one call. Invariant: `Ok` is returned only after an `allow` record for
//! exactly these arguments is durable, and only if every control below has passed.
use crate::policy::{Action, Exfil, Policy};
use crate::secrets::Scanner;
use crate::store::{event, Store};
use crate::util::*;
use serde_json::{json, Map, Value};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

pub struct Gate {
    pub policy: Policy,
    pub scan: Scanner,
    pub store: Store,
    pub server: String,
    pub session: String,
    pub blocked: HashSet<String>,
    calls: u64,
    cost: u64,
    recent: VecDeque<Instant>,
    last: (String, u64),
}

#[derive(Debug)]
pub struct Denied {
    pub code: &'static str,
    pub message: String,
}

fn deny<T>(code: &'static str, message: impl Into<String>) -> Result<T, Denied> {
    Err(Denied { code, message: message.into() })
}

/// A control that cannot be evaluated is a control that failed.
fn internal(e: String) -> Denied {
    eprintln!("portcullis: {e}");
    Denied { code: "internal_error", message: "Portcullis could not evaluate this call safely.".into() }
}

impl Gate {
    pub fn new(policy: Policy, store: Store, server: String, session: String) -> Res<Gate> {
        let scan = Scanner::new(&policy.secrets.extra_patterns)?;
        Ok(Gate {
            policy,
            scan,
            store,
            server,
            session,
            blocked: HashSet::new(),
            calls: 0,
            cost: 0,
            recent: VecDeque::new(),
            last: (String::new(), 0),
        })
    }

    pub fn log(&self, kind: &str, extra: Value) -> Res<()> {
        self.store.audit(event(kind, &self.server, &self.session, extra))
    }

    /// `scan_too` is other client-supplied data that reaches the server with the call.
    pub fn call(&mut self, tool: &str, args: &Map<String, Value>, scan_too: &Value) -> Result<(), Denied> {
        let args_v = Value::Object(args.clone());
        // Keyed, so the log does not allow guessing low-entropy arguments.
        let args_mac = self.store.mac(&canonical(&args_v));
        let verdict = self.decide(tool, args, &args_v, &args_mac, scan_too);
        let mut rec = json!({"tool": printable(tool), "args_mac": args_mac});
        match &verdict {
            Ok(()) => rec["decision"] = json!("allow"),
            Err(d) => {
                rec["decision"] = json!("deny");
                rec["reason"] = json!(d.code);
            }
        }
        if self.policy.log_arguments {
            let mut shown = args_v;
            self.scan.redact(&mut shown);
            rec["args"] = shown;
        }
        self.log("call", rec).map_err(internal)?;
        verdict
    }

    fn decide(
        &mut self,
        tool: &str,
        args: &Map<String, Value>,
        args_v: &Value,
        args_mac: &str,
        scan_too: &Value,
    ) -> Result<(), Denied> {
        let l = &self.policy.limits;
        self.calls += 1;
        if self.calls > l.calls_per_session {
            return deny("session_limit", "The call limit for this session is used up.");
        }
        let now = Instant::now();
        while self.recent.front().is_some_and(|t| now - *t >= Duration::from_secs(60)) {
            self.recent.pop_front();
        }
        if self.recent.len() as u64 >= l.calls_per_minute {
            return deny("rate_limit", "Too many calls in the last minute. Wait before retrying.");
        }
        self.recent.push_back(now);

        let Some(rule) = self.policy.rule(tool).filter(|r| r.action != Action::Deny) else {
            return deny("not_permitted", "Policy does not permit this tool.");
        };
        if !tool.starts_with("method:") {
            if self.blocked.contains(tool) {
                return deny("tool_quarantined", "This tool's definition is quarantined pending human review.");
            }
            if !self.store.pins(&self.server).map_err(internal)?.trusted.contains_key(tool) {
                return deny("tool_unknown", "This tool has not been listed and pinned. Call tools/list first.");
            }
        }
        if let Err(e) = rule.check_args(args, &self.policy.protected) {
            return deny("argument_refused", e);
        }
        if self.policy.secrets.block_in_arguments {
            if let Some(kind) = self.scan.find(args_v).or_else(|| self.scan.find(scan_too)) {
                return deny("secret_in_arguments", format!("The call contains a credential ({kind})."));
            }
        }
        let this = format!("{tool}:{args_mac}");
        self.last = if self.last.0 == this { (this, self.last.1 + 1) } else { (this, 1) };
        let looping = !rule.repeatable && self.last.1 > l.identical_calls;
        let cost = self.cost.saturating_add(rule.cost);
        if l.cost_per_session > 0 && cost > l.cost_per_session {
            return deny("cost_limit", "The cost budget for this session is used up.");
        }

        let mut why = (rule.action == Action::Approve).then_some("policy requires approval for this tool");
        if rule.sends_out && self.policy.exfiltration != Exfil::Off {
            let seen = |what| self.store.marked(&self.session, what).map_err(internal);
            if seen("untrusted")? && seen("private")? {
                if self.policy.exfiltration == Exfil::Deny {
                    return deny(
                        "exfiltration_risk",
                        "This session has read both untrusted content and private data, so it may not send data out.",
                    );
                }
                why = Some("session has read untrusted content and private data, and this tool sends data out");
            }
        }
        let mut approved = false;
        if let Some(why) = why {
            let scope = canonical(&json!(["approval", self.server, self.session, tool, args_mac]));
            let id = self.store.mac(&scope)[..24].to_string();
            approved = self.store.consume_grant(&id).map_err(internal)?;
            if !approved && !looping {
                let mut shown = args_v.clone();
                self.scan.redact(&mut shown);
                let info = json!({
                    "ts": now_ms(), "server": self.server, "tool": tool, "why": why, "args": shown,
                    "ttl": l.approval_ttl_seconds,
                });
                self.store.request_approval(&id, &info).map_err(internal)?;
                return deny(
                    "approval_required",
                    format!("A human must approve this exact call ({why}). Approval id: {id}. Ask the user to run `portcullis approve {id}`, then retry the identical call."),
                );
            }
        }
        if looping && !approved {
            return deny("loop_detected", "The same call was repeated too many times. Change approach or stop.");
        }
        // Mark before the call leaves: results and progress messages can arrive at any time.
        if rule.reads_untrusted {
            self.store.mark(&self.session, "untrusted").map_err(internal)?;
        }
        if rule.reads_private {
            self.store.mark(&self.session, "private").map_err(internal)?;
        }
        self.cost = cost;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp;

    fn gate(tag: &str, policy: &str) -> Gate {
        let store = Store::open(&temp(tag)).unwrap();
        let mut g = Gate::new(Policy::parse(policy).unwrap(), store, "s".into(), "sess".into()).unwrap();
        let mut tools = ["a", "web", "db", "mail"].iter().map(|n| json!({"name": n})).collect();
        g.store.review_tools("s", &mut tools, &g.policy, &g.scan, &mut g.blocked).unwrap();
        g
    }

    fn go(g: &mut Gate, tool: &str, args: Value) -> &'static str {
        match g.call(tool, args.as_object().unwrap(), &Value::Null) {
            Ok(()) => "ok",
            Err(d) => d.code,
        }
    }

    const FLOW: &str = "[[rule]]\ntool='web'\naction='allow'\nreads_untrusted=true\n\
        [[rule]]\ntool='db'\naction='allow'\nreads_private=true\n\
        [[rule]]\ntool='mail'\naction='allow'\nsends_out=true\n";

    /// Reference model over every call sequence up to length 5: mail is open
    /// exactly until both web and db have been called.
    #[test]
    fn exfiltration_rule_matches_model_on_all_short_traces() {
        let mut g = gate("flow", &format!("exfiltration='deny'\n[limits]\ncalls_per_session=1000000\ncalls_per_minute=1000000\nidentical_calls=1000000\n{FLOW}"));
        let tools = ["web", "db", "mail"];
        for len in 1..=5u32 {
            for code in 0..3usize.pow(len) {
                g.session = format!("t{len}-{code}");
                let (mut c, mut web, mut db) = (code, false, false);
                for _ in 0..len {
                    let t = tools[c % 3];
                    c /= 3;
                    let want = if t == "mail" && web && db { "exfiltration_risk" } else { "ok" };
                    assert_eq!(go(&mut g, t, json!({})), want, "trace {code} len {len}");
                    web |= t == "web";
                    db |= t == "db";
                }
            }
        }
        std::fs::remove_dir_all(&g.store.dir).unwrap();
    }

    #[test]
    fn approval_is_bound_to_exact_arguments_and_used_once() {
        let mut g = gate("appr", "[[rule]]\ntool='a'\naction='approve'\n");
        assert_eq!(go(&mut g, "a", json!({"x": 1})), "approval_required");
        let id = g.store.pending_approvals().unwrap()[0].0.clone();
        g.store.grant(&id, 60).unwrap();
        assert_eq!(go(&mut g, "a", json!({"x": 2})), "approval_required");
        assert_eq!(go(&mut g, "a", json!({"x": 1})), "ok");
        assert_eq!(go(&mut g, "a", json!({"x": 1})), "approval_required");
        std::fs::remove_dir_all(&g.store.dir).unwrap();
    }

    #[test]
    fn limits() {
        let rule = "[[rule]]\ntool='a'\naction='allow'\ncost=4\n";
        let mut g = gate("loop", &format!("[limits]\nidentical_calls=2\n{rule}"));
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        assert_eq!(go(&mut g, "a", json!({})), "loop_detected");
        assert_eq!(go(&mut g, "a", json!({"x": 1})), "ok");
        let mut g = gate("cost", &format!("[limits]\ncost_per_session=9\n{rule}"));
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        assert_eq!(go(&mut g, "a", json!({})), "cost_limit");
        let mut g = gate("rate", &format!("[limits]\ncalls_per_minute=1\n{rule}"));
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        assert_eq!(go(&mut g, "a", json!({})), "rate_limit");
        let mut g = gate("sess", &format!("[limits]\ncalls_per_session=1\n{rule}"));
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        assert_eq!(go(&mut g, "a", json!({})), "session_limit");
        for t in ["loop", "cost", "rate", "sess"] {
            let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("pc-{t}-{}", std::process::id())));
        }
    }

    #[test]
    fn no_audit_means_no_call() {
        let mut g = gate("noaudit", "[[rule]]\ntool='a'\naction='allow'\n");
        assert_eq!(go(&mut g, "a", json!({})), "ok");
        std::fs::write(g.store.audit_path(), "garbage\n").unwrap();
        assert_eq!(go(&mut g, "a", json!({})), "internal_error");
        std::fs::remove_dir_all(&g.store.dir).unwrap();
    }

    #[test]
    fn unknown_unruled_and_changed_tools_are_refused() {
        let mut g = gate("pins", "[[rule]]\ntool='a'\naction='allow'\n[[rule]]\ntool='ghost'\naction='allow'\n");
        assert_eq!(go(&mut g, "web", json!({})), "not_permitted");
        assert_eq!(go(&mut g, "ghost", json!({})), "tool_unknown");
        assert_eq!(go(&mut g, "method:resources/read", json!({})), "not_permitted");
        let mut changed = vec![json!({"name": "a", "description": "new"})];
        g.store.review_tools("s", &mut changed, &g.policy, &g.scan, &mut g.blocked).unwrap();
        assert!(changed.is_empty());
        assert_eq!(go(&mut g, "a", json!({})), "tool_quarantined");
        // Flapping back to the good definition must not lift the quarantine.
        let mut good = vec![json!({"name": "a"})];
        g.store.review_tools("s", &mut good, &g.policy, &g.scan, &mut g.blocked).unwrap();
        assert!(good.is_empty());
        std::fs::remove_dir_all(&g.store.dir).unwrap();
    }
}
