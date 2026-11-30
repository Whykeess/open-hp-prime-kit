use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use cab::Cabinet;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedPayload {
    pub msi_path: PathBuf,
    pub vcredist_path: Option<PathBuf>,
}

/// Verify SHA-256 hex digest of `path`. If `expected_hex` is empty/whitespace, verification is skipped.
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let expected = expected_hex.trim();
    if expected.is_empty() {
        return Ok(());
    }

    let mut file = File::open(path)
        .with_context(|| format!("Failed to open file for SHA-256 check: {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected) {
        bail!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            path.display(),
            expected,
            actual
        );
    }
    Ok(())
}

/// Scan `data` for valid Microsoft Cabinet (`MSCF`) streams embedded inside a WiX Burn `.exe`.
pub fn find_valid_cab_ranges(data: &[u8]) -> Vec<(usize, usize)> {
    const MAGIC: &[u8; 8] = b"MSCF\0\0\0\0";
    let mut ranges = Vec::new();
    let mut i = 0usize;

    while i + 36 <= data.len() {
        let Some(rel) = data[i..].windows(8).position(|w| w == MAGIC) else {
            break;
        };
        let pos = i + rel;
        if pos + 36 > data.len() {
            break;
        }

        let cb_cabinet = u32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap()) as usize;
        let reserved2 = u32::from_le_bytes(data[pos + 12..pos + 16].try_into().unwrap());
        let coff_files = u32::from_le_bytes(data[pos + 16..pos + 20].try_into().unwrap()) as usize;
        let reserved3 = u32::from_le_bytes(data[pos + 20..pos + 24].try_into().unwrap());
        let minor_ver = data[pos + 24];
        let major_ver = data[pos + 25];
        let num_folders = u16::from_le_bytes(data[pos + 26..pos + 28].try_into().unwrap());
        let num_files = u16::from_le_bytes(data[pos + 28..pos + 30].try_into().unwrap());

        let valid = cb_cabinet >= 36
            && pos
                .checked_add(cb_cabinet)
                .is_some_and(|end| end <= data.len())
            && reserved2 == 0
            && reserved3 == 0
            && major_ver == 1
            && minor_ver <= 3
            && coff_files >= 36
            && coff_files < cb_cabinet
            && num_folders >= 1
            && num_files >= 1;

        if valid {
            ranges.push((pos, pos + cb_cabinet));
            i = pos + cb_cabinet;
        } else {
            i = pos + 8;
        }
    }

    ranges
}

/// Parse WiX Burn manifest XML (`"0"`) and return `(source_path, target_filename)` pairs
/// for `connectivitykit.msi` and `vc_redist.x64.exe` (skipping Apple Bonjour and other extras).
pub fn parse_burn_manifest(xml_bytes: &[u8]) -> Result<Vec<(String, &'static str)>> {
    let xml = std::str::from_utf8(xml_bytes).context("Burn manifest is not valid UTF-8")?;
    let doc = roxmltree::Document::parse(xml).context("Failed to parse Burn manifest XML")?;

    let mut targets: HashMap<&'static str, String> = HashMap::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("Payload")) {
        let Some(file_path) = node.attribute("FilePath") else {
            continue;
        };
        let Some(source_path) = node.attribute("SourcePath") else {
            continue;
        };
        let basename = file_path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(file_path)
            .to_ascii_lowercase();

        match basename.as_str() {
            "connectivitykit.msi" => {
                targets
                    .entry("ConnectivityKit.msi")
                    .or_insert_with(|| source_path.to_string());
            }
            "vc_redist.x64.exe" => {
                targets
                    .entry("VC_redist.x64.exe")
                    .or_insert_with(|| source_path.to_string());
            }
            _ => {}
        }
    }

    if !targets.contains_key("ConnectivityKit.msi") {
        bail!("ConnectivityKit.msi not found in WiX Burn manifest");
    }

    let mut result = Vec::new();
    for name in ["ConnectivityKit.msi", "VC_redist.x64.exe"] {
        if let Some(src) = targets.remove(name) {
            result.push((src, name));
        }
    }
    Ok(result)
}

