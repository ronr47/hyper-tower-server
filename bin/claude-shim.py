#!/usr/bin/env python3
import json, os, uuid, urllib.request, traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

UPSTREAM = os.environ["UPSTREAM"]
UP_KEY   = os.environ.get("UP_KEY", "")
MODEL    = os.environ.get("UP_MODEL", "local")
PORT     = int(os.environ.get("PORT", "8787"))
ADVERTISE = [x.strip() for x in os.environ.get("ADVERTISE_MODELS", "").split(",") if x.strip()] or [MODEL]
REQLOG  = os.environ.get("REQLOG", "/tmp/shim_req.log")
BODYLOG = os.environ.get("BODYLOG", "/tmp/shim_body.log")

def log(o):
    try:
        with open(REQLOG, "a") as f: f.write(json.dumps(o) + "\n")
    except OSError: pass

def to_oai(req):
    msgs, s = [], req.get("system")
    if s:
        msgs.append({"role": "system", "content": s if isinstance(s, str)
                     else "".join(b.get("text", "") for b in s)})
    for m in req.get("messages", []):
        c = m["content"]
        if isinstance(c, str):
            msgs.append({"role": m["role"], "content": c}); continue
        text, calls = [], []
        for b in c:
            t = b.get("type")
            if t == "text": text.append(b.get("text", ""))
            elif t == "tool_use":
                calls.append({"id": b["id"], "type": "function",
                              "function": {"name": b["name"],
                                           "arguments": json.dumps(b.get("input", {}))}})
            elif t == "tool_result":
                cc = b.get("content")
                msgs.append({"role": "tool", "tool_call_id": b["tool_use_id"],
                             "content": cc if isinstance(cc, str) else json.dumps(cc)})
        if text or calls:
            m2 = {"role": m["role"], "content": "".join(text) or None}
            if calls: m2["tool_calls"] = calls
            msgs.append(m2)
    body = {"model": MODEL, "messages": msgs, "max_tokens": req.get("max_tokens", 4096)}
    if req.get("tools"):
        body["tools"] = [{"type": "function", "function": {"name": t["name"],
            "description": t.get("description", ""),
            "parameters": t.get("input_schema", {})}} for t in req["tools"]]
    if req.get("temperature") is not None: body["temperature"] = req["temperature"]
    return body

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass

    def _json(self, o, code=200):
        b = json.dumps(o).encode()
        self.send_response(code); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)

    def do_GET(self):
        p = self.path.split("?")[0].rstrip("/")
        log({"GET": p})
        if "/models" in p:
            if p.endswith("/models"):
                return self._json({"data": [{"type": "model", "id": i, "display_name": i,
                    "created_at": "2025-01-01T00:00:00Z"} for i in ADVERTISE],
                    "has_more": False, "first_id": ADVERTISE[0], "last_id": ADVERTISE[-1]})
            mid = p.rsplit("/", 1)[-1]
            return self._json({"type": "model", "id": mid, "display_name": mid,
                               "created_at": "2025-01-01T00:00:00Z"})
        return self._json({"type": "error",
                           "error": {"type": "not_found_error", "message": p}}, 404)

    def do_POST(self):
        try: self._post()
        except Exception as e:
            log({"error": type(e).__name__, "msg": str(e)}); traceback.print_exc()
            try: self._json({"type": "error", "error": {"type": "api_error",
                 "message": f"{type(e).__name__}: {e}"}}, 502)
            except Exception: pass

    def _post(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        rmodel = req.get("model") or MODEL
        log({"path": self.path, "stream": req.get("stream"), "keys": sorted(req),
             "n_tools": len(req.get("tools") or []),
             "tools": [t.get("name") for t in req.get("tools") or []],
             "sys_len": len(json.dumps(req.get("system") or "")),
             "model": rmodel, "max_tokens": req.get("max_tokens"),
             "msgs": len(req.get("messages") or [])})
        try:
            with open(BODYLOG, "a") as f: f.write(json.dumps(req) + "\n")
        except OSError: pass
        if self.path.split("?")[0].endswith("/count_tokens"):
            n = sum(len(json.dumps(m.get("content", ""))) for m in req.get("messages", [])) // 4
            return self._json({"input_tokens": n})
        body = to_oai(req)
        if req.get("stream"):
            body["stream"] = True
            body["stream_options"] = {"include_usage": True}
        r = urllib.request.Request(UPSTREAM, data=json.dumps(body).encode(),
            headers={"Content-Type": "application/json",
                     **({"Authorization": f"Bearer {UP_KEY}"} if UP_KEY else {})})
        resp = urllib.request.urlopen(r, timeout=900)
        if not req.get("stream"):
            d = json.loads(resp.read()); ch = (d.get("choices") or [{}])[0]
            msg = ch.get("message", {}) or {}; blocks = []
            if req.get("thinking"): blocks.append({"type": "thinking", "thinking": " ", "signature": ""})
            if msg.get("content"): blocks.append({"type": "text", "text": msg["content"]})
            for tc in msg.get("tool_calls") or []:
                blocks.append({"type": "tool_use", "id": tc.get("id") or "tu_" + uuid.uuid4().hex,
                               "name": tc["function"]["name"],
                               "input": json.loads(tc["function"].get("arguments") or "{}")})
            u = d.get("usage") or {}
            return self._json({"id": "msg_" + uuid.uuid4().hex, "type": "message",
                "role": "assistant", "model": rmodel,
                "content": blocks or [{"type": "text", "text": ""}],
                "stop_reason": "tool_use" if msg.get("tool_calls") else "end_turn",
                "usage": {"input_tokens": u.get("prompt_tokens", 0),
                          "output_tokens": u.get("completion_tokens", 0)}})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "close"); self.end_headers()
        mid = "msg_" + uuid.uuid4().hex
        def ev(t, d):
            self.wfile.write(f"event: {t}\ndata: {json.dumps(d)}\n\n".encode()); self.wfile.flush()
        ev("message_start", {"type": "message_start", "message": {"id": mid, "type": "message",
            "role": "assistant", "content": [], "model": rmodel, "stop_reason": None,
            "usage": {"input_tokens": 0, "output_tokens": 0}}})
        idx = 0
        if req.get("thinking"):
            ev("content_block_start", {"type": "content_block_start", "index": idx,
                "content_block": {"type": "thinking", "thinking": ""}})
            ev("content_block_delta", {"type": "content_block_delta", "index": idx,
                "delta": {"type": "thinking_delta", "thinking": " "}})
            ev("content_block_stop", {"type": "content_block_stop", "index": idx}); idx += 1
        started, tool, usage = False, {}, {}
        for raw in resp:
            if not raw.startswith(b"data: "): continue
            p = raw[6:].strip()
            if p == b"[DONE]": break
            try:
                chunk = json.loads(p)
                ch = chunk["choices"][0].get("delta") or {}
                if chunk.get("usage"): usage = chunk["usage"]
            except Exception: continue
            if ch.get("content"):
                if not started:
                    ev("content_block_start", {"type": "content_block_start", "index": idx,
                        "content_block": {"type": "text", "text": ""}}); started = True
                ev("content_block_delta", {"type": "content_block_delta", "index": idx,
                    "delta": {"type": "text_delta", "text": ch["content"]}})
            for tc in ch.get("tool_calls") or []:
                if started:
                    ev("content_block_stop", {"type": "content_block_stop", "index": idx})
                    idx += 1; started = False
                i = tc.get("index", 0)
                if i not in tool:
                    tool[i] = tc["function"].get("name", "")
                    ev("content_block_start", {"type": "content_block_start", "index": idx,
                        "content_block": {"type": "tool_use",
                        "id": tc.get("id") or "tu_" + uuid.uuid4().hex,
                        "name": tool[i], "input": {}}})
                if tc["function"].get("arguments"):
                    ev("content_block_delta", {"type": "content_block_delta", "index": idx,
                        "delta": {"type": "input_json_delta",
                                  "partial_json": tc["function"]["arguments"]}})
        if started or tool:
            ev("content_block_stop", {"type": "content_block_stop", "index": idx})
        ev("message_delta", {"type": "message_delta",
            "delta": {"stop_reason": "tool_use" if tool else "end_turn"},
            "usage": {"input_tokens": usage.get("prompt_tokens", 0),
                      "output_tokens": usage.get("completion_tokens", 0)}})
        ev("message_stop", {"type": "message_stop"})

ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
