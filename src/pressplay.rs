//! Press Play ICARUS V2 Nearlink (7768:6434) and the AJAZZ NearLink receivers (7768:6425 /
//! 6426 / 642D / 642E / 6D25 / 6D26 / 6438) on vendor collection FFB2:0001.
//!
//! ICARUS: 64-byte report 0x06, `06 05` asks for the battery and the reply is `06 05 26 ...`
//! with the level at byte 13.
//!
//! AJAZZ: the receiver's 06 FA status report carries percent at byte 6 and charging at byte 7.
//! The read-only setup exchange mirrors the AJAZZ app (06 05, 06 05, 06 07, 06 11, 06 31 3B,
//! 06 31 05 3B); once a status arrived the handle stays open and listens for later pushes.
//!
//! Protocol from Wireless-Device-Battery-Monitor (drivers/pressplay_icarus.cpp). Read-only.

use crate::device::{Kind, Observation, State};
use crate::diag;
use crate::probe;
use hidapi::{HidApi, HidDevice, HidResult};
use std::collections::HashMap;
use std::ffi::CString;
use std::time::{Duration, Instant};

const VID: u16 = 0x7768;
const PID: u16 = 0x6434;
const KEY: &str = "pressplay:6434";
const PAGE: u16 = 0xFFB2;
const USAGE: u16 = 0x0001;
const REPORT_ID: u8 = 0x06;
const BATTERY_CMD: u8 = 0x05;
const REPLY_MARKER: u8 = 0x26;
const PERCENT_OFFSET: usize = 13;
const REPLY_TIMEOUT: Duration = Duration::from_millis(500);

const AJAZZ_MODELS: &[(u16, &str, &str)] = &[
    (0x6425, "ajazz:aj159nlp-nearlink", "AJAZZ AJ159NL P"),
    (0x6426, "ajazz:nearlink-6426", "AJAZZ AJ159 NearLink"),
    (0x642D, "ajazz:nearlink-642d", "AJAZZ AJ179 NL"),
    (0x642E, "ajazz:nearlink-642e", "AJAZZ AJ179 NL P"),
    (0x6D25, "ajazz:nearlink-6d25", "AJAZZ AJ159 NL P"),
    (0x6D26, "ajazz:nearlink-6d26", "AJAZZ AJ159 NL"),
    (0x6438, "ajazz:nearlink-6438", "AJAZZ SLE mouse"),
];

const AJAZZ_SETUP: &[&[u8]] = &[
    &[0x06, 0x05],
    &[0x06, 0x05],
    &[0x06, 0x07],
    &[0x06, 0x11],
    &[0x06, 0x31, 0x3B],
    &[0x06, 0x31, 0x05, 0x3B],
];

struct AjazzSession {
    dev: HidDevice,
    percent: Option<(u8, bool)>,
    misses: u32,
}

#[derive(Default)]
pub struct Pressplay {
    /// Whether the ICARUS ever answered; until then a silent receiver isn't listed.
    seen: bool,
    ajazz: HashMap<CString, AjazzSession>,
}

