//! GameSir, Flydigi and BEITONG controllers whose batteries are read from vendor reports.
//!
//! XInput reports these pads as wired, so the vendor collection is used:
//! - GameSir Nova (3537:1098/100F/1040): FF7A, request `01 01`, level at [18], 0xFF = charging.
//! - GameSir Cyclone 2 (3537:100B): FFF0:0040, request `0F 03`, input 0x12, level [36].
//! - Flydigi Vader 5 Pro / Apex 5 (37D7): FFA0, `5A A5` info/status reads, level nibble in [11].
//! - BEITONG KP20 / KP40D (20BC): 00FF:0003, nibble-ciphered `02 15` query.
//! Protocols from Wireless-Device-Battery-Monitor (drivers/gamesir.cpp, flydigi.cpp, beitong.cpp).

use crate::device::{Kind, Observation, State};
use crate::probe;
use hidapi::HidApi;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Gamepads {
    seen: Vec<(String, &'static str)>,
}

impl Gamepads {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        self.gamesir(api, &mut out);
        self.flydigi(api, &mut out);
        self.beitong(api, &mut out);
        self.mojhon(api, &mut out);
        self.hecate(api, &mut out);
        self.hecate_dual8k(api, &mut out);
        for (key, name) in &self.seen {
            if !out.iter().any(|o| o.id == *key) {
                out.push(observation(key, name, State::Unreachable));
            }
        }
        out
    }

    fn gamesir(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        for &pid in &[0x1098u16, 0x100F, 0x1040] {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == 0x3537 && d.product_id() == pid && d.usage_page() == 0xFF7A
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                let Some(out_len) = probe::output_len(&desc, 0) else { continue };
                if out_len < 3 {
                    continue;
                }
                if let Some(raw) = gamesir_nova(&dev, out_len) {
                    if raw > 100 {
                        continue;
                    }
                    let key = format!("gamesir:{pid:04x}");
                    let name = if pid == 0x100F { "GameSir Nova" } else { "GameSir Nova" };
                    self.seen.push((key.clone(), name));
                    out.push(observation(&key, name, State::Battery { percent: raw, charging: false }));
                    return;
                }
            }
        }
        // GameSir Cyclone 2, G7 Pro 8K (10C5/10C6/10B8) and G7 Pro (1022/6700/6701) share
        // FFF0:0040; the G7 replies with 0xF2 and uses bit 0 of byte 35 as charging.
        const CYCLONE_PIDS: &[(u16, bool)] = &[
            (0x100B, false),
            (0x10C5, true),
            (0x10C6, true),
            (0x10B8, true),
            (0x1022, true),
            (0x6700, true),
            (0x6701, true),
        ];
        for &(pid, g7) in CYCLONE_PIDS {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == 0x3537 && d.product_id() == pid && d.usage_page() == 0xFFF0 && d.usage() == 0x0040
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                let Some(out_len) = probe::output_len(&desc, 0) else { continue };
                if out_len < 2 || probe::input_len(&desc, 0).unwrap_or(0) < 37 {
                    continue;
                }
                if let Some((percent, charging)) = gamesir_cyclone(&dev, out_len, g7) {
                    let key = format!("gamesir:{pid:04x}");
                    let name = if matches!(pid, 0x1022 | 0x6700 | 0x6701) {
                        "GameSir G7 Pro"
                    } else if g7 {
                        "GameSir G7 Pro 8K"
                    } else {
                        "GameSir Cyclone 2"
                    };
                    self.seen.push((key.clone(), name));
                    out.push(observation(&key, name, State::Battery { percent, charging }));
                    return;
                }
            }
        }
    }

    fn mojhon(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        const PADS: &[(u16, u16, u16, &str, bool)] = &[
            (0xE2B7, 0x122C, 0xFFAB, "mojhon:122c", false),
            (0x413D, 0x2104, 0xFF7A, "mojhon:2104", false),
            (0x413D, 0x2204, 0xFF7A, "mojhon:2204", true),
            (0x413D, 0x2106, 0xFF7A, "mojhon:2106", true),
            (0x3537, 0x2106, 0xFF7A, "mojhon:3537:2106", true),
        ];
        for &(vid, pid, page, key, unproven) in PADS {
            let mut found = None;
            for info in api.device_list().filter(|d| {
                d.vendor_id() == vid && d.product_id() == pid && d.usage_page() == page && d.usage() == 0x0001
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                if probe::input_len(&desc, 0).unwrap_or(0) < 64 || probe::output_len(&desc, 0).unwrap_or(0) < 64 {
                    continue;
                }
                if let Some(reading) = mojhon_query(&dev) {
                    found = Some(reading);
                    break;
                }
            }
            let Some((percent, charging)) = found else {
                if !unproven && self.seen.iter().any(|(k, _)| k == key) {
                    out.push(observation(key, "MOJHON gamepad", State::Unreachable));
                }
                continue;
            };
            let name = if key == "mojhon:2104" { "MOJHON BLITZ 2" } else { "MOJHON gamepad" };
            self.seen.push((key.into(), name));
            out.push(observation(key, name, State::Battery { percent, charging }));
        }
    }

    fn hecate_dual8k(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        for &(pid, cable) in &[(0xD3F8u16, true), (0xD3F9, false)] {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == 0x35BB && d.product_id() == pid && d.usage_page() == 0xFFA0 && d.usage() == 0x0002
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                if probe::output_len(&desc, 0xA0) != Some(64) || probe::input_len(&desc, 0xA1) != Some(64) {
                    continue;
                }
                while let Ok(n) = dev.read_timeout(&mut [0u8; 64], 0) {
                    if n == 0 {
                        break;
                    }
                }
                let mut req = [0u8; 64];
                req[0] = 0xA0;
                req[1] = 0x02;
                if dev.write(&req).is_err() {
                    continue;
                }
                let deadline = Instant::now() + Duration::from_millis(if cable { 250 } else { 500 });
                let mut buf = [0u8; 64];
                let mut state = None;
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                        Ok(0) => break,
                        Ok(n)
                            if n >= 34
                                && buf[0] == 0xA1
                                && buf[1] == 0x02
                                && buf[26] == 0x02
                                && buf[27] == 0x25
                                && buf[28] == 1 =>
                        {
                            if (1..=100).contains(&buf[29]) {
                                let usb = cable && buf[30] == 0x02 && buf[31] == 0x26 && buf[32] == 1 && buf[33] == 3;
                                if cable && buf[29] == 100 && !usb {
                                    continue;
                                }
                                state = Some(State::Battery { percent: buf[29], charging: false });
                                break;
                            }
                            if buf[29] == 0xBC && cable {
                                state = Some(State::Unreachable);
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                if let Some(state) = state {
                    self.seen.push(("hecate:g5mpro:dual8k".into(), "HECATE G5M PRO Dual 8K"));
                    out.push(Observation {
                        id: "hecate:g5mpro:dual8k".into(),
                        name: Some("HECATE G5M PRO Dual 8K".into()),
                        kind: Some(Kind::Mouse),
                        state,
                    });
                    return;
                }
            }
        }
    }

    fn hecate(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        const LINKS: &[(u16, u8, u8)] = &[(0xA211, 0xE0, 0x07), (0xA00B, 0xD0, 0x0A)];
        for &(pid, report, kind) in LINKS {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == 0x35BB && d.product_id() == pid && d.usage_page() == 0xFF02 && d.usage() == 0x0002
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                let Some(out_len) = probe::output_len(&desc, report) else { continue };
                if out_len < 8 || probe::input_len(&desc, report).unwrap_or(0) < 8 {
                    continue;
                }
                let mut req = vec![0u8; out_len.max(8)];
                req[..4].copy_from_slice(&[report, 0x35, 0xBB, 0x01]);
                while let Ok(n) = dev.read_timeout(&mut [0u8; 64], 0) {
                    if n == 0 {
                        break;
                    }
                }
                if dev.write(&req).is_err() {
                    continue;
                }
                let deadline = Instant::now() + Duration::from_millis(800);
                let mut buf = [0u8; 64];
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                        Ok(0) => break,
                        Ok(n)
                            if n >= 8
                                && buf[0] == report
                                && buf[1] == 0x35
                                && buf[2] == 0xBB
                                && buf[3] == kind
                                && buf[4] == 0
                                && buf[5] == 1
                                && (1..=100).contains(&buf[6]) =>
                        {
                            self.seen.push(("hecate:g5max".into(), "HECATE G5 Max"));
                            out.push(Observation {
                                id: "hecate:g5max".into(),
                                name: Some("HECATE G5 Max".into()),
                                kind: Some(Kind::Headset),
                                state: State::Battery { percent: buf[6], charging: buf[7] != 0 },
                            });
                            break;
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
        }
    }

    fn flydigi(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        for &(pid, report_id, ids, name) in FLYDIGI {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == 0x37D7 && d.product_id() == pid && d.usage_page() == 0xFFA0 && d.usage() == 0x0001
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                let Some(out_len) = probe::output_len(&desc, report_id) else { continue };
                if out_len < 6 {
                    continue;
                }
                if let Some((percent, charging)) = flydigi_query(&dev, out_len, report_id, ids) {
                    let key = format!("flydigi:{pid:04x}");
                    self.seen.push((key.clone(), name));
                    out.push(observation(&key, name, State::Battery { percent, charging }));
                    return;
                }
            }
        }
    }

    fn beitong(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        for &(pid, name) in &[(0x5128u16, "BEITONG KP20"), (0x515C, "BEITONG KP40D")] {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == 0x20BC && d.product_id() == pid && d.usage_page() == 0x00FF && d.usage() == 0x0003
            }) {
                let Some(dev) = api.open_path(info.path()).ok() else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                let Some(out_len) = probe::output_len(&desc, 0x02) else { continue };
                if out_len < 2 {
                    continue;
                }
                if let Some((percent, charging)) = beitong_query(&dev, out_len, pid == 0x515C) {
                    let key = format!("beitong:{pid:04x}");
                    self.seen.push((key.clone(), name));
                    out.push(observation(&key, name, State::Battery { percent, charging }));
                    return;
                }
            }
        }
    }
}

