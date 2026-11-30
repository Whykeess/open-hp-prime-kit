//! HP Prime file types, `.hpprgm` container inspection, and send-payload preparation.

use std::fmt;
use std::path::Path;
use thiserror::Error;

/// Maximum UTF-16 character length for a calculator-side file/variable name.
pub const MAX_CALC_NAME_CHARS: usize = 63;

/// Magic header for modern compiled/hybrid HP Prime G1/G2 `.hpprgm` files.
const MODERN_PRGM_MAGIC: [u8; 8] = [0x7C, 0x61, 0x8A, 0xB2, 0xFE, 0xFF, 0xFF, 0xFF];

/// Magic header for unpacked on-disk `.hpapp` metadata files (inside `.hpappdir`).
const RAW_APP_MAGIC: [u8; 8] = [0x7C, 0x61, 0x8A, 0xB2, 0xFF, 0xFF, 0xFF, 0xFF];

/// HP Prime variable/file type identifiers on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PrimeFileType {
    Settings = 0x00,
    Unknown1 = 0x01,
    App = 0x02,
    List = 0x03,
    Matrix = 0x04,
    Note = 0x05,
    Program = 0x06,
    AppNote = 0x07,
    AppProgram = 0x08,
    Complex = 0x09,
    Real = 0x0A,
    TestModeConfig = 0x0B,
    Unknown = 0xFF,
}

impl PrimeFileType {
    /// Convert a wire type byte into [`PrimeFileType`].
    pub fn from_byte(b: u8) -> Self {
        match b {
            0x00 => Self::Settings,
            0x01 => Self::Unknown1,
            0x02 => Self::App,
            0x03 => Self::List,
            0x04 => Self::Matrix,
            0x05 => Self::Note,
            0x06 => Self::Program,
            0x07 => Self::AppNote,
            0x08 => Self::AppProgram,
            0x09 => Self::Complex,
            0x0A => Self::Real,
            0x0B => Self::TestModeConfig,
            _ => Self::Unknown,
        }
    }

    /// Infer [`PrimeFileType`] from a filename extension (case-insensitive).
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "hpprgm" | "prgm" | "ppl" | "hpppl" | "txt" => Some(Self::Program),
            "hpapp" | "app" => Some(Self::App),
            "hplist" | "list" => Some(Self::List),
            "hpmatrix" | "matrix" => Some(Self::Matrix),
            "hpnote" | "note" => Some(Self::Note),
            "hpappnote" | "appnote" => Some(Self::AppNote),
            "hpappprgm" | "appprgm" => Some(Self::AppProgram),
            "hpcomplex" | "complex" => Some(Self::Complex),
            "hpreal" | "real" => Some(Self::Real),
            "hpsettings" | "settings" => Some(Self::Settings),
            "testmodeconfig" => Some(Self::TestModeConfig),
            _ => None,
        }
    }

    /// Infer [`PrimeFileType`] from a type name string (e.g. `"prgm"`, `"hpprgm"`, `"note"`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "settings" => Some(Self::Settings),
            "app" | "hpapp" => Some(Self::App),
            "list" | "hplist" => Some(Self::List),
            "matrix" | "hpmatrix" => Some(Self::Matrix),
            "note" | "hpnote" => Some(Self::Note),
            "prgm" | "program" | "hpprgm" => Some(Self::Program),
            "appnote" | "hpappnote" => Some(Self::AppNote),
            "appprgm" | "hpappprgm" => Some(Self::AppProgram),
            "complex" | "hpcomplex" => Some(Self::Complex),
            "real" | "hpreal" => Some(Self::Real),
            "testmodeconfig" => Some(Self::TestModeConfig),
            _ => None,
        }
    }

    /// Canonical file extension for saving this variable type (empty for Settings/TestModeConfig).
    pub fn extension(self) -> &'static str {
        match self {
            Self::Settings | Self::TestModeConfig => "",
            Self::Unknown1 | Self::Unknown => "bin",
            Self::App => "hpapp",
            Self::List => "hplist",
            Self::Matrix => "hpmatrix",
            Self::Note => "hpnote",
            Self::Program => "hpprgm",
            Self::AppNote => "hpappnote",
            Self::AppProgram => "hpappprgm",
            Self::Complex => "hpcomplex",
            Self::Real => "hpreal",
        }
    }
}

impl fmt::Display for PrimeFileType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Settings => "Settings",
            Self::Unknown1 => "Unknown(0x01)",
            Self::App => "App",
            Self::List => "List",
            Self::Matrix => "Matrix",
            Self::Note => "Note",
            Self::Program => "Program",
            Self::AppNote => "AppNote",
            Self::AppProgram => "AppProgram",
            Self::Complex => "Complex",
            Self::Real => "Real",
            Self::TestModeConfig => "TestModeConfig",
            Self::Unknown => "Unknown",
        };
        f.write_str(label)
    }
}

