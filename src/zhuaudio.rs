//! ZhuAudio ZG4 / DaiLing G3 headsets on the 2.4 GHz receiver 3654:5055.
//!
//! Interface 4, 64-byte reports, output report CD and input report CE:
//!   hello      CD 07 AA 5A CC <crc lo> <crc hi> 01 0k   k = 2..7
//!   subscribe  CD EE 80 00 13 00 FF 07 0F FE <items> AA (also FF 08)
//!   level      CE EE 80 00 08 00 FF 07 04 07 LL 00 00 AA
//! CRC-16/ARC over `01 0k`. Read-only; nothing is listed until a level frame arrives.
//! Protocol from Wireless-Device-Battery-Monitor (drivers/zhuaudio.cpp).

use crate::device::{Kind, Observation, State};
use crate::probe;
use hidapi::{HidApi, HidDevice, HidResult};
use std::time::{Duration, Instant};

const VID: u16 = 0x3654;
const PID: u16 = 0x5055;
const KEY: &str = "zhuaudio:3654:5055";
const ASK_EVERY: Duration = Duration::from_secs(5 * 60);
const SILENT_EVERY: Duration = Duration::from_secs(10 * 60);
const FIRST_TRIES: u32 = 5;

struct StateCache {
    next_ask: Option<Instant>,
    misses: u32,
    last: Option<u8>,
}

impl Default for StateCache {
    fn default() -> Self {
        Self { next_ask: None, misses: 0, last: None }
    }
}

#[derive(Default)]
pub struct Zhuaudio {
    state: StateCache,
}

fn crc16_arc(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}

fn hello(step: u8) -> [u8; 64] {
    let tail = [0x01, step];
    let crc = crc16_arc(&tail);
    let mut f = [0u8; 64];
    f[..9].copy_from_slice(&[0xCD, 0x07, 0xAA, 0x5A, 0xCC, crc as u8, (crc >> 8) as u8, 0x01, step]);
    f
}

fn subscribe(side: u8) -> [u8; 64] {
    let mut f = [0u8; 64];
    let body = [
        0xCD, 0xEE, 0x80, 0x00, 0x13, 0x00, 0xFF, side, 0x0F, 0xFE, 0x05, 0x07, 0x04, 0x06, 0x24, 0x1B, 0x22, 0x2C,
        0x1C, 0x2D, 0x26, 0x27, 0x1F, 0x2E, 0xAA,
    ];
    f[..body.len()].copy_from_slice(&body);
    f
}

fn parse_level(r: &[u8]) -> Option<u8> {
    if r.len() < 14
        || r[0] != 0xCE
        || r[1] != 0xEE
        || r[2] != 0x80
        || r[3] != 0x00
        || r[4] != 0x08
        || r[5] != 0x00
        || r[6] != 0xFF
        || (r[7] != 0x07 && r[7] != 0x08)
        || r[8] != 0x04
        || r[9] != 0x07
        || r[13] != 0xAA
        || !(1..=100).contains(&r[10])
    {
        return None;
    }
    Some(r[10])
}

fn read_level(dev: &HidDevice) -> HidResult<Option<u8>> {
    let mut r = [0u8; 64];
    let send = |frame: &[u8; 64], r: &mut [u8; 64]| -> HidResult<Option<u8>> {
        dev.write(frame)?;
        let deadline = Instant::now() + Duration::from_millis(60);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match dev.read_timeout(r, left.as_millis().clamp(1, 20) as i32) {
                Ok(0) => continue,
                Ok(_) => {
                    if let Some(level) = parse_level(r) {
                        return Ok(Some(level));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    };
    for step in 2..=7 {
        if let Some(level) = send(&hello(step), &mut r)? {
            return Ok(Some(level));
        }
    }
    for side in [0x07u8, 0x08] {
        if let Some(level) = send(&subscribe(side), &mut r)? {
            return Ok(Some(level));
        }
    }
    let deadline = Instant::now() + Duration::from_millis(1200);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut r, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => continue,
            Ok(_) => {
                if let Some(level) = parse_level(&r) {
                    return Ok(Some(level));
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

impl Zhuaudio {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut colls = Vec::new();
        for info in api.device_list().filter(|d| d.vendor_id() == VID && d.product_id() == PID && d.interface_number() == 4) {
            let Ok(dev) = api.open_path(info.path()) else { continue };
            let Some(desc) = probe::descriptor(&dev) else { continue };
            let page = info.usage_page();
            let usage = info.usage();
            if !((page == 0xFF05 && usage == 0x0001) || (page == 0xFF02 && usage == 0x0002)) {
                continue;
            }
            if probe::output_len(&desc, 0xCD) != Some(64) || probe::input_len(&desc, 0xCE) != Some(64) {
                continue;
            }
            colls.push((dev, info.product_string().unwrap_or("").trim().to_string()));
        }
        if colls.is_empty() {
            self.state = StateCache::default();
            return Vec::new();
        }
        let now = Instant::now();
        if self.state.next_ask.is_some_and(|at| now < at) {
            return self.last_observation(&colls);
        }
        let mut percent = None;
        for (dev, _) in &colls {
            while dev.read_timeout(&mut [0u8; 64], 0).is_ok_and(|n| n > 0) {}
            if let Ok(Some(p)) = read_level(dev) {
                percent = Some(p);
                break;
            }
        }
        match percent {
            Some(percent) => {
                self.state.misses = 0;
                self.state.last = Some(percent);
                self.state.next_ask = Some(now + ASK_EVERY);
                vec![self.observation(&colls, State::Battery { percent, charging: false })]
            }
            None => {
                self.state.misses = self.state.misses.saturating_add(1);
                if self.state.misses >= FIRST_TRIES {
                    self.state.next_ask = Some(now + SILENT_EVERY);
                }
                if self.state.last.is_some() {
                    vec![self.observation(&colls, State::Unreachable)]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn last_observation(&self, colls: &[(HidDevice, String)]) -> Vec<Observation> {
        match self.state.last {
            Some(percent) => vec![self.observation(colls, State::Battery { percent, charging: false })],
            None => Vec::new(),
        }
    }

    fn observation(&self, colls: &[(HidDevice, String)], state: State) -> Observation {
        let name = colls.first().map(|(_, p)| p.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| "ZhuAudio headset".into());
        Observation { id: KEY.into(), name: Some(name), kind: Some(Kind::Headset), state }
    }
}
