use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use xz2::read::XzDecoder;

use crate::burn;
use crate::hidpi;
use crate::paths::{AppPaths, BundlePaths};
use crate::pe_patch::{self, PatchOutcome};
use crate::ui::Logger;
use crate::usb;

pub const DEFAULT_WINE_URL: &str =
    "https://github.com/Gcenx/macOS_Wine_builds/releases/download/11.21/wine-devel-11.21-osx64.tar.xz";
pub const DEFAULT_WINE_SHA256: &str =
    "9909b486657e10ab66c7279371ae1f990345b596b3b1b3a0cf21f28af24fa0ce";
pub const DEFAULT_CK_URL: &str =
    "https://www.hpcalc.org/prime/pc/HP_Prime_Connectivity_Kit_x64_20260909.exe";
pub const DEFAULT_CK_SHA256: &str =
    "ebd00e76de63dc00c31b19a93720a0459c8edfdcd80b00df6dba7e9e12a649f9";

const MSVC_DLLS: &[&str] = &[
    "concrt140",
    "msvcp140",
    "msvcp140_1",
    "msvcp140_2",
    "msvcp140_atomic_wait",
    "msvcp140_codecvt_ids",
    "vcamp140",
    "vccorlib140",
    "vcomp140",
    "vcruntime140",
    "vcruntime140_1",
];

const PRUNE_BINS: &[&str] = &[
    "function_grep.pl",
    "widl",
    "winebuild",
    "winecpp",
    "wineg++",
    "winegcc",
    "winemaker",
    "wmc",
    "wrc",
    "winedump",
];

/// Download `url` into `dest` (using `.part` staging) if not already present, and verify `sha256`
/// unless `sha256` is empty. On checksum failure, deletes the corrupt file and errors.
pub fn fetch_verified(url: &str, dest: &Path, expected_sha256: &str, log: &Logger) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    let need_download = !dest.exists() || fs::metadata(dest).map(|m| m.len() == 0).unwrap_or(true);
    if need_download {
        log.log(&format!(
            "Downloading {}...",
            dest.file_name().and_then(|s| s.to_str()).unwrap_or(url)
        ));
        let part = dest.with_extension("part");
        let resp = ureq::get(url)
            .call()
            .with_context(|| format!("Failed to download {}", url))?;
        let mut reader = resp.into_reader();
        let out_file = File::create(&part)?;
        let mut writer = BufWriter::new(out_file);
        io::copy(&mut reader, &mut writer)?;
        drop(writer);
        fs::rename(&part, dest)?;
    }

    if let Err(err) = burn::verify_sha256(dest, expected_sha256) {
        let _ = fs::remove_file(dest);
        return Err(err);
    }
    Ok(())
}

/// Check whether an extracted Wine tarball path should be skipped when pruning dev files.
pub fn should_skip_wine_prune_entry(rel_path: &Path) -> bool {
    let mut comps = rel_path.components();
    let first = comps
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("");
    if first == "include" {
        return true;
    }
    if rel_path.extension().and_then(|e| e.to_str()) == Some("a") {
        return true;
    }
    if first == "bin" {
        if let Some(name) = rel_path.file_name().and_then(|s| s.to_str()) {
            return PRUNE_BINS.contains(&name);
        }
    }
    false
}

/// Locate the `Contents/Resources/wine` root (or direct `bin/wine` root) inside an unpacked archive.
pub fn locate_wine_root(extracted_dir: &Path) -> Result<PathBuf> {
    if extracted_dir.join("bin/wine").exists() {
        return Ok(extracted_dir.to_path_buf());
    }
    for entry in fs::read_dir(extracted_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            let candidate = path.join("Contents/Resources/wine");
            if candidate.join("bin/wine").exists() {
                return Ok(candidate);
            }
            if let Ok(found) = locate_wine_root(&path) {
                return Ok(found);
            }
        }
    }
    bail!(
        "Could not locate bin/wine inside unpacked Wine archive at {}",
        extracted_dir.display()
    );
}