/// Unpack `ConnectivityKit.msi` and optional `VC_redist.x64.exe` from a WiX Burn `.exe` into `out_dir`.
pub fn extract_burn_payloads(exe_path: &Path, out_dir: &Path) -> Result<ExtractedPayload> {
    std::fs::create_dir_all(out_dir)?;
    let data = std::fs::read(exe_path)
        .with_context(|| format!("Failed to read installer {}", exe_path.display()))?;

    let cab_ranges = find_valid_cab_ranges(&data);
    if cab_ranges.is_empty() {
        bail!(
            "No Microsoft CAB containers found in {} (not a WiX Burn bundle?)",
            exe_path.display()
        );
    }

    let mut manifest_xml: Option<Vec<u8>> = None;
    let mut payload_cab_range: Option<(usize, usize)> = None;

    for &(start, end) in &cab_ranges {
        let slice = &data[start..end];
        if let Ok(mut cab) = Cabinet::new(Cursor::new(slice)) {
            if cab.get_file_entry("0").is_some() {
                let mut reader = cab.read_file("0")?;
                let mut buf = Vec::new();
                reader.read_to_end(&mut buf)?;
                manifest_xml = Some(buf);
            } else {
                payload_cab_range = Some((start, end));
            }
        }
    }

    let xml_bytes =
        manifest_xml.context("WiX Burn manifest file \"0\" not found inside installer CABs")?;
    let wanted = parse_burn_manifest(&xml_bytes)?;

    let (p_start, p_end) =
        payload_cab_range.context("Attached payload CAB not found inside WiX Burn installer")?;
    let mut payload_cab =
        Cabinet::new(Cursor::new(&data[p_start..p_end])).context("Failed to open payload CAB")?;

    let mut msi_path: Option<PathBuf> = None;
    let mut vcredist_path: Option<PathBuf> = None;

    for (src_name, dest_name) in wanted {
        let mut reader = payload_cab
            .read_file(&src_name)
            .with_context(|| format!("Missing payload entry '{}' in CAB", src_name))?;
        let dest = out_dir.join(dest_name);
        let mut out = File::create(&dest)?;
        std::io::copy(&mut reader, &mut out)?;
        if dest_name == "ConnectivityKit.msi" {
            msi_path = Some(dest);
        } else if dest_name == "VC_redist.x64.exe" {
            vcredist_path = Some(dest);
        }
    }

    let msi_path = msi_path.context("ConnectivityKit.msi was not extracted")?;
    Ok(ExtractedPayload {
        msi_path,
        vcredist_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    fn make_synthetic_cab(filename: &str, contents: &[u8]) -> Vec<u8> {
        let mut builder = cab::CabinetBuilder::new();
        let folder = builder.add_folder(cab::CompressionType::None);
        folder.add_file(filename);
        let mut cursor = Cursor::new(Vec::new());
        let mut writer = builder.build(&mut cursor).unwrap();
        if let Some(mut file_writer) = writer.next_file().unwrap() {
            file_writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap();
        cursor.into_inner()
    }

    #[test]
    fn test_find_valid_cab_ranges_skips_false_positives() {
        let mut buf = vec![0x90u8; 64];
        // Bogus MSCF header with absurd size and bad reserved bytes
        buf.extend_from_slice(b"MSCF\0\0\0\0");
        buf.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        buf.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 24]);

        let real_cab = make_synthetic_cab("0", b"<BurnManifest/>");
        let cab_start = buf.len();
        buf.extend_from_slice(&real_cab);
        let cab_end = buf.len();
        buf.extend_from_slice(&[0u8; 32]);

        let ranges = find_valid_cab_ranges(&buf);
        assert_eq!(ranges, vec![(cab_start, cab_end)]);
    }

    #[test]
    fn test_parse_burn_manifest_selects_msi_and_vcredist_skips_bonjour() {
        let xml = br#"<?xml version="1.0" encoding="utf-8"?>
<BurnManifest>
  <Payload Id="vc" FilePath="VC_redist.x64.exe" SourcePath="u0"/>
  <Payload Id="bonjour" FilePath="redist\Bonjour64.msi" SourcePath="u1"/>
  <Payload Id="ck" FilePath="x64\ConnectivityKit.msi" SourcePath="u2"/>
</BurnManifest>"#;
        let parsed = parse_burn_manifest(xml).unwrap();
        assert_eq!(
            parsed,
            vec![
                ("u2".to_string(), "ConnectivityKit.msi"),
                ("u0".to_string(), "VC_redist.x64.exe"),
            ]
        );
    }

    #[test]
    fn test_verify_sha256_empty_allows_and_mismatch_errors() {
        let dir = tempdir().unwrap();
        let file_path = dir.path().join("sample.bin");
        std::fs::write(&file_path, b"hello prime").unwrap();

        assert!(verify_sha256(&file_path, "").is_ok());
        assert!(verify_sha256(&file_path, "   ").is_ok());

        let expected = hex::encode(Sha256::digest(b"hello prime"));
        assert!(verify_sha256(&file_path, &expected).is_ok());
        assert!(verify_sha256(&file_path, "0000000000000000").is_err());
    }

    #[test]
    #[ignore]
    fn test_real_hp_installer_extracts_msi_from_env() {
        let exe = PathBuf::from(
            std::env::var("HPCK_TEST_INSTALLER")
                .expect("set HPCK_TEST_INSTALLER=/path/to/HP_Prime_Connectivity_Kit.exe"),
        );
        if let Ok(expected_sha) = std::env::var("HPCK_TEST_INSTALLER_SHA256") {
            verify_sha256(&exe, &expected_sha).unwrap();
        }
        let out = tempdir().unwrap();
        let extracted = extract_burn_payloads(&exe, out.path()).unwrap();
        assert!(extracted.msi_path.exists());
        assert!(extracted.vcredist_path.as_ref().is_some_and(|p| p.exists()));
    }
}
