use std::path::Path;

use anyhow::{bail, Context, Result};

const PATCH: [u8; 16] = [
    0x48, 0xB8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x3F, // mov rax, 1.0 (f64)
    0x48, 0x89, 0x02, // mov [rdx], rax
    0x31, 0xC0, // xor eax, eax (S_OK)
    0xC3, // ret
];
const STUB_NAME: &[u8] = b"uisettings2_get_TextScaleFactor\0";
const E_NOTIMPL_MOV: [u8; 5] = [0xB8, 0x01, 0x40, 0x00, 0x80]; // mov eax, 0x80004001

const ONE_POINT_ZERO: [u8; 10] = [0x48, 0xB8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x3F];
const S_OK_XOR: [u8; 2] = [0x31, 0xC0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    Patched { rva: u32 },
    AlreadyPatched,
    AlreadyImplemented,
    StubNotFound,
}

/// Patch Wine's x86_64 `windows.ui.dll` in memory so `IUISettings2::get_TextScaleFactor`
/// writes `1.0` to `*value` and returns `S_OK`.
pub fn patch_windows_ui_bytes(data: &mut [u8]) -> Result<PatchOutcome> {
    if data.len() < 0x40 || &data[0..2] != b"MZ" {
        bail!("Not a PE file (missing MZ header)");
    }
    let pe = u32::from_le_bytes(data[0x3C..0x40].try_into().unwrap()) as usize;
    if pe + 24 > data.len() || &data[pe..pe + 4] != b"PE\0\0" {
        bail!("Not a PE file (missing PE signature)");
    }

    let machine = u16::from_le_bytes(data[pe + 4..pe + 6].try_into().unwrap());
    if machine != 0x8664 {
        bail!("Not an x86_64 DLL (machine={:#x})", machine);
    }
    let nsec = u16::from_le_bytes(data[pe + 6..pe + 8].try_into().unwrap()) as usize;
    let opt_size = u16::from_le_bytes(data[pe + 20..pe + 22].try_into().unwrap()) as usize;
    let opt = pe + 24;
    if opt + opt_size > data.len() || opt_size < 112 + 4 * 8 {
        bail!("Truncated PE32+ optional header");
    }

    // PE32+: data directories start at opt + 112; entry 3 = Exception Table (.pdata)
    let dd_off = opt + 112 + 3 * 8;
    let pdata_rva = u32::from_le_bytes(data[dd_off..dd_off + 4].try_into().unwrap()) as usize;
    let pdata_size = u32::from_le_bytes(data[dd_off + 4..dd_off + 8].try_into().unwrap()) as usize;
    if pdata_rva == 0 || pdata_size < 12 {
        bail!("PE32+ .pdata exception directory missing or empty");
    }

    let sec_base = opt + opt_size;
    if sec_base + nsec * 40 > data.len() {
        bail!("Truncated PE section table");
    }
    let mut secs = Vec::with_capacity(nsec);
    for i in 0..nsec {
        let s = sec_base + i * 40;
        let vsize = u32::from_le_bytes(data[s + 8..s + 12].try_into().unwrap()) as usize;
        let va = u32::from_le_bytes(data[s + 12..s + 16].try_into().unwrap()) as usize;
        let rsize = u32::from_le_bytes(data[s + 16..s + 20].try_into().unwrap()) as usize;
        let roff = u32::from_le_bytes(data[s + 20..s + 24].try_into().unwrap()) as usize;
        secs.push((va, vsize.max(rsize), roff, rsize));
    }

    let rva2off = |rva: usize| -> Result<usize> {
        for &(va, size, roff, _) in &secs {
            if rva >= va && rva < va + size {
                let off = rva - va + roff;
                if off <= data.len() {
                    return Ok(off);
                }
            }
        }
        bail!("RVA {:#x} out of section bounds", rva);
    };

    let off2rva = |off: usize| -> Result<usize> {
        for &(va, _, roff, rsize) in &secs {
            if off >= roff && off < roff + rsize {
                return Ok(off - roff + va);
            }
        }
        bail!("File offset {:#x} out of section bounds", off);
    };

    let Some(soff) = data.windows(STUB_NAME.len()).position(|w| w == STUB_NAME) else {
        return Ok(PatchOutcome::StubNotFound);
    };
    let srva = off2rva(soff)?;
    let pdata_off = rva2off(pdata_rva)?;
    if pdata_off + pdata_size > data.len() {
        bail!("Truncated .pdata section");
    }

    let mut hits: Vec<(u32, usize, usize)> = Vec::new();
    for i in 0..(pdata_size / 12) {
        let entry = pdata_off + i * 12;
        let begin = u32::from_le_bytes(data[entry..entry + 4].try_into().unwrap());
        let end = u32::from_le_bytes(data[entry + 4..entry + 8].try_into().unwrap());
        if end <= begin {
            continue;
        }
        let fn_len = (end - begin) as usize;
        let Ok(off) = rva2off(begin as usize) else {
            continue;
        };
        if off + fn_len > data.len() {
            continue;
        }
        let body = &data[off..off + fn_len];
        if body.starts_with(&PATCH) {
            return Ok(PatchOutcome::AlreadyPatched);
        }
        // Look for REX.W(+R) 8D /r with ModRM mod=00 rm=101 (lea reg, [rip+disp32])
        if body.len() >= 7 {
            for j in 0..=body.len() - 7 {
                if (body[j] == 0x48 || body[j] == 0x4C)
                    && body[j + 1] == 0x8D
                    && (body[j + 2] & 0xC7) == 0x05
                {
                    let disp = i32::from_le_bytes(body[j + 3..j + 7].try_into().unwrap()) as i64;
                    let target = (begin as i64) + (j as i64) + 7 + disp;
                    if target == srva as i64 {
                        hits.push((begin, off, fn_len));
                        break;
                    }
                }
            }
        }
    }

    if hits.len() != 1 {
        bail!(
            "Expected exactly 1 function referencing uisettings2_get_TextScaleFactor, found {}",
            hits.len()
        );
    }

    let (begin, off, fn_len) = hits[0];
    let body = &data[off..off + fn_len];
    let has_e_notimpl = body
        .windows(E_NOTIMPL_MOV.len())
        .any(|w| w == E_NOTIMPL_MOV);
    if !has_e_notimpl
        && body
            .windows(ONE_POINT_ZERO.len())
            .any(|w| w == ONE_POINT_ZERO)
        && body.windows(S_OK_XOR.len()).any(|w| w == S_OK_XOR)
    {
        return Ok(PatchOutcome::AlreadyImplemented);
    }
    if fn_len < PATCH.len() || !has_e_notimpl {
        bail!(
            "Function at RVA {:#x} does not look like the expected E_NOTIMPL stub; refusing to patch",
            begin
        );
    }

    data[off..off + PATCH.len()].copy_from_slice(&PATCH);
    Ok(PatchOutcome::Patched { rva: begin })
}

