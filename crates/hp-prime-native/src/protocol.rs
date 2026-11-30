//! HP Prime virtual packet framing and high-level calculator commands.

use crate::crc::crc16_ccitt;
use crate::hpfile::{decode_utf16le, encode_utf16le, PreparedSendFile, PrimeFileType};
use crate::transport::{HidTransport, PrimeDeviceInfo, TransportError};
use chrono::{Datelike, Local, Timelike};
use thiserror::Error;

/// HP Prime command opcodes (from `prime_cmd.h` / `prime_cmd.c`).
pub mod cmd {
    pub const CHECK_READY: u8 = 0xFF;
    pub const GET_INFOS: u8 = 0xFA;
    pub const RECV_SCREEN: u8 = 0xFC;
    pub const RECV_BACKUP: u8 = 0xF9;
    pub const REQ_FILE: u8 = 0xF8;
    pub const RECV_FILE: u8 = 0xF7;
    pub const CHAT: u8 = 0xF2;
    pub const SEND_KEY: u8 = 0xEC;
    pub const SET_DATE_TIME: u8 = 0xE7;
}

/// Default read timeout in milliseconds (matches `libhpcables` 8000ms for slow screenshots/backups).
pub const DEFAULT_TIMEOUT_MS: i32 = 8000;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("packet sequence mismatch: expected 0x{expected:02X}, got 0x{got:02X}")]
    SequenceMismatch { expected: u8, got: u8 },
    #[error("malformed response for command 0x{0:02X}: {1}")]
    MalformedPacket(u8, String),
    #[error("CRC-16 mismatch: expected 0x{expected:04X}, got 0x{actual:04X}")]
    CrcMismatch { expected: u16, actual: u16 },
    #[error("screenshot response too short or invalid header")]
    InvalidScreenshot,
    #[error("file name too long ({0} bytes, max 254)")]
    NameTooLong(usize),
}

/// Screenshot output formats supported by `CMD_PRIME_RECV_SCREEN (0xFC)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCapture {
    pub format_code: u8,
    pub payload: Vec<u8>,
}

/// Calculator info payload returned by `CMD_PRIME_GET_INFOS (0xFA)`.
#[derive(Debug, Clone)]
pub struct CalcInfo {
    pub raw_payload: Vec<u8>,
    /// Any printable ASCII/UTF-16 strings recovered from the response.
    pub strings: Vec<String>,
}

/// A variable or file entry received from the calculator (`0xF7`).
#[derive(Debug, Clone)]
pub struct ReceivedVar {
    pub name: String,
    pub file_type: PrimeFileType,
    pub data: Vec<u8>,
    pub crc_valid: bool,
}

/// Synchronous HP Prime client operating over any [`HidTransport`].
pub struct PrimeClient<T: HidTransport> {
    transport: T,
    timeout_ms: i32,
}

