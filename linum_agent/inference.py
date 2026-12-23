"""Provider-independent local inference: OpenAI-compatible (Hyper-Tower, llama.cpp) and Ollama.

No proxy, no fallback, no substitution: a response naming a different model is rejected.
Context capacity and slot count are reported only when the server states them (else None).
"""

from __future__ import annotations

import json
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from typing import Any, Dict, List, Optional

OPENAI_STYLE = {"hyper-tower", "llama-cpp", "openai-local", "explicit-local"}
LLAMA_PROPS = {"hyper-tower", "llama-cpp"}
MAX_RESPONSE_BYTES = 4 * 1024 * 1024


class InferenceError(RuntimeError):
    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


@dataclass(frozen=True)
class ServerFacts:
    model_ids: List[str]
    context_capacity: Optional[int]
    total_slots: Optional[int]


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


_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def _http_json(url: str, payload: Optional[Dict[str, Any]], timeout_s: float) -> Any:
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    req = urllib.request.Request(url, data=data, method="POST" if data else "GET",
                                 headers={"Content-Type": "application/json", "Accept": "application/json"})
    try:
        with _OPENER.open(req, timeout=timeout_s) as resp:
            raw = resp.read(MAX_RESPONSE_BYTES + 1)
    except urllib.error.HTTPError as exc:
        raise InferenceError("HTTP_ERROR", f"{url} -> HTTP {exc.code}") from exc
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        raise InferenceError("INFERENCE_UNAVAILABLE", f"{url}: {exc.__class__.__name__}: {exc}") from exc
    if len(raw) > MAX_RESPONSE_BYTES:
        raise InferenceError("RESPONSE_TOO_LARGE", url)
    try:
        return json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise InferenceError("MALFORMED_RESPONSE", f"{url}: not JSON") from exc


def _int_or_none(v: Any) -> Optional[int]:
    return v if isinstance(v, int) and not isinstance(v, bool) and v >= 0 else None


def probe_server(provider: str, endpoint: str, timeout_s: float = 5.0) -> ServerFacts:
    base = endpoint.rstrip("/")
    if provider == "ollama":
        tags = _http_json(f"{base}/api/tags", None, timeout_s)
        ids = [m.get("name") for m in (tags.get("models") or []) if isinstance(m, dict)] if isinstance(tags, dict) else []
        return ServerFacts([i for i in ids if isinstance(i, str)], None, None)
    if provider not in OPENAI_STYLE:
        raise InferenceError("UNSUPPORTED_PROVIDER", provider)
    models = _http_json(f"{base}/v1/models", None, timeout_s)
    data = models.get("data") if isinstance(models, dict) else None
    ids = [m.get("id") for m in data if isinstance(m, dict)] if isinstance(data, list) else []
    ctx = slots = None
    if provider in LLAMA_PROPS:
        props = _http_json(f"{base}/props", None, timeout_s)
        if isinstance(props, dict):
            gen = props.get("default_generation_settings")
            ctx = _int_or_none(gen.get("n_ctx")) if isinstance(gen, dict) else None
            slots = _int_or_none(props.get("total_slots"))
    return ServerFacts([i for i in ids if isinstance(i, str)], ctx, slots)


def complete(provider: str, endpoint: str, model: str, messages: List[Dict[str, str]],
             max_tokens: int, timeout_s: float, context_capacity: Optional[int] = None) -> Completion:
    base = endpoint.rstrip("/")
    t0 = time.monotonic()
    if provider == "ollama":
        body = _http_json(f"{base}/api/chat", {"model": model, "messages": messages, "stream": False,
                                               "options": {"num_predict": max_tokens, "temperature": 0}}, timeout_s)
        if not isinstance(body, dict):
            raise InferenceError("MALFORMED_RESPONSE", "ollama body is not an object")
        msg = body.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        returned = body.get("model")
        p_tok, c_tok = _int_or_none(body.get("prompt_eval_count")), _int_or_none(body.get("eval_count"))
        dur = _int_or_none(body.get("eval_duration"))
        tps = (c_tok / (dur / 1e9)) if (c_tok and dur) else None
    elif provider in OPENAI_STYLE:
        body = _http_json(f"{base}/v1/chat/completions", {"model": model, "messages": messages,
                                                         "max_tokens": max_tokens, "temperature": 0,
                                                         "stream": False}, timeout_s)
        if not isinstance(body, dict):
            raise InferenceError("MALFORMED_RESPONSE", "completion body is not an object")
        choices = body.get("choices")
        first = choices[0] if isinstance(choices, list) and choices and isinstance(choices[0], dict) else {}
        msg = first.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        returned = body.get("model")
        usage = body.get("usage") if isinstance(body.get("usage"), dict) else {}
        p_tok, c_tok = _int_or_none(usage.get("prompt_tokens")), _int_or_none(usage.get("completion_tokens"))
        timings = body.get("timings") if isinstance(body.get("timings"), dict) else {}
        pps = timings.get("predicted_per_second")
        tps = float(pps) if isinstance(pps, (int, float)) and not isinstance(pps, bool) else None
    else:
        raise InferenceError("UNSUPPORTED_PROVIDER", provider)
    latency_ms = round((time.monotonic() - t0) * 1000.0, 1)
    if returned != model:
        raise InferenceError("MODEL_SUBSTITUTED", f"requested={model} returned={returned!r}")
    if not isinstance(content, str) or not content.strip():
        raise InferenceError("MALFORMED_RESPONSE", "empty or missing message content")
    return Completion(provider, endpoint, model, returned, content, p_tok, c_tok, latency_ms,
                      round(tps, 2) if tps is not None else None, context_capacity)
