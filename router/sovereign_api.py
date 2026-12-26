#!/home/ron/.venv-argon/bin/python
"""
Dellamarie Sovereign Substrate API v2.0.0:
- Ed25519 Capability Token Authentication (PyJWT)
- Contiguous 8-Slot Cache-Line Twisted Group Algebra Z[(Z/2Z)^3]_omega
- Zero-Timeout Persistent Loopback Proxy (/v1/chat/completions -> :8080)
"""

from contextlib import asynccontextmanager
import asyncio
import hashlib
import json
import os
import secrets
import struct
import sys
import time
from pathlib import Path

# --- ALETHEIA SHARED-MEMORY TELEMETRY HOOK ---
import sys as _sys, time as _time
_RING_DIR = str(Path.home() / "src/linum/hyper-tower-server")
if _RING_DIR not in _sys.path:
    _sys.path.insert(0, _RING_DIR)
try:
    from aletheia_ctx import BackendId as _BackendId, trace_inference as _trace_inference
    from aletheia_ring_writer import AletheiaWriter as _AletheiaWriter
    _ALETHEIA_WRITER = _AletheiaWriter()
except Exception:
    _BackendId = None
    _trace_inference = None
    _ALETHEIA_WRITER = None

from typing import Any, AsyncIterator, Dict, List, Optional, Tuple

import httpx
import jwt
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import (
    Ed25519PrivateKey,
    Ed25519PublicKey,
)
from fastapi import Depends, FastAPI, HTTPException, Security, status
from fastapi.responses import StreamingResponse
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer
from pydantic import BaseModel, Field


# ==============================================================================
# 1. CONTIGUOUS 64-BYTE CACHE-LINE ALGEBRA KERNEL: Z[(Z/2Z)^3]_omega
# ==============================================================================

OMEGA_SIGN: Tuple[int, ...] = tuple(
    -1 if ((((i & 1) * ((j >> 1) & 1)) + (((i >> 1) & 1) * ((j >> 2) & 1)) + (((i >> 2) & 1) * (j & 1))) & 1) else 1
    for i in range(8)
    for j in range(8)
)

CONTRACTION_TABLE: Tuple[Tuple[int, int, int, int], ...] = tuple(
    (i, j, i ^ j, OMEGA_SIGN[(i << 3) | j])
    for i in range(8)
    for j in range(8)
)


