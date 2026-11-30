use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use plist::{Dictionary, Value};

use crate::burn;
use crate::msi_info;
use crate::ui::Logger;
use crate::wine::{self, DEFAULT_CK_SHA256, DEFAULT_CK_URL};

pub const APP_BUNDLE_NAME: &str = "HP Prime Connectivity Kit.app";

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub ck_installer: Option<PathBuf>,
    pub out_dir: PathBuf,
    pub install_app: bool,
}

/// Generate a macOS `Info.plist` for `HP Prime Connectivity Kit.app`.
pub fn generate_info_plist(version: &str) -> Result<Vec<u8>> {
    let mut dict = Dictionary::new();
    dict.insert(
        "CFBundleName".into(),
        Value::String("HP Prime Connectivity Kit".into()),
    );
    dict.insert(
        "CFBundleDisplayName".into(),
        Value::String("HP Prime Connectivity Kit".into()),
    );
    dict.insert(
        "CFBundleIdentifier".into(),
        Value::String("com.hp.prime.connectivitykit.wine".into()),
    );
    dict.insert("CFBundleVersion".into(), Value::String(version.to_string()));
    dict.insert(
        "CFBundleShortVersionString".into(),
        Value::String(version.to_string()),
    );
    dict.insert("CFBundlePackageType".into(), Value::String("APPL".into()));
    dict.insert(
        "CFBundleExecutable".into(),
        Value::String("hp-prime-ck".into()),
    );
    dict.insert(
        "CFBundleIconFile".into(),
        Value::String("AppIcon.icns".into()),
    );
    dict.insert(
        "LSMinimumSystemVersion".into(),
        Value::String("10.15".into()),
    );
    dict.insert("NSHighResolutionCapable".into(), Value::Boolean(true));

    let doc_types = ["hpprgm", "hpapp", "hpnote"]
        .into_iter()
        .map(|ext| {
            let mut d = Dictionary::new();
            d.insert(
                "CFBundleTypeName".into(),
                Value::String(format!("HP Prime .{}", ext)),
            );
            d.insert("CFBundleTypeRole".into(), Value::String("Editor".into()));
            d.insert(
                "CFBundleTypeExtensions".into(),
                Value::Array(vec![Value::String(ext.to_string())]),
            );
            Value::Dictionary(d)
        })
        .collect();
    dict.insert("CFBundleDocumentTypes".into(), Value::Array(doc_types));

    let mut buf = Vec::new();
    Value::Dictionary(dict).to_writer_xml(&mut buf)?;
    Ok(buf)
}

/// Copy the built `.app` bundle into `~/Applications/HP Prime Connectivity Kit.app`.
pub fn install_app_to_applications(app_bundle: &Path, log: &Logger) -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let apps_dir = PathBuf::from(home).join("Applications");
    fs::create_dir_all(&apps_dir)?;
    let dest = apps_dir.join(APP_BUNDLE_NAME);
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    let status = Command::new("ditto")
        .arg(app_bundle)
        .arg(&dest)
        .status()
        .context("Failed to run ditto to install .app bundle")?;
    if !status.success() {
        bail!(
            "ditto failed while copying {} to {}",
            app_bundle.display(),
            dest.display()
        );
    }
    log.info(&format!("Installed to {}", dest.display()));
    Ok(dest)
}