#[derive(Debug, Error)]
pub enum HpFileError {
    #[error("could not read file '{0}': {1}")]
    Io(String, #[source] std::io::Error),
    #[error("could not determine HP Prime file type for '{0}'; pass --type")]
    UnknownType(String),
    #[error("calculator file name cannot be empty")]
    EmptyName,
    #[error("calculator file name too long ({0} UTF-16 code units; limit is {MAX_CALC_NAME_CHARS} chars / 127 code units)")]
    NameTooLong(usize),
    #[error("failed to generate app icon: {0}")]
    IconGeneration(String),
}

/// Decoded container format detected inside a `.hpprgm` or HP file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerFormat {
    /// Compiled/hybrid `.hpprgm` header (`7C 61 8A B2 FE FF FF FF`, HP Prime OS 2.x).
    ModernCompiledPrgm { entry_name: Option<String> },
    /// Legacy Connectivity Kit `.hpprgm` wrapper (`0C 00 00 00 ... <u32 len> <utf16le>`).
    LegacyPrgmContainer,
    /// Raw UTF-16LE text (optionally prefixed by `FF FE` BOM).
    Utf16LeText { has_bom: bool },
    /// Plain UTF-8 source text.
    Utf8Text,
    /// Multi-part `.hpappdir` app bundle (`.hpapp` metadata + optional `.hpappnote` & `.hpappprgm`).
    AppBundle { has_note: bool, has_program: bool },
    /// Opaque binary payload (apps, matrices, settings, etc.).
    RawBinary,
}

impl ContainerFormat {
    /// Human-readable description of the detected container format.
    pub fn describe(&self) -> String {
        match self {
            Self::ModernCompiledPrgm { entry_name } => format!(
                "Modern .hpprgm (entry: {})",
                entry_name.as_deref().unwrap_or("none")
            ),
            Self::LegacyPrgmContainer => "Legacy .hpprgm wrapper".into(),
            Self::Utf16LeText { has_bom } => format!("UTF-16LE (BOM={has_bom})"),
            Self::Utf8Text => "UTF-8 source text".into(),
            Self::AppBundle {
                has_note,
                has_program,
            } => format!("HP Prime App bundle (.hpappdir, note={has_note}, program={has_program})"),
            Self::RawBinary => "Binary HP file".into(),
        }
    }
}

/// Offline inspection report for an HP Prime file.
#[derive(Debug, Clone)]
pub struct InspectedFile {
    pub calc_name: String,
    pub file_type: PrimeFileType,
    pub total_bytes: usize,
    pub format: ContainerFormat,
    /// Extracted PPL source text if the file contains UTF-16LE or UTF-8 source.
    pub extracted_source: Option<String>,
}

/// Decode bytes interpreted as UTF-16LE into a Rust `String` (stopping at embedded NUL if requested).
pub fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_string()
}

/// Encode a Rust string into UTF-16LE bytes (without BOM or trailing NUL).
pub fn encode_utf16le(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Validate and normalize a calculator-side file/program name.
pub fn normalize_calc_name(name: &str) -> Result<String, HpFileError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(HpFileError::EmptyName);
    }
    let truncated: String = trimmed.chars().take(MAX_CALC_NAME_CHARS).collect();
    let utf16_len = encode_utf16le(&truncated).len();
    if utf16_len > 255 {
        return Err(HpFileError::NameTooLong(utf16_len / 2));
    }
    Ok(truncated)
}

/// Inspect an on-disk HP Prime file or `.hpappdir` bundle (`.hpprgm`, `.hpapp`, `.hpappdir`, `.hpnote`, `.ppl`).
pub fn inspect_file(
    path: &Path,
    explicit_type: Option<PrimeFileType>,
) -> Result<InspectedFile, HpFileError> {
    if is_app_bundle_target(path, explicit_type) {
        let bundle = resolve_app_bundle(path)?;
        let calc_name = normalize_calc_name(&bundle.calc_name)?;
        return Ok(InspectedFile {
            calc_name,
            file_type: PrimeFileType::App,
            total_bytes: bundle.packed_bytes.len(),
            format: ContainerFormat::AppBundle {
                has_note: bundle.has_note,
                has_program: bundle.has_program,
            },
            extracted_source: bundle.extracted_source,
        });
    }

    let bytes = std::fs::read(path).map_err(|e| HpFileError::Io(path.display().to_string(), e))?;
    let file_type = explicit_type
        .or_else(|| {
            path.extension()
                .and_then(|e| e.to_str())
                .and_then(PrimeFileType::from_extension)
        })
        .unwrap_or(PrimeFileType::Unknown);

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Program");
    let calc_name = normalize_calc_name(stem)?;

    let (format, extracted_source) = analyze_bytes(&bytes, path);

    Ok(InspectedFile {
        calc_name,
        file_type,
        total_bytes: bytes.len(),
        format,
        extracted_source,
    })
}

