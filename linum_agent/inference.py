"""L05 model-independent inference adapter: OpenAI-compatible (Hyper-Tower, llama.cpp) and Ollama.

No proxy, no redirects, no fallback, no substitution: every streamed chunk and every response must
name the requested model. Context capacity is the per-slot n_ctx the server reports (the smaller of
/slots and /props when both exist); None when the server does not state it. Streaming is used for
OpenAI-style providers so deltas can be shown live and a request can be cancelled mid-generation.
"""

from __future__ import annotations

import json
import threading
import time
from dataclasses import dataclass
from typing import Any, Callable, Dict, List, Optional

from .localhttp import MAX_RESPONSE_BYTES, InferenceError, http_json, open_request

__all__ = ["InferenceError", "ServerFacts", "Completion", "probe_server", "count_prompt_tokens",
           "complete", "MAX_RESPONSE_BYTES"]

OPENAI_STYLE = {"hyper-tower", "llama-cpp", "openai-local", "explicit-local"}
LLAMA_PROPS = {"hyper-tower", "llama-cpp"}
Delta = Callable[[str], None]


@dataclass(frozen=True)
class ServerFacts:
    model_ids: List[str]
    context_capacity: Optional[int]
    total_slots: Optional[int]
    props_ctx: Optional[int] = None
    slot_ctx: Optional[int] = None
    n_ctx_train: Optional[int] = None


@dataclass
class Completion:
    provider: str
    endpoint: str
    requested_model: str
    model_id: str
    content: str
    prompt_tokens: Optional[int]
    completion_tokens: Optional[int]
    latency_ms: float
    throughput_tok_s: Optional[float]
    context_capacity: Optional[int]
    finish_reason: Optional[str] = None
    streamed: bool = False


def _int(v: Any) -> Optional[int]:
    return v if isinstance(v, int) and not isinstance(v, bool) and v >= 0 else None


def probe_server(provider: str, endpoint: str, timeout_s: float = 5.0) -> ServerFacts:
    base = endpoint.rstrip("/")
    if provider == "ollama":
        tags = http_json(f"{base}/api/tags", None, timeout_s)
        ids = [m.get("name") for m in (tags.get("models") or []) if isinstance(m, dict)] if isinstance(tags, dict) else []
        return ServerFacts([i for i in ids if isinstance(i, str)], None, None)
    if provider not in OPENAI_STYLE:
        raise InferenceError("UNSUPPORTED_PROVIDER", provider)
    models = http_json(f"{base}/v1/models", None, timeout_s)
    data = models.get("data") if isinstance(models, dict) else None
    entries = [m for m in data if isinstance(m, dict)] if isinstance(data, list) else []
    ids = [m["id"] for m in entries if isinstance(m.get("id"), str)]
    meta = entries[0].get("meta") if entries and isinstance(entries[0].get("meta"), dict) else {}
    props_ctx = slot_ctx = slots = None
    if provider in LLAMA_PROPS:
        props = http_json(f"{base}/props", None, timeout_s)
        if isinstance(props, dict):
            gen = props.get("default_generation_settings")
            props_ctx = _int(gen.get("n_ctx")) if isinstance(gen, dict) else None
            slots = _int(props.get("total_slots"))
        try:
            sl = http_json(f"{base}/slots", None, timeout_s)
        except InferenceError as exc:
            if exc.code != "HTTP_ERROR":  # /slots is disabled unless --slots; absence is not an error
                raise
            sl = None
        ctxs = [_int(s.get("n_ctx")) for s in sl if isinstance(s, dict)] if isinstance(sl, list) else []
        ctxs = [c for c in ctxs if c]
        slot_ctx = min(ctxs) if ctxs else None
    known = [c for c in (props_ctx, slot_ctx) if c]
    return ServerFacts(ids, min(known) if known else None, slots, props_ctx, slot_ctx, _int(meta.get("n_ctx_train")))


def count_prompt_tokens(provider: str, endpoint: str, messages: List[Dict[str, str]],
                        timeout_s: float = 15.0) -> Optional[int]:
    """Exact prompt token count via the server's own chat template and tokenizer (llama.cpp
    /apply-template + /tokenize). None for providers that do not expose them."""
    if provider not in LLAMA_PROPS:
        return None
    base = endpoint.rstrip("/")
    tmpl = http_json(f"{base}/apply-template", {"messages": messages}, timeout_s)
    prompt = tmpl.get("prompt") if isinstance(tmpl, dict) else None
    if not isinstance(prompt, str):
        raise InferenceError("MALFORMED_RESPONSE", "/apply-template returned no prompt")
    tok = http_json(f"{base}/tokenize", {"content": prompt}, timeout_s)
    tokens = tok.get("tokens") if isinstance(tok, dict) else None
    if not isinstance(tokens, list):
        raise InferenceError("MALFORMED_RESPONSE", "/tokenize returned no tokens")
    return len(tokens)