/// Build a self-contained `HP Prime Connectivity Kit.app` bundle inside `opts.out_dir`.
pub fn build_app(opts: &BuildOptions, log: &Logger) -> Result<PathBuf> {
    let build_root = PathBuf::from("build");
    let cache_dir = build_root.join("cache");
    fs::create_dir_all(&cache_dir)?;

    let app_dir = opts.out_dir.join(APP_BUNDLE_NAME);
    if app_dir.exists() {
        fs::remove_dir_all(&app_dir)?;
    }

    let contents_dir = app_dir.join("Contents");
    let macos_dir = contents_dir.join("MacOS");
    let resources_dir = contents_dir.join("Resources");
    let payload_dir = resources_dir.join("payload");
    let wine_dir = resources_dir.join("wine");
    let frameworks_dir = contents_dir.join("Frameworks");
    fs::create_dir_all(&macos_dir)?;
    fs::create_dir_all(&payload_dir)?;

    // 1. Resolve HP installer (.exe Burn bundle or .msi)
    let ck_sha = std::env::var("CK_SHA256")
        .ok()
        .unwrap_or_else(|| DEFAULT_CK_SHA256.to_string());
    let ck_installer = match &opts.ck_installer {
        Some(path) => {
            if !path.exists() {
                bail!("CK installer not found: {}", path.display());
            }
            path.clone()
        }
        None => {
            let ck_url = std::env::var("CK_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_CK_URL.to_string());
            let name = ck_url.rsplit('/').next().unwrap_or("HP_Prime_CK.exe");
            let dest = cache_dir.join(name);
            wine::fetch_verified(&ck_url, &dest, &ck_sha, log)?;
            dest
        }
    };

    let ext = ck_installer
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let msi_dest = payload_dir.join("ConnectivityKit.msi");
    match ext.as_str() {
        "msi" => {
            log.log(&format!("Copying {}", ck_installer.display()));
            fs::copy(&ck_installer, &msi_dest)?;
        }
        "exe" => {
            log.log(&format!(
                "Unpacking WiX Burn installer {}...",
                ck_installer.display()
            ));
            burn::extract_burn_payloads(&ck_installer, &payload_dir)?;
        }
        _ => bail!("Unsupported installer type: {}", ck_installer.display()),
    }

    let version = msi_info::read_product_version(&msi_dest)?;
    fs::write(payload_dir.join("VERSION"), format!("{}\n", version))?;
    log.log(&format!("Connectivity Kit version: {}", version));

    let icns_path = resources_dir.join("AppIcon.icns");
    msi_info::extract_app_icon(&msi_dest, &icns_path)?;

    // 2. Prepare & patch portable Gcenx Wine
    wine::prepare_wine(&cache_dir, &wine_dir, Some(&frameworks_dir), log)?;

    // 3. Copy self binary into Contents/MacOS/hp-prime-ck
    let self_exe = std::env::current_exe().context("Cannot locate current executable")?;
    let target_exe = macos_dir.join("hp-prime-ck");
    fs::copy(&self_exe, &target_exe)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&target_exe)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&target_exe, perms)?;
    }

    // 4. Write Info.plist
    let plist_bytes = generate_info_plist(&version)?;
    let mut plist_file = File::create(contents_dir.join("Info.plist"))?;
    std::io::Write::write_all(&mut plist_file, &plist_bytes)?;

    // 5. Strip quarantine and ad-hoc codesign
    log.log("Stripping quarantine attributes and ad-hoc signing .app bundle...");
    let _ = Command::new("xattr").args(["-cr"]).arg(&app_dir).status();
    let sign_status = Command::new("codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(&app_dir)
        .status()
        .context("Failed to execute codesign")?;
    if !sign_status.success() {
        bail!("Ad-hoc codesign failed for {}", app_dir.display());
    }

    log.log(&format!("Built {}", app_dir.display()));
    if opts.install_app {
        install_app_to_applications(&app_dir, log)?;
    }
    Ok(app_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_generate_info_plist_contains_required_keys() {
        let bytes = generate_info_plist("2.4.2").unwrap();
        let val = Value::from_reader(Cursor::new(&bytes)).unwrap();
        let dict = val.as_dictionary().unwrap();
        assert_eq!(
            dict.get("CFBundleExecutable").and_then(|v| v.as_string()),
            Some("hp-prime-ck")
        );
        assert_eq!(
            dict.get("CFBundleIconFile").and_then(|v| v.as_string()),
            Some("AppIcon.icns")
        );
        assert_eq!(
            dict.get("NSHighResolutionCapable")
                .and_then(|v| v.as_boolean()),
            Some(true)
        );
        assert_eq!(
            dict.get("CFBundleShortVersionString")
                .and_then(|v| v.as_string()),
            Some("2.4.2")
        );
        let doc_types = dict
            .get("CFBundleDocumentTypes")
            .and_then(|v| v.as_array())
            .unwrap();
        assert_eq!(doc_types.len(), 3);
    }
}
