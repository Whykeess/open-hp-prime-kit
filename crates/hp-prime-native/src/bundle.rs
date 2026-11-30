//! Package `hp-prime-native` as a standalone macOS `.app` bundle (`Open HP Prime Kit.app`).

use anyhow::{Context, Result};
use plist::Value;
use std::fs;
use std::path::{Path, PathBuf};

const APP_ICON_ICNS: &[u8] = include_bytes!("../assets/AppIcon.icns");

/// Create a standalone native macOS `.app` bundle at `output_dir/Open HP Prime Kit.app`
/// using `exe_path` (defaults to current executable).
pub fn build_native_app_bundle(output_dir: &Path, exe_path: Option<&Path>) -> Result<PathBuf> {
    let source_exe = match exe_path {
        Some(p) => p.to_path_buf(),
        None => std::env::current_exe().context("resolve current executable path")?,
    };

    let app_dir = output_dir.join("Open HP Prime Kit.app");
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources_dir = contents.join("Resources");

    if app_dir.exists() {
        fs::remove_dir_all(&app_dir)
            .with_context(|| format!("remove existing bundle {}", app_dir.display()))?;
    }
    fs::create_dir_all(&macos_dir)?;
    fs::create_dir_all(&resources_dir)?;

    let target_exe = macos_dir.join("hp-prime-native");
    fs::copy(&source_exe, &target_exe).with_context(|| {
        format!(
            "copy binary {} -> {}",
            source_exe.display(),
            target_exe.display()
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&target_exe)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&target_exe, perms)?;
    }

    let mut dict = plist::Dictionary::new();
    dict.insert(
        "CFBundleDevelopmentRegion".into(),
        Value::String("en".into()),
    );
    dict.insert(
        "CFBundleDisplayName".into(),
        Value::String("Open HP Prime Kit".into()),
    );
    dict.insert(
        "CFBundleExecutable".into(),
        Value::String("hp-prime-native".into()),
    );
    dict.insert(
        "CFBundleIdentifier".into(),
        Value::String("io.github.whykeess.open-hp-prime-kit".into()),
    );
    dict.insert(
        "CFBundleInfoDictionaryVersion".into(),
        Value::String("6.0".into()),
    );
    dict.insert(
        "CFBundleName".into(),
        Value::String("Open HP Prime Kit".into()),
    );
    dict.insert("CFBundlePackageType".into(), Value::String("APPL".into()));
    dict.insert(
        "CFBundleShortVersionString".into(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    dict.insert(
        "CFBundleVersion".into(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    dict.insert("NSHighResolutionCapable".into(), Value::Boolean(true));
    dict.insert(
        "CFBundleDocumentTypes".into(),
        Value::Array(vec![build_hp_doc_type()]),
    );

    let plist_path = contents.join("Info.plist");
    dict.insert(
        "CFBundleIconFile".into(),
        Value::String("AppIcon.icns".into()),
    );
    plist::to_file_xml(&plist_path, &Value::Dictionary(dict))
        .with_context(|| format!("write {}", plist_path.display()))?;

    let icon_path = resources_dir.join("AppIcon.icns");
    fs::write(&icon_path, APP_ICON_ICNS)
        .with_context(|| format!("write {}", icon_path.display()))?;

    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(&app_dir)
            .status()
            .context("run codesign on native app bundle")?;
        if !status.success() {
            anyhow::bail!("codesign failed with status {status}");
        }
    }

    Ok(app_dir)
}

fn build_hp_doc_type() -> Value {
    let mut doc = plist::Dictionary::new();
    doc.insert(
        "CFBundleTypeName".into(),
        Value::String("HP Prime File".into()),
    );
    doc.insert("CFBundleTypeRole".into(), Value::String("Viewer".into()));
    doc.insert(
        "CFBundleTypeExtensions".into(),
        Value::Array(vec![
            Value::String("hpprgm".into()),
            Value::String("hpapp".into()),
            Value::String("hpappdir".into()),
            Value::String("hpnote".into()),
            Value::String("hplist".into()),
            Value::String("hpmatrix".into()),
            Value::String("ppl".into()),
            Value::String("hpppl".into()),
        ]),
    );
    Value::Dictionary(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_macos_bundle_structure() {
        let root = std::env::temp_dir().join("hp_prime_native_bundle_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let fake_exe = root.join("fake-bin");
        fs::write(&fake_exe, b"#!/bin/sh\necho ok\n").unwrap();

        let app = build_native_app_bundle(&root, Some(&fake_exe)).unwrap();
        assert!(app.join("Contents/MacOS/hp-prime-native").exists());
        assert!(app.join("Contents/Resources/AppIcon.icns").exists());
        let plist_bytes = fs::read(app.join("Contents/Info.plist")).unwrap();
        let text = String::from_utf8_lossy(&plist_bytes);
        assert!(text.contains("Open HP Prime Kit"));
        assert!(text.contains("io.github.whykeess.open-hp-prime-kit"));
        assert!(text.contains("AppIcon.icns"));
        assert!(text.contains("hpprgm"));
        assert!(text.contains("hpppl"));
    }
}
