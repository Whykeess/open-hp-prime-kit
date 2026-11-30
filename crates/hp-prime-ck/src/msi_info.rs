use std::io::Read;
use std::path::Path;

use anyhow::{bail, Context, Result};
use msi::{Expr, Select};

/// Read `ProductVersion` from an MSI's `Property` table.
pub fn read_product_version(msi_path: &Path) -> Result<String> {
    let mut pkg = msi::open(msi_path)
        .with_context(|| format!("Failed to open MSI {}", msi_path.display()))?;
    let query = Select::table("Property")
        .columns(&["Value"])
        .with(Expr::col("Property").eq(Expr::string("ProductVersion")));
    let mut rows = pkg
        .select_rows(query)
        .context("Failed to query Property table")?;
    if let Some(row) = rows.next() {
        if let Some(ver) = row[0].as_str() {
            return Ok(ver.trim().to_string());
        }
    }
    bail!(
        "ProductVersion property not found in {}",
        msi_path.display()
    )
}

/// Parse a PE `.rsrc` resource tree and return the largest PNG stored under `RT_ICON` (type 3).
pub fn extract_largest_png_from_pe(pe: &[u8]) -> Option<Vec<u8>> {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if pe.len() < 0x40 || &pe[0..2] != b"MZ" {
        return None;
    }
    let pe_off = u32::from_le_bytes(pe[0x3C..0x40].try_into().ok()?) as usize;
    if pe_off + 24 > pe.len() || &pe[pe_off..pe_off + 4] != b"PE\0\0" {
        return None;
    }
    let num_sections = u16::from_le_bytes(pe[pe_off + 6..pe_off + 8].try_into().ok()?) as usize;
    let opt_size = u16::from_le_bytes(pe[pe_off + 20..pe_off + 22].try_into().ok()?) as usize;
    let opt_off = pe_off + 24;
    if opt_off + opt_size > pe.len() || opt_size < 2 {
        return None;
    }
    let magic = u16::from_le_bytes(pe[opt_off..opt_off + 2].try_into().ok()?);
    let dd_off = match magic {
        0x10b => opt_off + 96,  // PE32
        0x20b => opt_off + 112, // PE32+
        _ => return None,
    };
    // Resource directory is data directory index 2
    if dd_off + 3 * 8 + 8 > pe.len() {
        return None;
    }
    let rsrc_rva = u32::from_le_bytes(pe[dd_off + 16..dd_off + 20].try_into().ok()?) as usize;
    if rsrc_rva == 0 {
        return None;
    }

    let sec_start = opt_off + opt_size;
    let mut sections = Vec::with_capacity(num_sections);
    for idx in 0..num_sections {
        let s = sec_start + idx * 40;
        if s + 40 > pe.len() {
            return None;
        }
        let vsize = u32::from_le_bytes(pe[s + 8..s + 12].try_into().ok()?) as usize;
        let va = u32::from_le_bytes(pe[s + 12..s + 16].try_into().ok()?) as usize;
        let rsize = u32::from_le_bytes(pe[s + 16..s + 20].try_into().ok()?) as usize;
        let roff = u32::from_le_bytes(pe[s + 20..s + 24].try_into().ok()?) as usize;
        sections.push((va, vsize.max(rsize), roff));
    }

    let rva2off = |rva: usize| -> Option<usize> {
        for &(va, size, roff) in &sections {
            if rva >= va && rva < va + size {
                return Some(rva - va + roff);
            }
        }
        None
    };

    let rsrc_base = rva2off(rsrc_rva)?;
    let mut best: Option<Vec<u8>> = None;

    fn walk_dir(
        pe: &[u8],
        rsrc_base: usize,
        dir_off: usize,
        depth: usize,
        in_rt_icon: bool,
        rva2off: &dyn Fn(usize) -> Option<usize>,
        best: &mut Option<Vec<u8>>,
    ) {
        if dir_off + 16 > pe.len() {
            return;
        }
        let named = u16::from_le_bytes(pe[dir_off + 12..dir_off + 14].try_into().unwrap()) as usize;
        let id_cnt =
            u16::from_le_bytes(pe[dir_off + 14..dir_off + 16].try_into().unwrap()) as usize;
        let total = named + id_cnt;
        for i in 0..total {
            let e = dir_off + 16 + i * 8;
            if e + 8 > pe.len() {
                break;
            }
            let name_or_id = u32::from_le_bytes(pe[e..e + 4].try_into().unwrap());
            let offset_to_data = u32::from_le_bytes(pe[e + 4..e + 8].try_into().unwrap());

            let next_in_rt_icon = if depth == 0 {
                name_or_id == 3 // RT_ICON
            } else {
                in_rt_icon
            };

            if depth == 0 && !next_in_rt_icon {
                continue;
            }

            if (offset_to_data & 0x8000_0000) != 0 {
                let sub = rsrc_base + (offset_to_data & 0x7FFF_FFFF) as usize;
                walk_dir(
                    pe,
                    rsrc_base,
                    sub,
                    depth + 1,
                    next_in_rt_icon,
                    rva2off,
                    best,
                );
            } else if next_in_rt_icon {
                let data_entry = rsrc_base + offset_to_data as usize;
                if data_entry + 16 <= pe.len() {
                    let data_rva =
                        u32::from_le_bytes(pe[data_entry..data_entry + 4].try_into().unwrap())
                            as usize;
                    let size =
                        u32::from_le_bytes(pe[data_entry + 4..data_entry + 8].try_into().unwrap())
                            as usize;
                    if let Some(off) = rva2off(data_rva) {
                        if off + size <= pe.len()
                            && size >= 8
                            && &pe[off..off + 8] == PNG_MAGIC
                            && best.as_ref().is_none_or(|b| size > b.len())
                        {
                            *best = Some(pe[off..off + size].to_vec());
                        }
                    }
                }
            }
        }
    }

    walk_dir(pe, rsrc_base, rsrc_base, 0, false, &rva2off, &mut best);
    best
}

