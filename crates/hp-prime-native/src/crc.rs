//! CRC-16 CCITT (XMODEM, poly `0x1021`, init `0x0000`) used by HP Prime packets.

const fn build_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CCITT_CRC16_TABLE: [u16; 256] = build_table();

/// Compute HP Prime's CRC-16 CCITT checksum over `data` (init `0x0000`, poly `0x1021`).
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        let idx = ((crc >> 8) as u8 ^ byte) as usize;
        crc = CCITT_CRC16_TABLE[idx] ^ (crc << 8);
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc16_empty_and_known_vector() {
        assert_eq!(crc16_ccitt(&[]), 0x0000);
        // XMODEM CRC-16("123456789") == 0x31C3
        assert_eq!(crc16_ccitt(b"123456789"), 0x31C3);
    }
}
