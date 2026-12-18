#!/usr/bin/env bash
# Boot the kernel under QEMU (TCG) and require every in-kernel check to pass.
#   mb1: QEMU's built-in Multiboot v1 loader (-kernel build/kernel32.elf)
#   mb2: GRUB (multiboot2) from an ISO, if grub-mkrescue + i386-pc modules exist
#   q35: Multiboot v1 on the q35 machine (built-in AHCI, PCIe ECAM via MCFG)
# Every case attaches an NVMe drive and passes a 4 MiB GPT image as the first
# boot module, and must report the discovery lines named in run_case.
# Pass = QEMU exit status 33 (isa-debug-exit code 0x10) and the PASS banner.
# Usage: ./run_qemu_test.sh [mb1|mb2|q35|all]   (default: all)
set -euo pipefail
cd "$(dirname "$0")"

MODE="${1:-all}"
OUT=build
TIMEOUT_S=120
[ -f "$OUT/kernel.elf" ] && [ -f "$OUT/payload.elf" ] || ./build_and_audit.sh >/dev/null
tests/make_gpt_image.sh "$OUT/gpt.img" "$OUT/payload.elf"   # payload at the start of partition 2
cp "$OUT/gpt.img" "$OUT/nvme.img"
cp "$OUT/gpt.img" "$OUT/sata.img"   # q35 AHCI disk; the kernel writes to it and restores it
NVME=(-drive "if=none,id=nv0,format=raw,file=$OUT/nvme.img" -device nvme,serial=maat0,drive=nv0)

QEMU_COMMON=(-accel tcg -cpu max -m 256M -display none -no-reboot
             -serial "file:/dev/stdout" -monitor none
             -device isa-debug-exit,iobase=0xf4,iosize=0x04)

# run_case NAME "REQUIRED_PATTERN ..." QEMU_ARGS...
run_case() {
    local name="$1"; shift
    local required="$1"; shift
    local log="$OUT/serial_${name}.log"
    set +e
    timeout "$TIMEOUT_S" qemu-system-x86_64 "${QEMU_COMMON[@]}" "$@" >"$log" 2>"$OUT/qemu_${name}.err"
    local rc=$?
    set -e
    tr -d '\r' <"$log"
    local missing=""
    for pat in "MAAT: ALL CHECKS PASSED" $required; do
        grep -q -- "$pat" "$log" || missing="$missing '$pat'"
    done
    if [ "$rc" -eq 33 ] && [ -z "$missing" ]; then
        echo "== $name: PASS (qemu exit $rc)"
        return 0
    fi
    [ -z "$missing" ] || echo "   missing from serial log:$missing"
    echo "== $name: FAIL (qemu exit $rc; 33 = pass, 35 = check failed, 0 = triple fault/reset, 124 = timeout)"
    sed 's/^/   qemu: /' "$OUT/qemu_${name}.err" | head -20
    return 1
}

status=0
if [ "$MODE" = mb1 ] || [ "$MODE" = all ]; then
    run_case mb1 "DISC_NVMe DISC_GPT NVME_GPT ELF_RUN_NVME TIMER_OK" -kernel "$OUT/kernel32.elf" -initrd "$OUT/gpt.img" "${NVME[@]}" \
        || status=1
fi

if [ "$MODE" = q35 ] || [ "$MODE" = all ]; then
    run_case q35 "DISC_NVMe DISC_AHCI DISC_ECAM DISC_GPT AHCI_GPT NVME_GPT ELF_RUN_AHCI ELF_RUN_NVME TIMER_OK" -machine q35 \
        -kernel "$OUT/kernel32.elf" -initrd "$OUT/gpt.img" "${NVME[@]}" \
        -drive "if=none,id=sata0,format=raw,file=$OUT/sata.img" -device ide-hd,drive=sata0,bus=ide.0 || status=1
fi

if [ "$MODE" = mb2 ] || [ "$MODE" = all ]; then
    # GRUB BIOS (i386-pc) if present, otherwise GRUB EFI (x86_64-efi) + OVMF.
    fw_args=()
    grub_platform=""
    if [ -d /usr/lib/grub/i386-pc ]; then
        grub_platform=i386-pc
    elif [ -d /usr/lib/grub/x86_64-efi ] && [ -f /usr/share/OVMF/OVMF_CODE_4M.fd ]; then
        grub_platform=x86_64-efi
        cp /usr/share/OVMF/OVMF_VARS_4M.fd "$OUT/OVMF_VARS_4M.fd"
        fw_args=(-drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd
                 -drive "if=pflash,format=raw,file=$OUT/OVMF_VARS_4M.fd")
    fi
    if command -v grub-mkrescue >/dev/null && [ -n "$grub_platform" ]; then
        iso_root="$OUT/iso_root"
        rm -rf "$iso_root"
        mkdir -p "$iso_root/boot/grub"
        cp "$OUT/kernel.elf" "$iso_root/boot/kernel.elf"
        cp "$OUT/gpt.img" "$iso_root/boot/gpt.img"
        printf '%s\n' 'set timeout=0' 'set default=0' \
            'menuentry "maat multiboot2" {' '    multiboot2 /boot/kernel.elf' '    module2 /boot/gpt.img' '    boot' '}' \
            >"$iso_root/boot/grub/grub.cfg"
        grub-mkrescue -d "/usr/lib/grub/$grub_platform" -o "$OUT/maat.iso" "$iso_root" \
            >"$OUT/grub-mkrescue.log" 2>&1 \
            || { echo "grub-mkrescue failed:"; cat "$OUT/grub-mkrescue.log"; exit 1; }
        echo "== mb2: GRUB platform $grub_platform"
        run_case mb2 "DISC_NVMe DISC_GPT NVME_GPT ELF_RUN_NVME TIMER_OK" "${fw_args[@]}" "${NVME[@]}" -cdrom "$OUT/maat.iso" -boot d || status=1
    else
        echo "== mb2: SKIPPED (need grub-mkrescue with i386-pc, or x86_64-efi + OVMF)"
    fi
fi
# The kernel writes to both disks and restores what it wrote: the images must
# still equal the original GPT image byte for byte.
for img in nvme.img sata.img; do
    if cmp -s "$OUT/$img" "$OUT/gpt.img"; then
        echo "== disk $img: unchanged after the runs"
    else
        echo "== disk $img: DIFFERS from gpt.img after the runs"
        status=1
    fi
done
exit "$status"
