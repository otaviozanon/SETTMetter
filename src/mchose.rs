//! MCHOSE wireless headsets (V9 Pro, X9) over their 2.4 GHz dongle.
//!
//! Protocol as documented by HeadsetControl (captured from the "M HUB" app and checked on
//! real dongles): the vendor collection on usage page 0xFF90 carries a 64-byte report 0x55
//! both ways. Writing `55 65 01` asks for the battery; the dongle answers `55 65 <pct> 02`
//! (byte 3 names the field, 0x02 = battery). Other 0x55 reports (heartbeats, telemetry)
//! arrive on the same collection and are ignored. No charging flag is known.
//!
//! Dongles stay open between scans. A reply that arrives after the scan stopped waiting is
//! picked up at the start of the next one.

use crate::device::{Kind, Observation, State};
use crate::diag;
use hidapi::{HidApi, HidDevice};
use std::collections::HashMap;
use std::ffi::CString;
use std::time::Duration;

const USAGE_PAGE: u16 = 0xFF90;
const REPORT_ID: u8 = 0x55;
const MSG_VALUE: u8 = 0x65;
const QUERY_BATTERY: u8 = 0x01;
const REPORT_LEN: usize = 64;
const WAIT: Duration = Duration::from_millis(400);

/// (vendor id, product id, name)
const DEVICES: &[(u16, u16, &str)] = &[
    (0x291D, 0x385D, "MCHOSE V9 Pro"), // C-Media dongle
    (0x3837, 0x6045, "MCHOSE X9"),
];

struct Dongle {
    dev: HidDevice,
    key: String,
    name: &'static str,
    /// Whether it ever answered; until then a silent dongle isn't listed.
    seen: bool,
}

#[derive(Default)]
pub struct Mchose {
    open: HashMap<CString, Dongle>,
}

impl Mchose {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let present: Vec<_> = api
            .device_list()
            .filter(|d| d.usage_page() == USAGE_PAGE)
            .filter_map(|d| {
                let (_, pid, name) = DEVICES.iter().find(|(v, p, _)| *v == d.vendor_id() && *p == d.product_id())?;
                Some((d.path().to_owned(), *pid, *name))
            })
            .collect();
        self.open.retain(|path, _| present.iter().any(|(p, ..)| p == path));

        let mut out = Vec::new();
        for (path, pid, name) in present {
            if !self.open.contains_key(&path) {
                let key = format!("mchose:{pid:04x}");
                match api.open_path(&path) {
                    Ok(dev) => {
                        self.open.insert(path.clone(), Dongle { dev, key, name, seen: false });
                    }
                    Err(e) => {
                        diag::event(&key, format!("open failed: {e}"));
                        continue;
                    }
                }
            }
            let d = self.open.get_mut(&path).unwrap();
            match query_with_charging(&d.dev) {
                Ok(Some((percent, charging))) => {
                    d.seen = true;
                    diag::event(&d.key, "battery via report 0x55");
                    out.push(observation(d, State::Battery { percent, charging }));
                }
                Ok(None) => {
                    diag::event(&d.key, "no battery reply");
                    if d.seen {
                        out.push(observation(d, State::Unreachable));
                    }
                }
                Err(e) => {
                    // Unplugged or the handle went bad: reopen on the next scan.
                    diag::event(&d.key, format!("i/o failed: {e}"));
                    self.open.remove(&path);
                }
            }
        }
        out
    }
}

fn observation(d: &Dongle, state: State) -> Observation {
    Observation { id: d.key.clone(), name: Some(d.name.into()), kind: Some(Kind::Headset), state }
}

fn parse_frame(r: &[u8]) -> Option<(u8, bool)> {
    let percent = parse(r)?;
    Some((percent, charging(r)))
}

fn query(dev: &HidDevice) -> hidapi::HidResult<Option<(u8, bool)>> {
    let mut buf = [0u8; REPORT_LEN];
    // Late replies to the previous scan's request.
    let mut found = None;
    loop {
        match dev.read_timeout(&mut buf, 0)? {
            0 => break,
            n => found = parse_frame(&buf[..n]).or(found),
        }
    }

    let mut req = [0u8; REPORT_LEN];
    req[..3].copy_from_slice(&[REPORT_ID, MSG_VALUE, QUERY_BATTERY]);
    dev.write(&req)?;

    let deadline = std::time::Instant::now() + WAIT;
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis() as i32)? {
            0 => break,
            n => {
                if let Some(p) = parse_frame(&buf[..n]) {
                    return Ok(Some(p));
                }
            }
        }
    }
    Ok(found)
}

fn query_with_charging(dev: &HidDevice) -> hidapi::HidResult<Option<(u8, bool)>> {
    query(dev)
}

fn parse(r: &[u8]) -> Option<u8> {
    // 55 0A: headset off / asleep, keep the last value.
    if r.len() >= 2 && r[0] == REPORT_ID && r[1] == 0x0A {
        return None;
    }
    match r {
        [REPORT_ID, MSG_VALUE, p, state, ..] if *p <= 100 => match state {
            // 0 (unset on some firmware) and 2: on battery; 3: charging; 4: full.
            0 | 2 | 4 => Some(*p),
            3 => Some(*p),
            _ => None,
        },
        _ => None,
    }
}

/// Charging flag of a valid 55 65 reply: state 3 means charging.
fn charging(r: &[u8]) -> bool {
    r.len() >= 4 && r[0] == REPORT_ID && r[1] == MSG_VALUE && r[3] == 3
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse() {
        // State 2 = discharging, 3 = charging, 0 accepted on battery by some firmware.
        assert_eq!(super::parse(&[0x55, 0x65, 0x32, 0x02, 0x00]), Some(50));
        assert_eq!(super::parse(&[0x55, 0x65, 0x32, 0x00, 0x00]), Some(50));
        assert_eq!(super::parse(&[0x55, 0x65, 0x32, 0x03, 0x00]), Some(50));
        assert_eq!(super::charging(&[0x55, 0x65, 0x32, 0x03]), true);
        assert_eq!(super::parse(&[0x55, 0x65, 0x32, 0x1A]), None); // asleep
        assert_eq!(super::parse(&[0x55, 0x65, 0xff, 0x02]), None);
        assert_eq!(super::parse(&[0x55, 0x10]), None);
    }
}
