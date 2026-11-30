use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use hp_prime_ck::bundle::{self, BuildOptions};
use hp_prime_ck::hidpi;
use hp_prime_ck::paths::{AppPaths, BundlePaths};
use hp_prime_ck::ui::Logger;
use hp_prime_ck::usb;
use hp_prime_ck::wine;

#[derive(Debug, Parser)]
#[command(
    name = "hp-prime-ck",
    about = "HP Prime Connectivity Kit macOS .app bundler and Wine launcher"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Check whether a connected HP Prime is visible over USB
    #[arg(long)]
    pub check_usb: bool,

    /// UI scale for HiDPI/Retina screens (e.g. 1.5, 2, 150%, auto). Omit value to print current.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub scale: Option<String>,

    /// Re-install the bundled Connectivity Kit into the existing Wine prefix
    #[arg(long)]
    pub reinstall: bool,

    /// Install another HP installer (.exe or .msi) into the existing Wine prefix
    #[arg(long, value_name = "FILE")]
    pub installer: Option<PathBuf>,

    /// Open Wine configuration (winecfg) for this prefix
    #[arg(long)]
    pub winecfg: bool,

    /// Run bundled Wine with arbitrary arguments in this prefix
    #[arg(long, num_args = 1.., allow_hyphen_values = true, value_name = "ARGS")]
    pub wine: Vec<OsString>,

    /// Delete the Wine prefix (keeps scale preferences and logs)
    #[arg(long)]
    pub reset: bool,

    /// Copy the running .app bundle into ~/Applications
    #[arg(long)]
    pub install_app: bool,

    /// Files or arguments to pass to ConnectivityKit.exe
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub files: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Build a self-contained HP Prime Connectivity Kit.app bundle
    Build(BuildArgs),
}

#[derive(Debug, Args)]
pub struct BuildArgs {
    /// Path to HP_Prime_Connectivity_Kit_x64_*.exe or ConnectivityKit.msi
    #[arg(long, value_name = "FILE")]
    pub ck_installer: Option<PathBuf>,

    /// Output directory for HP Prime Connectivity Kit.app
    #[arg(long, default_value = "dist", value_name = "DIR")]
    pub out_dir: PathBuf,

    /// Also copy the built .app into ~/Applications
    #[arg(long)]
    pub install_app: bool,
}

/// Filter out macOS LaunchServices `-psn_*` process serial arguments before parsing CLI flags.
pub fn filter_macos_args<I>(args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = OsString>,
{
    args.into_iter()
        .enumerate()
        .filter(|(idx, arg)| {
            if *idx == 0 {
                return true;
            }
            !arg.to_string_lossy().starts_with("-psn_")
        })
        .map(|(_, arg)| arg)
        .collect()
}

fn run() -> Result<i32> {
    let raw_args = filter_macos_args(std::env::args_os());
    let cli = Cli::parse_from(raw_args);
    let paths = AppPaths::resolve()?;
    let log = Logger::new(&paths.log_file);

    if let Some(Commands::Build(b)) = cli.command {
        let opts = BuildOptions {
            ck_installer: b.ck_installer,
            out_dir: b.out_dir,
            install_app: b.install_app,
        };
        bundle::build_app(&opts, &log)?;
        return Ok(0);
    }

    if cli.check_usb {
        let devs = usb::detect_connected_primes();
        if devs.is_empty() {
            log.info("No HP Prime found on USB.\n\nConnect the calculator (switched on) and try again.\nThe Virtual Calculator and offline features work without one.");
        } else {
            let lines: Vec<String> = devs
                .iter()
                .map(|d| {
                    format!(
                        "- {} (VID {:04x}, PID {:04x}{})",
                        d.model,
                        d.vendor_id,
                        d.product_id,
                        d.product_name
                            .as_ref()
                            .map(|n| format!(", \"{}\"", n))
                            .unwrap_or_default()
                    )
                })
                .collect();
            log.info(&format!("HP Prime detected on USB:\n{}", lines.join("\n")));
        }
        return Ok(0);
    }

    if let Some(scale_val) = cli.scale {
        let env_scale = std::env::var("HPCK_SCALE").ok();
        if scale_val.is_empty() {
            let cur =
                std::fs::read_to_string(&paths.scale_file).unwrap_or_else(|_| "auto".to_string());
            let dpi = hidpi::detect_dpi(&paths.scale_file, env_scale.as_deref());
            println!("Current: {} -> {} DPI", cur.trim(), dpi);
            return Ok(0);
        }
        let dpi = hidpi::set_scale(&paths.scale_file, &scale_val)?;
        if let Ok(bundle) = BundlePaths::from_current_exe() {
            if paths.prefix_dir.join("system.reg").exists() {
                wine::apply_dpi(&paths, &bundle, &log)?;
            }
        }
        log.info(&format!(
            "Scale set to {} ({} DPI). Restart the Connectivity Kit to see it.",
            scale_val, dpi
        ));
        return Ok(0);
    }

    let bundle = BundlePaths::from_current_exe()?;

    if cli.install_app {
        let app_root = bundle
            .resources_dir
            .parent()
            .and_then(|c| c.parent())
            .ok_or_else(|| anyhow::anyhow!("Could not locate .app bundle root"))?;
        bundle::install_app_to_applications(app_root, &log)?;
        return Ok(0);
    }

    if cli.reset {
        wine::reset_prefix(&paths, &bundle, &log)?;
        return Ok(0);
    }

    if cli.reinstall {
        wine::reinstall(&paths, &bundle, &log)?;
        return Ok(0);
    }

    if let Some(installer) = cli.installer {
        wine::install_custom(&paths, &bundle, &installer, &log)?;
        return Ok(0);
    }

    if cli.winecfg {
        return wine::run_wine(&paths, &bundle, &[OsString::from("winecfg")]);
    }

    if !cli.wine.is_empty() {
        return wine::run_wine(&paths, &bundle, &cli.wine);
    }

    wine::launch_ck(&paths, &bundle, &cli.files, &log)
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            if let Ok(paths) = AppPaths::resolve() {
                let log = Logger::new(&paths.log_file);
                log.error(&format!("{:#}", err));
            } else {
                eprintln!("[hp-prime-ck] ERROR: {:#}", err);
            }
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_parses_build_and_runtime_flags() {
        let build_cli = Cli::try_parse_from([
            "hp-prime-ck",
            "build",
            "--ck-installer",
            "HP.exe",
            "--install-app",
        ])
        .unwrap();
        assert!(matches!(
            build_cli.command,
            Some(Commands::Build(BuildArgs {
                install_app: true,
                ..
            }))
        ));

        let scale_cli = Cli::try_parse_from(["hp-prime-ck", "--scale", "150%"]).unwrap();
        assert_eq!(scale_cli.scale.as_deref(), Some("150%"));

        let scale_query = Cli::try_parse_from(["hp-prime-ck", "--scale"]).unwrap();
        assert_eq!(scale_query.scale.as_deref(), Some(""));

        let wine_cli = Cli::try_parse_from(["hp-prime-ck", "--wine", "regedit", "/s"]).unwrap();
        assert_eq!(
            wine_cli.wine,
            vec![OsString::from("regedit"), OsString::from("/s")]
        );

        let filtered = filter_macos_args([
            OsString::from("hp-prime-ck"),
            OsString::from("-psn_0_123456"),
            OsString::from("MyProgram.hpprgm"),
        ]);
        let files_cli = Cli::try_parse_from(filtered).unwrap();
        assert_eq!(files_cli.files, vec!["MyProgram.hpprgm"]);
    }
}
