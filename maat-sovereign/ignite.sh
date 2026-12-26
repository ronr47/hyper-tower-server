#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
cc -std=c11 -O2 -Wall -Wextra -Werror arena_pulse.c -o arena_pulse
run="$(mktemp -d ./run.XXXXXX)"
./maat_audit.sh "$run/audit"
./arena_pulse init "$run/pulse"
./arena_pulse emit "$run/pulse" 100 200 7
mkdir "$run/fixture"
printf 'matched bytes\n' > "$run/fixture/a"
cp -- "$run/fixture/a" "$run/fixture/b"
./shard_sweep.py --arena "$run/pulse" "$run/fixture"
rc=0
./truth_hud.py --once --arena "$run/pulse" || rc=$?
case "$rc" in
    0) printf 'HUD NOMINAL\n';;
    1) printf 'HUD VIOLATION\n';;
    *) printf 'HUD UNKNOWN OR ERROR (%s)\n' "$rc" >&2;;
esac
./arena_pulse tail "$run/pulse" 16
printf 'RUN %s\n' "$run"
exit "$rc"
