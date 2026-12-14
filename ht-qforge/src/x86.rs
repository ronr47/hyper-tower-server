//! Finds where each x86-64 instruction ends. AVX prefixes are ordinary bytes
//! elsewhere (inside constants and addresses), so they can only be counted at
//! the start of an instruction.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Vex,
    Evex,
    Other,
}

/// The length and kind of the instruction at the start of `code`, or `None` if it is
/// not one this decoder knows or it is cut off.
pub fn decode(code: &[u8]) -> Option<(usize, Kind)> {
    let mut at = 0;
    let (mut short_operand, mut short_address, mut wide) = (false, false, false);
    loop {
        match *code.get(at)? {
            0x66 => short_operand = true,
            0x67 => short_address = true,
            0xF0 | 0xF2 | 0xF3 | 0x2E | 0x36 | 0x3E | 0x26 | 0x64 | 0x65 => {}
            _ => break,
        }
        at += 1;
    }
    if code[at] & 0xF0 == 0x40 {
        wide = code[at] & 8 != 0;
        at += 1;
    }
    // An immediate that follows the operand size, but never exceeds four bytes.
    let imm_z = if short_operand && !wide { 2 } else { 4 };
    let op = *code.get(at)?;
    let next = code.get(at + 1).copied();

    let (opcode_end, has_modrm, imm, kind) = match op {
        0xC5 => {
            let (modrm, imm) = vector_operands(1, *code.get(at + 2)?);
            (at + 3, modrm, imm, Kind::Vex)
        }
        0xC4 => {
            let (map, op) = (next? & 0x1F, *code.get(at + 3)?);
            let (modrm, imm) = vector_operands(map, op);
            // The BMI instructions share the prefix but work on ordinary registers.
            let scalar = matches!((map, op), (2, 0xF2 | 0xF3 | 0xF5..=0xF7) | (3, 0xF0));
            (
                at + 4,
                modrm,
                imm,
                if scalar { Kind::Other } else { Kind::Vex },
            )
        }
        0x62 => {
            let (_, imm) = vector_operands(next? & 7, *code.get(at + 4)?);
            (at + 5, true, imm, Kind::Evex)
        }
        0x0F => {
            let op = next?;
            let (end, modrm, imm) = match op {
                0x38 => (at + 3, true, 0),
                0x3A => (at + 3, true, 1),
                0x80..=0x8F => (at + 2, false, 4),
                0x05..=0x09 | 0x0B | 0x0E | 0x30..=0x37 | 0x77 => (at + 2, false, 0),
                0xA0..=0xA2 | 0xA8..=0xAA | 0xC8..=0xCF => (at + 2, false, 0),
                0x04 | 0x0A | 0x0C => return None,
                0x0F | 0x70..=0x73 | 0xA4 | 0xAC | 0xBA | 0xC2 | 0xC4..=0xC6 => (at + 2, true, 1),
                _ => (at + 2, true, 0),
            };
            (end, modrm, imm, Kind::Other)
        }
        _ => {
            let (modrm, imm) = match op {
                0x00..=0x3F => match op & 7 {
                    0..=3 => (true, 0),
                    4 => (false, 1),
                    5 => (false, imm_z),
                    _ => return None,
                },
                0x63 | 0x84..=0x8F | 0xD0..=0xD3 | 0xD8..=0xDF | 0xFE | 0xFF => (true, 0),
                0x69 | 0x81 | 0xC7 => (true, imm_z),
                0x6B | 0x80 | 0x83 | 0xC0 | 0xC1 | 0xC6 => (true, 1),
                0x68 | 0xA9 => (false, imm_z),
                0x6A | 0x70..=0x7F | 0xA8 | 0xB0..=0xB7 | 0xCD | 0xE0..=0xE7 | 0xEB => (false, 1),
                0xA0..=0xA3 => (false, if short_address { 4 } else { 8 }),
                0xB8..=0xBF => (false, if wide { 8 } else { imm_z }),
                0xC2 | 0xCA => (false, 2),
                0xC8 => (false, 3),
                0xE8 | 0xE9 => (false, 4),
                // TEST has an immediate; the rest of its group does not.
                0xF6 | 0xF7 => {
                    let test = next? & 0x38 < 0x10;
                    (
                        true,
                        if !test {
                            0
                        } else if op == 0xF6 {
                            1
                        } else {
                            imm_z
                        },
                    )
                }
                0x60..=0x62 | 0x82 | 0x9A | 0xCE | 0xD4..=0xD6 | 0xEA => return None,
                _ => (false, 0),
            };
            (at + 1, modrm, imm, Kind::Other)
        }
    };

    let operands = if has_modrm {
        modrm_len(code.get(opcode_end..)?)?
    } else {
        0
    };
    let len = opcode_end + operands + imm;
    (len <= code.len()).then_some((len, kind))
}

