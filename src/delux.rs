//! Delux / Attack Shark wireless mice on the Xenta 2.4 GHz dongles (1D57:FA60 and the 8K FA65).
//!
//! The dongle sends a 5-byte status report (id 0x03) on its HID Ordinal collection
//! (usage page 0x0A) about every 2 s: `03 <model> 40 01 <level>`. The model byte names the mouse;
//! the R1 and X6 send tenths (8 = 80%), every other model sends a whole percentage. The V6 sends
//! `03 24 41 01 64` at 100%, with 0x41 instead of 0x40. The charging flag isn't known, so it's
//! always reported as not charging.
//!
//! Observed while charging: `03 2c 40 01 36` (54%) -> `03 2c 40 01 37` (55%).
//! Model table and scaling from Joule (AttackSharkProvider.cs); the R1 was confirmed on hardware.
//!
//! The dongle stays open between scans and each scan drains the reports queued since the
//! last one without waiting, so a quiet dongle never delays the other sources.

use crate::device::{Kind, Observation, State};
use crate::diag;
use hidapi::{HidApi, HidDevice};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const VID: u16 = 0x1D57;
const PIDS: [u16; 2] = [0xFA60, 0xFA65];
/// A report this recent still counts as live (covers forced scans right after a regular one).
const FRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Receiver {
    dev: Option<HidDevice>,
    last: Option<(Report, Instant)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Report {
    model: u8,
    percent: u8,
}

#[derive(Default)]
pub struct Delux {
    receivers: HashMap<u16, Receiver>,
}

impl Delux {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let present: Vec<u16> = api
            .device_list()
            .filter(|d| d.vendor_id() == VID && PIDS.contains(&d.product_id()) && d.usage_page() == 0x0A)
            .map(|d| d.product_id())
            .collect();
        self.receivers.retain(|pid, _| present.contains(pid));

        let mut out = Vec::new();
        for pid in PIDS.into_iter().filter(|pid| present.contains(pid)) {
            let receiver = self.receivers.entry(pid).or_default();
            if receiver.dev.is_none() {
                let Some(d) = api
                    .device_list()
                    .find(|d| d.vendor_id() == VID && d.product_id() == pid && d.usage_page() == 0x0A)
                else {
                    receiver.last = None;
                    continue;
                };
                match api.open_path(d.path()) {
                    Ok(dev) => receiver.dev = Some(dev),
                    Err(e) => {
                        diag::event("delux", format!("{pid:04x} open failed: {e}"));
                        continue;
                    }
                }
            }
            let Some(dev) = receiver.dev.as_ref() else { continue };

            let mut buf = [0u8; 64];
            let mut other = None;
            let mut lost = false;
            loop {
                match dev.read_timeout(&mut buf, 0) {
                    Ok(0) => break,
                    Ok(n) => match parse(&buf[..n]) {
                        Some(report) => receiver.last = Some((report, Instant::now())),
                        None => other = Some((buf[0], n)),
                    },
                    Err(e) => {
                        // Dongle unplugged: reopen on the next scan.
                        diag::event("delux", format!("{pid:04x} read failed: {e}"));
                        receiver.dev = None;
                        lost = true;
                        break;
                    }
                }
            }
            if lost {
                continue;
            }

            let state = match receiver.last {
                Some((report, at)) if at.elapsed() < FRESH => {
                    diag::event("delux", format!("{pid:04x} battery via report 0x03"));
                    State::Battery { percent: report.percent, charging: false }
                }
                last => {
                    diag::event(
                        "delux",
                        match other {
                            Some((id, n)) => format!("{pid:04x} no 0x03 report since last scan (last: 0x{id:02X}, {n} bytes)"),
                            None => format!("{pid:04x} no 0x03 report since last scan"),
                        },
                    );
                    // Never read yet (just opened): nothing to show until the first report.
                    if last.is_none() {
                        continue;
                    }
                    State::Unreachable
                }
            };
            if let Some((report, _)) = receiver.last {
                out.push(Observation {
                    id: format!("delux:{pid:04x}"),
                    name: Some(name(report.model).into()),
                    kind: Some(Kind::Mouse),
                    state,
                });
            }
        }
        out
    }
}

/// Model byte 1, and whether its level is in tenths. Unknown models still pass if the frame is
/// otherwise valid, so a mouse missing from this table keeps its raw level instead of vanishing.
fn model(model: u8) -> (&'static str, bool) {
    match model {
        0x10 => ("Attack Shark R1", true),
        0x85 => ("Attack Shark X6", true),
        0x55 => ("Attack Shark X11", false),
        0x07 => ("Attack Shark X11 SE", false),
        0x20 => ("Delux M600 Pro", false),
        0x24 => ("Attack Shark V6", false),
        0x30 => ("M900 Pro 8K", false),
        _ => ("Wireless mouse", false),
    }
}

fn name(model_byte: u8) -> &'static str {
    model(model_byte).0
}

fn parse(r: &[u8]) -> Option<Report> {
    if r.len() < 5 || r[0] != 0x03 {
        return None;
    }
    let model_byte = r[1];
    // The V6's full-battery event has 0x41 where every other model has 0x40.
    let v6_full = model_byte == 0x24 && r[2] == 0x41 && r[4] == 100;
    if r[2] != 0x40 && !v6_full {
        return None;
    }
    if model_byte != 0x10 && r[3] != 0x01 {
        return None;
    }
    let (_, tenths) = model(model_byte);
    let percent = if tenths {
        if r[4] > 10 {
            return None;
        }
        r[4] * 10
    } else {
        if r[4] > 100 {
            return None;
        }
        r[4]
    };
    Some(Report { model: model_byte, percent })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_whole_and_tenths_levels() {
        assert_eq!(parse(&[0x03, 0x2c, 0x40, 0x01, 0x36]), Some(Report { model: 0x2c, percent: 54 }));
        assert_eq!(parse(&[0x03, 0x30, 0x40, 0x01, 0x53]), Some(Report { model: 0x30, percent: 83 }));
        assert_eq!(parse(&[0x03, 0x10, 0x40, 0x01, 8]), Some(Report { model: 0x10, percent: 80 }));
        assert_eq!(parse(&[0x03, 0x85, 0x40, 0x01, 9]), Some(Report { model: 0x85, percent: 90 }));
        assert_eq!(parse(&[0x03, 0x24, 0x41, 0x01, 100]), Some(Report { model: 0x24, percent: 100 }));
    }

    #[test]
    fn rejects_invalid_levels_and_ids() {
        assert_eq!(parse(&[0x03, 0x2c, 0x40, 0x01, 0xff]), None);
        assert_eq!(parse(&[0x03, 0x10, 0x40, 0x01, 11]), None);
        assert_eq!(parse(&[0x03, 0x24, 0x41, 0x01, 99]), None);
        assert_eq!(parse(&[0x03, 0x30, 0x40, 0x00, 50]), None);
        assert_eq!(parse(&[0x01, 0x00]), None);
    }

    #[test]
    fn names_the_model_byte() {
        assert_eq!(name(0x10), "Attack Shark R1");
        assert_eq!(name(0x24), "Attack Shark V6");
        assert_eq!(name(0x30), "M900 Pro 8K");
        assert_eq!(name(0x99), "Wireless mouse");
    }
}