/// Patch `windows.ui.dll` at `path` on disk.
pub fn patch_windows_ui_file(path: &Path) -> Result<PatchOutcome> {
    let mut data =
        std::fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
    let outcome = patch_windows_ui_bytes(&mut data)?;
    if matches!(outcome, PatchOutcome::Patched { .. }) {
        std::fs::write(path, &data)
            .with_context(|| format!("Failed to write patched {}", path.display()))?;
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_synthetic_pe32_plus(include_stub: bool, already_patched: bool) -> Vec<u8> {
        let mut buf = vec![0u8; 0x1000];
        // DOS header
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());

        // PE header at 0x80
        let pe = 0x80usize;
        buf[pe..pe + 4].copy_from_slice(b"PE\0\0");
        buf[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        buf[pe + 6..pe + 8].copy_from_slice(&3u16.to_le_bytes()); // 3 sections: .text, .rdata, .pdata
        let opt_size = 240u16; // standard PE32+ optional header (112 + 16*8)
        buf[pe + 20..pe + 22].copy_from_slice(&opt_size.to_le_bytes());

        let opt = pe + 24;
        buf[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
                                                                     // Data directory[3] (.pdata) at opt + 112 + 3*8 = opt + 136
        buf[opt + 136..opt + 140].copy_from_slice(&0x3000u32.to_le_bytes()); // .pdata VA
        buf[opt + 140..opt + 144].copy_from_slice(&12u32.to_le_bytes()); // 1 entry

        let sec_base = opt + opt_size as usize;
        let write_sec =
            |b: &mut [u8], idx: usize, name: &[u8; 8], va: u32, roff: u32, size: u32| {
                let s = sec_base + idx * 40;
                b[s..s + 8].copy_from_slice(name);
                b[s + 8..s + 12].copy_from_slice(&size.to_le_bytes());
                b[s + 12..s + 16].copy_from_slice(&va.to_le_bytes());
                b[s + 16..s + 20].copy_from_slice(&size.to_le_bytes());
                b[s + 20..s + 24].copy_from_slice(&roff.to_le_bytes());
            };
        write_sec(&mut buf, 0, b".text\0\0\0", 0x1000, 0x400, 0x200);
        write_sec(&mut buf, 1, b".rdata\0\0", 0x2000, 0x600, 0x200);
        write_sec(&mut buf, 2, b".pdata\0\0", 0x3000, 0x800, 0x200);

        // .rdata at 0x600 (VA 0x2000)
        if include_stub {
            buf[0x600..0x600 + STUB_NAME.len()].copy_from_slice(STUB_NAME);
        }

        // .text at 0x400 (VA 0x1000), function len 32 bytes (0x1000..0x1020)
        if already_patched {
            buf[0x400..0x400 + PATCH.len()].copy_from_slice(&PATCH);
        } else {
            // lea rcx, [rip + disp32] pointing to VA 0x2000 from VA 0x1000+7 => disp = 0x2000 - 0x1007 = 0x0FF9
            let disp: i32 = 0x2000 - 0x1007;
            buf[0x400..0x403].copy_from_slice(&[0x48, 0x8D, 0x0D]);
            buf[0x403..0x407].copy_from_slice(&disp.to_le_bytes());
            buf[0x407..0x40C].copy_from_slice(&E_NOTIMPL_MOV);
            buf[0x40C] = 0xC3; // ret
        }

        // .pdata at 0x800: Begin=0x1000, End=0x1020, Unwind=0
        buf[0x800..0x804].copy_from_slice(&0x1000u32.to_le_bytes());
        buf[0x804..0x808].copy_from_slice(&0x1020u32.to_le_bytes());

        buf
    }

    #[test]
    fn test_patches_unpatched_stub() {
        let mut pe = make_synthetic_pe32_plus(true, false);
        let res = patch_windows_ui_bytes(&mut pe).unwrap();
        assert_eq!(res, PatchOutcome::Patched { rva: 0x1000 });
        assert_eq!(&pe[0x400..0x400 + PATCH.len()], &PATCH);
    }

    #[test]
    fn test_already_patched_is_idempotent() {
        let mut pe = make_synthetic_pe32_plus(true, true);
        let original = pe.clone();
        let res = patch_windows_ui_bytes(&mut pe).unwrap();
        assert_eq!(res, PatchOutcome::AlreadyPatched);
        assert_eq!(pe, original);
    }

    #[test]
    fn test_stub_absent_returns_stub_not_found() {
        let mut pe = make_synthetic_pe32_plus(false, false);
        let original = pe.clone();
        let res = patch_windows_ui_bytes(&mut pe).unwrap();
        assert_eq!(res, PatchOutcome::StubNotFound);
        assert_eq!(pe, original);
    }

    #[test]
    fn test_upstream_implemented_returns_already_implemented() {
        let mut pe = make_synthetic_pe32_plus(true, false);
        // Simulate a DLL stub that already writes 1.0 to *value and returns S_OK.
        pe[0x407..0x411].copy_from_slice(&ONE_POINT_ZERO);
        pe[0x411..0x413].copy_from_slice(&S_OK_XOR);
        pe[0x413] = 0xC3;
        let original = pe.clone();
        let res = patch_windows_ui_bytes(&mut pe).unwrap();
        assert_eq!(res, PatchOutcome::AlreadyImplemented);
        assert_eq!(pe, original);
    }

    #[test]
    fn test_invalid_or_truncated_pe_errors() {
        assert!(patch_windows_ui_bytes(&mut [0u8; 16]).is_err());
        let mut bad_machine = make_synthetic_pe32_plus(true, false);
        bad_machine[0x84..0x86].copy_from_slice(&0x014Cu16.to_le_bytes()); // x86 32-bit
        assert!(patch_windows_ui_bytes(&mut bad_machine).is_err());
    }
}
