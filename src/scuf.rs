//! SCUF Nemesis Pro / Nemesis Pro 8K controllers (Corsair vendor id 1B1C).
//!
//! 3A42 = PC Wireless Performance Dongle without a linked controller (skipped),
//! 3A41 = the same dongle linked, 3A3F / 3A40 = controller on its USB cable.
//! Collection FF42:0001, 65-byte reports with Blitzwave framing: report 0x02, then a COBS
//! encoded `<cmd u16> <payload> <crc16>` frame. A read exchanges RequestSession (0),
//! Battery (29) and ReleaseSession (1). Only these read commands are sent.
//! Protocol from Wireless-Device-Battery-Monitor (drivers/scuf.cpp, scuf_protocol.h).

use crate::device::{Kind, Observation, State};
use crate::probe;
use hidapi::{HidApi, HidDevice};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const VID: u16 = 0x1B1C;
const DONGLE_UNLINKED: u16 = 0x3A42;
const DONGLE_LINKED: u16 = 0x3A41;
const CABLE_ROGUE: u16 = 0x3A3F;
const CABLE_GAMBIT: u16 = 0x3A40;
const HOST_CABLE: u8 = 2;
const HOST_DONGLE: u8 = 3;
const CONTROLLER: u8 = 4;
const PIPE_COMMAND: u8 = 1;
const PIPE_REPLY: u8 = 2;

#[derive(Default)]
pub struct Scuf {
    seen: HashSet<String>,
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

fn cobs_encode(input: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8];
    let mut code = 0usize;
    let mut dist = 1u8;
    for &b in input {
        if b == 0 {
            out[code] = dist;
            code = out.len();
            out.push(0);
            dist = 1;
            continue;
        }
        out.push(b);
        dist = dist.wrapping_add(1);
        if dist == 0 {
            out[code] = 0xFF;
            code = out.len();
            out.push(0);
            dist = 1;
        }
    }
    out[code] = dist;
    out
}

fn cobs_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        let code = input[i];
        i += 1;
        if code == 0 {
            break;
        }
        for _ in 1..code {
            if i >= input.len() {
                return None;
            }
            out.push(input[i]);
            i += 1;
        }
        if code < 0xFF && i < input.len() {
            out.push(0);
        }
    }
    Some(out)
}

fn build_frame(source: u8, dest: u8, pipe: u8, session: u8, cmd: u16, payload: &[u8]) -> Vec<u8> {
    let h0 = ((source & 7) << 2) | ((dest & 7) << 5);
    let h1 = (pipe & 15) | ((session & 15) << 4);
    let mut crc_in = vec![h0, h1, (cmd & 0xFF) as u8, (cmd >> 8) as u8];
    crc_in.extend_from_slice(payload);
    let crc = crc16(&crc_in);
    let mut body = crc_in[2..].to_vec();
    body.push((crc & 0xFF) as u8);
    body.push((crc >> 8) as u8);
    let mut f = vec![h0, h1];
    f.extend(cobs_encode(&body));
    f.push(0);
    f
}

fn looks_like_header(d: &[u8]) -> bool {
    if d.len() < 2 {
        return false;
    }
    let (src, dst, pipe) = ((d[0] >> 2) & 7, (d[0] >> 5) & 7, d[1] & 15);
    (d[0] & 3) == 0 && (1..=5).contains(&src) && (1..=5).contains(&dst) && (1..=3).contains(&pipe)
}

#[derive(Debug)]
struct Reply {
    source: u8,
    pipe: u8,
    cmd: u16,
    status: u8,
    data: Vec<u8>,
}

fn parse_frame(d: &[u8]) -> Option<Reply> {
    let (d, n) = if d.len() >= 3 && (d[0] == 0x01 || d[0] == 0x03) && looks_like_header(&d[1..]) {
        (&d[1..], d.len() - 1)
    } else {
        (d, d.len())
    };
    if !looks_like_header(&d[..n]) {
        return None;
    }
    let end = (2..n).find(|&i| d[i] == 0)?;
    if end >= n {
        return None;
    }
    let dec = cobs_decode(&d[2..end])?;
    if dec.len() < 4 {
        return None;
    }
    let len = dec.len() - 2;
    let crc_got = u16::from(dec[len]) | (u16::from(dec[len + 1]) << 8);
    let mut chk = vec![d[0], d[1]];
    chk.extend_from_slice(&dec[..len]);
    if crc16(&chk) != crc_got {
        return None;
    }
    Some(Reply {
        source: (d[0] >> 2) & 7,
        pipe: d[1] & 15,
        cmd: u16::from(dec[0]) | (u16::from(dec[1]) << 8),
        status: if len >= 3 { dec[2] } else { 0xFF },
        data: dec[3.min(len)..len].to_vec(),
    })
}

