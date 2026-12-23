import asyncio
from typing import Any, Callable, Coroutine

from aletheia_ctx import BackendId, trace_inference
from aletheia_ring_writer import AletheiaWriter

vulkan_sem = asyncio.Semaphore(1)
npu_sem = asyncio.Semaphore(1)
telemetry = AletheiaWriter()


async def run_vulkan_inference(
    call_fn: Callable[[], Coroutine[Any, Any, dict[str, Any]]]
) -> dict[str, Any]:
    async with vulkan_sem:
        async with trace_inference(telemetry, BackendId.VULKAN_QWEN3_8B) as meta:
            result = await call_fn()
            if result.get("error"):
                meta["status_code"] = 2
            return result


async def run_npu_inference(
    call_fn: Callable[[], Coroutine[Any, Any, dict[str, Any]]]
) -> dict[str, Any]:
    async with npu_sem:
        async with trace_inference(telemetry, BackendId.OPENVINO_QWEN25_1_5B) as meta:
            result = await call_fn()
            if result.get("error"):
                meta["status_code"] = 2
            return result
