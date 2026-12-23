//! iKF headsets on their 2.4 GHz receivers (VID 38B1): read-only battery query on the vendor
//! collection FF00:0001 (64-byte reports).
//! Query: report 0x02 `55 80 00 06 00 FF <seq> 02 FA 0C AA`; reply report 0x03
//! `55 80 00 08 00 FF <seq> 04 0C <percent> xx xx AA`.
//! Protocol from Wireless-Device-Battery-Monitor (drivers/ikf.cpp, ikf_protocol.h).

use crate::device::{Kind, Observation, State};
use crate::probe;
use hidapi::{HidApi, HidDevice};
use std::time::{Duration, Instant};

const VID: u16 = 0x38B1;
const MODELS: &[(u16, &str)] = &[
    (0x3411, "iKF-V11 Pro"),
    (0x3412, "iKF-King G"),
    (0x3418, "iKF-影刺 Pro"),
    (0x3419, "iKF-V11 Pro 2.0"),
    (0x341A, "iKF-V11 Turbo"),
];

#[derive(Default)]
pub struct Ikf {
    seq: u8,
}

impl Ikf {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        for &(pid, name) in MODELS {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == VID && d.product_id() == pid && d.usage_page() == 0xFF00 && d.usage() == 0x0001
            }) {
                let Ok(dev) = api.open_path(info.path()) else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                if probe::output_len(&desc, 0x02) != Some(64) || probe::input_len(&desc, 0x03) != Some(64) {
                    continue;
                }
                if let Some(percent) = self.query(&dev) {
                    out.push(Observation {
                        id: format!("ikf:38b1:{pid:04x}"),
                        name: Some(name.into()),
                        kind: Some(Kind::Headset),
                        state: State::Battery { percent, charging: false },
                    });
                }
                break;
            }
        }
        out
    }

    fn query(&mut self, dev: &HidDevice) -> Option<u8> {
        for _ in 0..2 {
            self.seq = self.seq.wrapping_add(1);
            let mut req = [0u8; 64];
            req[..12].copy_from_slice(&[0x02, 0x55, 0x80, 0x00, 0x06, 0x00, 0xFF, self.seq, 0x02, 0xFA, 0x0C, 0xAA]);
            while let Ok(n) = dev.read_timeout(&mut [0u8; 64], 0) {
                if n == 0 {
                    break;
                }
            }
            if dev.write(&req).is_err() {
                return None;
            }
            let deadline = Instant::now() + Duration::from_millis(800);
            let mut buf = [0u8; 64];
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Some(p) = decode(&buf[..n]) {
                            return Some(p);
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        None
    }
}

fn decode(r: &[u8]) -> Option<u8> {
    if r.len() < 12 || r[0] != 0x03 || r[1] != 0x55 || r[2] & 0x80 == 0 || r[6] != 0xFF {
        return None;
    }
    let payload_len = usize::from(r[8]);
    if payload_len < 2 || r.len() < 9 + payload_len + 1 {
        return None;
    }
    if r[9 + payload_len] != 0xAA || r[9] != 0x0C || r[10] > 100 {
        return None;
    }
    Some(r[10])
}
