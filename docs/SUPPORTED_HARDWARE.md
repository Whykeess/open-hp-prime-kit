# Supported Hardware Matrix

This matrix separates hardware observed during live USB HID runs from targets that exist only in code and offline `MockTransport` unit tests.

| Calculator | USB VID:PID | HID Endpoint Size | Framing | Status | Evidence |
| --- | --- | --- | --- | --- | --- |
| **HP Prime G2** | `03F0:2441` | 1024 B IN / 1024 B OUT | Legacy V1 + Protocol V2 (`0xFF 0xEC` + `0xFF` exit) | **Observed on hardware (macOS)** | Live USB HID session on macOS (`IN=1024B OUT=1024B`, `check_ready` ack `[59]`, `send_file` V1 & V2 up to 58,740 B, `recv_backup` 50 items, `recv_screen` format `10` 320×240 PNG); PID independently documented in [debrouxl/hplp#5](https://github.com/debrouxl/hplp/issues/5) (fw `2.1.14433`) and [usb-ids.gowdy.us/read/UD/03F0](https://usb-ids.gowdy.us/read/UD/03F0) (see [hplp#6](https://github.com/debrouxl/hplp/issues/6) for early G2 framing context). Note `REQ_FILE` (`0xF8`) timed out prior to adding UTF-16LE NUL termination + `0xF9` fallback (re-test pending reconnection), and `SEND_KEY` (`0xEC`) remains unverified on hardware |
| **HP Prime G1 (`fw >= 8151`)** | `03F0:1541` | 64 B IN / 64 B OUT | Legacy V1 (`0x00..=0xFE`) | **Implemented, hardware-untested** | PID + `64 B` descriptor/protocol logic covered offline via `MockTransport` tests in `protocol.rs` & `hid_desc.rs`; firmware/PID history also noted on [HP Museum](https://www.hpmuseum.org/forum/thread-52.html) |
| **HP Prime G1 (`fw < 8151`)** | `03F0:0441` | 64 B IN / 64 B OUT | Legacy V1 (`0x00..=0xFE`) | **Implemented, hardware-untested** | PID constant in `transport.rs`; shares 64 B `MockTransport` test path (no physical device test); HID & MSD reflashing on `0x0441` documented at [TI-Planet Linking Protocol](https://wiki.tiplanet.org/HP_Prime/Linking_Protocol) |

## Known Host OS Coverage

| OS | Transport / Build Status | Notes |
| --- | --- | --- |
| **macOS** | Builds & tests locally; live G2 tested | Persistent HID worker thread avoids `IOHIDManager` `CFRunLoopRef` lifetime crashes; requires **Input Monitoring** permission if prompted |
| **Linux** | Compiled & unit-tested in GitHub Actions CI | Requires `libhidapi-dev`, `libudev-dev`, `pkg-config`, GTK3/xkbcommon headers and `hidraw` `udev` rules for `03f0:0441/1541/2441`; runtime USB hardware unverified |
| **Windows** | Compiled & unit-tested in GitHub Actions CI | Uses `hidapi`; runtime USB hardware unverified |