/// Whether a VEX or EVEX instruction has a ModRM byte, and the size of its immediate.
fn vector_operands(map: u8, op: u8) -> (bool, usize) {
    match (map, op) {
        (1, 0x77) => (false, 0),
        (1, 0x70..=0x73 | 0xC2 | 0xC4..=0xC6) | (3, _) => (true, 1),
        _ => (true, 0),
    }
}

/// The ModRM byte with the SIB byte and displacement that it asks for.
fn modrm_len(code: &[u8]) -> Option<usize> {
    let modrm = *code.first()?;
    let (mode, rm) = (modrm >> 6, modrm & 7);
    if mode == 3 {
        return Some(1);
    }
    let (sib, base) = if rm == 4 {
        (1, *code.get(1)? & 7)
    } else {
        (0, rm)
    };
    let displacement = match mode {
        1 => 1,
        2 => 4,
        _ if base == 5 => 4,
        _ => 0,
    };
    Some(1 + sib + displacement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_where_instructions_end() {
        let cases: [(&[u8], Kind); 14] = [
            (&[0xC3], Kind::Other),
            (
                &[0x48, 0xB8, 0xC5, 0xF8, 0x77, 0x62, 0, 0, 0, 0],
                Kind::Other,
            ), // movabs
            (&[0x66, 0xB8, 1, 0], Kind::Other), // mov ax, 1
            (&[0x48, 0x8B, 0x84, 0x24, 0xC5, 0xF8, 0, 0], Kind::Other), // mov rax, [rsp+..]
            (&[0x48, 0x8D, 0x05, 1, 2, 3, 4], Kind::Other), // lea rax, [rip+..]
            (&[0xF7, 0xC1, 1, 0, 0, 0], Kind::Other), // test ecx, 1
            (&[0xF7, 0xD9], Kind::Other),       // neg ecx
            (&[0x0F, 0x84, 1, 2, 3, 4], Kind::Other), // je
            (&[0x66, 0x0F, 0x3A, 0x0F, 0xC1, 8], Kind::Other), // palignr
            (&[0xC5, 0xF8, 0x77], Kind::Vex),   // vzeroupper
            (&[0xC5, 0xFD, 0x6F, 0x06], Kind::Vex), // vmovdqa ymm0, [rsi]
            (&[0xC4, 0xE3, 0x7D, 0x39, 0xC1, 1], Kind::Vex), // vextracti128
            (&[0xC4, 0xE2, 0xF1, 0xF7, 0xC0], Kind::Other), // shlx
            (&[0x62, 0xF1, 0x7C, 0x48, 0x10, 0x06], Kind::Evex), // vmovups zmm0, [rsi]
        ];
        for (code, kind) in cases {
            assert_eq!(decode(code), Some((code.len(), kind)), "{code:02x?}");
            for cut in 0..code.len() {
                assert_eq!(decode(&code[..cut]), None, "{code:02x?} cut at {cut}");
            }
        }
    }
}
