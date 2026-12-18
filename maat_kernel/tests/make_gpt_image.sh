#!/usr/bin/env bash
# Create a 4 MiB GPT disk image with two partitions using sgdisk:
#   1: LBA 40..2087 (1 MiB), type EF00 (EFI System)
#   2: rest of the usable range, type 8300 (Linux filesystem)
# If PAYLOAD is given, its bytes are placed at the first sector of partition 2.
# Usage: tests/make_gpt_image.sh OUTPUT [PAYLOAD]
set -euo pipefail
out="${1:?usage: make_gpt_image.sh OUTPUT [PAYLOAD]}"
payload="${2:-}"
command -v sgdisk >/dev/null || PATH="$PATH:/usr/sbin:/sbin"
command -v sgdisk >/dev/null || { echo "sgdisk not found (package gdisk)" >&2; exit 1; }
rm -f "$out"
truncate -s 4M "$out"
sgdisk -a 8 -n 1:40:+1M -t 1:ef00 -c 1:maat-esp -n 2:0:0 -t 2:8300 -c 2:maat-data "$out" >/dev/null

if [ -n "$payload" ]; then
    first=$(sgdisk -i 2 "$out" | awk '/^First sector:/ {print $3}')
    last=$(sgdisk -i 2 "$out" | awk '/^Last sector:/ {print $3}')
    size=$(stat -c %s "$payload")
    total=$(stat -c %s "$out")
    off=$((first * 512))
    [ -n "$first" ] && [ $(( (last - first + 1) * 512 )) -ge "$size" ] \
        || { echo "payload does not fit in partition 2" >&2; exit 1; }
    # Splice: bytes before partition 2, the payload, the rest of the image.
    { head -c "$off" "$out"; cat "$payload"; tail -c "+$((off + size + 1))" "$out"; } >"$out.tmp"
    [ "$(stat -c %s "$out.tmp")" -eq "$total" ] || { echo "payload splice changed the image size" >&2; exit 1; }
    mv "$out.tmp" "$out"
fi
