# Architecture Overview

## Workspace Crates

### 1. `crates/hp-prime-native` (Primary Client)
Cross-platform native Rust USB HID client, desktop GUI (`eframe`/`egui`), and CLI for HP Prime calculators:

- `transport`: USB HID discovery via `hidapi`, HID report size parsing (`hid_desc`), `PrimeModel` classification, OS troubleshooting hints (`ioreg` on macOS, `udev` guidance on Linux), and `MockTransport` for offline tests. See [SUPPORTED_HARDWARE.md](SUPPORTED_HARDWARE.md).
- `crc`: CRC-16 CCITT (`0x1021`, init `0x0000`) used for headers and payloads.
- `hpfile`: HP Prime container inspection, UTF-16LE conversion, HP PPL static linter (`lint_ppl_source`), `.hpappdir` scaffolding (`scaffold_app_bundle`), and bundle packing.
- `protocol`: Framed packet client (`PrimeClient`) implementing Legacy V1 and Protocol V2 transfers. See [PROTOCOL.md](PROTOCOL.md) for all opcodes and wire layouts.
- `gui`: Cross-platform `eframe` UI keeping all `hidapi` calls on a persistent worker thread (preserving macOS `IOHIDManager`'s `CFRunLoopRef` across operations).
- `bundle`: macOS `.app` packager writing `Info.plist`, embedding `assets/AppIcon.icns`, and running `codesign` when compiled for `target_os = "macos"`.

### 2. `crates/hp-prime-ck` (Legacy macOS Wine Wrapper)
Legacy macOS-only helper that locates/extracts HP's Windows Connectivity Kit installer (`Setup.exe` -> `.msi`), creates an isolated Wine prefix (`~/.local/share/hp-prime-ck/wineprefix`), sets Wine registry keys (`Version = win10`, font smoothing, `LogPixels` DPI, MSVC `DllOverrides`), patches `windows.ui.dll` (`pe_patch`), and builds a macOS `.app` launcher (`bundle`).
