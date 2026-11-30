//! USB HID transport abstraction, native `hidapi` backend, and mock transport for tests.

use crate::hid_desc::{parse_report_descriptor, HidReportSizes};
use hidapi::{HidApi, HidDevice};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use thiserror::Error;

/// HP Inc. USB Vendor ID.
pub const USB_VID_HP: u16 = 0x03F0;
/// HP Prime G1 USB Product ID (firmware < 8151).
pub const USB_PID_PRIME_G1_OLD: u16 = 0x0441;
/// HP Prime G1 USB Product ID (firmware >= 8151).
pub const USB_PID_PRIME_G1: u16 = 0x1541;
/// HP Prime G2 USB Product ID.
pub const USB_PID_PRIME_G2: u16 = 0x2441;

/// All supported HP Prime USB Product IDs.
pub const PRIME_PIDS: &[u16] = &[USB_PID_PRIME_G1_OLD, USB_PID_PRIME_G1, USB_PID_PRIME_G2];

/// Known HP Prime hardware revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimeModel {
    G1Early,
    G1,
    G2,
    Unknown(u16),
}

impl PrimeModel {
    pub fn from_pid(pid: u16) -> Self {
        match pid {
            USB_PID_PRIME_G1_OLD => Self::G1Early,
            USB_PID_PRIME_G1 => Self::G1,
            USB_PID_PRIME_G2 => Self::G2,
            other => Self::Unknown(other),
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::G1Early => "HP Prime G1 (Legacy PID 0x0441)",
            Self::G1 => "HP Prime G1 (0x1541)",
            Self::G2 => "HP Prime G2 (0x2441)",
            Self::Unknown(_) => "HP Prime (Unknown PID)",
        }
    }
}

/// Metadata describing an attached HP Prime USB HID device.
#[derive(Debug, Clone)]
pub struct PrimeDeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    pub model: PrimeModel,
    pub serial_number: Option<String>,
    pub manufacturer: Option<String>,
    pub product_string: Option<String>,
    pub path: String,
    pub report_sizes: HidReportSizes,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("no HP Prime calculator found over USB HID (expected VID 0x03F0, PIDs 0x0441/0x1541/0x2441)")]
    NoDeviceFound,
    #[error("HID subsystem error: {0}")]
    Hid(String),
    #[error("HID read timed out after {0} ms")]
    Timeout(i32),
    #[error("device disconnected during transfer")]
    Disconnected,
}

/// Abstraction over a raw HP Prime HID packet endpoint.
pub trait HidTransport {
    /// Device metadata and negotiated input/output report lengths.
    fn info(&self) -> &PrimeDeviceInfo;

    /// Send one complete HID output report payload (`report_id 0x00 + output_bytes`).
    fn write_report(&mut self, report: &[u8]) -> Result<(), TransportError>;

    /// Read the next HID input report payload (up to `input_bytes`, blocking up to `timeout_ms`).
    fn read_report(&mut self, timeout_ms: i32) -> Result<Vec<u8>, TransportError>;
}

static INIT_DISCOVERY: std::sync::Once = std::sync::Once::new();

/// Create a `HidApi` instance filtered exclusively to HP vendor (`0x03F0`) Prime PIDs
/// so unrelated Apple system HID devices are never probed.
fn create_prime_hid_api() -> Result<HidApi, TransportError> {
    #[cfg(target_os = "macos")]
    INIT_DISCOVERY.call_once(HidApi::disable_device_discovery);
    #[cfg(not(target_os = "macos"))]
    let _ = &INIT_DISCOVERY;
    let mut api = HidApi::new().map_err(|e| TransportError::Hid(e.to_string()))?;
    for &pid in PRIME_PIDS {
        api.add_devices(USB_VID_HP, pid)
            .map_err(|e| TransportError::Hid(e.to_string()))?;
    }
    Ok(api)
}

/// Inspect OS USB/HID state to explain why an HP Prime wasn't found.
pub fn diagnose_no_device_hint() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        diagnose_no_device_hint_macos()
    }
    #[cfg(target_os = "linux")]
    {
        Some(
            "Check USB data cable, power on the HP Prime, and ensure a udev rule grants hidraw access to VID 03f0 (PIDs 0441, 1541, 2441): SUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"03f0\", MODE=\"0666\"."
                .into(),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Some(
            "Ensure the HP Prime is powered ON and connected with a data-capable USB cable (VID 03F0, PIDs 0441/1541/2441)."
                .into(),
        )
    }
}