fn analyze_bytes(bytes: &[u8], path: &Path) -> (ContainerFormat, Option<String>) {
    if bytes.starts_with(&MODERN_PRGM_MAGIC) {
        let entry_name = (bytes.len() >= 100)
            .then(|| decode_utf16le_until_nul(&bytes[68..bytes.len().min(132)]))
            .filter(|s| !s.is_empty());
        let source = extract_longest_utf16_source(bytes);
        return (ContainerFormat::ModernCompiledPrgm { entry_name }, source);
    }

    if bytes.len() >= 20 && bytes[0] == 0x0C && bytes[1..16].iter().all(|&b| b == 0) {
        let len = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;
        let payload = &bytes[20..bytes.len().min(20 + len)];
        return (
            ContainerFormat::LegacyPrgmContainer,
            Some(decode_utf16le(payload)),
        );
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if bytes.starts_with(&[0xFF, 0xFE]) {
        let body = &bytes[2..];
        let text = if matches!(ext.as_str(), "hpnote" | "hpappnote")
            || body.windows(4).any(|w| w == b"CSWD")
        {
            extract_note_text_utf16le(body)
        } else {
            decode_utf16le(body)
        };
        return (ContainerFormat::Utf16LeText { has_bom: true }, Some(text));
    }

    if !bytes.contains(&0)
        && matches!(
            ext.as_str(),
            "txt" | "ppl" | "hpppl" | "hpprgm" | "hpnote" | "hpappprgm" | "hpappnote"
        )
    {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return (ContainerFormat::Utf8Text, Some(text.to_string()));
        }
    }

    if matches!(ext.as_str(), "hpnote" | "hpappnote") {
        let text = extract_note_text_utf16le(bytes);
        if !text.is_empty() {
            return (ContainerFormat::Utf16LeText { has_bom: false }, Some(text));
        }
    }

    if looks_like_utf16le_text(bytes) {
        return (
            ContainerFormat::Utf16LeText { has_bom: false },
            Some(decode_utf16le(bytes)),
        );
    }

    (ContainerFormat::RawBinary, None)
}

/// Decode a UTF-16LE note body, stopping at the first `U+0000` NUL or trailing `CSWD` metadata.
fn extract_note_text_utf16le(bytes: &[u8]) -> String {
    let trimmed = if let Some(pos) = bytes.windows(4).position(|w| w == b"CSWD") {
        &bytes[..pos]
    } else {
        bytes
    };
    decode_utf16le_until_nul(trimmed)
}

fn decode_utf16le_until_nul(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn looks_like_utf16le_text(bytes: &[u8]) -> bool {
    if bytes.len() < 8 || !bytes.len().is_multiple_of(2) {
        return false;
    }
    let sample = &bytes[..bytes.len().min(256)];
    let ascii_pairs = sample
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|&&c| {
            c[1] == 0 && (c[0].is_ascii_graphic() || matches!(c[0], b' ' | b'\n' | b'\r' | b'\t'))
        })
        .count();
    ascii_pairs * 4 >= sample.len()
}

/// Find the main printable UTF-16LE PPL source block inside a modern `.hpprgm` container.
fn extract_longest_utf16_source(bytes: &[u8]) -> Option<String> {
    let mut best: Option<(usize, usize)> = None;
    for align in 0..2 {
        let mut i = 136usize.saturating_add(align);
        if i % 2 != align {
            i += 1;
        }
        while i + 1 < bytes.len() {
            // Start runs only on clean ASCII UTF-16LE (`hi == 0`) so binary headers aren't matched.
            if bytes[i + 1] == 0 && is_utf16le_source_char(bytes[i], 0) {
                let start = i;
                while i + 1 < bytes.len() && is_utf16le_source_char(bytes[i], bytes[i + 1]) {
                    i += 2;
                }
                let len = i - start;
                if len >= 32 && best.is_none_or(|(_, bl)| len > bl) {
                    best = Some((start, len));
                }
            }
            i += 2;
        }
    }
    best.map(|(start, len)| decode_utf16le(&bytes[start..start + len]))
}

fn is_utf16le_source_char(lo: u8, hi: u8) -> bool {
    let ch = u16::from_le_bytes([lo, hi]);
    if hi == 0 {
        lo.is_ascii_graphic() || matches!(lo, b' ' | b'\n' | b'\r' | b'\t')
    } else {
        // Common HP Prime Unicode blocks (Latin-1/Ext, Greek, Punctuation, Math, Arrows)
        // while excluding byte-swapped ASCII (hi in 0x01..=0x7F with lo == 0).
        !(lo == 0 && (0x01..=0x7F).contains(&hi)) && matches!(ch, 0x00A0..=0x04FF | 0x2000..=0x27FF)
    }
}

/// Prepared calculator file payload ready for USB transmission (`CMD_PRIME_RECV_FILE = 0xF7`).
#[derive(Debug, Clone)]
pub struct PreparedSendFile {
    pub calc_name: String,
    pub file_type: PrimeFileType,
    pub data: Vec<u8>,
}

