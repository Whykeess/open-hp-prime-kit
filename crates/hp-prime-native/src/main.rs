//! CLI & desktop entrypoint for `hp-prime-native`.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use hp_prime_native::bundle::build_native_app_bundle;
use hp_prime_native::gui::run_gui;
use hp_prime_native::hpfile::{
    inspect_file, lint_ppl_source, output_filename_for, prepare_file_for_send, scaffold_app_bundle,
    PrimeFileType,
};
use hp_prime_native::protocol::PrimeClient;
use hp_prime_native::transport::{enumerate_devices, HidapiTransport};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Parser, Debug)]
#[command(
    name = "hp-prime-native",
    version,
    about = "Native USB HID client and desktop GUI for HP Prime calculators (G2 tested; G1 experimental)"
)]
struct Cli {
    /// Filter USB device by hex Product ID (e.g. 2441 for G2, 1541 or 0441 for G1).
    #[arg(long, global = true, value_parser = parse_hex_u16)]
    pid: Option<u16>,

    /// Filter USB device by serial number.
    #[arg(long, global = true)]
    serial: Option<String>,

    /// Override HID report payload size in bytes (64 or 1024); auto-detected from descriptor by default.
    #[arg(long, global = true)]
    report_size: Option<usize>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// List connected HP Prime calculators over USB HID.
    List,
    /// Ping the connected calculator (`CMD_PRIME_CHECK_READY`).
    Ready,
    /// Query device/firmware info (`CMD_PRIME_GET_INFOS`).
    Info,
    /// Synchronize the calculator clock with local system time.
    SyncTime,
    /// Capture the calculator screen.
    Screenshot {
        /// Screen format code (10 = PNG on modern firmware; 8..11).
        #[arg(long, default_value_t = 10)]
        format: u8,
        /// Output image path.
        #[arg(short, long, default_value = "hp-prime-screen.png")]
        output: PathBuf,
    },
    /// Send a program/app/note/variable or `.ppl`/`.txt` source file to the calculator.
    Send {
        /// Path to `.hpprgm`, `.hpapp`, `.hpnote`, `.ppl`, `.txt`, or variable file.
        file: PathBuf,
        /// Override calculator-side name (defaults to file stem).
        #[arg(long)]
        name: Option<String>,
        /// Override HP file type (`prgm`, `app`, `note`, `list`, `matrix`, `complex`, `real`, `settings`).
        #[arg(long = "type")]
        file_type: Option<String>,
        /// Force treating input as UTF-8 text and encode to UTF-16LE before sending.
        #[arg(long)]
        from_text: bool,
    },
    /// Download a single file/variable from the calculator.
    Get {
        /// Calculator-side variable/program name.
        name: String,
        /// HP file type (`prgm`, `app`, `note`, `list`, `matrix`, `complex`, `real`).
        #[arg(long = "type", default_value = "prgm")]
        file_type: String,
        /// Output path (defaults to `<name>.<ext>` in current directory).
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Receive a full calculator backup into a directory.
    Backup {
        /// Destination directory for backed-up calculator files.
        #[arg(short, long, default_value = "hp-prime-backup")]
        output: PathBuf,
    },
    /// Send a text/chat command message (`0xF2`).
    Chat { message: String },
    /// Send a single remote keycode (`0xEC`).
    Key { code: u8 },
    /// Inspect an on-disk `.hpprgm` / HP Prime file offline (no USB required).
    Inspect {
        /// File to inspect.
        file: PathBuf,
        /// Optional path to write extracted HP PPL UTF-8 source text.
        #[arg(long)]
        extract_source: Option<PathBuf>,
    },
    /// List objects stored on the calculator (`Apps`, `Programs`, `Notes`, `Vars`).
    Ls {
        /// Include built-in system apps (`&Function`, `&Geometry`, etc.).
        #[arg(long)]
        all: bool,
    },
    /// Scaffold a runnable `<NAME>.hpappdir` app template with icon and starter code.
    NewApp {
        /// Calculator app name (e.g. `MySolver`).
        name: String,
        /// Parent directory where `<NAME>.hpappdir` will be created.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
    },
    /// Watch a file or `.hpappdir` folder and automatically re-send on changes.
    Watch {
        /// Path to file or `.hpappdir` directory to watch.
        file: PathBuf,
        /// Override calculator-side name.
        #[arg(long)]
        name: Option<String>,
        /// Override HP file type.
        #[arg(long = "type")]
        file_type: Option<String>,
        /// Force treating input as UTF-8 text and encode to UTF-16LE before sending.
        #[arg(long)]
        from_text: bool,
    },
    /// Open the native desktop GUI.
    Gui {
        /// Optional file to pre-load in the GUI.
        file: Option<PathBuf>,
    },
    /// Package this executable into `Open HP Prime Kit.app`.
    BundleApp {
        /// Output directory where `Open HP Prime Kit.app` will be created.
        #[arg(short, long, default_value = "dist")]
        output: PathBuf,
    },
}

fn parse_hex_u16(s: &str) -> std::result::Result<u16, String> {
    let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(clean, 16).map_err(|e| format!("invalid hex u16 '{s}': {e}"))
}

fn parse_file_type(s: &str) -> Result<PrimeFileType> {
    PrimeFileType::from_name(s).ok_or_else(|| anyhow::anyhow!("unknown HP Prime file type '{s}'"))
}

fn open_client(cli: &Cli) -> Result<PrimeClient<HidapiTransport>> {
    let transport = HidapiTransport::open(cli.pid, cli.serial.as_deref(), cli.report_size)?;
    Ok(PrimeClient::new(transport))
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        None => run_gui(None),
        Some(Commands::Gui { file }) => run_gui(file),
        Some(Commands::List) => {
            let devices = enumerate_devices()?;
            if devices.is_empty() {
                println!("No HP Prime calculator found over USB HID (expected VID 0x03F0, PIDs 0x0441/0x1541/0x2441).");
                if let Some(hint) = hp_prime_native::transport::diagnose_no_device_hint() {
                    println!("Hint: {hint}");
                }
            } else {
                for d in devices {
                    println!(
                        "{} | VID:PID={:04X}:{:04X} | IN={}B OUT={}B | S/N={} | {}",
                        d.model.display_name(),
                        d.vendor_id,
                        d.product_id,
                        d.report_sizes.input_bytes,
                        d.report_sizes.output_bytes,
                        d.serial_number.as_deref().unwrap_or("none"),
                        d.path
                    );
                }
            }
            Ok(())
        }
        Some(Commands::Ready) => {
            let mut client = open_client(&cli)?;
            let ack = client.check_ready()?;
            println!(
                "Calculator ready ({}): {:02X?}",
                client.device_info().model.display_name(),
                ack
            );
            Ok(())
        }
        Some(Commands::Info) => {
            let mut client = open_client(&cli)?;
            let info = client.get_info()?;
            println!(
                "Connected: {} (IN={}B, OUT={}B)",
                client.device_info().model.display_name(),
                client.device_info().report_sizes.input_bytes,
                client.device_info().report_sizes.output_bytes,
            );
            println!("Raw info bytes: {}", info.raw_payload.len());
            for s in info.strings {
                println!("  {s}");
            }
            Ok(())
        }
        Some(Commands::SyncTime) => {
            let mut client = open_client(&cli)?;
            client.sync_date_time_now()?;
            println!("Synchronized calculator clock to local system time.");
            Ok(())
        }
        Some(Commands::Screenshot { format, ref output }) => {
            let mut client = open_client(&cli)?;
            let cap = client.recv_screen(format)?;
            fs::write(output, &cap.payload)
                .with_context(|| format!("write screenshot {}", output.display()))?;
            println!(
                "Saved {} byte screenshot (format {}) to {}",
                cap.payload.len(),
                cap.format_code,
                output.display()
            );
            Ok(())
        }
        Some(Commands::Send {
            ref file,
            ref name,
            ref file_type,
            from_text,
        }) => send_with_lint(&cli, file, name.as_deref(), file_type.as_deref(), from_text),
        Some(Commands::Ls { all }) => {
            let mut client = open_client(&cli)?;
            let mut vars = client.recv_backup()?;
            vars.sort_by(|a, b| {
                a.file_type
                    .to_string()
                    .cmp(&b.file_type.to_string())
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            let mut shown = 0usize;
            for v in &vars {
                if !all && v.name.starts_with('&') {
                    continue;
                }
                println!("{:<12} {:>8} B  {}", v.file_type, v.data.len(), v.name);
                shown += 1;
            }
            println!(
                "Listed {shown} object(s) (total on calculator: {}).",
                vars.len()
            );
            Ok(())
        }
        Some(Commands::NewApp {
            ref name,
            ref output,
        }) => {
            let dir = scaffold_app_bundle(output, name)?;
            println!("Created HP Prime app bundle template at {}", dir.display());
            Ok(())
        }
        Some(Commands::Watch {
            ref file,
            ref name,
            ref file_type,
            from_text,
        }) => {
            send_with_lint(&cli, file, name.as_deref(), file_type.as_deref(), from_text)?;
            let mut last_stamp = latest_mtime(file)?;
            println!(
                "Watching {} for changes (Ctrl+C to stop)...",
                file.display()
            );
            loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if let Ok(stamp) = latest_mtime(file) {
                    if stamp > last_stamp {
                        last_stamp = stamp;
                        if let Err(e) = send_with_lint(
                            &cli,
                            file,
                            name.as_deref(),
                            file_type.as_deref(),
                            from_text,
                        ) {
                            eprintln!("Sync error: {e}");
                        }
                    }
                }
            }
        }
        Some(Commands::Get {
            ref name,
            ref file_type,
            ref output,
        }) => {
            let ftype = parse_file_type(file_type)?;
            let mut client = open_client(&cli)?;
            let Some(var) = client.recv_file(name, ftype)? else {
                anyhow::bail!("calculator returned no file for '{name}' ({ftype})");
            };
            let dest = output
                .clone()
                .unwrap_or_else(|| PathBuf::from(output_filename_for(&var.name, var.file_type)));
            fs::write(&dest, &var.data)?;
            println!(
                "Downloaded '{}' ({}, {} bytes, crc_valid={}) -> {}",
                var.name,
                var.file_type,
                var.data.len(),
                var.crc_valid,
                dest.display()
            );
            Ok(())
        }
        Some(Commands::Backup { ref output }) => {
            let mut client = open_client(&cli)?;
            let vars = client.recv_backup()?;
            fs::create_dir_all(output)?;
            for v in &vars {
                let dest = output.join(output_filename_for(&v.name, v.file_type));
                fs::write(&dest, &v.data)?;
            }
            println!("Backed up {} files to {}", vars.len(), output.display());
            Ok(())
        }
        Some(Commands::Chat { ref message }) => {
            let mut client = open_client(&cli)?;
            client.send_chat(message)?;
            println!("Sent chat message ({} chars).", message.chars().count());
            Ok(())
        }
        Some(Commands::Key { code }) => {
            let mut client = open_client(&cli)?;
            client.send_key(code)?;
            println!("Sent keycode 0x{code:02X}.");
            Ok(())
        }
        Some(Commands::Inspect {
            ref file,
            ref extract_source,
        }) => {
            let info = inspect_file(file, None)?;
            println!("File: {}", file.display());
            println!("Calculator Name: {}", info.calc_name);
            println!("Type: {}", info.file_type);
            println!("Total Size: {} bytes", info.total_bytes);
            println!("Container: {}", info.format.describe());
            if let Some(src) = &info.extracted_source {
                println!(
                    "Extracted Source: {} chars ({} lines)",
                    src.chars().count(),
                    src.lines().count()
                );
                if matches!(
                    info.file_type,
                    PrimeFileType::Program | PrimeFileType::AppProgram | PrimeFileType::App
                ) {
                    let issues = lint_ppl_source(src);
                    if issues.is_empty() {
                        println!("HP PPL Lint: 0 issues");
                    } else {
                        println!("HP PPL Lint Warnings ({}):", issues.len());
                        for issue in &issues {
                            println!("  - {issue}");
                        }
                    }
                }
                if let Some(out) = extract_source {
                    fs::write(out, src)?;
                    println!("Wrote extracted source to {}", out.display());
                } else {
                    println!("--- Source Preview (first 20 lines) ---");
                    for line in src.lines().take(20) {
                        println!("{line}");
                    }
                }
            }
            Ok(())
        }
        Some(Commands::BundleApp { ref output }) => {
            let bundle = build_native_app_bundle(output, None)?;
            println!("Created macOS app bundle at {}", bundle.display());
            Ok(())
        }
    }
}

fn send_with_lint(
    cli: &Cli,
    file: &Path,
    name: Option<&str>,
    file_type: Option<&str>,
    from_text: bool,
) -> Result<()> {
    let explicit_type = file_type.map(parse_file_type).transpose()?;
    let prepared = prepare_file_for_send(file, name, explicit_type, from_text)?;
    if matches!(
        prepared.file_type,
        PrimeFileType::Program | PrimeFileType::AppProgram | PrimeFileType::App
    ) {
        if let Ok(info) = inspect_file(file, explicit_type) {
            if let Some(src) = &info.extracted_source {
                for issue in lint_ppl_source(src) {
                    eprintln!("Warning [HP PPL lint]: {issue}");
                }
            }
        }
    }
    let mut client = open_client(cli)?;
    client.send_file(&prepared)?;
    println!(
        "Sent '{}' ({}, {} bytes) to {}",
        prepared.calc_name,
        prepared.file_type,
        prepared.data.len(),
        client.device_info().model.display_name()
    );
    Ok(())
}

fn latest_mtime(path: &Path) -> Result<SystemTime> {
    let mut newest = fs::metadata(path)?.modified()?;
    if path.is_dir() {
        for entry in fs::read_dir(path)? {
            let p = entry?.path();
            if p.is_file() {
                let t = fs::metadata(&p)?.modified()?;
                if t > newest {
                    newest = t;
                }
            }
        }
    }
    Ok(newest)
}
