#!/usr/bin/env bash
# bin/llama-9931.sh — Tuned Lunar Lake/Vulkan llama-server launcher (draft opt-in via SPEC=1)
set -euo pipefail

BIN="${HT_LLAMA_SERVER:-/home/ron/src/ai/llama.cpp/build-vulkan/bin/llama-server}"
MODEL="${MODEL:-/opt/models/qwen2.5-coder-16k.gguf}"
DRAFT="${DRAFT:-/opt/models/qwen2.5-coder-0.5b-instruct-q4_k_m.gguf}"
PORT="${PORT:-9931}"
HOST="127.0.0.1"
LOG="/tmp/llama-${PORT}.log"
PIDFILE="/tmp/llama-${PORT}.pid"

stop_srv() {
    if [[ -f "$PIDFILE" ]]; then
        local pid
        pid=$(cat "$PIDFILE")
        if kill -0 "$pid" 2>/dev/null; then
            kill "$pid" 2>/dev/null || true
            sleep 1
            kill -9 "$pid" 2>/dev/null || true
        fi
        rm -f "$PIDFILE"
    fi
    pkill -f "llama-server.*--port ${PORT}" 2>/dev/null || true
    echo "[llama-${PORT}] stopped"
}

start_srv() {
    stop_srv >/dev/null 2>&1 || true

    local args=(
        --model "$MODEL"
        --alias local-model
        --host "$HOST"
        --port "$PORT"
        --ctx-size 16384
        -np 1
        -t 4
        -b 512
        -ub 256
        --n-gpu-layers 99
        --flash-attn on
        --cache-type-k q8_0
        --cache-type-v q8_0
        --cache-reuse 256
        --slots
        --jinja
    )

    if [[ "${SPEC:-0}" == "1" && -f "$DRAFT" ]]; then
        echo "[llama-${PORT}] speculative decoding ON (draft: $DRAFT)"
        args+=(--model-draft "$DRAFT" --spec-draft-n-max 6 --n-gpu-layers-draft 99)
    else
        echo "[llama-${PORT}] speculative decoding OFF (set SPEC=1 to enable)"
    fi

    nohup "$BIN" "${args[@]}" > "$LOG" 2>&1 &
    local pid=$!
    echo "$pid" > "$PIDFILE"

    echo -n "[llama-${PORT}] waiting for /health"
    for _ in $(seq 1 40); do
        if ! kill -0 "$pid" 2>/dev/null; then
            echo " FAILED (process exited)"
            tail -n 20 "$LOG"
            exit 1
        fi
        if curl -sf "http://${HOST}:${PORT}/health" | grep -q '"ok"'; then
            echo " OK (pid=$pid)"
            return 0
        fi
        echo -n "."
        sleep 0.5
    done
    echo " TIMEOUT"
    tail -n 20 "$LOG"
    exit 1
}

status_srv() {
    if curl -sf "http://${HOST}:${PORT}/health" >/dev/null 2>&1; then
        echo "[llama-${PORT}] UP ($(cat "$PIDFILE" 2>/dev/null || echo 'external pid'))"
    else
        echo "[llama-${PORT}] DOWN"
    fi
}

case "${1:-start}" in
    start)   start_srv ;;
    stop)    stop_srv ;;
    restart) stop_srv; start_srv ;;
    status)  status_srv ;;
    log)     tail -n 40 "$LOG" ;;
    *)       echo "usage: $0 {start|stop|restart|status|log}"; exit 1 ;;
esac
