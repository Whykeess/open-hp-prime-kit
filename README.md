<div align="center">
  <img src="crates/hp-prime-native/assets/icon-256.png" width="96" height="96" alt="open-hp-prime-kit icon" />
  <h1>open-hp-prime-kit</h1>
  <p>
    Native Rust USB HID client and desktop GUI (<code>hp-prime-native</code>) for HP Prime calculators — G2 hardware-tested, G1 experimental.
  </p>
  <p>
    <a href="https://github.com/Whykeess/open-hp-prime-kit/actions/workflows/ci.yml"><img src="https://github.com/Whykeess/open-hp-prime-kit/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT" /></a>
  </p>
</div>

## Status

> [!NOTE]
> This is a personal tool and may be archived if I don't have the time, don't hit meaningful bugs, or forget about it.

**v1.0.0** — Core USB HID operations (`check_ready`, `send_file` Legacy V1 & Protocol V2, `recv_backup`, `recv_screen`, `sync_date_time_now`) are hardware-tested on physical **HP Prime G2 (`03F0:2441`)** on macOS. **HP Prime G1** (`03F0:1541`, `03F0:0441`), Linux, and Windows are implemented and tested in CI with `MockTransport`, pending live hardware verification.

<p align="center">
  <img src="docs/gui-preview.png" width="840" alt="Open HP Prime Kit desktop GUI with PPL linter and screen capture" />
</p>

## Features

- **Calculator Explorer**: Browse user and built-in apps (with **Built-in** toggle), programs, notes, lists, and matrices with live filtering (`0xF9`).
- **Note & PPL Editor**: Strip `CSWD` trailers and decode UTF-16LE notes, extract HP PPL source (`.hpprgm`, `.ppl`, `.hpppl`), lint common mistakes (`LOCAL` order, `!=`/`&&`/`||`, unclosed blocks), scaffold `.hpappdir` bundles, and upload edits over USB (`0xF7`).
- **Screen Capture & Virtual Keypad**: Export `320x240` PNG screenshots or toggle `1.5 s` live polling (`0xFC`), switch Dark/Light themes, and toggle the experimental 5-column remote keypad (`0xEC`).
- **CLI & File Watcher**: Scriptable transfers, single-object fetch (`0xF8` with `0xF9` fallback), full backups, clock sync (`0xE7`), chat banners (`0xF2`), and auto-sync on save.

## Supported Hardware

| Model | USB VID:PID | HID Report Size | Protocol / Framing | Verification |
| --- | --- | --- | --- | --- |
| **HP Prime G2** | `03F0:2441` | 1024 B IN / 1024 B OUT | Legacy V1 + Protocol V2 (`0xFF 0xEC`) | Exercised on G2 hardware + `MockTransport` |
| **HP Prime G1 (`fw >= 8151`)** | `03F0:1541` | 64 B IN / 64 B OUT | Legacy V1 (`0x00..=0xFE`) | `MockTransport` only (G1 hardware unverified) |
| **HP Prime G1 (`fw < 8151`)** | `03F0:0441` | 64 B IN / 64 B OUT | Legacy V1 (`0x00..=0xFE`) | `MockTransport` only (G1 hardware unverified) |

## Install & Run

