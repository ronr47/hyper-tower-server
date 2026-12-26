#!/usr/bin/env bash
set -euo pipefail
echo "=== NETWORK AUDIT // $(hostname) ==="
sysctl net.ipv4.tcp_congestion_control net.core.default_qdisc
ip -s link show up
ss -s