class ContiguousTwistedAlgebra:
    IDX_G_PLUS: int = 1
    IDX_G_MINUS: int = 3

    @staticmethod
    def mul(x: List[int], y: List[int]) -> List[int]:
        out = [0, 0, 0, 0, 0, 0, 0, 0]
        for i, j, k, sign in CONTRACTION_TABLE:
            xi = x[i]
            yj = y[j]
            if xi and yj:
                out[k] += sign * xi * yj
        return out

    @staticmethod
    def sub(x: List[int], y: List[int]) -> List[int]:
        return [x[i] - y[i] for i in range(8)]

    @staticmethod
    def trace(x: List[int]) -> int:
        return int(x[0])

    @staticmethod
    def l0_norm(x: List[int]) -> int:
        return sum(1 for v in x if v != 0)

    @classmethod
    def sample_unipotent_unit(cls, bound: int = 2**31) -> List[int]:
        coeff = secrets.randbelow(bound - 1) + 1
        if secrets.randbelow(2):
            coeff = -coeff
        u = [1, 0, 0, 0, 0, 0, 0, 0]
        u[cls.IDX_G_PLUS] = coeff
        u[cls.IDX_G_MINUS] = coeff
        return u

    @classmethod
    def invert_unipotent(cls, u: List[int]) -> List[int]:
        if u[0] != 1:
            raise ValueError("Unipotent unit must have identity coefficient 1.")
        n = [0, u[1], u[2], u[3], u[4], u[5], u[6], u[7]]
        if any(cls.mul(n, n)):
            raise ValueError("Element is not square-zero unipotent (n^2 != 0).")
        return [1, -u[1], -u[2], -u[3], -u[4], -u[5], -u[6], -u[7]]

    @staticmethod
    def derive_key_digest(elem: List[int]) -> str:
        h = hashlib.blake2b(digest_size=32)
        for v in elem:
            iv = int(v)
            sign = -1 if iv < 0 else (1 if iv > 0 else 0)
            mag = abs(iv).to_bytes((abs(iv).bit_length() + 7) // 8, "little")
            h.update(struct.pack("<bH", sign, len(mag)))
            h.update(mag)
        return h.hexdigest()


# ==============================================================================
# 2. ED25519 SOVEREIGN KEYSTORE & CAPABILITY TOKEN ENGINE
# ==============================================================================

KEY_DIR = Path.home() / ".sovereign" / "keys"
PRIV_KEY_PATH = KEY_DIR / "dellamarie_ed25519.pem"
PUB_KEY_PATH = KEY_DIR / "dellamarie_ed25519.pub"
ADMIN_SECRET_PATH = KEY_DIR / "bootstrap_admin.secret"
REVOKED_JTIS: set[str] = set()


def ensure_key_material() -> Tuple[Ed25519PrivateKey, Ed25519PublicKey, str]:
    KEY_DIR.mkdir(parents=True, exist_ok=True)
    os.chmod(KEY_DIR, 0o700)

    if not PRIV_KEY_PATH.exists():
        priv = Ed25519PrivateKey.generate()
        pub = priv.public_key()
        PRIV_KEY_PATH.write_bytes(
            priv.private_bytes(
                encoding=serialization.Encoding.PEM,
                format=serialization.PrivateFormat.PKCS8,
                encryption_algorithm=serialization.NoEncryption(),
            )
        )
        os.chmod(PRIV_KEY_PATH, 0o600)
        PUB_KEY_PATH.write_bytes(
            pub.public_bytes(
                encoding=serialization.Encoding.PEM,
                format=serialization.PublicFormat.SubjectPublicKeyInfo,
            )
        )
    else:
        priv = serialization.load_pem_private_key(PRIV_KEY_PATH.read_bytes(), password=None)
        pub = serialization.load_pem_public_key(PUB_KEY_PATH.read_bytes())

    if not ADMIN_SECRET_PATH.exists():
        admin_secret = secrets.token_urlsafe(32)
        ADMIN_SECRET_PATH.write_text(admin_secret)
        os.chmod(ADMIN_SECRET_PATH, 0o600)
    else:
        admin_secret = ADMIN_SECRET_PATH.read_text().strip()

    return priv, pub, admin_secret


PRIV_KEY, PUB_KEY, BOOTSTRAP_SECRET = ensure_key_material()
security_scheme = HTTPBearer(auto_error=True)


def mint_capability_token(subject: str, scopes: List[str], ttl_seconds: int = 86400) -> str:
    now = int(time.time())
    payload = {
        "iss": "dellamarie://linum-substrate",
        "sub": subject,
        "scopes": scopes,
        "iat": now,
        "exp": now + ttl_seconds,
        "jti": secrets.token_hex(16),
    }
    return jwt.encode(payload, PRIV_KEY, algorithm="EdDSA")


def require_scope(required_scope: str):
    def _dependency(
        creds: HTTPAuthorizationCredentials = Security(security_scheme),
    ) -> Dict[str, Any]:
        try:
            claims = jwt.decode(
                creds.credentials,
                PUB_KEY,
                algorithms=["EdDSA"],
                issuer="dellamarie://linum-substrate",
            )
        except jwt.ExpiredSignatureError:
            raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="Token expired.")
        except jwt.InvalidTokenError as exc:
            raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail=f"Invalid token: {exc}")

        if claims.get("jti") in REVOKED_JTIS:
            raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="Token revoked.")

        scopes = claims.get("scopes", [])
        if required_scope not in scopes and "*" not in scopes:
            raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail=f"Missing scope: {required_scope}")
        return claims

    return _dependency