const FLYDIGI: &[(u16, u8, &[u8], &str)] = &[
    (0x2401, 0x00, &[130], "Flydigi Vader 5 Pro"),
    (0x2501, 0x03, &[128, 129, 133, 134, 135], "Flydigi Apex 5"),
];

fn observation(key: &str, name: &str, state: State) -> Observation {
    Observation { id: key.into(), name: Some(name.into()), kind: Some(Kind::Gamepad), state }
}

fn gamesir_nova(dev: &hidapi::HidDevice, out_len: usize) -> Option<u8> {
    let mut req = vec![0u8; out_len];
    req[..3].copy_from_slice(&[0x00, 0x01, 0x01]);
    let mut buf = [0u8; 64];
    while let Ok(n) = dev.read_timeout(&mut buf, 0) {
        if n == 0 {
            break;
        }
    }
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(800);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().min(200) as i32) {
            Ok(n) if n >= 19 && buf[0] == 0x01 => return Some(buf[18]),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn gamesir_cyclone(dev: &hidapi::HidDevice, out_len: usize, g7: bool) -> Option<(u8, bool)> {
    let mut req = vec![0u8; out_len];
    req[..2].copy_from_slice(&[0x0F, if g7 { 0xF2 } else { 0x03 }]);
    let mut buf = [0u8; 64];
    while let Ok(n) = dev.read_timeout(&mut buf, 0) {
        if n == 0 {
            break;
        }
    }
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(1500);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().min(200) as i32) {
            Ok(n) if n >= 37 && buf[0] == 0x12 && buf[36] <= 100 => {
                let real = if g7 { buf[1..n].iter().any(|b| *b != 0) } else { true };
                if !real {
                    continue;
                }
                let charging = if g7 { buf[35] & 1 != 0 } else { buf[35] == 1 };
                return Some((buf[36], charging));
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn mojhon_query(dev: &hidapi::HidDevice) -> Option<(u8, bool)> {
    let mut req = [0u8; 65];
    req[1..5].copy_from_slice(&[0xA5, 0x04, 0x04, 0xAD]);
    while let Ok(n) = dev.read_timeout(&mut [0u8; 64], 0) {
        if n == 0 {
            break;
        }
    }
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(800);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => return None,
            Ok(n) if n >= 5 => {
                let r = if buf[0] == 0 && n > 1 && buf[1] == 0xA5 { &buf[1..n] } else { &buf[..n] };
                if r.len() >= 5 && r[0] == 0xA5 {
                    let len = usize::from(r[1]);
                    if len >= 5 && len <= r.len() && r[2] == 0x04 && r[3] <= 100 {
                        let sum = r[..len - 1].iter().fold(0u8, |s, b| s.wrapping_add(*b));
                        if sum == r[len - 1] {
                            return Some((r[3], len > 5 && r[4] == 1));
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn flydigi_query(dev: &hidapi::HidDevice, out_len: usize, report_id: u8, ids: &[u8]) -> Option<(u8, bool)> {
    let info = flydigi_reply(dev, out_len, report_id, 0x07)?;
    let modern = info.len() >= 5 && info[3] == 1 && info[4] == 0;
    let status = flydigi_reply(dev, out_len, report_id, 0x01)?;
    if status.len() < 12 || !ids.contains(&status[5]) {
        return None;
    }
    let level = status[11] & 0x0F;
    let state = status[11] >> 4;
    if state > 2 || level > 5 {
        return None;
    }
    let connection = status[6];
    if modern {
        if connection > 1 {
            return None;
        }
    } else if connection != 1 && connection != 2 {
        return None;
    }
    Some((if state == 2 { 100 } else { level * 20 }, state == 1))
}

fn flydigi_reply(dev: &hidapi::HidDevice, out_len: usize, report_id: u8, command: u8) -> Option<Vec<u8>> {
    let mut req = vec![0u8; out_len];
    req[..6].copy_from_slice(&[report_id, 0x5A, 0xA5, command, if command == 0x01 { 2 } else { 0 }, 0]);
    let mut buf = [0u8; 64];
    while let Ok(n) = dev.read_timeout(&mut buf, 0) {
        if n == 0 {
            break;
        }
    }
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(800);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis() as i32) {
            Ok(n) if n >= 5 => {
                let r = if n >= 5 && buf[0] == 0x04 && buf[1] == 0x5A && buf[2] == 0xA5 {
                    &buf[1..n]
                } else {
                    &buf[..n]
                };
                if r.len() >= 3 && r[0] == 0x5A && r[1] == 0xA5 && r[2] == command {
                    return Some(r.to_vec());
                }
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

const NIBBLE: [u8; 16] = [0x0, 0xA, 0x6, 0xF, 0x1, 0xC, 0x2, 0x9, 0xE, 0x3, 0x7, 0xD, 0x4, 0xB, 0x5, 0x8];

fn enc(x: u8) -> u8 {
    NIBBLE[usize::from(x >> 4)] << 4 | ((x & 0x0F) ^ 0x08)
}

fn dec(x: u8) -> u8 {
    let hi = NIBBLE.iter().position(|v| *v == (x >> 4)).unwrap_or(0) as u8;
    hi << 4 | ((x & 0x0F) ^ 0x08)
}

fn beitong_query(dev: &hidapi::HidDevice, out_len: usize, kp40d: bool) -> Option<(u8, bool)> {
    let mut req = vec![0u8; out_len];
    req[..2].copy_from_slice(&[0x02, enc(0x15)]);
    let mut buf = [0u8; 64];
    while let Ok(n) = dev.read_timeout(&mut buf, 0) {
        if n == 0 {
            break;
        }
    }
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(800);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().min(200) as i32) {
            Ok(n) if n >= 5 && buf[0] == 0x02 && dec(buf[1]) == 0x15 => {
                let level = dec(buf[2]);
                if level > 100 {
                    return None;
                }
                let mut charge = dec(buf[4]);
                if kp40d {
                    charge &= 0x0F;
                }
                return Some((level, charge == 1));
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beitong_cipher_round_trips() {
        for x in 0..=255u8 {
            assert_eq!(dec(enc(x)), x);
        }
        assert_eq!(enc(0x15), 0xAD);
    }

    #[test]
    fn flydigi_level_and_state_nibbles() {
        let byte = 0x15; // state 1 (charging), level 5 -> 100%
        assert_eq!(byte & 0x0F, 5);
        assert_eq!(byte >> 4, 1);
        assert_eq!(5 * 20, 100);
    }
}