def _check_model(returned: Any, model: str) -> None:
    if returned != model:
        raise InferenceError("MODEL_SUBSTITUTED", f"requested={model} returned={returned!r}")


def _stream_openai(base: str, payload: Dict[str, Any], model: str, deadline: float,
                   cancel: Optional[threading.Event], on_delta: Optional[Delta]) -> Dict[str, Any]:
    out: Dict[str, Any] = {"parts": [], "usage": {}, "timings": {}, "finish": None, "done": False}
    with open_request(f"{base}/v1/chat/completions", payload, deadline, cancel) as r:
        for line in r.lines():
            line = line.strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if data == "[DONE]":
                out["done"] = True
                break
            try:
                obj = json.loads(data)
            except json.JSONDecodeError as exc:
                raise InferenceError("MALFORMED_RESPONSE", "stream chunk is not JSON") from exc
            if not isinstance(obj, dict) or "error" in obj:
                raise InferenceError("HTTP_ERROR", f"stream error: {str(obj)[:300]}")
            _check_model(obj.get("model"), model)
            for ch in obj.get("choices") or []:
                delta = ch.get("delta") if isinstance(ch, dict) else None
                text = delta.get("content") if isinstance(delta, dict) else None
                if isinstance(text, str) and text:
                    out["parts"].append(text)
                    if on_delta:
                        on_delta(text)
                if isinstance(ch, dict) and ch.get("finish_reason"):
                    out["finish"] = ch["finish_reason"]
            if isinstance(obj.get("usage"), dict):
                out["usage"] = obj["usage"]
            if isinstance(obj.get("timings"), dict):
                out["timings"] = obj["timings"]
    if not out["done"]:
        raise InferenceError("MALFORMED_RESPONSE", "stream ended without [DONE]")
    return out


def complete(provider: str, endpoint: str, model: str, messages: List[Dict[str, str]], max_tokens: int,
             timeout_s: float, context_capacity: Optional[int] = None,
             cancel: Optional[threading.Event] = None, on_delta: Optional[Delta] = None) -> Completion:
    """One inference request with a total deadline of timeout_s (not per socket operation)."""
    base = endpoint.rstrip("/")
    t0 = time.monotonic()
    deadline = t0 + timeout_s
    finish: Optional[str] = None
    if provider == "ollama":
        with open_request(f"{base}/api/chat", {"model": model, "messages": messages, "stream": False,
                                               "options": {"num_predict": max_tokens, "temperature": 0}},
                          deadline, cancel) as r:
            body = r.read_json()
        if not isinstance(body, dict):
            raise InferenceError("MALFORMED_RESPONSE", "ollama body is not an object")
        _check_model(body.get("model"), model)
        msg = body.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        p_tok, c_tok, dur = _int(body.get("prompt_eval_count")), _int(body.get("eval_count")), _int(body.get("eval_duration"))
        tps = (c_tok / (dur / 1e9)) if (c_tok and dur) else None
        finish, streamed = body.get("done_reason"), False
    elif provider in OPENAI_STYLE:
        s = _stream_openai(base, {"model": model, "messages": messages, "max_tokens": max_tokens,
                                  "temperature": 0, "stream": True, "stream_options": {"include_usage": True}},
                           model, deadline, cancel, on_delta)
        content = "".join(s["parts"])
        p_tok, c_tok = _int(s["usage"].get("prompt_tokens")), _int(s["usage"].get("completion_tokens"))
        pps = s["timings"].get("predicted_per_second")
        tps = float(pps) if isinstance(pps, (int, float)) and not isinstance(pps, bool) else None
        finish, streamed = s["finish"], True
    else:
        raise InferenceError("UNSUPPORTED_PROVIDER", provider)
    latency_ms = round((time.monotonic() - t0) * 1000.0, 1)
    if not isinstance(content, str) or not content.strip():
        raise InferenceError("MALFORMED_RESPONSE", "empty or missing message content")
    return Completion(provider, endpoint, model, model, content, p_tok, c_tok, latency_ms,
                      round(tps, 2) if tps is not None else None, context_capacity, finish, streamed)