# ==============================================================================
# 3. FASTAPI PINHOLE ENDPOINTS & PERSISTENT ZERO-TIMEOUT LLM PROXY
# ==============================================================================

LOCAL_LLM_BASE_URL = os.environ.get("LOCAL_LLM_BASE_URL", "http://127.0.0.1:8080/v1")
LLM_TIMEOUT = httpx.Timeout(connect=5.0, read=None, write=30.0, pool=5.0)
HTTP_POOL: Optional[httpx.AsyncClient] = None


@asynccontextmanager
async def lifespan(app: FastAPI):
    global HTTP_POOL
    HTTP_POOL = httpx.AsyncClient(timeout=LLM_TIMEOUT)
    yield
    await HTTP_POOL.aclose()


app = FastAPI(title="Dellamarie Sovereign Substrate API", version="2.0.0", lifespan=lifespan)
SparsePairs = List[Tuple[Tuple[int, int, int], int]]


class TokenMintRequest(BaseModel):
    admin_secret: str
    subject: str
    scopes: List[str] = Field(default=["algebra:eval", "chat:invoke"])
    ttl_seconds: int = Field(default=86400, ge=60, le=31536000)


class AlgebraOpRequest(BaseModel):
    x: SparsePairs
    y: SparsePairs


class UnipotentSampleRequest(BaseModel):
    party: str = Field(default="A", pattern="^[AaBb]$")
    bound: int = Field(default=2**31, ge=2, le=2**62)


class UnipotentElementRequest(BaseModel):
    u: SparsePairs


class KeyExchangeRoundRequest(BaseModel):
    m0: SparsePairs
    u_self: SparsePairs
    v_self: SparsePairs
    p_peer: Optional[SparsePairs] = None


class ChatMessage(BaseModel):
    role: str
    content: str


class ChatCompletionRequest(BaseModel):
    model: str = "local-model"
    messages: List[ChatMessage]
    temperature: float = 0.2
    max_tokens: int = 4096
    stream: bool = False


def _to_vec(pairs: SparsePairs) -> List[int]:
    vec = [0, 0, 0, 0, 0, 0, 0, 0]
    for basis, coeff in pairs:
        idx = (basis[0] & 1) | ((basis[1] & 1) << 1) | ((basis[2] & 1) << 2)
        vec[idx] += coeff
    return vec


def _from_vec(vec: List[int]) -> List[List[Any]]:
    return [[[i & 1, (i >> 1) & 1, (i >> 2) & 1], int(vec[i])] for i in range(8) if vec[i] != 0]


@app.get("/health")
async def health_check() -> Dict[str, Any]:
    gpu_ready, npu_ready = False, False
    try:
        r = await _http_client.get(_VULKAN_URL.replace("/v1", "/health"), timeout=1.0)
        gpu_ready = r.status_code == 200
    except httpx.HTTPError:
        pass
    try:
        r = await _http_client.get(_NPU_URL.replace("/v1", "/health"), timeout=1.0)
        npu_ready = r.status_code == 200
    except httpx.HTTPError:
        pass
    qwen3_ready = False
    try:
        r = await _http_client.get(_QWEN3_URL.replace("/v1", "/health"), timeout=1.0)
        qwen3_ready = r.status_code == 200
    except httpx.HTTPError:
        pass
    return {
        "node": "Dellamarie",
        "version": "2.0.0",
        "status": "OPTIMAL" if (gpu_ready and npu_ready) else "DEGRADED_LLM_LOADING",
        "llm_backend_ready": gpu_ready,
        "npu_backend_ready": npu_ready,
        "qwen3_backend_ready": qwen3_ready,
        "algebra": "Z[(Z/2Z)^3]_omega::int64[8]",
    }


