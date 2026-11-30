//! Minimal USB HID Report Descriptor parser to discover Input/Output report lengths.

/// Parsed USB HID report byte lengths (excluding any leading HID Report ID byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidReportSizes {
    /// Payload size of an Input report in bytes (64 on G1, 64 or 1024 on G2).
    pub input_bytes: usize,
    /// Payload size of an Output report in bytes (64 on G1, 64 or 1024 on G2).
    pub output_bytes: usize,
    /// Whether the descriptor declares numbered reports (`Report ID` item != 0).
    pub uses_report_ids: bool,
}

impl Default for HidReportSizes {
    fn default() -> Self {
        Self {
            input_bytes: 64,
            output_bytes: 64,
            uses_report_ids: false,
        }
    }
}

/// Parse a raw USB HID report descriptor and extract max Input and Output report sizes.
///
/// Falls back to 64-byte defaults if the descriptor is empty or malformed.
pub fn parse_report_descriptor(desc: &[u8]) -> HidReportSizes {
    if desc.is_empty() {
        return HidReportSizes::default();
    }

    let mut report_size_bits: u32 = 0;
    let mut report_count: u32 = 0;
    let mut current_report_id: u8 = 0;
    let mut uses_report_ids = false;

    // Accumulate bits per (direction, report_id) because a report can contain multiple fields.
    let mut in_bits_by_id = [0u32; 256];
    let mut out_bits_by_id = [0u32; 256];

    let mut i = 0;
    while i < desc.len() {
        let prefix = desc[i];
        i += 1;

        // Long item (0xFE)
        if prefix == 0xFE {
            if i + 2 > desc.len() {
                break;
            }
            let data_len = desc[i] as usize;
            i += 2 + data_len;
            continue;
        }

        let size_code = prefix & 0x03;
        let data_len = if size_code == 3 {
            4
        } else {
            size_code as usize
        };
        if i + data_len > desc.len() {
            break;
        }

        let mut val: u32 = 0;
        for b in 0..data_len {
            val |= (desc[i + b] as u32) << (8 * b);
        }
        i += data_len;

        let item_type = (prefix >> 2) & 0x03;
        let tag = (prefix >> 4) & 0x0F;

        match (item_type, tag) {
            // Global: Report Size (0x75), Report ID (0x85), Report Count (0x95)
            (1, 0x07) => report_size_bits = val,
            (1, 0x08) => {
                current_report_id = val as u8;
                if current_report_id != 0 {
                    uses_report_ids = true;
                }
            }
            (1, 0x09) => report_count = val,
            // Main: Input (0x80), Output (0x90)
            (0, 0x08) => {
                in_bits_by_id[current_report_id as usize] = in_bits_by_id
                    [current_report_id as usize]
                    .saturating_add(report_size_bits.saturating_mul(report_count));
            }
            (0, 0x09) => {
                out_bits_by_id[current_report_id as usize] = out_bits_by_id
                    [current_report_id as usize]
                    .saturating_add(report_size_bits.saturating_mul(report_count));
            }
            _ => {}
        }
    }

    let max_in_bits = in_bits_by_id.into_iter().max().unwrap_or(0);
    let max_out_bits = out_bits_by_id.into_iter().max().unwrap_or(0);

    HidReportSizes {
        input_bytes: if max_in_bits >= 8 {
            (max_in_bits as usize).div_ceil(8)
        } else {
            64
        },
        output_bytes: if max_out_bits >= 8 {
            (max_out_bits as usize).div_ceil(8)
        } else {
            64
        },
        uses_report_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_64_byte_vendor_hid_descriptor() {
        // Usage Page (Vendor 0xFF00), Usage (1), Collection (App),
        // Logical Min 0, Logical Max 255, Report Size 8, Report Count 64,
        // Input (Data,Var,Abs), Report Count 64, Output (Data,Var,Abs), End Collection
        let desc = [
            0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08,
            0x95, 0x40, 0x81, 0x02, 0x95, 0x40, 0x91, 0x02, 0xC0,
        ];
        assert_eq!(
            parse_report_descriptor(&desc),
            HidReportSizes {
                input_bytes: 64,
                output_bytes: 64,
                uses_report_ids: false,
            }
        );
    }

    #[test]
    fn parses_1024_byte_g2_style_vendor_hid_descriptor() {
        // Report Size 8, Report Count 1024 (0x0400 LE), Input, Report Count 1024, Output
        let desc = [
            0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x75, 0x08, 0x96, 0x00, 0x04, 0x81, 0x02,
            0x96, 0x00, 0x04, 0x91, 0x02, 0xC0,
        ];
        assert_eq!(
            parse_report_descriptor(&desc),
            HidReportSizes {
                input_bytes: 1024,
                output_bytes: 1024,
                uses_report_ids: false,
            }
        );
    }
}
