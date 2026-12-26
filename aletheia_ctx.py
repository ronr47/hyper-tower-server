from contextlib import asynccontextmanager
from enum import IntEnum
import time
from typing import AsyncIterator, Optional

from aletheia_ring_writer import AletheiaWriter


class BackendId(IntEnum):
    VULKAN_QWEN3_8B = 1
    OPENVINO_QWEN25_1_5B = 2


@asynccontextmanager
async def trace_inference(
    writer: Optional[AletheiaWriter],
    backend_id: BackendId,
) -> AsyncIterator[dict[str, int]]:
    meta: dict[str, int] = {"status_code": 0}
    start_ns = time.perf_counter_ns()
    try:
        yield meta
    except Exception:
        meta["status_code"] = 1
        raise
    finally:
        if writer is not None:
            elapsed_us = (time.perf_counter_ns() - start_ns) // 1_000
            writer.record(
                latency_us=max(0, int(elapsed_us)),
                backend_id=int(backend_id),
                status_code=int(meta["status_code"]),
            )
