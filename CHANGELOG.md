# Changelog

## [1.0.0] - 2026-11-30

### Added
- Native Rust USB HID client (`hp-prime-native`) supporting Legacy V1 and Protocol V2 (`0xFF 0xEC` + `0xFF` exit) transfers.
- Desktop GUI (`Open HP Prime Kit`) with Dark and Light themes, Calculator Explorer (`Built-in` toggle and search filter), Note & HP PPL Editor with static linter, 320×240 screen capture / `1.5 s` live monitor, experimental 5-column Virtual Keypad (`0xEC`), and Activity Log Copy/Clear controls.
- Full CLI (`list`, `ls`, `ready`, `info`, `sync-time`, `screenshot`, `send`, `watch`, `new-app`, `get`, `backup`, `chat`, `key`, `inspect`, `gui`, `bundle-app`).
- macOS `.app` packager (`Open HP Prime Kit.app`) with `73x74` app icon support, `.hpppl` support, and `CSWD` note trailer stripping.
- Cross-platform Release CI publishing macOS, Linux, Windows archives and `SHA256SUMS.txt`.

### Hardware Verification
- Core USB HID operations (`check_ready`, `send_file` V1 & V2, `recv_backup`, `recv_screen`, `sync_date_time_now`) are hardware-tested on physical **HP Prime G2 (`03F0:2441`)** on macOS.
- **HP Prime G1** (`03F0:1541`, `03F0:0441`), Linux `hidraw`, and Windows runtime USB paths are verified in CI via build and `MockTransport` tests, pending live hardware verification.