/// Wrap a PNG image into a valid macOS `.icns` container.
pub fn png_to_icns(png_bytes: &[u8], out_icns: &Path) -> Result<()> {
    if png_bytes.len() < 24 || &png_bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        bail!("Input bytes are not a valid PNG image");
    }
    let width = u32::from_be_bytes(png_bytes[16..20].try_into().unwrap());
    let chunk_type: &[u8; 4] = match width {
        512 => b"ic09",
        256 => b"ic08",
        128 => b"ic07",
        _ => b"ic08",
    };

    let chunk_len = (8 + png_bytes.len()) as u32;
    let total_len = 8 + chunk_len;

    if let Some(parent) = out_icns.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(&chunk_len.to_be_bytes());
    out.extend_from_slice(png_bytes);
    std::fs::write(out_icns, out)?;
    Ok(())
}

/// Generate a solid blue 64×64 placeholder PNG for fallback icons.
fn placeholder_png() -> Vec<u8> {
    // Encode a 64x64 solid-blue RGBA image using an uncompressed zlib store block.
    let w: u32 = 64;
    let h: u32 = 64;
    let mut row = Vec::with_capacity(w as usize * 4 + 1);
    row.push(0); // filter type 0
    for _ in 0..w {
        row.extend_from_slice(&[30, 90, 160, 255]);
    }
    let mut raw = Vec::with_capacity(row.len() * h as usize);
    for _ in 0..h {
        raw.extend_from_slice(&row);
    }
    let zlib = zlib_store(&raw);

    fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = Vec::with_capacity(12 + data.len());
        c.extend_from_slice(&(data.len() as u32).to_be_bytes());
        c.extend_from_slice(tag);
        c.extend_from_slice(data);
        let crc = crc32(tag, data);
        c.extend_from_slice(&crc.to_be_bytes());
        c
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(b"IDAT", &zlib));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    out.extend_from_slice(&[0x78, 0x01]); // zlib header (no compression)
    let mut pos = 0usize;
    while pos < data.len() {
        let end = (pos + 65535).min(data.len());
        let is_last = if end == data.len() { 1u8 } else { 0u8 };
        let len = (end - pos) as u16;
        out.push(is_last);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(&data[pos..end]);
        pos = end;
    }
    // Adler-32
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    out.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    out
}

fn crc32(tag: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in tag.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Extract the application icon from `ConnectivityKit.msi` and write a macOS `.icns` to `out_icns`.
pub fn extract_app_icon(msi_path: &Path, out_icns: &Path) -> Result<()> {
    let png = (|| -> Option<Vec<u8>> {
        let mut pkg = msi::open(msi_path).ok()?;
        let stream_name = pkg
            .streams()
            .find(|s| s.eq_ignore_ascii_case("Icon.PRODUCT_ICON.exe"))
            .or_else(|| pkg.streams().find(|s| s.starts_with("Icon.")))?;
        let mut reader = pkg.read_stream(&stream_name).ok()?;
        let mut pe_bytes = Vec::new();
        reader.read_to_end(&mut pe_bytes).ok()?;
        extract_largest_png_from_pe(&pe_bytes)
    })()
    .unwrap_or_else(placeholder_png);

    png_to_icns(&png, out_icns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_png_to_icns_wraps_256px_png_as_ic08() {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&256u32.to_be_bytes());
        png.extend_from_slice(&256u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&[0u8; 8]);

        let dir = tempdir().unwrap();
        let icns_path = dir.path().join("AppIcon.icns");
        png_to_icns(&png, &icns_path).unwrap();

        let out = std::fs::read(&icns_path).unwrap();
        assert_eq!(&out[0..4], b"icns");
        let total = u32::from_be_bytes(out[4..8].try_into().unwrap()) as usize;
        assert_eq!(total, out.len());
        assert_eq!(&out[8..12], b"ic08");
        assert_eq!(&out[16..], png.as_slice());
    }

    #[test]
    fn test_extract_largest_png_from_pe_handles_non_pe() {
        assert!(extract_largest_png_from_pe(b"not a pe file").is_none());
        assert!(extract_largest_png_from_pe(&[]).is_none());
    }

    #[test]
    fn test_placeholder_png_has_valid_header_and_wraps_to_icns() {
        let png = placeholder_png();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let dir = tempdir().unwrap();
        let icns_path = dir.path().join("fallback.icns");
        png_to_icns(&png, &icns_path).unwrap();
        let out = std::fs::read(&icns_path).unwrap();
        assert!(out.starts_with(b"icns"));
    }
}