#[cfg(target_os = "macos")]
fn diagnose_no_device_hint_macos() -> Option<String> {
    let out = std::process::Command::new("ioreg")
        .args(["-c", "IOUSBHostDevice", "-r", "-l", "-w", "0"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let hp_vid_pattern = format!("\"idVendor\" = {USB_VID_HP}");
    let mut saw_hp_vid = false;
    let mut usb_names = Vec::new();
    for line in text.lines() {
        if line.contains(&hp_vid_pattern) {
            saw_hp_vid = true;
        }
        if let Some(rest) = line.split("\"USB Product Name\" = \"").nth(1) {
            if let Some(name) = rest.strip_suffix('"') {
                if !usb_names.iter().any(|n| n == name) {
                    usb_names.push(name.to_string());
                }
            }
        }
    }
    if saw_hp_vid {
        return Some(
            "macOS sees an HP USB device (VID 0x03F0), but it has not bound as HID (0x0441/0x1541/0x2441). Try resetting the calculator or reconnecting the cable."
                .into(),
        );
    }
    if usb_names.is_empty() {
        Some(
            "No HP Prime (VID 0x03F0) detected on USB. Make sure the calculator is ON and connected with a data-capable Micro-USB cable (not charge-only), ideally directly without an intermediate hub."
                .into(),
        )
    } else {
        let visible = usb_names.join(", ");
        Some(format!(
            "No HP Prime (VID 0x03F0) detected on USB (other USB devices seen: {visible}). Make sure the calculator is ON and connected with a data-capable Micro-USB cable (not charge-only), ideally directly without an intermediate hub."
        ))
    }
}

/// Enumerate all connected HP Prime calculators via macOS IOKit / hidapi.
///
/// NOTE: On macOS ARM64, keep calls to `enumerate_devices` on a single persistent thread
/// (e.g. the main thread or a dedicated long-lived HID worker) because `hidapi`'s macOS
/// `IOHIDManager` binds to the first calling thread's `CFRunLoop`.
pub fn enumerate_devices() -> Result<Vec<PrimeDeviceInfo>, TransportError> {
    let api = create_prime_hid_api()?;
    let mut found = Vec::new();

    for dev in api.device_list() {
        if dev.vendor_id() != USB_VID_HP || !PRIME_PIDS.contains(&dev.product_id()) {
            continue;
        }
        let path = dev.path().to_string_lossy().into_owned();
        // Skip duplicate macOS collections if the same interface already appeared.
        if found
            .iter()
            .any(|existing: &PrimeDeviceInfo| existing.path == path)
        {
            continue;
        }

        let report_sizes = dev
            .open_device(&api)
            .ok()
            .and_then(|opened| read_descriptor_sizes(&opened))
            .unwrap_or_default();

        found.push(PrimeDeviceInfo {
            vendor_id: dev.vendor_id(),
            product_id: dev.product_id(),
            model: PrimeModel::from_pid(dev.product_id()),
            serial_number: dev
                .serial_number()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            manufacturer: dev
                .manufacturer_string()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            product_string: dev
                .product_string()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            path,
            report_sizes,
        });
    }

    Ok(found)
}

fn read_descriptor_sizes(device: &HidDevice) -> Option<HidReportSizes> {
    let mut buf = [0u8; 4096];
    let len = device.get_report_descriptor(&mut buf).ok()?;
    if len == 0 {
        return None;
    }
    Some(parse_report_descriptor(&buf[..len]))
}

/// Live USB HID transport backed by `hidapi`.
pub struct HidapiTransport {
    device: HidDevice,
    info: PrimeDeviceInfo,
}

impl HidapiTransport {
    /// Open the first connected HP Prime (preferring G2, then G1, then legacy G1),
    /// or match a specific serial/PID filter.
    pub fn open(
        pid_filter: Option<u16>,
        serial_filter: Option<&str>,
        report_size_override: Option<usize>,
    ) -> Result<Self, TransportError> {
        let api = create_prime_hid_api()?;
        let mut candidates: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == USB_VID_HP && PRIME_PIDS.contains(&d.product_id()))
            .filter(|d| pid_filter.is_none_or(|p| d.product_id() == p))
            .filter(|d| serial_filter.is_none_or(|s| d.serial_number() == Some(s)))
            .collect();

        // Prefer G2 -> G1 -> early G1 when multiple are matched.
        candidates.sort_by_key(|d| match d.product_id() {
            USB_PID_PRIME_G2 => 0,
            USB_PID_PRIME_G1 => 1,
            USB_PID_PRIME_G1_OLD => 2,
            _ => 3,
        });

        let selected = candidates.first().ok_or(TransportError::NoDeviceFound)?;
        let device = selected
            .open_device(&api)
            .map_err(|e| TransportError::Hid(e.to_string()))?;

        let mut report_sizes = read_descriptor_sizes(&device).unwrap_or_default();
        if let Some(sz) = report_size_override {
            report_sizes.input_bytes = sz;
            report_sizes.output_bytes = sz;
        }

        let info = PrimeDeviceInfo {
            vendor_id: selected.vendor_id(),
            product_id: selected.product_id(),
            model: PrimeModel::from_pid(selected.product_id()),
            serial_number: selected
                .serial_number()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            manufacturer: selected
                .manufacturer_string()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            product_string: selected
                .product_string()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            path: selected.path().to_string_lossy().into_owned(),
            report_sizes,
        };

        Ok(Self { device, info })
    }
}

impl HidTransport for HidapiTransport {
    fn info(&self) -> &PrimeDeviceInfo {
        &self.info
    }

    fn write_report(&mut self, report: &[u8]) -> Result<(), TransportError> {
        let written = self
            .device
            .write(report)
            .map_err(|e| TransportError::Hid(e.to_string()))?;
        if written == 0 {
            return Err(TransportError::Hid("HID write transferred 0 bytes".into()));
        }
        Ok(())
    }

    fn read_report(&mut self, timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
        // Reserve one extra byte in case the platform returns a leading Report ID.
        let cap = self.info.report_sizes.input_bytes.max(64) + 1;
        let mut buf = vec![0u8; cap];
        let n = self
            .device
            .read_timeout(&mut buf, timeout_ms)
            .map_err(|e| TransportError::Hid(e.to_string()))?;
        if n == 0 {
            return Err(TransportError::Timeout(timeout_ms));
        }
        buf.truncate(n);
        Ok(buf)
    }
}

/// Thread-safe mock USB HID transport used for protocol unit tests.
#[derive(Debug, Clone)]
pub struct MockTransport {
    pub info: PrimeDeviceInfo,
    pub sent_reports: Arc<Mutex<Vec<Vec<u8>>>>,
    pub responses: Arc<Mutex<VecDeque<Vec<u8>>>>,
}

impl MockTransport {
    pub fn new(report_bytes: usize) -> Self {
        Self {
            info: PrimeDeviceInfo {
                vendor_id: USB_VID_HP,
                product_id: USB_PID_PRIME_G2,
                model: PrimeModel::G2,
                serial_number: Some("MOCK-G2-001".into()),
                manufacturer: Some("HP Inc.".into()),
                product_string: Some("HP Prime".into()),
                path: "mock://prime-g2".into(),
                report_sizes: HidReportSizes {
                    input_bytes: report_bytes,
                    output_bytes: report_bytes,
                    uses_report_ids: false,
                },
            },
            sent_reports: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// Enqueue a complete virtual response packet by slicing it into raw HID input chunks.
    pub fn push_virtual_response(&self, vtl_data: &[u8]) {
        let report_bytes = self.info.report_sizes.input_bytes;
        let chunk_payload = report_bytes.saturating_sub(1).max(1);
        let mut seq: u8 = 0;

        if vtl_data.is_empty() {
            let mut raw = vec![0u8; report_bytes];
            raw[0] = 0;
            self.responses.lock().unwrap().push_back(raw);
            return;
        }

        for slice in vtl_data.chunks(chunk_payload) {
            let mut raw = vec![0u8; report_bytes];
            raw[0] = seq;
            raw[1..1 + slice.len()].copy_from_slice(slice);
            self.responses.lock().unwrap().push_back(raw);
            seq = if seq == 0xFE { 0 } else { seq + 1 };
        }
    }

    /// Reconstruct the single virtual packet sent on the OUT endpoint (stripping `[0x00, seq]`).
    pub fn take_sent_virtual_payload(&self) -> Vec<u8> {
        let reports = self.sent_reports.lock().unwrap();
        let mut out = Vec::new();
        for r in reports.iter() {
            if r.len() >= 2 {
                out.extend_from_slice(&r[2..]);
            }
        }
        out
    }
}

impl HidTransport for MockTransport {
    fn info(&self) -> &PrimeDeviceInfo {
        &self.info
    }

    fn write_report(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.sent_reports.lock().unwrap().push(report.to_vec());
        Ok(())
    }

    fn read_report(&mut self, timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or(TransportError::Timeout(timeout_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_hid_enumeration_on_single_worker_thread_does_not_crash() {
        let handle = std::thread::spawn(|| {
            let first = enumerate_devices().expect("first enumerate");
            let second = enumerate_devices().expect("second enumerate");
            assert_eq!(first.len(), second.len());
        });
        handle.join().expect("hid worker thread joined cleanly");
        let _hint = diagnose_no_device_hint();
    }
}
