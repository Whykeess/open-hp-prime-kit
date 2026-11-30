# HP Prime USB HID Protocol Specification

Single source of truth for wire opcodes, packet framing, and file bundle formats implemented in [`crates/hp-prime-native/src/protocol.rs`](../crates/hp-prime-native/src/protocol.rs) and [`crates/hp-prime-native/src/hpfile.rs`](../crates/hp-prime-native/src/hpfile.rs).

## Command Opcodes (`protocol::cmd`)

| Constant | Opcode | Direction | Purpose |
| --- | --- | --- | --- |
| `CHECK_READY` | `0xFF` | Host ↔ Calc | Ping calculator readiness |
| `GET_INFOS` | `0xFA` | Host → Calc → Host | Query device/firmware info payload |
| `RECV_SCREEN` | `0xFC` | Host → Calc → Host | Request screen capture (format `8..11`, PNG = `10`) |
| `RECV_BACKUP` | `0xF9` | Host → Calc → Host | Stream all stored objects until `0xF9` sentinel |
| `REQ_FILE` | `0xF8` | Host → Calc → Host | Request single named object (UTF-16LE + NUL) |
| `RECV_FILE` | `0xF7` | Host → Calc | Transfer file/app/note to calculator |
| `CHAT` | `0xF2` | Host → Calc | Send UTF-16LE NUL-terminated message |
| `SEND_KEY` | `0xEC` | Host → Calc | Send single remote keycode (`0..=49`) |
| `SET_DATE_TIME` | `0xE7` | Host → Calc | Set calculator date and local time |

## Transfer State Machine

```mermaid
sequenceDiagram
  autonumber
  participant Host as Host (hp-prime-native)
  participant Calc as HP Prime (USB HID)

  Note over Host,Calc: Small Transfer (Legacy V1)
  Host->>Calc: [0x00, seq 0x00..0xFE] Virtual packet (0xF7 / 0xFA / 0xFC)
  Calc-->>Host: Reply or 0xFF Check-Ready ACK

  Note over Host,Calc: Single-Object Fetch (0xF8 + 0xF9 Fallback)
  Host->>Calc: 0xF8 REQ_FILE (UTF-16LE name + 0x00 0x00)
  alt Object returned within 1500 ms
    Calc-->>Host: 0xF7 file payload
  else Probe timeout
    Host->>Calc: 0xF9 RECV_BACKUP fallback scan
    Calc-->>Host: Stream objects ... [0xF9] sentinel
  end

  Note over Host,Calc: Large G2 Transfer (Protocol V2, OUT >= 1024B)
  Host->>Calc: 0xFA GET_INFOS (sync to Legacy state)
  Calc-->>Host: Device info payload
  Host->>Calc: Control [0x00, 0xFF, 0xEC] (switch to V2)
  loop Frames: start 0x01, cont 0x02..0xFD wrap
    Host->>Calc: V2 frame [0x00, seq, ...]
    Calc-->>Host: 0xFE ACK/NACK report (rewind on NACK)
  end
```

## HID Framing

### Legacy V1 Framing
- **Report layout**: `[0x00 (report ID), seq, payload...]` padded to `report_sizes.output_bytes + 1` bytes.
- **Sequence byte (`seq`)**: Starts at `0x00`, increments up to `0xFE`, and wraps `0xFE -> 0x00` (skipping `0xFF`, which G1/G2 firmware emits as an unsolicited ready/control marker).
- **Checksum**: CRC-16 CCITT (polynomial `0x1021`, initial value `0x0000`) stored little-endian at offsets `8..10` inside `0xF7`/`0xF8` headers and big-endian at `6..8` inside `0xFC` responses.

### Single-Object Request (`REQ_FILE` = `0xF8`) & Key Injection (`SEND_KEY` = `0xEC`)
- **`0xF8` (`REQ_FILE`)**: Encodes `[0xF8, 0x01, size(u32 BE), file_type, namelen, crc_lo, crc_hi, name_utf16le, 0x00, 0x00]`. Appending the trailing `0x00` `0x00` UTF-16LE NUL terminator is required for firmware C-string matching. `PrimeClient::recv_file` probes `0xF8` with a bounded timeout (`<= 1500 ms`) and falls back to scanning `recv_backup()` (`0xF9`) when `0xF8` times out cleanly.
- **`0xEC` (`SEND_KEY`)**: Encodes the 7-byte `libhpcalcs`/Connectivity Kit virtual packet `[0xEC, 0x01, 0x00, 0x00, 0x00, 0x01, keycode]`.

### Protocol V2 Framing (Large `0xF7` Transfers)
Used when sending via `send_file` on endpoints with `output_bytes >= 1024` and payload size exceeding `(output_bytes - 1) * 240` bytes (`protocol::send_file_v2`):
1. Calls `get_info()` (`0xFA`) to ensure a known Legacy state.
2. Sends control report `[0x00, 0xFF, 0xEC]` to switch to Protocol V2.
3. Streams frames built by `build_v2_frames`:
   - Start frame: `seq = 0x01`, little-endian `msg_id` (`u32`) and `msg_len` (`u32`), followed by payload bytes.
   - Continuation frames: `seq` cycles `0x02..=0xFD`, wrapping `0xFD -> 0x02` (`0x00`, `0x01`, `0xFE`, `0xFF` never used as continuation sequence numbers).
4. Drains incoming `0xFE` ACK/NACK reports after each frame (with NACK rewind retry up to `16` retries, then final completion wait). Mock unit tests verify `310 KB` and `1.2 MB` payloads, and `cargo bench -p hp-prime-native` benchmarks up to `4 MB`.
5. Exits Protocol V2 by sending a Legacy `CHECK_READY` (`0xFF`) packet and draining any remaining `0xFE` reports (`exit_v2_mode`, per [debrouxl/hplp PR #4](https://github.com/debrouxl/hplp/pull/4)) so subsequent commands on the same session stay synchronized. Uncompressed transfers only are implemented (HP's compressed V2 mode noted in PR #4 is not implemented).

## App Bundle & Note Wire Serialization
- **`.hpappdir` wire layout** (`hpfile::prepare_file_for_send`): packs uncompressed bundles with big-endian length prefixes:
  1. `[u32_be l1][.hpapp metadata]`
  2. `[u32_be l2][.hpappnote UTF-16LE + NUL]`
  3. `[u32_be l3][.hpappprgm UTF-16LE + NUL]`
  4. Zero or more sibling non-hidden files (e.g. `icon.png`): `[u32_be (fname_utf16le_nul.len() + data.len())][fname_utf16le\0][data]`.
- **`.hpappdir/icon.png` dimensions**: Per real G2 measurements on firmware `2.4.15515` ([JordiRigau/hp-prime-kit `apps.md`](https://github.com/JordiRigau/hp-prime-kit/blob/main/docs/topics/apps.md)), shipped app icons are `73x74` RGBA PNGs (`new-app` generates `73x74` RGBA); the calculator writes a half-size `37x38` RGBA copy back during round-trips.
- **`.hpnote` & `.hpprgm` formats**: `.hpnote` payloads contain UTF-16LE text followed by `U+0000` (`0x00` `0x00`) and a `CSWD110` formatting metadata trailer ([TI-Planet File Format wiki](https://wiki.tiplanet.org/HP_Prime/File_Format)), which `hpfile::extract_source_text` and `inspect_file` strip cleanly. Legacy unnamed `.hpprgm` containers start with `0C 00 ...` + little-endian payload length and are subject to firmware's `~64 KB` size limit noted on the same wiki.
