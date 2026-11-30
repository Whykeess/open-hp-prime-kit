use std::fs;
use std::path::Path;
use std::process::Command;

fn fixtures_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

#[test]
fn cli_inspects_committed_modern_prgm_and_extracts_source() {
    let fixture = fixtures_dir().join("DemoModern.hpprgm");
    let out_dir = std::env::temp_dir().join("hp_prime_native_cli_inspect_test");
    let _ = fs::remove_dir_all(&out_dir);
    fs::create_dir_all(&out_dir).unwrap();
    let extracted = out_dir.join("extracted.ppl");

    let out = Command::new(env!("CARGO_BIN_EXE_hp-prime-native"))
        .arg("inspect")
        .arg(&fixture)
        .arg("--extract-source")
        .arg(&extracted)
        .output()
        .expect("run hp-prime-native inspect");

    assert!(
        out.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Calculator Name: DemoModern"));
    assert!(stdout.contains("Modern .hpprgm (entry: Main)"));
    assert!(stdout.contains("HP PPL Lint: 0 issues"));

    let src = fs::read_to_string(&extracted).expect("read extracted ppl");
    assert!(src.contains("EXPORT DemoMain()"));
}

#[test]
fn cli_inspects_committed_hpappdir_bundle() {
    let fixture = fixtures_dir().join("DemoApp.hpappdir");
    let out = Command::new(env!("CARGO_BIN_EXE_hp-prime-native"))
        .arg("inspect")
        .arg(&fixture)
        .output()
        .expect("run hp-prime-native inspect on .hpappdir");

    assert!(
        out.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Calculator Name: DemoApp"));
    assert!(stdout.contains("Type: App"));
    assert!(stdout.contains("note=true, program=true"));
    assert!(stdout.contains("HP PPL Lint: 0 issues"));
}

#[test]
fn cli_scaffolds_new_app_and_decodes_screenshot_fixture() {
    let out_dir = std::env::temp_dir().join("hp_prime_native_cli_new_app_test");
    let _ = fs::remove_dir_all(&out_dir);
    fs::create_dir_all(&out_dir).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_hp-prime-native"))
        .args(["new-app", "SmokeApp", "-o"])
        .arg(&out_dir)
        .output()
        .expect("run hp-prime-native new-app");
    assert!(out.status.success());

    let appdir = out_dir.join("SmokeApp.hpappdir");
    assert!(appdir.join("SmokeApp.hpapp").is_file());
    assert!(appdir.join("SmokeApp.hpappnote").is_file());
    assert!(appdir.join("SmokeApp.hpappprgm").is_file());
    assert!(appdir.join("icon.png").is_file());

    let png_bytes = fs::read(fixtures_dir().join("screen_320x240.png")).unwrap();
    let img = image::load_from_memory(&png_bytes).expect("decode 320x240 screen fixture");
    assert_eq!((img.width(), img.height()), (320, 240));
}