impl Pressplay {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        self.icarus(api, &mut out);
        self.ajazz(api, &mut out);
        out
    }

    fn icarus(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        let infos: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == VID && d.product_id() == PID && d.usage_page() == PAGE && d.usage() == USAGE)
            .collect();
        if infos.is_empty() {
            return;
        }

        let mut state = None;
        for info in infos {
            let Ok(dev) = api.open_path(info.path()) else { continue };
            let Some(desc) = probe::descriptor(&dev) else { continue };
            if probe::input_len(&desc, REPORT_ID) != Some(64) || probe::output_len(&desc, REPORT_ID) != Some(64) {
                continue;
            }
            match read(&dev) {
                Ok(Some(percent)) => {
                    state = Some(State::Battery { percent, charging: false });
                    break;
                }
                Ok(None) => {}
                Err(e) => diag::event(KEY, format!("i/o failed: {e}")),
            }
        }

        let state = match state {
            Some(s) => {
                self.seen = true;
                s
            }
            None if self.seen => State::Unreachable,
            None => return,
        };
        out.push(Observation {
            id: KEY.into(),
            name: Some("Press Play ICARUS V2 Nearlink".into()),
            kind: Some(Kind::Mouse),
            state,
        });
    }

    fn ajazz(&mut self, api: &HidApi, out: &mut Vec<Observation>) {
        let mut sessions_present: Vec<CString> = Vec::new();
        for &(pid, key, name) in AJAZZ_MODELS {
            for info in api.device_list().filter(|d| {
                d.vendor_id() == VID && d.product_id() == pid && d.interface_number() == 1 && d.usage_page() == PAGE && d.usage() == USAGE
            }) {
                let path = info.path().to_owned();
                if !self.ajazz.contains_key(&path) {
                    let Ok(dev) = api.open_path(&path) else { continue };
                    let Some(desc) = probe::descriptor(&dev) else { continue };
                    if probe::input_len(&desc, REPORT_ID) != Some(64) || probe::output_len(&desc, REPORT_ID) != Some(64) {
                        continue;
                    }
                    let _ = dev.read_timeout(&mut [0u8; 64], 0);
                    self.ajazz.insert(path.clone(), AjazzSession { dev, percent: None, misses: 0 });
                }
                sessions_present.push(path.clone());
                let sess = self.ajazz.get_mut(&path).unwrap();
                let ask = sess.percent.is_none() && (sess.misses < 5 || sess.misses.is_multiple_of(10));
                if sess.percent.is_none() {
                    sess.misses = sess.misses.saturating_add(1);
                }
                if ask {
                    for cmd in AJAZZ_SETUP {
                        let mut req = [0u8; 64];
                        req[..cmd.len()].copy_from_slice(cmd);
                        if sess.dev.write(&req).is_err() {
                            break;
                        }
                        let deadline = Instant::now() + Duration::from_millis(250);
                        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                            let mut buf = [0u8; 64];
                            match sess.dev.read_timeout(&mut buf, left.as_millis().clamp(1, 60) as i32) {
                                Ok(0) => break,
                                Ok(n) => {
                                    if let Some(v) = parse_ajazz(&buf[..n]) {
                                        sess.percent = Some(v);
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
                let first = ask && sess.percent.is_none();
                for i in 0..6 {
                    let mut buf = [0u8; 64];
                    let wait = if i == 0 && first { 1500 } else { 50 };
                    match sess.dev.read_timeout(&mut buf, wait) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Some(v) = parse_ajazz(&buf[..n]) {
                                sess.percent = Some(v);
                            }
                        }
                    }
                }
                if let Some((percent, charging)) = sess.percent {
                    out.push(Observation {
                        id: key.into(),
                        name: Some(name.into()),
                        kind: Some(Kind::Mouse),
                        state: State::Battery { percent, charging },
                    });
                    break;
                }
            }
        }
        // Keep only sessions whose HID collection is still present.
        self.ajazz.retain(|path, _| sessions_present.contains(path));
    }
}

fn parse_ajazz(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 8 || r[0] != 0x06 || r[1] != 0xFA || r[2] != 0x03 || r[5] != 0x03 || r[6] > 100 || r[7] > 1 {
        return None;
    }
    Some((r[6], r[7] != 0))
}

fn read(dev: &HidDevice) -> HidResult<Option<u8>> {
    drain(dev)?;
    let mut req = [0u8; 64];
    req[0] = REPORT_ID;
    req[1] = BATTERY_CMD;
    // The collection has no interrupt OUT pipe on some receivers, so use SetOutputReport.
    if dev.send_output_report(&req).is_err() && dev.write(&req).is_err() {
        return Ok(None);
    }

    let mut buf = [0u8; 128];
    let deadline = Instant::now() + REPLY_TIMEOUT;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().max(1) as i32) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(percent) = parse(&buf[..n]) {
                    return Ok(Some(percent));
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn drain(dev: &HidDevice) -> HidResult<()> {
    let mut buf = [0u8; 128];
    while dev.read_timeout(&mut buf, 0)? > 0 {}
    Ok(())
}

/// `06 05 26 …`, level at byte 13.
fn parse(r: &[u8]) -> Option<u8> {
    if r.len() < PERCENT_OFFSET + 1 || r[0] != REPORT_ID || r[1] != BATTERY_CMD || r[2] != REPLY_MARKER {
        return None;
    }
    let percent = r[PERCENT_OFFSET];
    (percent <= 100).then_some(percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(percent: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..3].copy_from_slice(&[0x06, 0x05, 0x26]);
        r[PERCENT_OFFSET] = percent;
        r
    }

    #[test]
    fn parses_the_battery_reply() {
        assert_eq!(parse(&reply(87)), Some(87));
        assert_eq!(parse(&reply(0)), Some(0));
        assert_eq!(parse(&reply(100)), Some(100));
    }

    #[test]
    fn rejects_other_frames() {
        assert_eq!(parse(&reply(101)), None);
        assert_eq!(parse(&reply(87)[..13]), None);
        let mut wrong = reply(87);
        wrong[2] = 0x27;
        assert_eq!(parse(&wrong), None);
        let mut echo = reply(87);
        echo[1] = 0x07;
        assert_eq!(parse(&echo), None);
    }

    #[test]
    fn ajazz_status_frame() {
        let mut frame = [0u8; 8];
        frame[..6].copy_from_slice(&[0x06, 0xFA, 0x03, 0x00, 0x00, 0x03]);
        frame[6] = 64;
        frame[7] = 1;
        assert_eq!(parse_ajazz(&frame), Some((64, true)));
        frame[7] = 2;
        assert_eq!(parse_ajazz(&frame), None);
    }
}