/// Read a file from disk and prepare it for sending to the HP Prime.
///
/// - `.txt` / `.ppl` files (or when `convert_utf8_text` is true) are encoded as UTF-16LE program text.
/// - Binary/native `.hpprgm`, `.hpapp`, `.hpnote`, etc. are sent verbatim (with leading UTF-16LE BOM stripped on `PRGM`/`NOTE`, matching `libhpcalcs`).
pub fn prepare_file_for_send(
    path: &Path,
    override_name: Option<&str>,
    override_type: Option<PrimeFileType>,
    force_utf8_text: bool,
) -> Result<PreparedSendFile, HpFileError> {
    if is_app_bundle_target(path, override_type) {
        let bundle = resolve_app_bundle(path)?;
        let raw_name = override_name.unwrap_or(&bundle.calc_name);
        let calc_name = normalize_calc_name(raw_name)?;
        return Ok(PreparedSendFile {
            calc_name,
            file_type: override_type.unwrap_or(PrimeFileType::App),
            data: bundle.packed_bytes,
        });
    }

    let raw = std::fs::read(path).map_err(|e| HpFileError::Io(path.display().to_string(), e))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let file_type = override_type
        .or_else(|| PrimeFileType::from_extension(&ext))
        .ok_or_else(|| HpFileError::UnknownType(path.display().to_string()))?;

    let raw_name = override_name
        .map(str::to_string)
        .or_else(|| {
            if matches!(
                file_type,
                PrimeFileType::Settings | PrimeFileType::TestModeConfig
            ) {
                path.file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            } else {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            }
        })
        .ok_or(HpFileError::EmptyName)?;
    let calc_name = normalize_calc_name(&raw_name)?;

    let data = if force_utf8_text || matches!(ext.as_str(), "txt" | "ppl") {
        let text = if raw.starts_with(&[0xFF, 0xFE]) {
            decode_utf16le(&raw[2..])
        } else {
            String::from_utf8_lossy(&raw).into_owned()
        };
        encode_utf16le(&text)
    } else if matches!(
        file_type,
        PrimeFileType::Program | PrimeFileType::Note | PrimeFileType::AppProgram
    ) {
        extract_source_or_raw_payload(raw, path).0
    } else {
        raw
    };

    Ok(PreparedSendFile {
        calc_name,
        file_type,
        data,
    })
}

fn extract_source_or_raw_payload(raw: Vec<u8>, path: &Path) -> (Vec<u8>, Option<String>) {
    let (fmt, extracted) = analyze_bytes(&raw, path);
    let payload = match (fmt, extracted.as_ref()) {
        (
            ContainerFormat::ModernCompiledPrgm { .. }
            | ContainerFormat::LegacyPrgmContainer
            | ContainerFormat::Utf8Text,
            Some(src),
        ) => encode_utf16le(src),
        _ if raw.starts_with(&[0xFF, 0xFE]) => raw[2..].to_vec(),
        _ => raw,
    };
    (payload, extracted)
}

struct ResolvedAppBundle {
    calc_name: String,
    packed_bytes: Vec<u8>,
    has_note: bool,
    has_program: bool,
    extracted_source: Option<String>,
}

fn is_already_packed_wire_app(raw: &[u8]) -> bool {
    if raw.len() < 12 || raw.starts_with(&RAW_APP_MAGIC) {
        return false;
    }
    let l1 = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    4 + l1 <= raw.len() && raw[4..].starts_with(&RAW_APP_MAGIC)
}

fn is_app_bundle_target(path: &Path, explicit_type: Option<PrimeFileType>) -> bool {
    if path.is_dir() {
        return true;
    }
    if let Some(t) = explicit_type {
        if t != PrimeFileType::App {
            return false;
        }
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "hpapp" | "app") {
        return false;
    }
    std::fs::read(path)
        .map(|bytes| !is_already_packed_wire_app(&bytes))
        .unwrap_or(false)
}

fn ensure_utf16le_nul(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.is_empty() {
        return bytes;
    }
    if !bytes.len().is_multiple_of(2) {
        bytes.push(0);
    }
    if !bytes.ends_with(&[0x00, 0x00]) {
        bytes.extend_from_slice(&[0x00, 0x00]);
    }
    bytes
}

fn locate_app_entry(path: &Path) -> Result<(std::path::PathBuf, String), HpFileError> {
    if path.is_dir() {
        let dir_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("App");
        let direct = path.join(format!("{dir_stem}.hpapp"));
        if direct.is_file() {
            return Ok((direct, dir_stem.to_string()));
        }
        let mut found: Option<std::path::PathBuf> = None;
        let entries =
            std::fs::read_dir(path).map_err(|e| HpFileError::Io(path.display().to_string(), e))?;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("hpapp"))
            {
                found = Some(p);
                break;
            }
        }
        let app_file = found.ok_or_else(|| HpFileError::UnknownType(path.display().to_string()))?;
        let stem = app_file
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(dir_stem)
            .to_string();
        return Ok((app_file, stem));
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or(HpFileError::EmptyName)?
        .to_string();
    Ok((path.to_path_buf(), stem))
}