@app.post("/auth/token")
async def issue_token(req: TokenMintRequest) -> Dict[str, Any]:
    if not secrets.compare_digest(req.admin_secret, BOOTSTRAP_SECRET):
        raise HTTPException(status_code=403, detail="Invalid bootstrap admin secret.")
    token = mint_capability_token(req.subject, req.scopes, req.ttl_seconds)
    return {"access_token": token, "token_type": "bearer", "expires_in": req.ttl_seconds}


@app.post("/v1/algebra/evaluate")
async def evaluate_algebra(
    req: AlgebraOpRequest,
    claims: Dict[str, Any] = Depends(require_scope("algebra:eval")),
) -> Dict[str, Any]:
    x = _to_vec(req.x)
    y = _to_vec(req.y)
    xy = ContiguousTwistedAlgebra.mul(x, y)
    yx = ContiguousTwistedAlgebra.mul(y, x)
    comm = ContiguousTwistedAlgebra.sub(xy, yx)
    return {
        "product_xy": _from_vec(xy),
        "product_yx": _from_vec(yx),
        "commutator": _from_vec(comm),
        "commutator_l0_norm": ContiguousTwistedAlgebra.l0_norm(comm),
        "trace_xy": ContiguousTwistedAlgebra.trace(xy),
    }


@app.post("/v1/algebra/unipotent/sample")
async def sample_unipotent(
    req: UnipotentSampleRequest,
    claims: Dict[str, Any] = Depends(require_scope("algebra:eval")),
) -> Dict[str, Any]:
    u = ContiguousTwistedAlgebra.sample_unipotent_unit(req.bound)
    u_inv = ContiguousTwistedAlgebra.invert_unipotent(u)
    return {
        "party": req.party.upper(),
        "u": _from_vec(u),
        "u_inv": _from_vec(u_inv),
        "trace": ContiguousTwistedAlgebra.trace(u),
    }


@app.post("/v1/algebra/unipotent/invert")
async def invert_unipotent(
    req: UnipotentElementRequest,
    claims: Dict[str, Any] = Depends(require_scope("algebra:eval")),
) -> Dict[str, Any]:
    u = _to_vec(req.u)
    try:
        u_inv = ContiguousTwistedAlgebra.invert_unipotent(u)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc))
    return {
        "u_inv": _from_vec(u_inv),
        "verified_identity": _from_vec(ContiguousTwistedAlgebra.mul(u, u_inv)),
    }


@app.post("/v1/algebra/key-exchange")
async def bilateral_key_exchange(
    req: KeyExchangeRoundRequest,
    claims: Dict[str, Any] = Depends(require_scope("algebra:eval")),
) -> Dict[str, Any]:
    m0 = _to_vec(req.m0)
    u_self = _to_vec(req.u_self)
    v_self = _to_vec(req.v_self)
    try:
        v_self_inv = ContiguousTwistedAlgebra.invert_unipotent(v_self)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=f"Invalid v_self: {exc}")

    p_self = ContiguousTwistedAlgebra.mul(ContiguousTwistedAlgebra.mul(u_self, m0), v_self_inv)
    result: Dict[str, Any] = {
        "public_key": _from_vec(p_self),
        "public_trace": ContiguousTwistedAlgebra.trace(p_self),
    }

    if req.p_peer is not None:
        p_peer = _to_vec(req.p_peer)
        k_shared = ContiguousTwistedAlgebra.mul(ContiguousTwistedAlgebra.mul(u_self, p_peer), v_self_inv)
        result["shared_key"] = _from_vec(k_shared)
        result["shared_trace"] = ContiguousTwistedAlgebra.trace(k_shared)
        result["shared_secret_blake2b"] = ContiguousTwistedAlgebra.derive_key_digest(k_shared)

    return result


