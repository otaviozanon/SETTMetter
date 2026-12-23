//! Turtle Beach Stealth 700 Gen 3 / Stealth 600 Gen 3 (10F5) on the USB transmitter or cable.
//!
//! Vendor collection FF13:0001 on interface 3: host -> device 62-byte output report 06 framed
//! `06 <len16 LE> <RACE bytes>`, device -> host input report 07 framed `07 <len> 00 <payload>`.
//! Stealth 700: enable CoAP `05 5A 02 00 42 99`, then GET /GSI `05 5A 0A 00 02 99 40 01 00 01 B3 47 53 49`.
//! Stealth 600: GET /BatHub with an 8-byte token, key 240 = level and 250 = charging.
//!
//! Protocol from Wireless-Device-Battery-Monitor (drivers/turtlebeach.cpp), which credits
//! HaloBattery (MIT) and PaulRichez's Swarm II reverse engineering. Only these reads are sent.

use crate::device::{Kind, Observation, State};
use crate::diag;
use crate::probe;
use hidapi::{HidApi, HidDevice};
use std::time::Duration;

const VID: u16 = 0x10F5;
const FRAME: usize = 62;

/// (pid, cable, gen600). Transmitters first, the headset cable last, so one headset is listed
/// through whichever answers first.
const MODELS: &[(u16, bool, bool)] = &[
    (0x2251, false, false),
    (0x2262, false, false),
    (0x2267, false, false),
    (0x226B, false, false),
    (0x2253, true, false),
    (0x2232, false, true),
    (0x223C, false, true),
    (0x2235, true, true),
    (0x2238, false, true),
    (0x2242, false, true),
    (0x224C, false, true),
    (0x224E, false, true),
];

const ENABLE_COAP: [u8; 6] = [0x05, 0x5A, 0x02, 0x00, 0x42, 0x99];
const GET_GSI: [u8; 14] = [0x05, 0x5A, 0x0A, 0x00, 0x02, 0x99, 0x40, 0x01, 0x00, 0x01, 0xB3, b'G', b'S', b'I'];

#[derive(Default)]
pub struct Turtlebeach {}

impl Turtlebeach {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        for gen600 in [false, true] {
            let mut found: Option<(String, &'static str)> = None;
            let mut state: Option<State> = None;
            for &(pid, _cable, is600) in MODELS {
                if is600 != gen600 {
                    continue;
                }
                for info in api.device_list().filter(|d| {
                    d.vendor_id() == VID && d.product_id() == pid && d.usage_page() == 0xFF13 && d.usage() == 0x0001
                }) {
                    let Ok(dev) = api.open_path(info.path()) else { continue };
                    let Some(desc) = probe::descriptor(&dev) else { continue };
                    if !probe::has_output(&desc) {
                        continue;
                    }
                    let product = info.product_string().unwrap_or("").trim().to_string();
                    let name = model_name(&product, gen600);
                    if found.is_none() {
                        found = Some((name.clone(), if gen600 { "turtlebeach:stealth600" } else { "turtlebeach:stealth700" }));
                    }
                    let reading = if gen600 { read_level600(&dev) } else { read_level(&dev).map(|p| (p, false)) };
                    match reading {
                        Some((level, charging)) => {
                            found = Some((name, if gen600 { "turtlebeach:stealth600" } else { "turtlebeach:stealth700" }));
                            state = Some(State::Battery { percent: level, charging });
                            break;
                        }
                        None => diag::event(if gen600 { "turtlebeach:stealth600" } else { "turtlebeach:stealth700" }, "no GSI reply (headset off, or Swarm holding the channel)"),
                    }
                }
                if state.is_some() {
                    break;
                }
            }
            if let Some((name, key)) = found {
                // The transmitter stays enumerated while the headset is off: keep the last level.
                out.push(Observation {
                    id: key.into(),
                    name: Some(name),
                    kind: Some(Kind::Headset),
                    state: state.unwrap_or(State::Unreachable),
                });
            }
        }
        out
    }
}

fn model_name(product: &str, gen600: bool) -> String {
    if product.is_empty() {
        return if gen600 { "Turtle Beach Stealth 600 Gen 3".into() } else { "Turtle Beach Stealth 700 Gen 3".into() };
    }
    if product.to_ascii_lowercase().starts_with("turtle beach") {
        product.into()
    } else {
        format!("Turtle Beach {product}")
    }
}

/// `06 <len> 00 <race...>`, zero-padded to the 62-byte output report.
fn frame(race: &[u8]) -> [u8; FRAME] {
    let mut f = [0u8; FRAME];
    f[0] = 0x06;
    f[1] = race.len() as u8;
    f[3..3 + race.len()].copy_from_slice(race);
    f
}

/// One GetInputReport of report 07.
fn input(dev: &HidDevice) -> Option<Vec<u8>> {
    let mut buf = [0u8; 64];
    buf[0] = 0x07;
    dev.get_input_report(&mut buf).ok().map(|n| buf[..n].to_vec())
}