Download prebuilt binaries (`Open-HP-Prime-Kit-macOS-arm64.app.zip`, `hp-prime-native-macos-arm64.tar.gz`, `hp-prime-native-linux-x86_64.tar.gz`, `hp-prime-native-windows-x86_64.zip`, and `SHA256SUMS.txt`) from [GitHub Releases](https://github.com/Whykeess/open-hp-prime-kit/releases), or build from source below.

> On macOS, the prebuilt `.app` is ad-hoc signed (not notarized); if Gatekeeper blocks it after unzipping, run `xattr -cr "Open HP Prime Kit.app"`.

### Build from Source

Install the [Rust toolchain](https://rustup.rs/) once, connect your HP Prime with a **data-capable** Micro-USB cable (not charge-only), and turn the calculator **ON**.

<details open>
<summary><strong>macOS (Apple Silicon / Intel)</strong></summary>

Build the release binary and package `Open HP Prime Kit.app`:

```bash
cargo build --release -p hp-prime-native
./target/release/hp-prime-native bundle-app --output dist
open "dist/Open HP Prime Kit.app"
```

Copy `Open HP Prime Kit.app` from `dist/` into **Applications** to launch it later without Terminal. Allow **Input Monitoring** if macOS prompts.

</details>

<details>
<summary><strong>Linux (Ubuntu / Debian)</strong></summary>

Install USB/GTK dependencies and grant `hidraw` access to HP Prime devices (`03f0:0441`, `03f0:1541`, `03f0:2441`), then launch the GUI:

```bash
sudo apt-get update && sudo apt-get install -y libhidapi-dev libudev-dev pkg-config libgtk-3-dev libxkbcommon-dev
cat <<'EOF' | sudo tee /etc/udev/rules.d/99-hp-prime.rules
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="03f0", ATTRS{idProduct}=="0441", MODE="0666"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="03f0", ATTRS{idProduct}=="1541", MODE="0666"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="03f0", ATTRS{idProduct}=="2441", MODE="0666"
EOF
sudo udevadm control --reload-rules && sudo udevadm trigger
cargo run --release -p hp-prime-native -- gui
```

</details>

<details>
<summary><strong>Windows</strong></summary>

Uses the standard Windows USB HID driver (no extra driver install needed):

```powershell
cargo run --release -p hp-prime-native -- gui
```

</details>

In the window, click **Scan USB** if the calculator isn't listed yet, drag and drop any `.hpprgm`, `.hpnote`, `.hpapp`, `.ppl`, `.hpppl`, or `.hpappdir` folder onto the window, and click **Send to Calculator**.

## Usage

Running `hp-prime-native` with no subcommand opens the desktop GUI.

```bash
hp-prime-native [GLOBAL OPTIONS] <COMMAND>
```

**Global Options:**

- `--pid <HEX>`: Filter USB Product ID (`2441`, `1541`, or `0441`)
- `--serial <SERIAL>`: Filter USB device by serial number
- `--report-size <BYTES>`: Override HID report payload size (`64` or `1024`)

**Commands:**

| Command | Purpose | Example |
| --- | --- | --- |
| `list` | List connected HP Prime USB HID devices | `hp-prime-native list` |
| `ls` | List objects stored on calculator | `hp-prime-native ls --all` |
| `ready` | Ping calculator readiness (`0xFF`) | `hp-prime-native ready` |
| `info` | Query device/firmware info (`0xFA`) | `hp-prime-native info` |
| `sync-time` | Set calculator clock to local system time (`0xE7`) | `hp-prime-native sync-time` |
| `screenshot` | Capture screen image (`0xFC`) | `hp-prime-native screenshot --format 10 -o screen.png` |
| `send` | Send file or `.hpappdir` bundle (`0xF7`) | `hp-prime-native send MyProg.ppl --name MyProg --type prgm --from-text` |
| `watch` | Re-send file or `.hpappdir` on every save | `hp-prime-native watch MyApp.hpappdir` |
| `new-app` | Scaffold runnable `<NAME>.hpappdir` template | `hp-prime-native new-app MyApp -o .` |
| `get` | Request/download single object (`0xF8`) | `hp-prime-native get MyProg --type prgm -o MyProg.hpprgm` |
| `backup` | Receive full backup into a directory (`0xF9`) | `hp-prime-native backup -o hp-prime-backup` |
| `chat` | Send UTF-16LE chat/command message (`0xF2`) | `hp-prime-native chat "Hello"` |
| `key` | Send single remote keycode (`0xEC`) | `hp-prime-native key 4` |
| `inspect` | Inspect file/bundle & lint HP PPL offline | `hp-prime-native inspect MyProg.hpprgm --extract-source out.ppl` |
| `gui` | Open desktop GUI (optional file pre-load) | `hp-prime-native gui MyProg.hpprgm` |
| `bundle-app` | Package `Open HP Prime Kit.app` on macOS | `hp-prime-native bundle-app -o dist` |

<details>
<summary><strong>Legacy Wine Wrapper (<code>crates/hp-prime-ck</code>, maintenance-only)</strong></summary>

Wraps HP's official Windows `.msi` installer under Wine on macOS:

```bash
cargo run -p hp-prime-ck -- --help
```

Flags: `--check-usb`, `--scale`, `--reinstall`, `--installer`, `--winecfg`, `--wine`, `--reset`, `--install-app`, and `build` (`--ck-installer`, `--out-dir`).

</details>

## Limitations & Not Supported

> [!WARNING]
> - **Untested platforms on real hardware**: G1 calculators (`03F0:1541`, `03F0:0441`), Linux `hidraw`, and Windows runtime USB paths are verified in CI via build/mock tests only. See [docs/SUPPORTED_HARDWARE.md](docs/SUPPORTED_HARDWARE.md).
> - **Single-file `get` (`0xF8`) & `key` (`0xEC`) caveats**: `recv_file` appends UTF-16LE NUL termination and falls back to `0xF9` (`recv_backup`) on timeout (mock-tested; live G2 re-test pending). Remote `0xEC` keypad execution uses standard 7-byte framing, but physical G1/G2 firmware acceptance is unverified.
> - **No firmware flashing**: ROM/bootloader recovery flashing is not implemented.
> - **Protocol V2 transfer model**: `send_file_v2` uses uncompressed Protocol V2 framing (HP's compressed V2 transfer mode is not implemented), exits back to Legacy via `0xFF`, and is mock-tested up to `1.2 MB` (`cargo bench` covers up to `4 MB`); legacy unnamed `.hpprgm` containers also carry a ~64 KB firmware size limit.
> - **No incremental directory API**: Both `ls` and the GUI **Calculator** panel refresh by running a full `recv_backup()` (`0xF9`).

## Development

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo bench -p hp-prime-native
```

- [`crates/hp-prime-native`](crates/hp-prime-native) — primary native USB HID client, protocol V1/V2, `.hpprgm`/`.hpappdir` tooling, GUI, and CLI.
- [`crates/hp-prime-ck`](crates/hp-prime-ck) — legacy (maintenance-only) macOS Wine `.app` wrapper for HP's Windows installer.
- [docs/PROTOCOL.md](docs/PROTOCOL.md) — wire opcodes, V1/V2 framing, and `.hpappdir` serialization.
- [docs/SUPPORTED_HARDWARE.md](docs/SUPPORTED_HARDWARE.md) — verified vs. untested hardware matrix.
- [docs/architecture.md](docs/architecture.md) — crate & module map.
- [CHANGELOG.md](CHANGELOG.md) — release notes and version history.
- [CONTRIBUTING.md](CONTRIBUTING.md) — contributor workflow & verification rules.

## License

Licensed under the [MIT License](LICENSE). Not affiliated with or endorsed by HP Inc. or Moravia Consulting.
