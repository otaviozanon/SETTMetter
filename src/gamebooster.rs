//! GAMEBOOSTER GB-WM18W and sibling mice on their 2.4 GHz receivers/cables (36A4/B6A4/B832).
//!
//! Vendor collection FF01:0001 (interface 2), feature report 06, 41 bytes:
//! request `06 00 <sel> 81 <seq> 00 00 00 03 00 ..`; reply about 80 ms (310 ms for selector 0x10)
//! echoes the command with link at byte 9 and battery in byte 10 (bit 7 = charging, bits 0-6 = %).
//! An all-zero echo means the mouse is asleep or off. Read-only command 81.
//! Protocol from Wireless-Device-Battery-Monitor (drivers/gamebooster.cpp).

use crate::device::{Kind, Observation, State};
use crate::probe;
use hidapi::{HidApi, HidDevice};
use std::time::Duration;

struct Model {
    vid: u16,
    pid: u16,
    name: &'static str,
    cable: bool,
    selector: u8,
}

const MODELS: &[Model] = &[
    Model { vid: 0x36A4, pid: 0x4001, name: "GAMEBOOSTER GB-WM18W", cable: false, selector: 0 },
    Model { vid: 0x36A4, pid: 0x4000, name: "GAMEBOOSTER GB-WM18W", cable: true, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x4001, name: "GAMEBOOSTER GB-WM18W", cable: false, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x4000, name: "GAMEBOOSTER GB-WM18W", cable: true, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x40C1, name: "AULA SC580 EVO", cable: false, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x40A1, name: "Fantech KANATA Wireless WG9RD", cable: false, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x4091, name: "EWEADN G2 SE", cable: false, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x4101, name: "SXS W909", cable: false, selector: 0 },
    Model { vid: 0xB6A4, pid: 0x4100, name: "W908 wireless mouse", cable: true, selector: 0 },
    Model { vid: 0x36A4, pid: 0x4081, name: "GPW-II wireless mouse", cable: false, selector: 0 },
    Model { vid: 0x36A4, pid: 0x4080, name: "EGA M15", cable: true, selector: 0 },
    Model { vid: 0xB832, pid: 0x0011, name: "FURYCUBE G11", cable: false, selector: 0x10 },
    Model { vid: 0xB832, pid: 0x0010, name: "FURYCUBE G11", cable: true, selector: 0x10 },
];
const REPORT: u8 = 0x06;
const CMD: u8 = 0x81;
const LEN: usize = 41;

#[derive(Default)]
pub struct Gamebooster {
    seq: u8,
}

impl Gamebooster {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        for m in MODELS {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == m.vid && d.product_id() == m.pid && d.usage_page() == 0xFF01 && d.usage() == 0x0001
            }) {
                let Ok(dev) = api.open_path(info.path()) else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                if probe::feature_len(&desc, REPORT).unwrap_or(0) < LEN - 1 {
                    continue;
                }
                let Some((link, level)) = self.query(&dev, m.selector) else { continue };
                let key = format!("gamebooster:{:04x}:{:04x}", m.vid, m.pid);
                let state = if !m.cable && link == 0 {
                    State::Unreachable
                } else {
                    State::Battery { percent: (level & 0x7F).min(100), charging: level & 0x80 != 0 }
                };
                out.push(Observation { id: key, name: Some(m.name.into()), kind: Some(Kind::Mouse), state });
                break;
            }
        }
        out
    }

    fn query(&mut self, dev: &HidDevice, selector: u8) -> Option<(u8, u8)> {
        let attempts = if selector != 0 { 3 } else { 5 };
        let wait_ms = if selector != 0 { 310 } else { 80 };
        let mut silent = false;
        for _ in 0..attempts {
            self.seq = self.seq.wrapping_add(1);
            if self.seq == 0 {
                self.seq = 1;
            }
            let mut req = [0u8; LEN];
            req[0] = REPORT;
            req[2] = selector;
            req[3] = CMD;
            req[4] = self.seq;
            req[8] = 3;
            if dev.send_feature_report(&req).is_err() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(wait_ms));
            let mut r = [0u8; LEN];
            r[0] = REPORT;
            let Ok(n) = dev.get_feature_report(&mut r) else { continue };
            if n < 12 || r[0] != REPORT {
                continue;
            }
            if r[3] == 0 && r[8] == 0 {
                if r[1..n].iter().all(|b| *b == 0) {
                    silent = true;
                }
                continue;
            }
            if r[2] != selector || r[3] != CMD || r[4] != self.seq || r[8] == 0 {
                continue;
            }
            return Some((r[9], r[10]));
        }
        if silent { Some((0, 0)) } else { None }
    }
}
