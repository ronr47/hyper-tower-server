import ctypes
import mmap
import os
import time

SHM_PATH = "/dev/shm/aletheia_ring"
SO_PATH = os.path.expanduser(
    "~/src/linum/hyper-tower-server/aletheia-ring/target/release/libaletheia_ring.so"
)
SHM_BYTES = 128 + (1024 * 64)


class AletheiaWriter:
    def __init__(self, shm_path: str = SHM_PATH, so_path: str = SO_PATH) -> None:
        self._lib = ctypes.CDLL(so_path)
        self._lib.aletheia_ring_write.argtypes = [
            ctypes.c_void_p,
            ctypes.c_uint64,
            ctypes.c_uint64,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.c_uint32,
        ]
        self._lib.aletheia_ring_write.restype = ctypes.c_int

        self._fd = os.open(shm_path, os.O_RDWR)
        self._mm = mmap.mmap(self._fd, SHM_BYTES, access=mmap.ACCESS_WRITE)
        self._buf = ctypes.c_char.from_buffer(self._mm)
        self._ptr = ctypes.addressof(self._buf)
        self._seq = 0

    def record(self, latency_us: int, backend_id: int, status_code: int = 0) -> int:
        self._seq += 1
        ts_ns = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
        return self._lib.aletheia_ring_write(
            self._ptr,
            self._seq,
            ts_ns,
            latency_us & 0xFFFFFFFF,
            backend_id & 0xFFFFFFFF,
            status_code & 0xFFFFFFFF,
        )

    def close(self) -> None:
        if hasattr(self, "_buf"):
            del self._buf
        self._mm.close()
        os.close(self._fd)