fn read_level(dev: &HidDevice) -> Option<u8> {
    for _ in 0..5 {
        let _ = input(dev);
    }
    if dev.write(&frame(&ENABLE_COAP)).is_err() {
        return None;
    }
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..5 {
        let _ = input(dev);
    }
    if dev.write(&frame(&GET_GSI)).is_err() {
        return None;
    }

    let mut payload = String::new();
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(30));
        let Some(r) = input(dev) else { continue };
        if r.len() < 3 || r[0] != 0x07 {
            continue;
        }
        let n = usize::from(r[1]).min(r.len() - 3);
        payload.push_str(&String::from_utf8_lossy(&r[3..3 + n]));
        if let Some(level) = find_level(&payload) {
            return Some(level);
        }
    }
    None
}

fn read_level600(dev: &HidDevice) -> Option<(u8, bool)> {
    static ID: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let mut payload = String::new();
    for _ in 0..3 {
        let id = ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_add(1);
        for _ in 0..3 {
            let _ = input(dev);
        }
        payload.clear();
        let race = [
            0x05, 0x5A, 0x12, 0x00, 0x02, 0x99, 0x48, 0x01, 0x42, id, b'B', b'a', b't', b'H', b'u', b'b', 0x00, id,
            0xB3, b'G', b'S', b'I',
        ];
        if dev.write(&frame(&race)).is_err() {
            return None;
        }
        let mut level = -1i32;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(30));
            let Some(r) = input(dev) else { continue };
            if r.len() < 3 || r[0] != 0x07 {
                continue;
            }
            let n = usize::from(r[1]).min(r.len() - 3);
            payload.push_str(&String::from_utf8_lossy(&r[3..3 + n]));
            level = find_level(&payload).map(i32::from).unwrap_or(-1);
            let plugged = find_charging(&payload);
            if level >= 0 && let Some(flag) = plugged {
                return Some((level as u8, flag == 1));
            }
        }
        if level >= 0 {
            return Some((level as u8, false));
        }
    }
    None
}

/// Newest `"240":"<percent>"` of a GSI document, or None.
fn find_level(s: &str) -> Option<u8> {
    if !s.contains("\"GSI\"") {
        return None;
    }
    const KEY: &str = "\"240\":\"";
    let mut level = None;
    let mut rest = s;
    while let Some(p) = rest.find(KEY) {
        let tail = &rest[p + KEY.len()..];
        let (mut v, mut digits) = (0u32, 0usize);
        for c in tail.chars().take(4) {
            let Some(d) = c.to_digit(10) else { break };
            v = v * 10 + d;
            digits += 1;
        }
        if digits > 0 && v <= 100 && tail[digits..].starts_with('"') {
            level = Some(v as u8);
        }
        rest = tail;
    }
    level
}

/// Newest `"250":"1"` / `"0"` charging value, or None when absent.
fn find_charging(s: &str) -> Option<i8> {
    const KEY: &str = "\"250\":\"";
    let p = s.rfind(KEY)?;
    match s.as_bytes().get(p + KEY.len())? {
        b'1' => Some(1),
        b'0' => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn race_frame_offsets() {
        let f = frame(&GET_GSI);
        assert_eq!(&f[..4], &[0x06, 0x0E, 0x00, 0x05]);
        assert_eq!(&f[3..17], &GET_GSI);
        assert!(f[17..].iter().all(|b| *b == 0));
        assert_eq!(f.len(), 62);
    }

    #[test]
    fn finds_the_level_across_split_reports() {
        let first = r#"{"OR":"GSI","KVP":{"250":"0","24"#;
        let rest = r#"0":"87","241":"0"}}"#;
        assert_eq!(find_level(&format!("{first}{rest}")), Some(87));
        assert_eq!(find_level(r#"{"OR":"GSI","KVP":{"240":"100"}}"#), Some(100));
        assert_eq!(find_level(r#"{"OR":"GSI","KVP":{"240":"101"}}"#), None);
        assert_eq!(find_level(r#"{"KVP":{"240":"87"}}"#), None);
        assert_eq!(find_level(r#"{"OR":"GSI","KVP":{"240":"8"#), None);
    }

    #[test]
    fn newest_level_wins() {
        assert_eq!(find_level(r#"{"OR":"GSI","240":"80","240":"79"}"#), Some(79));
    }

    #[test]
    fn finds_charging_state() {
        assert_eq!(find_charging(r#"{"OR":"GSI","KVP":{"250":"1","240":"50"}}"#), Some(1));
        assert_eq!(find_charging(r#"{"OR":"GSI","KVP":{"250":"0","240":"50"}}"#), Some(0));
        assert_eq!(find_charging(r#"{"OR":"GSI","KVP":{"240":"50"}}"#), None);
    }
}
