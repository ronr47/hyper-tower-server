#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
set -a
# shellcheck source=/dev/null
source "${ROOT}/config/sovereign.env"
set +a

mkdir -p "${SOVEREIGN_DATA_DIR}" "${SOVEREIGN_LOG_DIR}"
OUT="${1:-${ROOT}/systemd/sovereign-api.service.rendered}"

envsubst \
  '${SOVEREIGN_ROOT} ${SOVEREIGN_DATA_DIR} ${SOVEREIGN_LOG_DIR} ${SOVEREIGN_HOST} ${SOVEREIGN_ROUTER_PORT} ${SOVEREIGN_NPU_URL} ${SOVEREIGN_VULKAN_URL} ${ALETHEIA_RING_PATH} ${SOVEREIGN_LOG_PATH} ${SOVEREIGN_MEMORY_DB}' \
  < "${ROOT}/systemd/sovereign-api.service.tmpl" > "${OUT}"

grep -q "WorkingDirectory=${SOVEREIGN_ROOT}" "${OUT}" || {
  echo "ERROR: rendered unit missing WorkingDirectory=${SOVEREIGN_ROOT}" >&2
  exit 1
}

echo "RENDERED=${OUT}"