fn resolve_app_bundle(path: &Path) -> Result<ResolvedAppBundle, HpFileError> {
    let (app_path, calc_name) = locate_app_entry(path)?;
    let app_bytes =
        std::fs::read(&app_path).map_err(|e| HpFileError::Io(app_path.display().to_string(), e))?;

    if is_already_packed_wire_app(&app_bytes) {
        return Ok(ResolvedAppBundle {
            calc_name,
            packed_bytes: app_bytes,
            has_note: false,
            has_program: false,
            extracted_source: None,
        });
    }

    let parent = app_path.parent().unwrap_or_else(|| Path::new("."));
    let note_path = parent.join(format!("{calc_name}.hpappnote"));
    let note_bytes = if note_path.is_file() {
        let raw = std::fs::read(&note_path)
            .map_err(|e| HpFileError::Io(note_path.display().to_string(), e))?;
        let (payload, _) = extract_source_or_raw_payload(raw, &note_path);
        ensure_utf16le_nul(payload)
    } else {
        Vec::new()
    };

    let prgm_path = parent.join(format!("{calc_name}.hpappprgm"));
    let (prgm_bytes, extracted_source) = if prgm_path.is_file() {
        let raw = std::fs::read(&prgm_path)
            .map_err(|e| HpFileError::Io(prgm_path.display().to_string(), e))?;
        let (payload, extracted) = extract_source_or_raw_payload(raw, &prgm_path);
        (ensure_utf16le_nul(payload), extracted)
    } else {
        (Vec::new(), None)
    };

    let mut extra_entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(parent) {
        let mut paths: Vec<std::path::PathBuf> = read_dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        for extra in paths {
            let Some(fname) = extra.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if fname.starts_with('.') {
                continue;
            }
            let lower = fname.to_ascii_lowercase();
            let app_lower = format!("{}.hpapp", calc_name.to_ascii_lowercase());
            let note_lower = format!("{}.hpappnote", calc_name.to_ascii_lowercase());
            let prgm_lower = format!("{}.hpappprgm", calc_name.to_ascii_lowercase());
            if lower == app_lower || lower == note_lower || lower == prgm_lower {
                continue;
            }
            let raw_extra = std::fs::read(&extra)
                .map_err(|e| HpFileError::Io(extra.display().to_string(), e))?;
            let mut fname_utf16 = encode_utf16le(fname);
            fname_utf16.extend_from_slice(&[0x00, 0x00]);
            extra_entries.push((fname_utf16, raw_extra));
        }
    }

    let extra_bytes_len: usize = extra_entries
        .iter()
        .map(|(n, b)| 4 + n.len() + b.len())
        .sum();
    let mut packed = Vec::with_capacity(
        12 + app_bytes.len() + note_bytes.len() + prgm_bytes.len() + extra_bytes_len,
    );
    packed.extend_from_slice(&(app_bytes.len() as u32).to_be_bytes());
    packed.extend_from_slice(&app_bytes);
    packed.extend_from_slice(&(note_bytes.len() as u32).to_be_bytes());
    packed.extend_from_slice(&note_bytes);
    packed.extend_from_slice(&(prgm_bytes.len() as u32).to_be_bytes());
    packed.extend_from_slice(&prgm_bytes);
    for (fname_utf16, raw_extra) in extra_entries {
        let entry_len = (fname_utf16.len() + raw_extra.len()) as u32;
        packed.extend_from_slice(&entry_len.to_be_bytes());
        packed.extend_from_slice(&fname_utf16);
        packed.extend_from_slice(&raw_extra);
    }

    Ok(ResolvedAppBundle {
        calc_name,
        packed_bytes: packed,
        has_note: !note_bytes.is_empty(),
        has_program: !prgm_bytes.is_empty(),
        extracted_source,
    })
}

/// Build the output filename for a variable entry received from the calculator.
pub fn output_filename_for(calc_name: &str, file_type: PrimeFileType) -> String {
    let sanitized: String = calc_name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' => '_',
            other => other,
        })
        .collect();
    let ext = file_type.extension();
    if ext.is_empty() || sanitized.ends_with(&format!(".{ext}")) {
        sanitized
    } else {
        format!("{sanitized}.{ext}")
    }
}

/// Static syntax finding returned by [`lint_ppl_source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PplLintIssue {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for PplLintIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Check HP PPL source text for common on-device compile pitfalls before sending.
///
/// Catches `LOCAL` declarations placed after executable statements, C-style boolean/equality
/// operators (`!=`, `&&`, `||`), and unbalanced `BEGIN`/`THEN`/`DO` vs `END` blocks.
pub fn lint_ppl_source(source: &str) -> Vec<PplLintIssue> {
    let mut issues = Vec::new();
    let mut in_fn = false;
    let mut saw_exec = false;
    let mut depth: isize = 0;

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = strip_ppl_comments_and_strings(raw_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if trimmed.contains("!=") || trimmed.contains("&&") || trimmed.contains("||") {
            issues.push(PplLintIssue {
                line: line_no,
                message: "use HP PPL operators (<> / ≠, AND, OR) instead of !=, &&, ||".into(),
            });
        }

        let words = tokenize_upper_words(&stripped);
        let starts_local = words.first().is_some_and(|w| w == "LOCAL");
        if starts_local {
            if in_fn && saw_exec {
                issues.push(PplLintIssue {
                    line: line_no,
                    message: "LOCAL must be declared at the top of BEGIN before any statements"
                        .into(),
                });
            }
            continue;
        }

        let opens = words
            .iter()
            .filter(|w| matches!(w.as_str(), "BEGIN" | "THEN" | "DO" | "CASE"))
            .count() as isize;
        let closes = words.iter().filter(|w| w.as_str() == "END").count() as isize;

        if !in_fn && words.iter().any(|w| w == "BEGIN") {
            in_fn = true;
            saw_exec = false;
        } else if in_fn {
            let only_end = words.iter().all(|w| w == "END");
            if !only_end {
                saw_exec = true;
            }
        }

        depth += opens - closes;
        if depth < 0 {
            issues.push(PplLintIssue {
                line: line_no,
                message: "unmatched END statement".into(),
            });
            depth = 0;
            in_fn = false;
        } else if depth == 0 {
            in_fn = false;
            saw_exec = false;
        }
    }

    if depth > 0 {
        issues.push(PplLintIssue {
            line: source.lines().count().max(1),
            message: format!("unclosed block ({depth} missing END statement(s))"),
        });
    }

    issues
}