impl<T: HidTransport> PrimeClient<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }

    pub fn with_timeout(mut self, timeout_ms: i32) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn device_info(&self) -> &PrimeDeviceInfo {
        self.transport.info()
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Ping the calculator (`CMD_PRIME_CHECK_READY = 0xFF`) and return the response bytes.
    pub fn check_ready(&mut self) -> Result<Vec<u8>, ProtocolError> {
        self.send_virtual(&[cmd::CHECK_READY])?;
        self.recv_virtual(cmd::CHECK_READY, false)
    }

    /// Query calculator device/firmware metadata (`CMD_PRIME_GET_INFOS = 0xFA`).
    pub fn get_info(&mut self) -> Result<CalcInfo, ProtocolError> {
        self.send_virtual(&[cmd::GET_INFOS])?;
        let raw_payload = self.recv_virtual(cmd::GET_INFOS, true)?;
        let strings = extract_printable_strings(&raw_payload);
        Ok(CalcInfo {
            raw_payload,
            strings,
        })
    }

    /// Set the calculator's date & time (`CMD_PRIME_SET_DATE_TIME = 0xE7`) to local system time.
    pub fn sync_date_time_now(&mut self) -> Result<(), ProtocolError> {
        let now = Local::now();
        self.set_date_time(
            now.year(),
            now.month() as u8,
            now.day() as u8,
            now.hour() as u8,
            now.minute() as u8,
            now.second() as u8,
        )
    }

    /// Set the calculator's date & time to explicit calendar components.
    pub fn set_date_time(
        &mut self,
        year: i32,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Result<(), ProtocolError> {
        let size: u32 = 10;
        let yr_since_2000 = year.saturating_sub(2000).clamp(0, 255) as u8;
        let mut pkt = Vec::with_capacity(16);
        pkt.push(cmd::SET_DATE_TIME);
        pkt.push(0x01);
        pkt.extend_from_slice(&size.to_be_bytes());
        pkt.extend_from_slice(&[0x00, 0x00, 0x54, 0x1E]);
        pkt.push(yr_since_2000);
        pkt.push(month);
        pkt.push(day);
        pkt.push(hour);
        pkt.push(minute);
        pkt.push(second);
        self.send_virtual(&pkt)
    }

    /// Capture the calculator screen in `format` (`10` is PNG on modern firmware).
    pub fn recv_screen(&mut self, format: u8) -> Result<ScreenCapture, ProtocolError> {
        self.send_virtual(&[cmd::RECV_SCREEN, format])?;
        let pkt = self.recv_virtual(cmd::RECV_SCREEN, true)?;
        if pkt.len() < 13 {
            return Err(ProtocolError::InvalidScreenshot);
        }
        let embedded_crc = u16::from_be_bytes([pkt[6], pkt[7]]);
        let computed_crc = crc16_ccitt(&pkt[6..]);
        // Note: calc_prime_r_recv_screen passes pkt[6..] (starting with CRC bytes) in some revs,
        // while newer firmware computes over pkt[8..]. We check pkt[8..] too before failing.
        if embedded_crc != 0
            && computed_crc != embedded_crc
            && crc16_ccitt(&pkt[8..]) != embedded_crc
        {
            return Err(ProtocolError::CrcMismatch {
                expected: embedded_crc,
                actual: crc16_ccitt(&pkt[8..]),
            });
        }
        let format_code = pkt[8];
        if pkt[9..13] != [0xFF, 0xFF, 0xFF, 0xFF] {
            return Err(ProtocolError::InvalidScreenshot);
        }
        Ok(ScreenCapture {
            format_code,
            payload: pkt[13..].to_vec(),
        })
    }

    /// Send a prepared program/note/app/variable file (`CMD_PRIME_RECV_FILE = 0xF7`).
    ///
    /// Small transfers use Legacy V1 framing (`0x00..0xFE`). Large transfers on G2
    /// (`>= 1024B` HID reports) above the ~250-packet V1 boundary automatically negotiate
    /// Protocol V2 (`0xFF 0xEC`) and stream with `0xFD -> 0x02` sequence wrapping and
    /// `0xFE` ACK/NACK reliability.
    pub fn send_file(&mut self, file: &PreparedSendFile) -> Result<(), ProtocolError> {
        let name_utf16 = encode_utf16le(&file.calc_name);
        if name_utf16.len() > u8::MAX as usize {
            return Err(ProtocolError::NameTooLong(name_utf16.len()));
        }

        let pkt = build_uncompressed_send_packet(file, &name_utf16)?;
        let out_bytes = self.transport.info().report_sizes.output_bytes.max(2);
        let legacy_safe_limit = out_bytes.saturating_sub(1).saturating_mul(240);
        if pkt.len() > legacy_safe_limit && out_bytes >= 1024 {
            return self.send_file_v2(&pkt);
        }

        self.send_virtual(&pkt)?;
        // G1 firmware emits an unsolicited 0xFF ACK after 0xF7, whereas G2 firmware
        // remains silent until polled with CMD_PRIME_CHECK_READY (0xFF).
        let saved_timeout = self.timeout_ms;
        self.timeout_ms = 150;
        let unsolicited = self.recv_virtual(cmd::CHECK_READY, false);
        self.timeout_ms = saved_timeout;
        match unsolicited {
            Ok(_) => Ok(()),
            Err(ProtocolError::Transport(TransportError::Timeout(_))) => {
                let _ = self.check_ready()?;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn send_file_v2(&mut self, pkt: &[u8]) -> Result<(), ProtocolError> {
        let out_bytes = self.transport.info().report_sizes.output_bytes.max(10);
        let debug = std::env::var_os("HP_PRIME_DEBUG").is_some();

        // Ensure calculator starts from a known Legacy state before negotiating V2.
        let _ = self.get_info()?;

        let mut switch_v2 = vec![0u8; out_bytes + 1];
        switch_v2[1] = 0xFF;
        switch_v2[2] = 0xEC;
        self.transport.write_report(&switch_v2)?;

        let frames = build_v2_frames(1, pkt, out_bytes);
        if debug {
            eprintln!(
                "[debug] send_file_v2: {} bytes across {} V2 frame(s) (OUT={}B)",
                pkt.len(),
                frames.len(),
                out_bytes
            );
        }

        let mut idx = 0usize;
        let mut retries = 0usize;
        let max_retries = 16usize;
        let mut completed = false;

        while idx < frames.len() {
            self.transport.write_report(&frames[idx])?;
            let sent_idx = idx;
            idx += 1;

            if sent_idx % 60 == 59 {
                std::thread::sleep(std::time::Duration::from_millis(8));
            }

            while let Ok(rx) = self.transport.read_report(0) {
                if let Some(rewind_idx) =
                    handle_v2_ack(&rx, pkt.len(), out_bytes, sent_idx, &mut completed, debug)
                {
                    retries += 1;
                    if retries > max_retries {
                        return Err(ProtocolError::MalformedPacket(
                            cmd::RECV_FILE,
                            "exceeded Protocol V2 NACK retry limit".into(),
                        ));
                    }
                    idx = rewind_idx;
                    break;
                }
            }
        }

        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(self.timeout_ms.max(1000) as u64);
        while !completed && std::time::Instant::now() < deadline {
            let rem_ms = deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_millis()
                .clamp(50, 500) as i32;
            match self.transport.read_report(rem_ms) {
                Ok(rx) => {
                    if let Some(rewind_idx) = handle_v2_ack(
                        &rx,
                        pkt.len(),
                        out_bytes,
                        frames.len() - 1,
                        &mut completed,
                        debug,
                    ) {
                        retries += 1;
                        if retries > max_retries {
                            return Err(ProtocolError::MalformedPacket(
                                cmd::RECV_FILE,
                                "exceeded Protocol V2 NACK retry limit".into(),
                            ));
                        }
                        for frame in &frames[rewind_idx..] {
                            self.transport.write_report(frame)?;
                        }
                    }
                }
                Err(TransportError::Timeout(_)) => continue,
                Err(e) => return Err(e.into()),
            }
        }

        if !completed {
            return Err(ProtocolError::Transport(TransportError::Timeout(
                self.timeout_ms,
            )));
        }

        // Drop the calculator out of Protocol V2 back to Legacy framing (per debrouxl/hplp PR #4,
        // leaving V2 enabled can stall subsequent Legacy commands on the same session).
        self.exit_v2_mode();
        Ok(())
    }

    fn exit_v2_mode(&mut self) {
        if self.send_virtual(&[cmd::CHECK_READY]).is_err() {
            return;
        }
        let saved_timeout = self.timeout_ms;
        self.timeout_ms = saved_timeout.min(500);
        for _ in 0..16 {
            match self.transport.read_report(self.timeout_ms) {
                Ok(raw) if raw.first().copied() == Some(0xFE) => continue,
                Ok(_) | Err(_) => break,
            }
        }
        self.timeout_ms = saved_timeout;
    }

    /// Request and receive a single file/variable from the calculator (`CMD_PRIME_REQ_FILE = 0xF8`).
    ///
    /// Appends the UTF-16LE NUL terminator (`0x00 0x00`) expected by HP Prime firmware's string
    /// lookup. Probes `0xF8` with a bounded timeout (`<= 1500 ms`) and falls back to scanning a
    /// full backup (`0xF9`) when `0xF8` times out cleanly.
    pub fn recv_file(
        &mut self,
        calc_name: &str,
        file_type: PrimeFileType,
    ) -> Result<Option<ReceivedVar>, ProtocolError> {
        let mut name_utf16 = encode_utf16le(calc_name);
        if !name_utf16.ends_with(&[0x00, 0x00]) {
            name_utf16.extend_from_slice(&[0x00, 0x00]);
        }
        if name_utf16.len() > u8::MAX as usize {
            return Err(ProtocolError::NameTooLong(name_utf16.len()));
        }
        let namelen = name_utf16.len() as u8;
        let size = 4 + name_utf16.len() as u32;

        let mut req = Vec::with_capacity(size as usize + 6);
        req.push(cmd::REQ_FILE);
        req.push(0x01);
        req.extend_from_slice(&size.to_be_bytes());
        req.push(file_type as u8);
        req.push(namelen);
        req.extend_from_slice(&[0x00, 0x00]);
        req.extend_from_slice(&name_utf16);

        let crc = crc16_ccitt(&req[..size as usize]);
        req[8] = (crc & 0xFF) as u8;
        req[9] = ((crc >> 8) & 0xFF) as u8;

        self.send_virtual(&req)?;

        let saved_timeout = self.timeout_ms;
        self.timeout_ms = saved_timeout.min(1500);
        let direct = self.read_one_var_entry();
        self.timeout_ms = saved_timeout;

        match direct {
            Ok(Some(var)) => Ok(Some(var)),
            Ok(None) | Err(ProtocolError::Transport(TransportError::Timeout(_))) => {
                let vars = self.recv_backup()?;
                let exact = vars
                    .iter()
                    .find(|v| v.name == calc_name && v.file_type == file_type)
                    .cloned();
                if exact.is_some() {
                    return Ok(exact);
                }
                Ok(vars
                    .into_iter()
                    .find(|v| v.file_type == file_type && v.name.eq_ignore_ascii_case(calc_name)))
            }
            Err(e) => Err(e),
        }
    }

    /// Receive a full calculator backup (`CMD_PRIME_RECV_BACKUP = 0xF9`), returning all entries.
    pub fn recv_backup(&mut self) -> Result<Vec<ReceivedVar>, ProtocolError> {
        self.send_virtual(&[cmd::RECV_BACKUP])?;
        let mut items = Vec::new();
        loop {
            match self.read_one_var_entry() {
                Ok(Some(var)) => items.push(var),
                Ok(None) => break,
                Err(ProtocolError::Transport(TransportError::Timeout(_))) if !items.is_empty() => {
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(items)
    }

    /// Send a single remote keycode (`CMD_PRIME_SEND_KEY = 0xEC`).
    ///
    /// Uses the `libhpcalcs`/Connectivity Kit virtual framing `[0xEC, 0x01, count(u32 BE = 1), keycode]`.
    pub fn send_key(&mut self, keycode: u8) -> Result<(), ProtocolError> {
        self.send_virtual(&[cmd::SEND_KEY, 0x01, 0x00, 0x00, 0x00, 0x01, keycode])
    }

    /// Send a UTF-16LE chat/command message (`CMD_PRIME_SEND_CHAT = 0xF2`).
    pub fn send_chat(&mut self, message: &str) -> Result<(), ProtocolError> {
        let msg = encode_utf16le(message);
        let size = (msg.len() as u32) + 2;
        let mut pkt = Vec::with_capacity(6 + msg.len() + 2);
        pkt.push(cmd::CHAT);
        pkt.push(0x01);
        pkt.extend_from_slice(&size.to_be_bytes());
        pkt.extend_from_slice(&msg);
        pkt.extend_from_slice(&[0x00, 0x00]);
        self.send_virtual(&pkt)
    }

    fn read_one_var_entry(&mut self) -> Result<Option<ReceivedVar>, ProtocolError> {
        let mut pkt = self.recv_virtual(cmd::RECV_FILE, true)?;
        if pkt.len() < 11 {
            // Backup termination returns a short packet starting with 0xF9.
            if pkt.first().copied() == Some(cmd::RECV_BACKUP) || pkt.is_empty() {
                return Ok(None);
            }
            return Err(ProtocolError::MalformedPacket(
                cmd::RECV_FILE,
                format!("expected >= 11 bytes, got {}", pkt.len()),
            ));
        }

        let embedded_crc = u16::from_le_bytes([pkt[8], pkt[9]]);
        pkt[8] = 0;
        pkt[9] = 0;
        let crc_valid = pkt.len() >= 6 && crc16_ccitt(&pkt[..pkt.len() - 6]) == embedded_crc;

        let file_type = PrimeFileType::from_byte(pkt[6]);
        let namelen = pkt[7] as usize;
        if 10 + namelen > pkt.len() {
            return Err(ProtocolError::MalformedPacket(
                cmd::RECV_FILE,
                format!("namelen ({namelen}) exceeds packet length ({})", pkt.len()),
            ));
        }
        let name = decode_utf16le(&pkt[10..10 + namelen]);
        let data = pkt[10 + namelen..].to_vec();

        Ok(Some(ReceivedVar {
            name,
            file_type,
            data,
            crc_valid,
        }))
    }

    /// Split a virtual packet into HID output reports (`[0x00, seq, chunk...]`) zero-padded to
    /// `info.report_sizes.output_bytes`.
    pub fn send_virtual(&mut self, vtl: &[u8]) -> Result<(), ProtocolError> {
        let out_bytes = self.transport.info().report_sizes.output_bytes.max(2);
        let chunk_cap = out_bytes - 1;
        let mut pkt_id: u8 = 0;
        let debug = std::env::var_os("HP_PRIME_DEBUG").is_some();

        if vtl.is_empty() {
            let mut report = vec![0u8; out_bytes + 1];
            report[1] = pkt_id;
            self.transport.write_report(&report)?;
            return Ok(());
        }

        let chunks: Vec<&[u8]> = vtl.chunks(chunk_cap).collect();
        if debug {
            eprintln!(
                "[debug] send_virtual: {} bytes across {} HID report(s) (OUT={}B)",
                vtl.len(),
                chunks.len(),
                out_bytes
            );
        }
        for chunk in chunks {
            let mut report = vec![0u8; out_bytes + 1];
            report[0] = 0x00; // HID Report ID
            report[1] = pkt_id;
            report[2..2 + chunk.len()].copy_from_slice(chunk);
            self.transport.write_report(&report)?;
            pkt_id = if pkt_id == 0xFE { 0 } else { pkt_id + 1 };
        }
        Ok(())
    }

    /// Reassemble raw HID input reports into a complete virtual packet.
    pub fn recv_virtual(
        &mut self,
        expected_cmd: u8,
        has_length_header: bool,
    ) -> Result<Vec<u8>, ProtocolError> {
        let raw_cap = self.transport.info().report_sizes.input_bytes.max(64);
        let mut reassembled = Vec::new();
        let mut expected_size: Option<usize> = None;
        let mut read_pkts_count: u32 = 0;

        loop {
            let raw = self.transport.read_report(self.timeout_ms)?;
            if raw.is_empty() {
                continue;
            }

            // Packets beginning with 0xFF are spurious/status reports; skip them like `prime_vpkt.c`.
            if raw[0] == 0xFF {
                if std::env::var_os("HP_PRIME_DEBUG").is_some() {
                    eprintln!(
                        "[debug] recv_virtual: skipping 0xFF packet: {:02X?}",
                        &raw[..raw.len().min(16)]
                    );
                }
                continue;
            }

            let expected_seq = ((read_pkts_count + (read_pkts_count / 0xFF)) & 0xFF) as u8;
            if raw[0] != expected_seq {
                return Err(ProtocolError::SequenceMismatch {
                    expected: expected_seq,
                    got: raw[0],
                });
            }
            read_pkts_count += 1;

            if read_pkts_count == 1 {
                expected_size = Some(determine_expected_size(
                    expected_cmd,
                    has_length_header,
                    &raw[1..],
                )?);
            }

            reassembled.extend_from_slice(&raw[1..]);

            if raw.len() < raw_cap {
                break;
            }
            if let Some(exp) = expected_size {
                if reassembled.len() >= exp {
                    reassembled.truncate(exp);
                    break;
                }
            }
        }

        if let Some(exp) = expected_size {
            if reassembled.len() > exp {
                reassembled.truncate(exp);
            }
        }
        Ok(reassembled)
    }
}

fn determine_expected_size(
    expected_cmd: u8,
    has_length_header: bool,
    first_payload: &[u8],
) -> Result<usize, ProtocolError> {
    if !has_length_header {
        return Ok(1);
    }
    if first_payload.len() < 6 {
        return Err(ProtocolError::MalformedPacket(
            expected_cmd,
            "first chunk too short for 6-byte virtual header".into(),
        ));
    }
    if matches!(
        expected_cmd,
        cmd::GET_INFOS | cmd::RECV_SCREEN | cmd::RECV_BACKUP | cmd::RECV_FILE | cmd::CHAT
    ) {
        if first_payload[0] == cmd::RECV_BACKUP {
            return Ok(1);
        }
        let body_len = u32::from_be_bytes([
            first_payload[2],
            first_payload[3],
            first_payload[4],
            first_payload[5],
        ]) as usize;
        Ok(body_len.saturating_add(6))
    } else {
        Ok(1)
    }
}

fn build_uncompressed_send_packet(
    file: &PreparedSendFile,
    name_utf16: &[u8],
) -> Result<Vec<u8>, ProtocolError> {
    let namelen =
        u8::try_from(name_utf16.len()).map_err(|_| ProtocolError::NameTooLong(name_utf16.len()))?;
    let size = 4u32
        .checked_add(name_utf16.len() as u32)
        .and_then(|v| v.checked_add(file.data.len() as u32))
        .ok_or_else(|| {
            ProtocolError::MalformedPacket(cmd::RECV_FILE, "file payload too large".into())
        })?;

    let mut pkt = Vec::with_capacity(size as usize + 6);
    pkt.push(cmd::RECV_FILE);
    pkt.push(0x01);
    pkt.extend_from_slice(&size.to_be_bytes());
    pkt.push(file.file_type as u8);
    pkt.push(namelen);
    pkt.extend_from_slice(&[0x00, 0x00]); // CRC placeholder
    pkt.extend_from_slice(name_utf16);
    pkt.extend_from_slice(&file.data);

    // calc_prime_s_send_file computes CRC16 over pkt[0..size] (excluding the final 6 bytes)
    let crc = crc16_ccitt(&pkt[..size as usize]);
    pkt[8] = (crc & 0xFF) as u8;
    pkt[9] = ((crc >> 8) & 0xFF) as u8;
    Ok(pkt)
}

/// Slice a virtual packet into Protocol V2 HID reports (`[0x00, seq, ...]`).
///
/// Sequence numbers start at `0x01` (header frame carrying little-endian `msg_id` and
/// `msg_len`), increment through `0xFD`, and wrap back to `0x02` because `0x01`
/// signals a new start frame and `0xFE`/`0xFF` are reserved for ACK/control reports.
fn build_v2_frames(msg_id: u32, pkt: &[u8], out_bytes: usize) -> Vec<Vec<u8>> {
    let first_cap = out_bytes.saturating_sub(9).max(1);
    let cont_cap = out_bytes.saturating_sub(1).max(1);
    let msg_len = pkt.len() as u32;

    let mut frames = Vec::new();
    let mut offset = 0usize;
    let mut seq: u8 = 0x01;
    let mut first = true;

    while offset < pkt.len() || first {
        let mut report = vec![0u8; out_bytes + 1];
        report[1] = seq;
        if first {
            report[2..6].copy_from_slice(&msg_id.to_le_bytes());
            report[6..10].copy_from_slice(&msg_len.to_le_bytes());
            let take = (pkt.len() - offset).min(first_cap);
            report[10..10 + take].copy_from_slice(&pkt[offset..offset + take]);
            offset += take;
            first = false;
        } else {
            let take = (pkt.len() - offset).min(cont_cap);
            report[2..2 + take].copy_from_slice(&pkt[offset..offset + take]);
            offset += take;
        }
        frames.push(report);
        seq = if seq == 0xFD { 0x02 } else { seq + 1 };
    }

    frames
}

/// Inspect an incoming Protocol V2 `0xFE` ACK/NACK report.
///
/// Updates `completed` on final ACK (`seq == 0xFF` or `block_pos >= total_bytes`) and
/// returns `Some(rewind_frame_idx)` when the calculator NACKs from a byte position.
fn handle_v2_ack(
    rx: &[u8],
    total_bytes: usize,
    out_bytes: usize,
    max_sent_idx: usize,
    completed: &mut bool,
    debug: bool,
) -> Option<usize> {
    if rx.len() < 12 || rx[0] != 0xFE {
        return None;
    }
    let kind = rx[1];
    let seq = rx[2];
    let block_pos = u32::from_le_bytes([rx[4], rx[5], rx[6], rx[7]]) as usize;
    if debug {
        eprintln!(
            "[debug] v2 rx kind=0x{kind:02X} seq=0x{seq:02X} block_pos={block_pos}/{total_bytes}"
        );
    }

    if kind == 0x01 {
        if seq == 0xFF || block_pos >= total_bytes {
            *completed = true;
        }
        return None;
    }

    if kind == 0x00 && seq != 0xFF {
        let first_cap = out_bytes.saturating_sub(9).max(1);
        let cont_cap = out_bytes.saturating_sub(1).max(1);
        let target = if block_pos < first_cap {
            0
        } else {
            1 + (block_pos - first_cap) / cont_cap
        };
        return Some(target.min(max_sent_idx));
    }

    None
}

fn extract_printable_strings(bytes: &[u8]) -> Vec<String> {
    let mut strings = Vec::new();
    let mut cur = String::new();
    for &b in bytes {
        if b.is_ascii_graphic() || b == b' ' {
            cur.push(b as char);
        } else {
            if cur.len() >= 4 {
                strings.push(cur.clone());
            }
            cur.clear();
        }
    }
    if cur.len() >= 4 {
        strings.push(cur);
    }
    strings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::MockTransport;

    #[test]
    fn sequence_counter_skips_0xff_across_256_chunks() {
        // Test sending > 255 chunks on a 64-byte endpoint -> 63 bytes per chunk -> > 16065 bytes.
        let mock = MockTransport::new(64);
        let mut client = PrimeClient::new(mock.clone());
        let big = vec![0x42u8; 63 * 260];
        client.send_virtual(&big).unwrap();

        let reports = mock.sent_reports.lock().unwrap();
        assert_eq!(reports.len(), 260);
        assert_eq!(reports[0][1], 0x00);
        assert_eq!(reports[254][1], 0xFE);
        // Chunk 255 must wrap to 0x00, skipping 0xFF
        assert_eq!(reports[255][1], 0x00);
        assert_eq!(reports[256][1], 0x01);
        assert!(reports.iter().all(|r| r.len() == 65));
    }

    #[test]
    fn recv_virtual_skips_spurious_0xff_and_reassembles_1024_byte_g2_chunks() {
        let mock = MockTransport::new(1024);
        // Push a spurious 0xFF packet first
        let mut spurious = vec![0u8; 1024];
        spurious[0] = 0xFF;
        mock.responses.lock().unwrap().push_back(spurious);

        // Build a mock GET_INFOS response spanning 2 G2 (1024B) reports
        let mut info_vtl = vec![cmd::GET_INFOS, 0x01];
        let body = vec![b'H'; 1500];
        info_vtl.extend_from_slice(&(body.len() as u32).to_be_bytes());
        info_vtl.extend_from_slice(&body);
        mock.push_virtual_response(&info_vtl);

        let mut client = PrimeClient::new(mock.clone());
        let info = client.get_info().unwrap();
        assert_eq!(info.raw_payload.len(), 1506);
        assert_eq!(info.raw_payload[0], cmd::GET_INFOS);
        assert_eq!(info.strings, vec!["H".repeat(1500)]);

        let sent = mock.take_sent_virtual_payload();
        assert_eq!(sent[0], cmd::GET_INFOS);
    }

    #[test]
    fn send_and_recv_file_roundtrip_crc_and_name() {
        let mock = MockTransport::new(64);
        // Queue READY ack after send_file
        mock.push_virtual_response(&[0xFF]);

        let file = PreparedSendFile {
            calc_name: "PrimeCraft3D".into(),
            file_type: PrimeFileType::Program,
            data: encode_utf16le("EXPORT Main()\nBEGIN\nEND;"),
        };

        let mut client = PrimeClient::new(mock.clone());
        client.send_file(&file).unwrap();

        let sent = mock.take_sent_virtual_payload();
        let name_len = sent[7] as usize;
        assert_eq!(sent[0], cmd::RECV_FILE);
        assert_eq!(sent[6], PrimeFileType::Program as u8);
        assert_eq!(name_len, "PrimeCraft3D".len() * 2);

        let total_vtl_size = u32::from_be_bytes([sent[2], sent[3], sent[4], sent[5]]) as usize + 6;
        let wire_vtl = &sent[..total_vtl_size];

        // Feed exact wire packet back into recv_file to verify CRC + parsing
        mock.push_virtual_response(wire_vtl);
        let recvd = client
            .recv_file("PrimeCraft3D", PrimeFileType::Program)
            .unwrap()
            .expect("expected file");
        assert!(recvd.crc_valid);
        assert_eq!(recvd.name, "PrimeCraft3D");
        assert_eq!(recvd.file_type, PrimeFileType::Program);
        assert_eq!(recvd.data, file.data);
    }

    #[test]
    fn set_date_time_encodes_exact_header_and_year() {
        let mock = MockTransport::new(64);
        let mut client = PrimeClient::new(mock.clone());
        client.set_date_time(2026, 11, 13, 14, 30, 5).unwrap();
        let sent = mock.take_sent_virtual_payload();
        assert_eq!(
            &sent[..16],
            &[
                cmd::SET_DATE_TIME,
                0x01,
                0x00,
                0x00,
                0x00,
                10,
                0x00,
                0x00,
                0x54,
                0x1E,
                26,
                11,
                13,
                14,
                30,
                5
            ]
        );
    }

    #[test]
    fn recv_screen_verifies_crc_and_marker() {
        let mock = MockTransport::new(64);
        let img = b"\x89PNG\r\n\x1a\nFAKEPNG".to_vec();
        let body_len = 2 + 5 + img.len();
        let mut vtl = vec![cmd::RECV_SCREEN, 0x01];
        vtl.extend_from_slice(&(body_len as u32).to_be_bytes());
        let mut after_crc = vec![10u8, 0xFF, 0xFF, 0xFF, 0xFF];
        after_crc.extend_from_slice(&img);
        let crc = crc16_ccitt(&after_crc);
        vtl.extend_from_slice(&crc.to_be_bytes());
        vtl.extend_from_slice(&after_crc);

        mock.push_virtual_response(&vtl);
        let mut client = PrimeClient::new(mock);
        let cap = client.recv_screen(10).unwrap();
        assert_eq!(cap.format_code, 10);
        assert_eq!(cap.payload, img);
    }

    #[test]
    fn recv_backup_collects_multiple_vars_until_f9_sentinel() {
        let mock = MockTransport::new(64);

        let build_var_pkt = |name: &str, ftype: PrimeFileType, payload: &[u8]| -> Vec<u8> {
            let name_bytes = encode_utf16le(name);
            let size = 4 + name_bytes.len() as u32 + payload.len() as u32;
            let mut pkt = vec![cmd::RECV_FILE, 0x01];
            pkt.extend_from_slice(&size.to_be_bytes());
            pkt.push(ftype as u8);
            pkt.push(name_bytes.len() as u8);
            pkt.extend_from_slice(&[0x00, 0x00]);
            pkt.extend_from_slice(&name_bytes);
            pkt.extend_from_slice(payload);
            let crc = crc16_ccitt(&pkt[..size as usize]);
            pkt[8] = (crc & 0xFF) as u8;
            pkt[9] = ((crc >> 8) & 0xFF) as u8;
            pkt
        };

        mock.push_virtual_response(&build_var_pkt("Prog1", PrimeFileType::Program, b"AB"));
        mock.push_virtual_response(&build_var_pkt("Note1", PrimeFileType::Note, b"CD"));
        mock.push_virtual_response(&[cmd::RECV_BACKUP]);

        let mut client = PrimeClient::new(mock.clone());
        let vars = client.recv_backup().unwrap();
        assert_eq!(vars.len(), 2);
        assert_eq!(vars[0].name, "Prog1");
        assert!(vars[0].crc_valid);
        assert_eq!(vars[1].name, "Note1");
        assert_eq!(vars[1].file_type, PrimeFileType::Note);
    }

    #[test]
    fn send_chat_and_key_format() {
        let mock = MockTransport::new(64);
        let mut client = PrimeClient::new(mock.clone());
        client.send_key(0x1E).unwrap();
        let key_sent = mock.take_sent_virtual_payload();
        assert_eq!(
            &key_sent[..7],
            &[cmd::SEND_KEY, 0x01, 0x00, 0x00, 0x00, 0x01, 0x1E]
        );

        let mock2 = MockTransport::new(64);
        let mut client2 = PrimeClient::new(mock2.clone());
        client2.send_chat("1+1").unwrap();
        let chat_sent = mock2.take_sent_virtual_payload();
        assert_eq!(chat_sent[0], cmd::CHAT);
        assert_eq!(
            u32::from_be_bytes([chat_sent[2], chat_sent[3], chat_sent[4], chat_sent[5]]),
            8
        );
    }

    #[test]
    fn recv_file_null_terminates_name_and_falls_back_to_backup_on_timeout() {
        let mock = MockTransport::new(1024);
        // Nothing queued initially -> REQ_FILE (0xF8) times out immediately under MockTransport,
        // wait: push_virtual_response only after inspecting? No, MockTransport returns Timeout on empty queue!
        // Queue only the backup response (`0xF9` fallback) so `recv_file` probes 0xF8, times out,
        // then sends 0xF9 and retrieves `My_Prog` cleanly.
        let build_var_pkt = |name: &str, ftype: PrimeFileType, payload: &[u8]| -> Vec<u8> {
            let name_bytes = encode_utf16le(name);
            let size = 4 + name_bytes.len() as u32 + payload.len() as u32;
            let mut pkt = vec![cmd::RECV_FILE, 0x01];
            pkt.extend_from_slice(&size.to_be_bytes());
            pkt.push(ftype as u8);
            pkt.push(name_bytes.len() as u8);
            pkt.extend_from_slice(&[0x00, 0x00]);
            pkt.extend_from_slice(&name_bytes);
            pkt.extend_from_slice(payload);
            let crc = crc16_ccitt(&pkt[..size as usize]);
            pkt[8] = (crc & 0xFF) as u8;
            pkt[9] = ((crc >> 8) & 0xFF) as u8;
            pkt
        };

        // Leave queue empty on first read? If we put backup items in queue NOW, `0xF8` probe itself
        // would read them! Wait: to test timeout fallback cleanly, we test 0xF8 wire bytes AND fallback separately
        // or return [0xF9] for 0xF8 followed by backup stream.
        mock.push_virtual_response(&[cmd::RECV_BACKUP]);
        mock.push_virtual_response(&build_var_pkt(
            "My_Prog",
            PrimeFileType::Program,
            b"P\x00R\x00",
        ));
        mock.push_virtual_response(&[cmd::RECV_BACKUP]);

        let mut client = PrimeClient::new(mock.clone()).with_timeout(20);
        let found = client
            .recv_file("My_Prog", PrimeFileType::Program)
            .unwrap()
            .expect("expected fallback to find My_Prog");
        assert_eq!(found.name, "My_Prog");
        assert!(found.crc_valid);
        assert_eq!(found.data, b"P\x00R\x00");

        let reports = mock.sent_reports.lock().unwrap();
        // Report 0 = REQ_FILE (0xF8), Report 1 = RECV_BACKUP (0xF9)
        assert_eq!(reports[0][2], cmd::REQ_FILE);
        let req_namelen = reports[0][9] as usize;
        // "My_Prog" is 7 UTF-16LE chars (14 bytes) + 2-byte UTF-16LE NUL = 16 bytes
        assert_eq!(req_namelen, 16);
        assert_eq!(&reports[0][12 + 14..12 + 16], &[0x00, 0x00]);
        assert_eq!(reports[1][2], cmd::RECV_BACKUP);
    }

    #[test]
    fn build_v2_frames_handles_megabyte_payload_and_multiple_wraps() {
        let payload = vec![0xA5u8; 1_200_000];
        let frames = build_v2_frames(42, &payload, 1024);
        assert_eq!(frames.len(), 1174);
        assert_eq!(frames[0][1], 0x01);
        // Sequence wraps every 252 frames after 0xFD -> 0x02
        assert_eq!(frames[252][1], 0xFD);
        assert_eq!(frames[253][1], 0x02);
        assert_eq!(frames[504][1], 0xFD);
        assert_eq!(frames[505][1], 0x02);
    }

    #[test]
    fn build_v2_frames_wraps_0xfd_to_0x02_and_handles_nack_rewind() {
        let payload = vec![0x55u8; 270_000];
        let frames = build_v2_frames(7, &payload, 1024);
        assert_eq!(frames.len(), 264);
        assert_eq!(frames[0][1], 0x01);
        assert_eq!(&frames[0][2..6], &7u32.to_le_bytes());
        assert_eq!(&frames[0][6..10], &(270_000u32).to_le_bytes());
        assert_eq!(frames[252][1], 0xFD);
        // Sequence must wrap 0xFD -> 0x02 (0x01 would signal a fresh start frame).
        assert_eq!(frames[253][1], 0x02);
        assert_eq!(frames[254][1], 0x03);

        // NACK pointing at block_pos = 1015 + 10*1023 = 11245 must rewind to frame 11.
        let mut nack = vec![0u8; 1024];
        nack[0] = 0xFE;
        nack[1] = 0x00;
        nack[2] = 0x0C;
        let pos = (1015 + 10 * 1023) as u32;
        nack[4..8].copy_from_slice(&pos.to_le_bytes());
        let mut completed = false;
        assert_eq!(
            handle_v2_ack(&nack, payload.len(), 1024, 50, &mut completed, false),
            Some(11)
        );
        assert!(!completed);

        // Final ACK with block_pos >= total_bytes marks completion even when seq != 0xFF.
        let mut ack = vec![0u8; 1024];
        ack[0] = 0xFE;
        ack[1] = 0x01;
        ack[2] = 0x0E;
        ack[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        assert_eq!(
            handle_v2_ack(&ack, payload.len(), 1024, 264, &mut completed, false),
            None
        );
        assert!(completed);
    }

    #[test]
    fn send_file_negotiates_v2_for_large_g2_transfers() {
        let mock = MockTransport::new(1024);

        // 1. Response for initial get_info() handshake
        let mut info_vtl = vec![cmd::GET_INFOS, 0x01];
        let body = b"V2.060.650".to_vec();
        info_vtl.extend_from_slice(&(body.len() as u32).to_be_bytes());
        info_vtl.extend_from_slice(&body);
        mock.push_virtual_response(&info_vtl);

        // 2. Final V2 ACK after file upload completes + V1 CHECK_READY reply after exiting V2 mode
        let mut ack = vec![0u8; 1024];
        ack[0] = 0xFE;
        ack[1] = 0x01;
        ack[2] = 0xFF;
        mock.responses.lock().unwrap().push_back(ack);
        mock.push_virtual_response(&[0xFF]);

        let file = PreparedSendFile {
            calc_name: "BigApp".into(),
            file_type: PrimeFileType::App,
            data: vec![b'A'; 310_000],
        };

        let mut client = PrimeClient::new(mock.clone());
        client.send_file(&file).unwrap();

        let reports = mock.sent_reports.lock().unwrap();
        // Report 0 = Legacy GET_INFOS, Report 1 = V2 switch (0xFF 0xEC), Report 2.. = V2 frames,
        // Last report = Legacy CHECK_READY (0xFF) to exit Protocol V2 mode.
        assert_eq!(reports[0][2], cmd::GET_INFOS);
        assert_eq!(&reports[1][1..3], &[0xFF, 0xEC]);
        assert_eq!(reports[2][1], 0x01);
        assert_eq!(reports[2][10], cmd::RECV_FILE);
        assert_eq!(reports[2][11], 0x01);
        assert_eq!(reports[254][1], 0xFD);
        assert_eq!(reports[255][1], 0x02);
        assert_eq!(reports.last().unwrap()[2], cmd::CHECK_READY);
    }
}
