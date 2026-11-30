use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

fn repo_root() -> Option<&'static Path> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())?;
    (root.join("docs/PROTOCOL.md").is_file()
        && root.join("README.md").is_file()
        && root.join("crates/hp-prime-ck/src/main.rs").is_file())
    .then_some(root)
}

#[test]
fn documented_protocol_opcodes_match_protocol_rs() {
    let Some(root) = repo_root() else {
        return;
    };
    let proto_doc = fs::read_to_string(root.join("docs/PROTOCOL.md")).expect("read PROTOCOL.md");
    let readme = fs::read_to_string(root.join("README.md")).expect("read README.md");
    let arch = fs::read_to_string(root.join("docs/architecture.md")).expect("read architecture.md");
    let proto_src = fs::read_to_string(root.join("crates/hp-prime-native/src/protocol.rs"))
        .expect("read protocol.rs");
    let crc_src =
        fs::read_to_string(root.join("crates/hp-prime-native/src/crc.rs")).expect("read crc.rs");

    let expected_cmds = [
        ("CHECK_READY", "0xFF"),
        ("GET_INFOS", "0xFA"),
        ("RECV_SCREEN", "0xFC"),
        ("RECV_BACKUP", "0xF9"),
        ("REQ_FILE", "0xF8"),
        ("RECV_FILE", "0xF7"),
        ("CHAT", "0xF2"),
        ("SEND_KEY", "0xEC"),
        ("SET_DATE_TIME", "0xE7"),
    ];

    for (name, hex) in expected_cmds {
        let needle = format!("pub const {name}: u8 = {hex};");
        assert!(
            proto_src.contains(&needle),
            "protocol.rs missing expected constant: {needle}"
        );
        assert!(
            proto_doc.contains(&format!("| `{name}` | `{hex}` |")),
            "docs/PROTOCOL.md missing table row for {name} = {hex}"
        );
        assert!(
            readme.contains(hex),
            "README.md missing documented opcode {hex} ({name})"
        );
    }

    // Ensure every backticked 0x.. hex token inside docs/PROTOCOL.md appears in protocol.rs or crc.rs.
    let allowed_framing_hex = BTreeSet::from(["0x00", "0x01", "0x02", "0xFD", "0xFE"]);
    let mut idx = 0usize;
    while let Some(pos) = proto_doc[idx..].find("`0x") {
        let start = idx + pos + 1;
        let end = proto_doc[start..]
            .find('`')
            .map(|e| start + e)
            .unwrap_or(proto_doc.len());
        idx = end;
        for tok in proto_doc[start..end].split(|c: char| !c.is_ascii_alphanumeric()) {
            if tok.starts_with("0x") {
                assert!(
                    proto_src.contains(tok)
                        || crc_src.contains(tok)
                        || allowed_framing_hex.contains(tok),
                    "docs/PROTOCOL.md cites `{tok}` not present in protocol.rs or crc.rs"
                );
            }
        }
    }

    assert!(!proto_doc.contains("0xFB") && !readme.contains("0xFB") && !arch.contains("0xFB"));
}

#[test]
fn readme_cli_commands_and_flags_match_live_help_and_sources() {
    let Some(root) = repo_root() else {
        return;
    };
    let readme = fs::read_to_string(root.join("README.md")).expect("read README.md");
    let ck_main = fs::read_to_string(root.join("crates/hp-prime-ck/src/main.rs"))
        .expect("read hp-prime-ck/src/main.rs");

    let bin = env!("CARGO_BIN_EXE_hp-prime-native");
    let help_out = Command::new(bin)
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(help_out.status.success());
    let top_help = String::from_utf8_lossy(&help_out.stdout);

    // Build combined help text across top-level + every documented subcommand.
    let subcommands = [
        "list",
        "ls",
        "ready",
        "info",
        "sync-time",
        "screenshot",
        "send",
        "watch",
        "new-app",
        "get",
        "backup",
        "chat",
        "key",
        "inspect",
        "gui",
        "bundle-app",
    ];

    let mut all_native_help = top_help.to_string();
    for cmd in subcommands {
        assert!(
            readme.contains(&format!("| `{cmd}` |")),
            "README CLI table missing `{cmd}`"
        );
        assert!(
            top_help.contains(&format!("  {cmd}")),
            "`hp-prime-native --help` missing `{cmd}`"
        );
        let sub = Command::new(bin)
            .args([cmd, "--help"])
            .output()
            .expect("run subcommand --help");
        assert!(sub.status.success(), "`{cmd} --help` failed");
        all_native_help.push_str(&String::from_utf8_lossy(&sub.stdout));
    }

    let ck_flags = [
        "--check-usb",
        "--scale",
        "--reinstall",
        "--installer",
        "--winecfg",
        "--wine",
        "--reset",
        "--install-app",
        "--ck-installer",
        "--out-dir",
    ];
    for flag in ck_flags {
        assert!(
            readme.contains(flag),
            "README missing documented hp-prime-ck flag {flag}"
        );
        let field = flag.trim_start_matches("--").replace('-', "_");
        assert!(
            ck_main.contains(&field),
            "hp-prime-ck main.rs missing field {field} for {flag}"
        );
    }

    let external_flags = BTreeSet::from([
        "--release",
        "--help",
        "--workspace",
        "--all-targets",
        "--reload-rules",
        "--check",
    ]);

    let mut idx = 0usize;
    let bytes = readme.as_bytes();
    while let Some(pos) = readme[idx..].find("--") {
        let start = idx + pos;
        let rest = &readme[start + 2..];
        let len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
            .count();
        idx = start + 2 + len;
        if len == 0 || (start > 0 && bytes[start - 1] == b'-') {
            continue;
        }
        let flag = &readme[start..start + 2 + len];
        if flag.chars().all(|c| c == '-') {
            continue;
        }
        let snake = flag.trim_start_matches("--").replace('-', "_");
        let in_help = external_flags.contains(flag)
            || all_native_help.contains(flag)
            || ck_main.contains(&snake);
        assert!(
            in_help,
            "README mentions flag `{flag}` not found in live CLI `--help` or `hp-prime-ck` sources"
        );
    }
}
