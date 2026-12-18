#!/usr/bin/env bash
# Create a 4 MiB GPT disk image with two partitions using sgdisk:
#   1: LBA 40..2087 (1 MiB), type EF00 (EFI System)
#   2: rest of the usable range, type 8300 (Linux filesystem)
# Usage: tests/make_gpt_image.sh OUTPUT
set -euo pipefail
out="${1:?usage: make_gpt_image.sh OUTPUT}"
command -v sgdisk >/dev/null || PATH="$PATH:/usr/sbin:/sbin"
command -v sgdisk >/dev/null || { echo "sgdisk not found (package gdisk)" >&2; exit 1; }
rm -f "$out"
truncate -s 4M "$out"
sgdisk -a 8 -n 1:40:+1M -t 1:ef00 -c 1:maat-esp -n 2:0:0 -t 2:8300 -c 2:maat-data "$out" >/dev/null
