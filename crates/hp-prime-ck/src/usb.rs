use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimeDevice {
    pub model: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub product_name: Option<String>,
    pub location_id: Option<String>,
}

const HP_VENDOR_ID: u16 = 0x03F0;

fn model_for_pid(pid: u16) -> Option<&'static str> {
    match pid {
        0x0441 | 0x1541 => Some("HP Prime (G1)"),
        0x2441 => Some("HP Prime G2"),
        _ => None,
    }
}

/// Parse `ioreg -r -c IOUSBHostDevice -l` output for connected HP Prime calculators.
pub fn parse_ioreg_usb_devices(output: &str) -> Vec<PrimeDevice> {
    let mut devices = Vec::new();
    let mut cur_vid: Option<u16> = None;
    let mut cur_pid: Option<u16> = None;
    let mut cur_name: Option<String> = None;
    let mut cur_loc: Option<String> = None;
    let mut in_block = false;

    let flush = |devices: &mut Vec<PrimeDevice>,
                 vid: &mut Option<u16>,
                 pid: &mut Option<u16>,
                 name: &mut Option<String>,
                 loc: &mut Option<String>| {
        if let (Some(v), Some(p)) = (*vid, *pid) {
            if v == HP_VENDOR_ID {
                if let Some(model) = model_for_pid(p) {
                    devices.push(PrimeDevice {
                        model: model.to_string(),
                        vendor_id: v,
                        product_id: p,
                        product_name: name.take(),
                        location_id: loc.take(),
                    });
                }
            }
        }
        *vid = None;
        *pid = None;
        *name = None;
        *loc = None;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.starts_with("+-o ") {
            if in_block {
                flush(
                    &mut devices,
                    &mut cur_vid,
                    &mut cur_pid,
                    &mut cur_name,
                    &mut cur_loc,
                );
            }
            in_block = true;
            continue;
        }
        if !in_block {
            continue;
        }
        if line == "}" {
            flush(
                &mut devices,
                &mut cur_vid,
                &mut cur_pid,
                &mut cur_name,
                &mut cur_loc,
            );
            in_block = false;
            continue;
        }

        if let Some(val) = extract_ioreg_num(line, "\"idVendor\"") {
            cur_vid = u16::try_from(val).ok();
        } else if let Some(val) = extract_ioreg_num(line, "\"idProduct\"") {
            cur_pid = u16::try_from(val).ok();
        } else if let Some(val) = extract_ioreg_str(line, "\"USB Product Name\"") {
            cur_name = Some(val);
        } else if let Some(val) = extract_ioreg_num(line, "\"locationID\"") {
            cur_loc = Some(format!("{:#x}", val));
        }
    }

    if in_block {
        flush(
            &mut devices,
            &mut cur_vid,
            &mut cur_pid,
            &mut cur_name,
            &mut cur_loc,
        );
    }

    devices
}

fn extract_ioreg_num(line: &str, key: &str) -> Option<u64> {
    let (_, rhs) = line.split_once('=')?;
    if !line.contains(key) {
        return None;
    }
    let val = rhs.trim();
    if let Some(hex_str) = val.strip_prefix("0x").or_else(|| val.strip_prefix("0X")) {
        u64::from_str_radix(hex_str, 16).ok()
    } else {
        val.parse::<u64>().ok()
    }
}

fn extract_ioreg_str(line: &str, key: &str) -> Option<String> {
    let (_, rhs) = line.split_once('=')?;
    if !line.contains(key) {
        return None;
    }
    let trimmed = rhs.trim();
    Some(trimmed.trim_matches('"').to_string())
}

/// Probe macOS IOKit USB registry for connected HP Prime calculators.
pub fn detect_connected_primes() -> Vec<PrimeDevice> {
    let Ok(out) = Command::new("ioreg")
        .args(["-r", "-c", "IOUSBHostDevice", "-l"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_ioreg_usb_devices(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ioreg_usb_devices_matches_g1_and_g2() {
        let sample = r#"
+-o AppleUSBHostCompositeDevice@01100000  <class IOUSBHostDevice>
  {
    "idVendor" = 1452
    "idProduct" = 34048
    "USB Product Name" = "Keyboard"
  }
+-o HP Prime@02100000  <class IOUSBHostDevice>
  {
    "idVendor" = 0x3f0
    "idProduct" = 0x2441
    "USB Product Name" = "HP Prime"
    "locationID" = 34603008
  }
+-o HP Prime G1@02200000  <class IOUSBHostDevice>
  {
    "idVendor" = 1008
    "idProduct" = 1089
    "USB Product Name" = "HP Prime G1"
  }
"#;
        let devs = parse_ioreg_usb_devices(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].model, "HP Prime G2");
        assert_eq!(devs[0].vendor_id, 0x03F0);
        assert_eq!(devs[0].product_id, 0x2441);
        assert_eq!(devs[0].product_name.as_deref(), Some("HP Prime"));
        assert_eq!(devs[1].model, "HP Prime (G1)");
        assert_eq!(devs[1].product_id, 0x0441);
    }
}