# --- Dual-Hemisphere Routing (:9932 Intel NPU Reflex vs. :9931 Arc 140V Vulkan Cortex) ---
_VULKAN_URL = os.getenv("LOCAL_LLM_BASE_URL", "http://127.0.0.1:18081/v1")
_NPU_URL = os.getenv("NPU_LLM_BASE_URL", "http://127.0.0.1:9932/v1")
_QWEN3_URL = os.getenv("QWEN3_LLM_BASE_URL", "http://127.0.0.1:18080/v1")
_CODE_MARKERS = (
    "```", "def ", "fn ", "struct ", "impl ", "class ", "#include",
    "SELECT ", "INSERT ", "UPDATE ", "PATCH ", "import ", "const ",
    "systemctl", "cmake", "vulkan", "kernel", "0x", "->", "::"
)
_http_client = httpx.AsyncClient(timeout=httpx.Timeout(connect=5.0, read=600.0, write=30.0, pool=5.0))

_VULKAN_SEM = asyncio.Semaphore(1)
_NPU_SEM = asyncio.Semaphore(1)

def _backend_sem(url: str) -> asyncio.Semaphore:
    return _NPU_SEM if url == _NPU_URL else _VULKAN_SEM


def _select_hemisphere(messages: list[dict], requested_model: str) -> tuple[str, str, str]:
    req_norm = (requested_model or "auto").strip().lower()
    if req_norm in ("npu", "reflex", "qwen2.5-1.5b-npu") or req_norm.endswith("-npu"):
        return _NPU_URL, "qwen2.5-1.5b-npu", "npu-explicit"
    if req_norm in ("gpu", "vulkan", "cortex", "local-model"):
        return _VULKAN_URL, "local-model", "vulkan-explicit"
    if req_norm in ("qwen3-8b", "qwen3", "general", "reason"):
        return _QWEN3_URL, "qwen3-8b", "qwen3-explicit"

    user_msgs = [m.get("content", "") for m in messages if m.get("role") == "user"]
    last_text = user_msgs[-1] if user_msgs else ""
    total_chars = sum(len(str(m.get("content", ""))) for m in messages)
    has_code = any(marker in last_text for marker in _CODE_MARKERS)

    try:
        import sys as _sys
        from pathlib import Path as _Path
        _root_s = str(_Path(__file__).resolve().parent.parent)
        if _root_s not in _sys.path:
            _sys.path.insert(0, _root_s)
        import sovereign_bandit_hook as _sbh
        _arm = _sbh.select_arm(prompt_chars=total_chars, has_code=has_code) if hasattr(_sbh, "select_arm") else None
        if _arm == "npu":
            return _NPU_URL, "qwen2.5-1.5b-npu", "bandit:npu"
        if _arm == "vulkan":
            return _VULKAN_URL, "local-model", "bandit:vulkan"
    except Exception as _exc:
        import sys as _sys
        print(f"[SOVEREIGN-BANDIT] fallback to heuristic: {_exc!r}", file=_sys.stderr)

    if total_chars < 480 and not has_code:
        return _NPU_URL, "qwen2.5-1.5b-npu", "npu-reflex"
    if has_code:
        return _VULKAN_URL, "local-model", "vulkan-cortex"
    return _QWEN3_URL, "qwen3-8b", "qwen3-general"


@app.get("/v1/models")
async def list_models():
    return {
        "object": "list",
        "data": [
            {"id": "auto", "object": "model", "owned_by": "dellamarie-router"},
            {"id": "local-model", "object": "model", "owned_by": "arc-140v-vulkan"},
            {"id": "qwen2.5-1.5b-npu", "object": "model", "owned_by": "intel-ai-boost-npu"},
            {"id": "qwen3-8b", "object": "model", "owned_by": "arc-140v-vulkan"},
        ],
    }


from fastapi import Request as _FastAPIRequest