fn copy_dir_filtered(src: &Path, dst: &Path, base: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let rel = src_path.strip_prefix(base).unwrap_or(&src_path);
        if should_skip_wine_prune_entry(rel) {
            continue;
        }
        let dst_path = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&src_path)?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&src_path)?;
            let _ = fs::remove_file(&dst_path);
            std::os::unix::fs::symlink(target, &dst_path)?;
        } else if meta.is_dir() {
            copy_dir_filtered(&src_path, &dst_path, base)?;
        } else {
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// Download/verify Gcenx Wine, extract into `dest_wine_dir`, copy adjacent `Frameworks/` if present
/// into `dest_frameworks_dir`, strip dev files, and patch `windows.ui.dll`.
pub fn prepare_wine(
    cache_dir: &Path,
    dest_wine_dir: &Path,
    dest_frameworks_dir: Option<&Path>,
    log: &Logger,
) -> Result<()> {
    let wine_url = std::env::var("WINE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_WINE_URL.to_string());
    let wine_sha = std::env::var("WINE_SHA256")
        .ok()
        .unwrap_or_else(|| DEFAULT_WINE_SHA256.to_string());

    let filename = wine_url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("wine-osx64.tar.xz");
    let archive_path = cache_dir.join(filename);
    fetch_verified(&wine_url, &archive_path, &wine_sha, log)?;

    let unpack_tmp = tempfile::tempdir_in(cache_dir)?;
    log.log(&format!("Unpacking {}...", filename));
    let tar_xz = File::open(&archive_path)?;
    let xz = XzDecoder::new(tar_xz);
    let mut archive = tar::Archive::new(xz);
    archive.unpack(unpack_tmp.path())?;

    let wine_root = locate_wine_root(unpack_tmp.path())?;
    if dest_wine_dir.exists() {
        fs::remove_dir_all(dest_wine_dir)?;
    }
    log.log("Copying and pruning Wine runtime...");
    copy_dir_filtered(&wine_root, dest_wine_dir, &wine_root)?;

    // Copy adjacent Contents/Frameworks (e.g. GStreamer.framework) if present
    if let Some(frameworks_dst) = dest_frameworks_dir {
        if let Some(contents_dir) = wine_root.parent().and_then(|p| p.parent()) {
            let frameworks_src = contents_dir.join("Frameworks");
            if frameworks_src.is_dir() {
                if frameworks_dst.exists() {
                    fs::remove_dir_all(frameworks_dst)?;
                }
                copy_dir_filtered(&frameworks_src, frameworks_dst, &frameworks_src)?;
            }
        }
    }

    let dll_path = dest_wine_dir.join("lib/wine/x86_64-windows/windows.ui.dll");
    if !dll_path.exists() {
        bail!("Expected Wine DLL not found: {}", dll_path.display());
    }
    match pe_patch::patch_windows_ui_file(&dll_path)? {
        PatchOutcome::Patched { rva } => {
            log.log(&format!(
                "Patched windows.ui.dll get_TextScaleFactor at RVA {:#x}",
                rva
            ));
        }
        PatchOutcome::AlreadyPatched => {
            log.log("windows.ui.dll is already patched");
        }
        PatchOutcome::AlreadyImplemented => {
            log.log("windows.ui.dll already returns 1.0 / S_OK for get_TextScaleFactor; no patch needed");
        }
        PatchOutcome::StubNotFound => {
            log.log("WARNING: uisettings2_get_TextScaleFactor stub not found in windows.ui.dll; skipping patch.");
        }
    }

    Ok(())
}

/// Verify Rosetta 2 is available on Apple Silicon Macs before invoking x86_64 Wine.
pub fn check_rosetta() -> Result<()> {
    #[cfg(target_arch = "aarch64")]
    {
        let status = Command::new("arch")
            .args(["-x86_64", "/usr/bin/true"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Ok(s) if s.success() => Ok(()),
            _ => bail!(
                "Rosetta 2 is required to run HP Prime Connectivity Kit on Apple Silicon.\n\nInstall it with:\n  softwareupdate --install-rosetta"
            ),
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        Ok(())
    }
}

fn wine_cmd(paths: &AppPaths, bundle: &BundlePaths, bin_name: &str) -> Command {
    let mut cmd = Command::new(bundle.wine_dir.join("bin").join(bin_name));
    let bin_dir = bundle.wine_dir.join("bin");
    let sys_path = std::env::var("PATH").unwrap_or_default();
    cmd.env("PATH", format!("{}:{}", bin_dir.display(), sys_path));
    cmd.env("WINEPREFIX", &paths.prefix_dir);
    cmd.env("WINEARCH", "win64");
    let debug = std::env::var("WINEDEBUG").unwrap_or_else(|_| "-all".to_string());
    cmd.env("WINEDEBUG", debug);
    let overrides = std::env::var("WINEDLLOVERRIDES")
        .unwrap_or_else(|_| "mscoree=;mshtml=;winemenubuilder.exe=".to_string());
    cmd.env("WINEDLLOVERRIDES", overrides);
    if let Some(contents) = bundle.resources_dir.parent() {
        let frameworks = contents.join("Frameworks");
        if frameworks.is_dir() {
            cmd.env("DYLD_FALLBACK_FRAMEWORK_PATH", frameworks);
        }
    }
    cmd
}

fn wine_run_logged(
    paths: &AppPaths,
    bundle: &BundlePaths,
    args: &[&str],
    log: &Logger,
) -> Result<i32> {
    let mut cmd = wine_cmd(paths, bundle, "wine");
    cmd.args(args);
    if let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log.log_file)
    {
        let err_file = file.try_clone()?;
        cmd.stdout(Stdio::from(file));
        cmd.stderr(Stdio::from(err_file));
    }
    let status = cmd.status().context("Failed to execute wine")?;
    Ok(status.code().unwrap_or(1))
}

fn wine_wait(paths: &AppPaths, bundle: &BundlePaths) {
    let _ = wine_cmd(paths, bundle, "wineserver")
        .arg("-w")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn reg_add(paths: &AppPaths, bundle: &BundlePaths, args: &[&str], log: &Logger) -> Result<()> {
    let mut full = vec!["reg", "add"];
    full.extend_from_slice(args);
    full.push("/f");
    let rc = wine_run_logged(paths, bundle, &full, log)?;
    if rc != 0 {
        bail!("reg add {:?} failed with exit code {}", args, rc);
    }
    Ok(())
}

fn ck_exe_path(paths: &AppPaths) -> PathBuf {
    paths
        .prefix_dir
        .join("drive_c/Program Files/HP/HP Connectivity Kit/ConnectivityKit.exe")
}

fn init_prefix(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    paths.ensure_dirs()?;
    if !paths.prefix_dir.join("system.reg").exists() {
        log.log("Creating Wine prefix...");
        let rc = wine_run_logged(paths, bundle, &["wineboot", "--init"], log)?;
        if rc != 0 {
            bail!("wineboot --init failed with exit code {}", rc);
        }
        wine_wait(paths, bundle);
    }

    log.log("Configuring Wine prefix (Windows 10, font smoothing, MSVC overrides)...");
    reg_add(
        paths,
        bundle,
        &[r"HKCU\Software\Wine", "/v", "Version", "/d", "win10"],
        log,
    )?;
    reg_add(
        paths,
        bundle,
        &[
            r"HKCU\Control Panel\Desktop",
            "/v",
            "FontSmoothing",
            "/d",
            "2",
        ],
        log,
    )?;
    reg_add(
        paths,
        bundle,
        &[
            r"HKCU\Control Panel\Desktop",
            "/v",
            "FontSmoothingType",
            "/t",
            "REG_DWORD",
            "/d",
            "2",
        ],
        log,
    )?;
    reg_add(
        paths,
        bundle,
        &[
            r"HKCU\Control Panel\Desktop",
            "/v",
            "FontSmoothingGradientOrientation",
            "/t",
            "REG_DWORD",
            "/d",
            "1",
        ],
        log,
    )?;

    for dll in MSVC_DLLS {
        reg_add(
            paths,
            bundle,
            &[
                r"HKCU\Software\Wine\DllOverrides",
                "/v",
                dll,
                "/d",
                "native,builtin",
            ],
            log,
        )?;
    }
    wine_wait(paths, bundle);
    Ok(())
}

fn sync_patched_dlls(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    let src = bundle
        .wine_dir
        .join("lib/wine/x86_64-windows/windows.ui.dll");
    let dst = paths
        .prefix_dir
        .join("drive_c/windows/system32/windows.ui.dll");
    if src.exists() && dst.exists() {
        let src_bytes = fs::read(&src)?;
        let dst_bytes = fs::read(&dst)?;
        if src_bytes != dst_bytes {
            fs::copy(&src, &dst)?;
            log.log("Updated patched windows.ui.dll in prefix");
        }
    }
    Ok(())
}

pub fn apply_dpi(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    let env_scale = std::env::var("HPCK_SCALE").ok();
    let dpi = hidpi::detect_dpi(&paths.scale_file, env_scale.as_deref());
    let current = fs::read_to_string(&paths.dpi_file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok());
    if current == Some(dpi) {
        return Ok(());
    }

    log.log(&format!(
        "Display scaling: setting Wine DPI to {} ({}%)",
        dpi,
        ((dpi as f64 / 96.0) * 100.0 + 0.5).floor() as u32
    ));
    let dpi_str = dpi.to_string();
    reg_add(
        paths,
        bundle,
        &[
            r"HKCU\Control Panel\Desktop",
            "/v",
            "LogPixels",
            "/t",
            "REG_DWORD",
            "/d",
            &dpi_str,
        ],
        log,
    )?;
    reg_add(
        paths,
        bundle,
        &[
            r"HKLM\System\CurrentControlSet\Hardware Profiles\Current\Software\Fonts",
            "/v",
            "LogPixels",
            "/t",
            "REG_DWORD",
            "/d",
            &dpi_str,
        ],
        log,
    )?;
    wine_wait(paths, bundle);
    fs::write(&paths.dpi_file, format!("{}\n", dpi))?;
    Ok(())
}

fn install_bundled(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    log.log("Setting up HP Prime Connectivity Kit (first run takes a minute)...");
    init_prefix(paths, bundle, log)?;

    let vcredist = bundle.payload_dir.join("VC_redist.x64.exe");
    if vcredist.exists() {
        log.log("Installing Microsoft Visual C++ runtime...");
        let vc_str = vcredist.to_string_lossy().to_string();
        let rc = wine_run_logged(paths, bundle, &[&vc_str, "/q", "/norestart"], log)?;
        wine_wait(paths, bundle);
        if rc != 0 && rc != 3010 && rc != 1638 {
            log.log(&format!("Note: VC_redist returned exit code {}", rc));
        }
    }

    let msi = bundle.payload_dir.join("ConnectivityKit.msi");
    if !msi.exists() {
        bail!("Bundled ConnectivityKit.msi missing at {}", msi.display());
    }
    let version = fs::read_to_string(bundle.payload_dir.join("VERSION"))
        .unwrap_or_default()
        .trim()
        .to_string();
    log.log(&format!("Installing HP Connectivity Kit {}...", version));
    let msi_str = msi.to_string_lossy().to_string();
    let rc = wine_run_logged(
        paths,
        bundle,
        &["msiexec", "/i", &msi_str, "/qn", "/norestart"],
        log,
    )?;
    wine_wait(paths, bundle);
    if rc != 0 && rc != 3010 {
        bail!("msiexec install failed with exit code {}", rc);
    }

    sync_patched_dlls(paths, bundle, log)?;
    if !ck_exe_path(paths).exists() {
        bail!(
            "Installation finished, but ConnectivityKit.exe was not found at {}. See log: {}",
            ck_exe_path(paths).display(),
            log.log_file.display()
        );
    }

    if !version.is_empty() {
        fs::write(&paths.stamp_file, format!("{}\n", version))?;
    }
    log.log("Connectivity Kit installed OK.");
    Ok(())
}

pub fn ensure_installed(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    check_rosetta()?;
    let ck_exe = ck_exe_path(paths);
    if !ck_exe.exists() {
        return install_bundled(paths, bundle, log);
    }

    let have = fs::read_to_string(&paths.stamp_file).unwrap_or_default();
    let have = have.trim();
    if have.starts_with("custom:") {
        return Ok(());
    }
    let want = fs::read_to_string(bundle.payload_dir.join("VERSION"))
        .unwrap_or_default()
        .trim()
        .to_string();
    if !want.is_empty() && have != want {
        log.log(&format!("Upgrading Connectivity Kit {} -> {}", have, want));
        install_bundled(paths, bundle, log)?;
    }
    Ok(())
}

pub fn install_custom(
    paths: &AppPaths,
    bundle: &BundlePaths,
    installer: &Path,
    log: &Logger,
) -> Result<()> {
    check_rosetta()?;
    if !installer.exists() {
        bail!("Installer file not found: {}", installer.display());
    }
    init_prefix(paths, bundle, log)?;
    let path_str = installer.to_string_lossy().to_string();
    let is_msi = installer
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"));

    log.log(&format!("Installing {}...", installer.display()));
    let rc = if is_msi {
        wine_run_logged(
            paths,
            bundle,
            &["msiexec", "/i", &path_str, "/qn", "/norestart"],
            log,
        )?
    } else {
        wine_run_logged(paths, bundle, &[&path_str], log)?
    };
    wine_wait(paths, bundle);
    if rc != 0 && rc != 3010 {
        bail!("Installer {} exited with code {}", installer.display(), rc);
    }

    sync_patched_dlls(paths, bundle, log)?;
    fs::write(
        &paths.stamp_file,
        format!("custom: {}\n", installer.display()),
    )?;
    log.log("Custom installer completed.");
    Ok(())
}

pub fn reinstall(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    check_rosetta()?;
    let msi = bundle.payload_dir.join("ConnectivityKit.msi");
    if msi.exists() && paths.prefix_dir.join("system.reg").exists() {
        log.log("Removing existing Connectivity Kit installation...");
        let msi_str = msi.to_string_lossy().to_string();
        let _ = wine_run_logged(paths, bundle, &["msiexec", "/x", &msi_str, "/qn"], log);
        wine_wait(paths, bundle);
    }
    let _ = fs::remove_file(&paths.stamp_file);
    install_bundled(paths, bundle, log)
}

pub fn reset_prefix(paths: &AppPaths, bundle: &BundlePaths, log: &Logger) -> Result<()> {
    if !paths.prefix_dir.exists() {
        log.info("No Wine prefix exists yet.");
        return Ok(());
    }
    let prompt = format!(
        "Delete the Wine prefix at\n{}\n\n(Scale preferences and logs will be kept.)",
        paths.prefix_dir.display()
    );
    if log.ask_yes_no(&prompt) {
        let _ = wine_cmd(paths, bundle, "wineserver")
            .arg("-k")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        fs::remove_dir_all(&paths.prefix_dir)?;
        let _ = fs::remove_file(&paths.dpi_file);
        log.info("Wine prefix deleted.");
    }
    Ok(())
}

/// Convert existing host file paths to Windows paths (`winepath -w`); pass non-paths verbatim.
pub fn resolve_launch_args<F>(raw_args: &[String], mut to_win: F) -> Vec<String>
where
    F: FnMut(&Path) -> String,
{
    raw_args
        .iter()
        .map(|arg| {
            let p = Path::new(arg);
            if p.exists() {
                to_win(p)
            } else {
                arg.clone()
            }
        })
        .collect()
}

fn to_win_path(paths: &AppPaths, bundle: &BundlePaths, path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Ok(out) = wine_cmd(paths, bundle, "winepath")
        .arg("-w")
        .arg(&abs)
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    abs.to_string_lossy().to_string()
}

pub fn launch_ck(
    paths: &AppPaths,
    bundle: &BundlePaths,
    args: &[String],
    log: &Logger,
) -> Result<i32> {
    ensure_installed(paths, bundle, log)?;
    sync_patched_dlls(paths, bundle, log)?;
    apply_dpi(paths, bundle, log)?;

    let devs = usb::detect_connected_primes();
    if devs.is_empty() {
        log.log("USB check: no HP Prime detected (Virtual Calculator / offline mode available)");
    } else {
        for d in &devs {
            log.log(&format!(
                "USB check: detected {} ({:04x}:{:04x})",
                d.model, d.vendor_id, d.product_id
            ));
        }
    }

    let win_args = resolve_launch_args(args, |p| to_win_path(paths, bundle, p));
    let ck_exe = ck_exe_path(paths);
    let ck_dir = ck_exe.parent().unwrap_or(&paths.prefix_dir);

    log.log(&format!("Starting {}", ck_exe.display()));
    let started = Instant::now();
    let mut cmd = wine_cmd(paths, bundle, "wine");
    cmd.current_dir(ck_dir);
    cmd.arg(&ck_exe);
    cmd.args(&win_args);

    if let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log.log_file)
    {
        let err_file = file.try_clone()?;
        cmd.stdout(Stdio::from(file));
        cmd.stderr(Stdio::from(err_file));
    }

    let status = cmd
        .status()
        .context("Failed to start ConnectivityKit.exe")?;
    let rc = status.code().unwrap_or(1);
    wine_wait(paths, bundle);

    if rc != 0 && started.elapsed().as_secs() < 30 {
        log.error(&format!(
            "The Connectivity Kit quit unexpectedly (exit code {}).\n\nLog: {}",
            rc,
            log.log_file.display()
        ));
    }
    Ok(rc)
}

pub fn run_wine(paths: &AppPaths, bundle: &BundlePaths, args: &[OsString]) -> Result<i32> {
    check_rosetta()?;
    paths.ensure_dirs()?;
    let status = wine_cmd(paths, bundle, "wine")
        .args(args)
        .status()
        .context("Failed to execute wine")?;
    wine_wait(paths, bundle);
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_find_wine_root_in_gcenx_layout() {
        let dir = tempdir().unwrap();
        let wine_root = dir.path().join("Wine Devel.app/Contents/Resources/wine");
        fs::create_dir_all(wine_root.join("bin")).unwrap();
        fs::create_dir_all(wine_root.join("lib/wine/x86_64-windows")).unwrap();
        fs::write(wine_root.join("bin/wine"), b"").unwrap();
        fs::write(
            wine_root.join("lib/wine/x86_64-windows/windows.ui.dll"),
            b"",
        )
        .unwrap();

        let found = locate_wine_root(dir.path()).unwrap();
        assert_eq!(found, wine_root);
    }

    #[test]
    fn test_should_skip_wine_prune_entry() {
        assert!(should_skip_wine_prune_entry(Path::new(
            "include/wine/windows.h"
        )));
        assert!(should_skip_wine_prune_entry(Path::new("lib/libwine.a")));
        assert!(should_skip_wine_prune_entry(Path::new("bin/winegcc")));
        assert!(should_skip_wine_prune_entry(Path::new("bin/widl")));
        assert!(should_skip_wine_prune_entry(Path::new("bin/winedump")));

        assert!(!should_skip_wine_prune_entry(Path::new("bin/wine")));
        assert!(!should_skip_wine_prune_entry(Path::new(
            "lib/wine/x86_64-windows/windows.ui.dll"
        )));
        assert!(!should_skip_wine_prune_entry(Path::new("share/wine/gecko")));
    }

    #[test]
    fn test_resolve_launch_args_translates_existing_paths_only() {
        let dir = tempdir().unwrap();
        let existing = dir.path().join("My Program.hpprgm");
        fs::write(&existing, b"EXPORT Main() BEGIN END;").unwrap();

        let args = vec![
            existing.to_string_lossy().to_string(),
            "--some-flag".to_string(),
        ];
        let out = resolve_launch_args(&args, |p| format!("Z:{}", p.display()));
        assert_eq!(out[0], format!("Z:{}", existing.display()));
        assert_eq!(out[1], "--some-flag");
    }
}
