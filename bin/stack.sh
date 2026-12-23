#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=/dev/null
source "${ROOT}/config/sovereign.env"

mkdir -p "${SOVEREIGN_DATA_DIR}" "${SOVEREIGN_LOG_DIR}"

cmd="${1:-status}"

check_http() {
  local name="$1" url="$2"
  local code
  code="$(curl -s -o /dev/null -w "%{http_code}" -m 2 "${url}" 2>/dev/null || echo "000")"
  if [[ "${code}" == "200" ]]; then
    printf "  [OK]   %-14s %s (HTTP %s)\n" "${name}" "${url}" "${code}"
  else
    printf "  [FAIL] %-14s %s (HTTP %s)\n" "${name}" "${url}" "${code}"
  fi
}

case "${cmd}" in
  status)
    echo "=== hyper-tower-server (${ROOT}) ==="
    check_http "router"  "http://${SOVEREIGN_HOST}:${SOVEREIGN_ROUTER_PORT}/health"
    check_http "npu"     "${SOVEREIGN_NPU_URL}/models"
    check_http "vulkan"  "http://127.0.0.1:18080/health"
    echo "  [RING] $(ls -lh "${ALETHEIA_RING_PATH}" 2>/dev/null || echo "missing")"
    echo "  [DB]   $(ls -lh "${SOVEREIGN_MEMORY_DB}" 2>/dev/null || echo "not initialized yet")"
    echo "  [LOG]  $([ -f "${SOVEREIGN_LOG_PATH}" ] && wc -l < "${SOVEREIGN_LOG_PATH}" || echo "0") JSONL rows"
    ;;

  test)
    echo "=== Running cross-boundary contract tests ==="
    PYTHONPATH="${ROOT}" python3 -m unittest "${ROOT}/tests/test_aletheia_contract.py" -v
    ;;

  doctor)
    echo "=== Self-containment & loopback perimeter check ==="
    for bin in python3 curl cargo; do
      command -v "${bin}" >/dev/null 2>&1 \
        && echo "  [OK]   bin/${bin}" \
        || echo "  [WARN] bin/${bin} missing"
    done
    # Verify non-loopback binds aren't configured in sovereign.env
    if grep -E '0\.0\.0\.0|::' "${ROOT}/config/sovereign.env" >/dev/null; then
      echo "  [FAIL] Non-loopback bind found in config/sovereign.env"
      exit 1
    fi
    echo "  [OK]   Loopback-only invariant intact"
    ;;

  init)
    echo "=== Initializing self-contained data directory ==="
    PYTHONPATH="${ROOT}" SOVEREIGN_MEMORY_DB="${SOVEREIGN_MEMORY_DB}" python3 - <<'PYEOF'
from sovereign_memory import SovereignMemory
m = SovereignMemory()
m.put_fact("stack", "self_contained", True)
m.close()
print("  [OK]   SQLite WAL initialized")
PYEOF
    ;;

  *)
    echo "Usage: $0 {status|test|doctor|init}"
    exit 2
    ;;
esac
