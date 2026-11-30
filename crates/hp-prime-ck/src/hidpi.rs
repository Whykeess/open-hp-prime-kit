use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};

/// Parse a user-supplied scale (`"1.5"`, `"2"`, `"150%"`, `"200"`) into Wine `LogPixels` DPI `[72, 480]`.
pub fn parse_scale_to_dpi(raw: &str) -> Result<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Empty scale value");
    }

    let factor: f64 = if let Some(pct) = trimmed.strip_suffix('%') {
        pct.trim()
            .parse::<f64>()
            .with_context(|| format!("Invalid percentage scale '{}'", raw))?
            / 100.0
    } else {
        let num = trimmed
            .parse::<f64>()
            .with_context(|| format!("Invalid scale '{}'", raw))?;
        if num > 10.0 {
            num / 100.0
        } else {
            num
        }
    };

    if !factor.is_finite() {
        bail!("Invalid scale '{}'", raw);
    }
    let dpi = (96.0 * factor + 0.5).floor() as i64;
    if !(72..=480).contains(&dpi) {
        bail!(
            "Scale '{}' maps to {} DPI, which is outside valid range [72, 480]",
            raw,
            dpi
        );
    }
    Ok(dpi as u32)
}

/// Parse `system_profiler SPDisplaysDataType` output to determine the highest display backing scale.
pub fn parse_system_profiler_scale(output: &str) -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut last_pixel_width: Option<f64> = None;
    let mut saw_retina = false;

    for line in output.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Resolution:") {
            if rest.contains("Retina") {
                saw_retina = true;
            }
            if let Some(w) = parse_first_dimension(rest) {
                last_pixel_width = Some(w);
            }
        } else if let Some(rest) = t.strip_prefix("UI Looks like:") {
            if let (Some(px_w), Some(pt_w)) = (last_pixel_width, parse_first_dimension(rest)) {
                if pt_w > 0.0 {
                    let ratio = px_w / pt_w;
                    if (0.75..=4.0).contains(&ratio) {
                        best = Some(best.map_or(ratio, |b| b.max(ratio)));
                    }
                }
            }
        }
    }

    if best.is_none() && saw_retina {
        return Some(2.0);
    }
    best
}

fn parse_first_dimension(s: &str) -> Option<f64> {
    let tok = s.split_whitespace().next()?;
    tok.parse::<f64>().ok()
}

/// Detect the effective Wine `LogPixels` DPI from `HPCK_SCALE`, persisted `scale_file`, or macOS display scale.
pub fn detect_dpi(scale_file: &Path, env_scale: Option<&str>) -> u32 {
    if let Some(env_val) = env_scale.filter(|s| !s.trim().is_empty()) {
        if !env_val.eq_ignore_ascii_case("auto") {
            if let Ok(dpi) = parse_scale_to_dpi(env_val) {
                return dpi;
            }
        }
    } else if let Ok(saved) = std::fs::read_to_string(scale_file) {
        let saved = saved.trim();
        if !saved.is_empty() && !saved.eq_ignore_ascii_case("auto") {
            if let Ok(dpi) = parse_scale_to_dpi(saved) {
                return dpi;
            }
        }
    }

    if let Ok(out) = Command::new("system_profiler")
        .arg("SPDisplaysDataType")
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(scale) = parse_system_profiler_scale(&text) {
                let dpi = (96.0 * scale + 0.5).floor() as u32;
                return dpi.clamp(72, 480);
            }
        }
    }

    96
}

/// Persist `--scale` (`"auto"` clears the override) and return the resulting DPI.
pub fn set_scale(scale_file: &Path, value: &str) -> Result<u32> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        let _ = std::fs::remove_file(scale_file);
        return Ok(detect_dpi(scale_file, None));
    }

    let dpi = parse_scale_to_dpi(trimmed)?;
    if let Some(parent) = scale_file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(scale_file, format!("{}\n", trimmed))?;
    Ok(dpi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_parse_scale_to_dpi_variants() {
        assert_eq!(parse_scale_to_dpi("2").unwrap(), 192);
        assert_eq!(parse_scale_to_dpi("1.5").unwrap(), 144);
        assert_eq!(parse_scale_to_dpi("150%").unwrap(), 144);
        assert_eq!(parse_scale_to_dpi("200").unwrap(), 192);

        assert!(parse_scale_to_dpi("0").is_err());
        assert!(parse_scale_to_dpi("10%").is_err());
        assert!(parse_scale_to_dpi("900%").is_err());
        assert!(parse_scale_to_dpi("abc").is_err());
    }

    #[test]
    fn test_parse_system_profiler_retina_scale() {
        let sample = "\
Graphics/Displays:
    Apple M3 Pro:
      Displays:
        Built-in Liquid Retina XDR Display:
          Resolution: 3024 x 1964 Retina
          UI Looks like: 1512 x 982 @ 120.00Hz
";
        assert_eq!(parse_system_profiler_scale(sample), Some(2.0));
    }

    #[test]
    fn test_set_scale_persists_and_auto_clears() {
        let dir = tempdir().unwrap();
        let scale_file = dir.path().join("scale");

        let dpi = set_scale(&scale_file, "150%").unwrap();
        assert_eq!(dpi, 144);
        assert_eq!(std::fs::read_to_string(&scale_file).unwrap().trim(), "150%");

        set_scale(&scale_file, "auto").unwrap();
        assert!(!scale_file.exists());
    }
}