@app.post("/v1/chat/completions")
async def chat_completions(request: _FastAPIRequest):
    from fastapi import Response
    from fastapi.responses import StreamingResponse

    body = await request.json()
    base_url, target_model, route_reason = _select_hemisphere(
        body.get("messages", []), body.get("model", "auto")
    )
    body["model"] = target_model
    target_endpoint = f"{base_url}/chat/completions"

    import time as _time
    _msgs = body.get("messages", [])
    _prompt_chars = sum(len(str(m.get("content", ""))) for m in _msgs if isinstance(m, dict))
    _t0 = _time.perf_counter()

    if body.get("stream"):
        async def event_stream():
            _status = 0
            try:
                async with _backend_sem(base_url):
                    async with _http_client.stream("POST", target_endpoint, json=body) as upstream:
                        _status = upstream.status_code
                        async for chunk in upstream.aiter_bytes():
                            yield chunk
            finally:
                _append_route_jsonl({
                    "ts": round(_time.time(), 3),
                    "prompt_chars": _prompt_chars,
                    "stream": True,
                    "model": target_model,
                    "upstream": base_url,
                    "reason": route_reason,
                    "status": _status,
                    "latency_ms": round((_time.perf_counter() - _t0) * 1000.0, 2),
                })

        return StreamingResponse(
            event_stream(),
            media_type="text/event-stream",
            headers={"X-Sovereign-Route": route_reason},
        )

    async with _backend_sem(base_url):
        upstream = await _http_client.post(target_endpoint, json=body)
    _append_route_jsonl({
        "ts": round(_time.time(), 3),
        "prompt_chars": _prompt_chars,
        "stream": False,
        "model": target_model,
        "upstream": base_url,
        "reason": route_reason,
        "status": upstream.status_code,
        "latency_ms": round((_time.perf_counter() - _t0) * 1000.0, 2),
    })
    if upstream.status_code != 200:
        return Response(content=upstream.content, status_code=upstream.status_code, media_type="application/json")

    data = upstream.json()
    data["x_sovereign_route"] = route_reason
    data["x_sovereign_upstream"] = base_url
    return data



_SOVEREIGN_MEM = None


def _append_route_jsonl(entry: dict) -> None:
    """Append one compact JSONL audit record and mirror it to SovereignMemory (SQLite WAL)."""
    global _SOVEREIGN_MEM
    import json as _json
    import os as _os
    import sys as _sys
    from pathlib import Path as _Path

    _root = _Path(__file__).resolve().parent.parent
    log_path = _Path(_os.environ.get("SOVEREIGN_LOG_PATH", str(_root / "data" / "route_audit.jsonl")))
    try:
        log_path.parent.mkdir(parents=True, exist_ok=True)
        with log_path.open("a", encoding="utf-8") as _f:
            _f.write(_json.dumps(entry, separators=(",", ":")) + "\n")
    except Exception as _exc:
        print(f"[SOVEREIGN-LOG] write failed: {_exc!r}", file=_sys.stderr)

    try:
        if _SOVEREIGN_MEM is None:
            _root_s = str(_root)
            if _root_s not in _sys.path:
                _sys.path.insert(0, _root_s)
            from sovereign_memory import SovereignMemory as _SM
            _db = _Path(_os.environ.get("SOVEREIGN_MEMORY_DB", str(_root / "data" / "sovereign_memory.db")))
            _SOVEREIGN_MEM = _SM(_db)
        _up = str(entry.get("upstream", ""))
        _arm = "npu" if "9932" in _up else "vulkan"
        _SOVEREIGN_MEM.record_route(
            ts=entry.get("ts"),
            prompt_chars=int(entry.get("prompt_chars", 0)),
            stream=bool(entry.get("stream", False)),
            arm=_arm,
            model=str(entry.get("model", "unknown")),
            upstream=_up,
            reason=str(entry.get("reason", "unknown")),
            status=int(entry.get("status", 0)),
            latency_ms=float(entry.get("latency_ms", 0.0)),
        )
    except Exception as _exc:
        print(f"[SOVEREIGN-MEM] write failed: {_exc!r}", file=_sys.stderr)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "mint":
        sub = sys.argv[2] if len(sys.argv) > 2 else "ron@dellamarie"
        scopes = sys.argv[3].split(",") if len(sys.argv) > 3 else ["*"]
        print(mint_capability_token(sub, scopes))
        sys.exit(0)

    import uvicorn

    uvicorn.run(app, host="127.0.0.1", port=8420)