fn strip_ppl_comments_and_strings(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_string = false;
                }
            }
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(' ');
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            break;
        }
        out.push(c);
    }
    out
}

fn tokenize_upper_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            cur.push(c.to_ascii_uppercase());
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Template 124-byte custom HP Prime `.hpapp` metadata header (`RAW_APP_MAGIC` prefix followed by
/// default app settings slots observed in minimal custom HP Prime app backups).
const MINIMAL_RAW_APP_HEADER: [u8; 124] = [
    0x7c, 0x61, 0x8a, 0xb2, 0xff, 0xff, 0xff, 0xff, 0x01, 0x00, 0x01, 0x00, 0x08, 0x00, 0x00, 0x00,
    0x85, 0xff, 0x7f, 0x00, 0x14, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x85, 0xff, 0xbf, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x85, 0xff, 0xff, 0x00, 0x02, 0x00, 0x00, 0x00,
    0x08, 0x00, 0x00, 0x00, 0x85, 0xff, 0x3f, 0x01, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00,
    0x85, 0xff, 0x7f, 0x01, 0x04, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x85, 0xff, 0xbf, 0x01,
    0x00, 0x00, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x85, 0xff, 0xff, 0x01, 0x01, 0x00, 0x00, 0x00,
    0x10, 0x00, 0x00, 0x00, 0x14, 0x00, 0x00, 0x00, 0x1e, 0x06, 0x09, 0x05, 0x0c, 0x00, 0x00, 0x00,
    0x08, 0x00, 0x00, 0x00, 0x05, 0x06, 0x49, 0x00, 0x00, 0x00, 0x00, 0x00,
];

const APP_TEMPLATE_ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");

/// Scaffold a runnable `<name>.hpappdir` folder ready to edit or send with `hp-prime-native send`.
pub fn scaffold_app_bundle(
    output_dir: &Path,
    name: &str,
) -> Result<std::path::PathBuf, HpFileError> {
    let clean_name = normalize_calc_name(name)?;
    let app_dir = output_dir.join(format!("{clean_name}.hpappdir"));
    std::fs::create_dir_all(&app_dir)
        .map_err(|e| HpFileError::Io(app_dir.display().to_string(), e))?;

    let app_path = app_dir.join(format!("{clean_name}.hpapp"));
    std::fs::write(&app_path, MINIMAL_RAW_APP_HEADER)
        .map_err(|e| HpFileError::Io(app_path.display().to_string(), e))?;

    let note_text = format!(
        "{clean_name}\n\nOpen Shift+Apps (Info) to view app notes.\nEdit {clean_name}.hpappprgm and send the .hpappdir folder."
    );
    let note_path = app_dir.join(format!("{clean_name}.hpappnote"));
    std::fs::write(&note_path, ensure_utf16le_nul(encode_utf16le(&note_text)))
        .map_err(|e| HpFileError::Io(note_path.display().to_string(), e))?;

    let prgm_source = format!(
        "#pragma mode( separator(.,;) integer(h32) )\n\nEXPORT START()\nBEGIN\n  LOCAL bg, fg, ev;\n  bg := RGB(17, 24, 39);\n  fg := RGB(56, 189, 248);\n  RECT_P(G0, 0, 0, 319, 239, bg, bg);\n  TEXTOUT_P(\"{clean_name}\", G0, 20, 40, 4, fg);\n  TEXTOUT_P(\"Tap screen or press Esc to exit\", G0, 20, 90, 2, RGB(226, 232, 240));\n  ev := WAIT(-1);\nEND;\n"
    );
    let prgm_path = app_dir.join(format!("{clean_name}.hpappprgm"));
    let mut prgm_bytes = vec![0xFF, 0xFE];
    prgm_bytes.extend_from_slice(&encode_utf16le(&prgm_source));
    prgm_bytes.extend_from_slice(&[0x00, 0x00]);
    std::fs::write(&prgm_path, prgm_bytes)
        .map_err(|e| HpFileError::Io(prgm_path.display().to_string(), e))?;

    let icon_img = image::load_from_memory(APP_TEMPLATE_ICON_PNG)
        .map_err(|e| HpFileError::IconGeneration(e.to_string()))?
        .into_rgba8();
    // HP Prime .hpappdir icons ship as 73x74 RGBA PNGs (the calculator writes a 37x38 copy on round-trip).
    let resized = image::imageops::resize(&icon_img, 73, 74, image::imageops::FilterType::Lanczos3);
    let icon_path = app_dir.join("icon.png");
    resized
        .save(&icon_path)
        .map_err(|e| HpFileError::IconGeneration(e.to_string()))?;

    Ok(app_dir)
}

/// Extract editable UTF-8 text or HP PPL source from an in-memory variable payload received from
/// the calculator (strips leading `FF FE` BOM, truncates `.hpnote` / `.hpappnote` before `NUL`
/// or `CSWD` metadata trailers, or extracts source from `.hpprgm` containers).
pub fn extract_source_text(bytes: &[u8], file_type: PrimeFileType) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    if matches!(file_type, PrimeFileType::Note | PrimeFileType::AppNote) {
        let stripped = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
        if stripped.len() >= 2 {
            let decoded = extract_note_text_utf16le(stripped);
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    let dummy = Path::new(match file_type {
        PrimeFileType::Program | PrimeFileType::AppProgram => "item.hpprgm",
        PrimeFileType::Note | PrimeFileType::AppNote => "item.hpnote",
        _ => "item.bin",
    });
    let (_, extracted) = analyze_bytes(bytes, dummy);
    extracted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_compiled_prgm_header_and_extracts_source() {
        let dir = std::env::temp_dir().join("hp_prime_native_modern_prgm_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("DemoModern.hpprgm");

        // Build a synthetic MODERN_PRGM_MAGIC container: 68B header + UTF-16LE entry name at [68..132]
        // + padding to offset 136 + UTF-16LE PPL source block.
        let mut blob = vec![0u8; 136];
        blob[..8].copy_from_slice(&MODERN_PRGM_MAGIC);
        let entry = encode_utf16le("Main");
        blob[68..68 + entry.len()].copy_from_slice(&entry);
        let src_text = "EXPORT DemoMain()\nBEGIN\n  MSGBOX(\"Hi\");\nEND;\n";
        blob.extend_from_slice(&encode_utf16le(src_text));
        std::fs::write(&path, &blob).unwrap();

        let info = inspect_file(&path, None).expect("inspect synthetic modern .hpprgm");
        assert_eq!(info.calc_name, "DemoModern");
        assert_eq!(info.file_type, PrimeFileType::Program);
        assert_eq!(info.total_bytes, blob.len());
        assert_eq!(
            info.format,
            ContainerFormat::ModernCompiledPrgm {
                entry_name: Some("Main".to_string())
            }
        );
        assert_eq!(info.extracted_source.as_deref(), Some(src_text));

        let prepared = prepare_file_for_send(&path, None, None, false).expect("prepare send");
        assert_eq!(prepared.calc_name, "DemoModern");
        assert_eq!(decode_utf16le(&prepared.data), src_text);
    }

    #[test]
    fn packs_hpappdir_bundle_for_wire_send_and_accepts_wire_passthrough() {
        let root = std::env::temp_dir().join("hp_prime_native_hpappdir_test");
        let appdir = root.join("DemoApp.hpappdir");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&appdir).unwrap();

        let mut app_bin = RAW_APP_MAGIC.to_vec();
        app_bin.extend_from_slice(&[0x01, 0x00, 0x01, 0x00, 0xAA, 0xBB]);
        std::fs::write(appdir.join("DemoApp.hpapp"), &app_bin).unwrap();
        let mut note_utf16 = encode_utf16le("hi");
        note_utf16.extend_from_slice(&[0, 0]);
        std::fs::write(appdir.join("DemoApp.hpappnote"), &note_utf16).unwrap();
        let mut prgm_bom = vec![0xFF, 0xFE];
        prgm_bom.extend_from_slice(&encode_utf16le("EXPORT F()\nBEGIN\nEND;"));
        std::fs::write(appdir.join("DemoApp.hpappprgm"), &prgm_bom).unwrap();

        let from_dir = prepare_file_for_send(&appdir, None, None, false).unwrap();
        let from_file =
            prepare_file_for_send(&appdir.join("DemoApp.hpapp"), None, None, false).unwrap();
        assert_eq!(from_dir.calc_name, "DemoApp");
        assert_eq!(from_dir.file_type, PrimeFileType::App);
        assert_eq!(from_dir.data, from_file.data);

        // Verify exact 3-part wire framing matching calculator backups
        let d = &from_dir.data;
        let l1 = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize;
        assert_eq!(l1, app_bin.len());
        assert_eq!(&d[4..4 + l1], &app_bin[..]);
        let l2 = u32::from_be_bytes([d[4 + l1], d[5 + l1], d[6 + l1], d[7 + l1]]) as usize;
        assert_eq!(l2, note_utf16.len());
        let off3 = 8 + l1 + l2;
        let l3 = u32::from_be_bytes([d[off3], d[off3 + 1], d[off3 + 2], d[off3 + 3]]) as usize;
        assert!(d[off3 + 4..].ends_with(&[0x00, 0x00]));
        assert_eq!(d.len(), off3 + 4 + l3);

        // Wire-backed-up .hpapp passes through unchanged
        let wire_path = root.join("BackedUp.hpapp");
        std::fs::write(&wire_path, d).unwrap();
        let passthrough = prepare_file_for_send(&wire_path, None, None, false).unwrap();
        assert_eq!(passthrough.data, *d);
    }

    #[test]
    fn strips_utf16_bom_for_program_and_encodes_ppl() {
        let dir = std::env::temp_dir().join("hp_prime_native_hpfile_test");
        let _ = std::fs::create_dir_all(&dir);
        let ppl_path = dir.join("Hello.ppl");
        std::fs::write(&ppl_path, "EXPORT Hello()\nBEGIN\nEND;\n").unwrap();

        let prepared = prepare_file_for_send(&ppl_path, None, None, false).unwrap();
        assert_eq!(prepared.file_type, PrimeFileType::Program);
        assert_eq!(
            decode_utf16le(&prepared.data),
            "EXPORT Hello()\nBEGIN\nEND;\n"
        );

        let bom_prgm = dir.join("BomTest.hpprgm");
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend_from_slice(&encode_utf16le("EXPORT A()\nBEGIN\nEND;"));
        std::fs::write(&bom_prgm, &bytes).unwrap();
        let prep_bom = prepare_file_for_send(&bom_prgm, None, None, false).unwrap();
        assert!(!prep_bom.data.starts_with(&[0xFF, 0xFE]));
        assert_eq!(decode_utf16le(&prep_bom.data), "EXPORT A()\nBEGIN\nEND;");
    }

    #[test]
    fn converts_utf8_app_program_and_note_inside_hpappdir() {
        let root = std::env::temp_dir().join("hp_prime_native_utf8_appdir_test");
        let appdir = root.join("Utf8App.hpappdir");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&appdir).unwrap();

        std::fs::write(appdir.join("Utf8App.hpapp"), MINIMAL_RAW_APP_HEADER).unwrap();
        std::fs::write(appdir.join("Utf8App.hpappnote"), "Formula v=i*R\n").unwrap();
        std::fs::write(
            appdir.join("Utf8App.hpappprgm"),
            "EXPORT START()\nBEGIN\n  MSGBOX(\"ok\");\nEND;\n",
        )
        .unwrap();

        let info = inspect_file(&appdir, None).unwrap();
        assert_eq!(
            info.format,
            ContainerFormat::AppBundle {
                has_note: true,
                has_program: true
            }
        );

        let prepared = prepare_file_for_send(&appdir, None, None, false).unwrap();
        let d = &prepared.data;
        let l1 = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize;
        let l2 = u32::from_be_bytes([d[4 + l1], d[5 + l1], d[6 + l1], d[7 + l1]]) as usize;
        let off3 = 8 + l1 + l2;
        let l3 = u32::from_be_bytes([d[off3], d[off3 + 1], d[off3 + 2], d[off3 + 3]]) as usize;

        assert_eq!(decode_utf16le(&d[8 + l1..8 + l1 + l2]), "Formula v=i*R\n");
        assert_eq!(
            decode_utf16le(&d[off3 + 4..off3 + 4 + l3]),
            "EXPORT START()\nBEGIN\n  MSGBOX(\"ok\");\nEND;\n"
        );
    }

    #[test]
    fn ppl_linter_catches_common_mistakes_and_accepts_valid_code() {
        let good = "#pragma mode( separator(.,;) integer(h32) )\nEXPORT F()\nBEGIN\n  LOCAL x, y;\n  x := 1;\n  IF x <> 0 THEN\n    y := 2;\n  END;\nEND;\n";
        assert!(lint_ppl_source(good).is_empty());

        let bad = "EXPORT Bad()\nBEGIN\n  LOCAL a;\n  a := 1;\n  IF a != 2 THEN\n    LOCAL b;\n    b := 3;\nEND;\n";
        let issues = lint_ppl_source(bad);
        assert!(issues.iter().any(|i| i.message.contains("!=, &&, ||")));
        assert!(issues.iter().any(|i| i.message.contains("LOCAL")));
        assert!(issues.iter().any(|i| i.message.contains("unclosed block")));
    }

    #[test]
    fn scaffolds_valid_hpappdir_bundle() {
        let root = std::env::temp_dir().join("hp_prime_native_scaffold_test");
        let _ = std::fs::remove_dir_all(&root);
        let appdir = scaffold_app_bundle(&root, "MyApp").unwrap();
        assert!(appdir.join("MyApp.hpapp").is_file());
        assert!(appdir.join("MyApp.hpappnote").is_file());
        assert!(appdir.join("MyApp.hpappprgm").is_file());
        let icon_path = appdir.join("icon.png");
        assert!(icon_path.is_file());
        let img = image::open(&icon_path).expect("decode scaffolded icon.png");
        assert_eq!((img.width(), img.height()), (73, 74));
        assert_eq!(img.color(), image::ColorType::Rgba8);

        let prepared = prepare_file_for_send(&appdir, None, None, false).unwrap();
        assert_eq!(prepared.calc_name, "MyApp");
        assert_eq!(prepared.file_type, PrimeFileType::App);
    }

    #[test]
    fn strips_cswd_trailer_from_hpnote_and_supports_hpppl() {
        let dir = std::env::temp_dir().join("hp_prime_native_cswd_note_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut note_bytes = vec![0xFF, 0xFE];
        note_bytes.extend_from_slice(&encode_utf16le("Calc Note"));
        note_bytes.extend_from_slice(&[0x00, 0x00]);
        note_bytes.extend_from_slice(b"CSWD110\x01\x02\x03");

        let extracted = extract_source_text(&note_bytes, PrimeFileType::Note).unwrap();
        assert_eq!(extracted, "Calc Note");

        let note_path = dir.join("Study.hpnote");
        std::fs::write(&note_path, &note_bytes).unwrap();
        let inspected = inspect_file(&note_path, None).unwrap();
        assert_eq!(inspected.extracted_source.as_deref(), Some("Calc Note"));

        let hpppl_path = dir.join("Solver.hpppl");
        std::fs::write(&hpppl_path, "EXPORT Solve()\nBEGIN\nEND;\n").unwrap();
        let prepared = prepare_file_for_send(&hpppl_path, None, None, false).unwrap();
        assert_eq!(prepared.file_type, PrimeFileType::Program);
        assert_eq!(
            decode_utf16le(&prepared.data),
            "EXPORT Solve()\nBEGIN\nEND;\n"
        );
    }
}