fn command(dev: &HidDevice, out_len: usize, host: u8, session: u8, cmd: u16, payload: &[u8], timeout: Duration) -> Option<Reply> {
    let frame = build_frame(host, CONTROLLER, PIPE_COMMAND, session, cmd, payload);
    let mut report = vec![0u8; out_len.max(frame.len() + 1)];
    report[0] = 0x02;
    report[1..1 + frame.len()].copy_from_slice(&frame);
    while let Ok(n) = dev.read_timeout(&mut [0u8; 64], 0) {
        if n == 0 {
            break;
        }
    }
    dev.write(&report).ok()?;
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 128];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => return None,
            Ok(n) => {
                let Some(p) = parse_frame(&buf[..n]) else { continue };
                if p.pipe != PIPE_REPLY || p.cmd != cmd || p.source != CONTROLLER {
                    continue;
                }
                return Some(p);
            }
            Err(_) => return None,
        }
    }
    None
}

enum ReadResult {
    NoAnswer,
    NotConnected,
    Ok(u8, bool),
}

fn read_battery(dev: &HidDevice, out_len: usize, host: u8, timeout: Duration) -> ReadResult {
    // Random token isn't security sensitive; a per-process counter is plenty.
    static TOKEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x1234_5678);
    let token = TOKEN.fetch_add(0x9E37_79B9, std::sync::atomic::Ordering::Relaxed);
    let tok = token.to_le_bytes();
    let Some(r) = command(dev, out_len, host, 0, 0, &tok, timeout) else { return ReadResult::NoAnswer };
    if r.status == 5 {
        return ReadResult::NotConnected;
    }
    if r.status != 0 || r.data.len() < 5 || r.data[1..5] != tok {
        return ReadResult::NoAnswer;
    }
    let session = r.data[0] & 0x0F;
    let mut result = ReadResult::NoAnswer;
    if let Some(b) = command(dev, out_len, host, session, 29, &[], timeout) {
        if b.status == 0 && b.data.len() >= 2 && b.data[0] <= 100 {
            result = ReadResult::Ok(b.data[0], matches!(b.data[1], 1 | 2));
        }
    }
    for _ in 0..2 {
        match command(dev, out_len, host, session, 1, &[session], timeout) {
            Some(rel) if rel.status != 4 && rel.status != 6 => break,
            _ => {}
        }
    }
    result
}

impl Scuf {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        for &pid in &[DONGLE_LINKED, DONGLE_UNLINKED, CABLE_ROGUE, CABLE_GAMBIT] {
            if pid == DONGLE_UNLINKED {
                continue;
            }
            let dongle = pid == DONGLE_LINKED;
            let key_pid = if pid == CABLE_GAMBIT { CABLE_GAMBIT } else { CABLE_ROGUE };
            let key = format!("scuf:{key_pid:04x}");
            for info in api.device_list().filter(|d| {
                d.vendor_id() == VID
                    && d.product_id() == pid
                    && d.usage_page() == 0xFF42
                    && d.usage() == 0x0001
            }) {
                let Ok(dev) = api.open_path(info.path()) else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                let out_len = probe::output_len(&desc, 0x02).unwrap_or(64).max(64);
                if probe::input_len(&desc, 0x03).unwrap_or(0) < 64
                    && probe::input_len(&desc, 0x01).unwrap_or(0) < 64
                {
                    continue;
                }
                let res = read_battery(&dev, out_len, if dongle { HOST_DONGLE } else { HOST_CABLE }, if dongle { Duration::from_secs(3) } else { Duration::from_secs(1) });
                let state = match res {
                    ReadResult::Ok(percent, charging) => {
                        self.seen.insert(key.clone());
                        State::Battery { percent, charging }
                    }
                    ReadResult::NotConnected => continue,
                    ReadResult::NoAnswer if !self.seen.contains(&key) => continue,
                    ReadResult::NoAnswer => State::Unreachable,
                };
                out.push(Observation { id: key.clone(), name: Some("SCUF Nemesis Pro".into()), kind: Some(Kind::Gamepad), state });
                break;
            }
        }
        out
    }
}
