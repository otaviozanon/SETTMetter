//! Receivers and cables that speak a protocol another driver already reads, one table row per
//! exact USB id. Ported from Wireless-Device-Battery-Monitor (drivers/known_receivers.cpp and
//! family_readers.h): Compx, ATK BitMouse, Holtek, DriverCore, Nordic Launcher, Icarus, Raigor,
//! Telink, Sinowealth, EWEADN feature 09, EVision keyboards/mice, IQUNIX, Semico, NearLink,
//! XIBERIA/C-Media BLK, HECATE headsets and MCHOSE-G3-style mice.
//!
//! Every query is read-only; each family validates the shape of the reply before a level is shown.
//! EVision/IQUNIX/Semico keyboards are asked at most every 10 minutes so a sleeping keyboard is
//! not woken; a product that never answered is asked five times, then every 10 minutes.

use crate::device::{Kind, Observation, State};
use crate::hidutil::{self, checksum55 as sum55, sum as byte_sum};
use crate::probe;
use hidapi::{HidApi, HidDevice, HidResult};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const SLOW_INTERVAL: Duration = Duration::from_secs(10 * 60);
const FIRST_TRIES: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    Compx,
    Bitmouse,
    Holtek,
    DriverCore,
    Launcher,
    Icarus,
    Raigor,
    Telink,
    Sinowealth,
    Feature09,
    Evision,
    Iqunix,
    EvisionMouse,
    Semico,
    SemicoMouse,
    NearLink,
    Xiberia,
    Blk,
    Hecate,
    Yjx,
    Pwnage,
}

#[allow(dead_code)]
struct KnownRow {
    vid: u16,
    pid: u16,
    family: Family,
    name: Option<&'static str>,
    cable: bool,
}

const KNOWN: &[KnownRow] = &[
    KnownRow { vid: 0x379A, pid: 0x3904, family: Family::Compx, name: Some("HATOR Pulsar 3 PRO"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3907, family: Family::Compx, name: Some("HATOR Pulsar 3"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3906, family: Family::Compx, name: Some("HATOR Pulsar 3"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3901, family: Family::Compx, name: Some("HATOR Pulsar 3 Ultra"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3930, family: Family::Compx, name: Some("HATOR Pulsar 4"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x0CF0, family: Family::Compx, name: Some("HATOR Quasar 3"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x0CEF, family: Family::Compx, name: Some("HATOR Quasar 3"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3308, family: Family::Compx, name: Some("HATOR Quasar 3 Ultra"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3331, family: Family::Compx, name: Some("HATOR Quasar 3S PRO"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x3608, family: Family::Compx, name: Some("HATOR Stellar"), cable: false },
    KnownRow { vid: 0x379A, pid: 0xA202, family: Family::Compx, name: Some("HELLYBERRY HM47"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1175, family: Family::Compx, name: Some("DAREU A950 GM"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1261, family: Family::Compx, name: Some("DAREU AE6 V2"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1257, family: Family::Compx, name: Some("DAREU AE7"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1118, family: Family::Compx, name: Some("DAREU A950G"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1112, family: Family::Compx, name: Some("DAREU A950 Pro"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1334, family: Family::Compx, name: Some("DAREU A950 WING"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1227, family: Family::Compx, name: Some("DAREU wireless mouse"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1156, family: Family::Compx, name: Some("DAREU wireless mouse"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1115, family: Family::Compx, name: Some("DAREU wireless mouse"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1219, family: Family::Compx, name: Some("DAREU wireless mouse"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1288, family: Family::Compx, name: Some("DAREU wireless mouse"), cable: false },
    KnownRow { vid: 0x260D, pid: 0x1108, family: Family::Compx, name: Some("DAREU wireless mouse"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xD011, family: Family::Compx, name: Some("HECATE G2M PRO"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xD013, family: Family::Compx, name: Some("HECATE G5M Pro"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xD017, family: Family::Compx, name: Some("HECATE G5M Ultra"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00AE, family: Family::Compx, name: Some("ENDORFY LIV Plus Wireless"), cable: false },
    KnownRow { vid: 0x3299, pid: 0x00A6, family: Family::Compx, name: Some("ENDORFY LIV Plus Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00B0, family: Family::Compx, name: Some("ENDORFY LIV Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00B1, family: Family::Compx, name: Some("ENDORFY LIV Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00B2, family: Family::Compx, name: Some("ENDORFY LIV Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00BD, family: Family::Evision, name: Some("ENDORFY Celeris 1800"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00C1, family: Family::Evision, name: Some("ENDORFY Thock V2 TKL Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00C3, family: Family::Evision, name: Some("ENDORFY Thock V2 Compact Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00C5, family: Family::Evision, name: Some("ENDORFY Thock V2 75% Wireless"), cable: false },
    KnownRow { vid: 0x3738, pid: 0x00C7, family: Family::Evision, name: Some("ENDORFY Thock V2 Wireless"), cable: false },
    KnownRow { vid: 0x25AA, pid: 0x400F, family: Family::Compx, name: Some("Philips Evnia mouse"), cable: false },
    KnownRow { vid: 0x373B, pid: 0x11DC, family: Family::Bitmouse, name: Some("ATK / VXE NK mouse"), cable: false },
    KnownRow { vid: 0x373B, pid: 0x12F5, family: Family::Bitmouse, name: Some("ATK / VXE wireless mouse"), cable: false },
    KnownRow { vid: 0x373B, pid: 0x12CD, family: Family::Bitmouse, name: Some("ATK / VXE wireless mouse"), cable: false },
    KnownRow { vid: 0x373B, pid: 0x11DB, family: Family::Bitmouse, name: Some("ATK A9 PRO MAX 2.0 NK"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x1264, family: Family::Bitmouse, name: Some("ATK A9 PRO MAX 2.0 NK"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x1224, family: Family::Bitmouse, name: Some("ATK A9 PLUS 2.0 NK"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x1263, family: Family::Bitmouse, name: Some("ATK A9 PLUS 2.0 NK"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x1223, family: Family::Bitmouse, name: Some("ATK A9 2.0 NK"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x1305, family: Family::Bitmouse, name: Some("ATK A9 3.0 NK"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x1312, family: Family::Bitmouse, name: Some("ATK PHANTOM ULTIMATE"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x12DC, family: Family::Bitmouse, name: Some("VXE R1 SE+"), cable: true },
    KnownRow { vid: 0x373B, pid: 0x112D, family: Family::Holtek, name: Some("ATK A9 PRO"), cable: true },
    KnownRow { vid: 0x3662, pid: 0x2004, family: Family::DriverCore, name: Some("Pwnage StormBreaker"), cable: false },
    KnownRow { vid: 0x3662, pid: 0x2006, family: Family::DriverCore, name: Some("Pwnage Trinity CF"), cable: false },
    KnownRow { vid: 0x2022, pid: 0x2865, family: Family::DriverCore, name: Some("ThundeRobot ML903"), cable: false },
    KnownRow { vid: 0x2022, pid: 0x2869, family: Family::DriverCore, name: Some("ThundeRobot ML903"), cable: false },
    KnownRow { vid: 0x2022, pid: 0x2867, family: Family::DriverCore, name: Some("ThundeRobot ML903"), cable: true },
    KnownRow { vid: 0x2023, pid: 0xF024, family: Family::DriverCore, name: Some("MCHOSE AX5"), cable: false },
    KnownRow { vid: 0x2023, pid: 0xF006, family: Family::DriverCore, name: Some("Darmoshark 4K dock mouse"), cable: false },
    KnownRow { vid: 0x2023, pid: 0xF038, family: Family::DriverCore, name: Some("Noir M2 Pro"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0728, family: Family::Launcher, name: Some("WAIZOWL OGM 8K"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x07A0, family: Family::Launcher, name: Some("WAIZOWL OGM V2"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x07A3, family: Family::Launcher, name: Some("WAIZOWL OGM Cloud XS"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0805, family: Family::Launcher, name: Some("Darmoshark M3 ULTRA"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0801, family: Family::Launcher, name: Some("Darmoshark wireless mouse"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x073A, family: Family::Launcher, name: Some("Darmoshark M3 PRO MAX"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x073E, family: Family::Launcher, name: Some("Darmoshark M3 Micro Pro"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0809, family: Family::Launcher, name: Some("Darmoshark M3 Micro V2"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0746, family: Family::Launcher, name: Some("Orbital Pathfinder"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x080C, family: Family::Launcher, name: Some("Orbital Pathfinder 1A"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0810, family: Family::Launcher, name: Some("Beast One Pro"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x074E, family: Family::Launcher, name: Some("HM420"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x0724, family: Family::Launcher, name: Some("Lethal Gaming Gear LA-1"), cable: false },
    KnownRow { vid: 0x1915, pid: 0x3301, family: Family::Launcher, name: Some("TRIAINA 8K"), cable: false },
    KnownRow { vid: 0x7768, pid: 0x642C, family: Family::Icarus, name: Some("Inphic IN9 SLE"), cable: false },
    KnownRow { vid: 0x32C2, pid: 0x0018, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x32C2, pid: 0x0012, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x32C2, pid: 0x0025, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x32C2, pid: 0xFF00, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x1EA7, pid: 0x0169, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x1EA7, pid: 0x0067, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x1EA7, pid: 0x0002, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x248A, pid: 0xFF41, family: Family::Telink, name: Some("Acer OMR404"), cable: false },
    KnownRow { vid: 0x248A, pid: 0xFF43, family: Family::Telink, name: Some("ARDOR GAMING Fury Plus"), cable: false },
    KnownRow { vid: 0x248A, pid: 0xFF4B, family: Family::Telink, name: Some("RAKK Kaptan"), cable: false },
    KnownRow { vid: 0x258A, pid: 0x0138, family: Family::Feature09, name: None, cable: false },
    KnownRow { vid: 0x258A, pid: 0x002E, family: Family::Sinowealth, name: Some("HATOR Pulsar"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x5048, family: Family::Iqunix, name: Some("IQUNIX keyboard"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x511C, family: Family::Evision, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x22AA, family: Family::Evision, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x5152, family: Family::Evision, name: Some("Akko wireless keyboard"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x50BD, family: Family::Evision, name: Some("FL ESPORTS CMK NX108"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x50C1, family: Family::Evision, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x50A0, family: Family::Evision, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x50E5, family: Family::Evision, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x5125, family: Family::Evision, name: None, cable: false },
    KnownRow { vid: 0x388D, pid: 0x0025, family: Family::Evision, name: Some("Lofree Hyzen 67"), cable: false },
    KnownRow { vid: 0x3783, pid: 0x9001, family: Family::Evision, name: Some("Varmilo wireless keyboard"), cable: false },
    KnownRow { vid: 0x3233, pid: 0x0018, family: Family::Evision, name: Some("Ducky One X"), cable: false },
    KnownRow { vid: 0x3233, pid: 0x001A, family: Family::Evision, name: Some("Ducky One X"), cable: false },
    KnownRow { vid: 0x3233, pid: 0x001C, family: Family::Evision, name: Some("Ducky One X Mini"), cable: false },
    KnownRow { vid: 0x379A, pid: 0x0903, family: Family::Evision, name: Some("HATOR Icefall Mecha TKL"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x614B, family: Family::Evision, name: Some("Lenovo Legion K7"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x61A2, family: Family::Evision, name: Some("Lenovo XiaoXin K5 Pro"), cable: false },
    KnownRow { vid: 0x2717, pid: 0x50A9, family: Family::Evision, name: Some("Xiaomi MK71 Pro"), cable: false },
    KnownRow { vid: 0x24AE, pid: 0x407B, family: Family::Evision, name: Some("Rapoo V500PRO"), cable: false },
    KnownRow { vid: 0x276D, pid: 0x1101, family: Family::Raigor, name: Some("HyeKu keyboard"), cable: false },
    KnownRow { vid: 0x276D, pid: 0x3507, family: Family::Raigor, name: Some("HP Engineer 1"), cable: false },
    KnownRow { vid: 0x276D, pid: 0x2068, family: Family::Raigor, name: Some("Vandrox Rush"), cable: false },
    KnownRow { vid: 0x276D, pid: 0x1902, family: Family::Raigor, name: Some("Rexus QZ10"), cable: false },
    KnownRow { vid: 0x276D, pid: 0x3501, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x09DA, pid: 0x0025, family: Family::Raigor, name: Some("A4Tech wireless device"), cable: false },
    KnownRow { vid: 0x2B89, pid: 0x0043, family: Family::Raigor, name: Some("UGREEN wireless mouse"), cable: false },
    KnownRow { vid: 0x2B89, pid: 0x6209, family: Family::Raigor, name: Some("UGREEN MU006"), cable: false },
    KnownRow { vid: 0x2B89, pid: 0x0912, family: Family::Raigor, name: Some("UGREEN wireless mouse"), cable: false },
    KnownRow { vid: 0x2B89, pid: 0x6206, family: Family::Raigor, name: Some("UGREEN wireless mouse"), cable: false },
    KnownRow { vid: 0x03F0, pid: 0x6341, family: Family::Raigor, name: Some("HP 330 combo"), cable: false },
    KnownRow { vid: 0x03F0, pid: 0x6241, family: Family::Raigor, name: Some("HP 150 Wireless Mouse"), cable: false },
    KnownRow { vid: 0x03F0, pid: 0x0066, family: Family::Raigor, name: Some("HP M290"), cable: false },
    KnownRow { vid: 0x145F, pid: 0x0326, family: Family::Raigor, name: Some("Trust GXT 929 HELOX"), cable: false },
    KnownRow { vid: 0x145F, pid: 0x0343, family: Family::Raigor, name: Some("Trust VAIYA Keyboard"), cable: false },
    KnownRow { vid: 0x1956, pid: 0x3005, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x17EF, pid: 0x6242, family: Family::Raigor, name: Some("Lenovo KN210"), cable: false },
    KnownRow { vid: 0x046A, pid: 0xC124, family: Family::Raigor, name: Some("CHERRY MW 2300"), cable: false },
    KnownRow { vid: 0x056E, pid: 0x10AD, family: Family::Raigor, name: Some("ELECOM Silent Keyboard"), cable: false },
    KnownRow { vid: 0x056E, pid: 0x01C8, family: Family::Raigor, name: Some("ELECOM Precisionist"), cable: false },
    KnownRow { vid: 0x3285, pid: 0x0F04, family: Family::Raigor, name: Some("Nacon GM-190"), cable: false },
    KnownRow { vid: 0x3938, pid: 0x1283, family: Family::Raigor, name: None, cable: false },
    KnownRow { vid: 0x3044, pid: 0xEAC6, family: Family::Raigor, name: Some("MIIIW wireless device"), cable: false },
    KnownRow { vid: 0x2717, pid: 0x5023, family: Family::Raigor, name: Some("Xiaomi wireless mouse"), cable: false },
    KnownRow { vid: 0x339B, pid: 0x4702, family: Family::Raigor, name: Some("HONOR wireless mouse"), cable: false },
    KnownRow { vid: 0x12D1, pid: 0x10DD, family: Family::Icarus, name: Some("HUAWEI Mouse GT"), cable: false },
    KnownRow { vid: 0x12D1, pid: 0x10DB, family: Family::Icarus, name: Some("HUAWEI Mouse CD28S"), cable: false },
    KnownRow { vid: 0x12D1, pid: 0x10E5, family: Family::Icarus, name: Some("HUAWEI wireless mouse"), cable: false },
    KnownRow { vid: 0x12D1, pid: 0x10E3, family: Family::Icarus, name: Some("HUAWEI Mouse HH26K"), cable: false },
    KnownRow { vid: 0x25AA, pid: 0x2012, family: Family::Yjx, name: Some("Philips Evnia mouse"), cable: false },
    KnownRow { vid: 0x25AA, pid: 0x2010, family: Family::Yjx, name: Some("Philips Evnia mouse"), cable: false },
    KnownRow { vid: 0x04E8, pid: 0x7021, family: Family::Yjx, name: Some("Armaggeddon GMK-100"), cable: false },
    KnownRow { vid: 0xA8A6, pid: 0x3353, family: Family::Yjx, name: Some("Firewing K81"), cable: false },
    KnownRow { vid: 0xA8A8, pid: 0x3355, family: Family::Yjx, name: None, cable: false },
    KnownRow { vid: 0xA8A4, pid: 0x2266, family: Family::Yjx, name: Some("AJAZZ wireless mouse"), cable: false },
    KnownRow { vid: 0x1209, pid: 0x3A88, family: Family::Yjx, name: Some("EXX 8K mouse"), cable: false },
    KnownRow { vid: 0x1209, pid: 0x5A87, family: Family::Yjx, name: Some("EWEADN 8K mouse"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x706E, family: Family::EvisionMouse, name: Some("HECATE G3M PRO"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x706B, family: Family::EvisionMouse, name: Some("HECATE G3M PRO"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x7065, family: Family::EvisionMouse, name: Some("HECATE G3M PRO"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x7063, family: Family::EvisionMouse, name: Some("HECATE G4M PRO"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x7067, family: Family::EvisionMouse, name: Some("HECATE G4K"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xD00B, family: Family::EvisionMouse, name: Some("HECATE G5M Pro"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xD00F, family: Family::EvisionMouse, name: Some("HECATE RX01"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x225B, family: Family::EvisionMouse, name: Some("Delux wireless mouse"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x228A, family: Family::EvisionMouse, name: Some("Delux M700 PRO+"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x2260, family: Family::EvisionMouse, name: Some("Delux wireless mouse"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x2284, family: Family::EvisionMouse, name: Some("L8 Max"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x225F, family: Family::EvisionMouse, name: Some("L8 Max"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x2261, family: Family::EvisionMouse, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x227C, family: Family::EvisionMouse, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x222F, family: Family::EvisionMouse, name: None, cable: false },
    KnownRow { vid: 0x320F, pid: 0x2298, family: Family::EvisionMouse, name: Some("Kondor SG7"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x22B5, family: Family::EvisionMouse, name: Some("CB Umbra"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x22AF, family: Family::EvisionMouse, name: Some("F18 wireless mouse"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x2275, family: Family::EvisionMouse, name: Some("AJAZZ AJ199 PRO"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x6197, family: Family::EvisionMouse, name: Some("Lenovo Legion M410"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x6198, family: Family::EvisionMouse, name: Some("Lenovo Legion M410"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x627F, family: Family::EvisionMouse, name: Some("Lenovo Legion M220"), cable: false },
    KnownRow { vid: 0x3879, pid: 0x1110, family: Family::EvisionMouse, name: Some("WALLHACK M-001"), cable: false },
    KnownRow { vid: 0x258A, pid: 0x009A, family: Family::Sinowealth, name: Some("Lenovo Legion M500"), cable: false },
    KnownRow { vid: 0x1A2C, pid: 0xA047, family: Family::Semico, name: None, cable: false },
    KnownRow { vid: 0x1A2C, pid: 0x8FF0, family: Family::Semico, name: None, cable: false },
    KnownRow { vid: 0x35AB, pid: 0x0004, family: Family::DriverCore, name: Some("Higround wireless mouse"), cable: false },
    KnownRow { vid: 0x35AB, pid: 0x0005, family: Family::DriverCore, name: Some("Higround wireless mouse"), cable: false },
    KnownRow { vid: 0x3842, pid: 0x2402, family: Family::DriverCore, name: Some("EVGA X20"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x617E, family: Family::Sinowealth, name: Some("Lenovo Legion M5"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x618B, family: Family::Sinowealth, name: Some("Lenovo Legion M5 Pro"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x6166, family: Family::Sinowealth, name: Some("Lenovo Legion M7"), cable: false },
    KnownRow { vid: 0x0D8C, pid: 0x0343, family: Family::Blk, name: Some("MCHOSE V9 PRO"), cable: false },
    KnownRow { vid: 0x0D8C, pid: 0x05C7, family: Family::Blk, name: Some("MCHOSE G9 PRO"), cable: false },
    KnownRow { vid: 0x38EE, pid: 0x0024, family: Family::EvisionMouse, name: Some("Akko wireless mouse"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x22BA, family: Family::EvisionMouse, name: Some("AULA X9 Pro"), cable: false },
    KnownRow { vid: 0x320F, pid: 0x22B6, family: Family::EvisionMouse, name: Some("AULA X9 Ultra"), cable: false },
    KnownRow { vid: 0x36A7, pid: 0xA887, family: Family::EvisionMouse, name: Some("WLMouse wireless mouse"), cable: false },
    KnownRow { vid: 0x38EE, pid: 0x000D, family: Family::EvisionMouse, name: Some("Akko wireless mouse"), cable: false },
    KnownRow { vid: 0x3662, pid: 0x0002, family: Family::EvisionMouse, name: Some("Wireless gaming mouse"), cable: false },
    KnownRow { vid: 0x0D8C, pid: 0x033B, family: Family::Blk, name: Some("Lunacy Louder"), cable: false },
    KnownRow { vid: 0x0D8C, pid: 0x0331, family: Family::Blk, name: Some("XIBERIA S21GS PRO"), cable: false },
    KnownRow { vid: 0x0D8C, pid: 0x0347, family: Family::Blk, name: Some("XIBERIA K03S Wireless 7.1"), cable: false },
    KnownRow { vid: 0x0D8C, pid: 0x0379, family: Family::Blk, name: Some("Graphite 2 Pro"), cable: false },
    KnownRow { vid: 0x2B0D, pid: 0x0168, family: Family::Blk, name: Some("Lomz Clear W"), cable: false },
    KnownRow { vid: 0x3299, pid: 0x2725, family: Family::Blk, name: Some("Crave Pro Wireless"), cable: false },
    KnownRow { vid: 0x1B1C, pid: 0x2A13, family: Family::Blk, name: Some("Corsair HS35 v3 Wireless"), cable: false },
    KnownRow { vid: 0x10D6, pid: 0x0019, family: Family::Blk, name: Some("VXE V1"), cable: false },
    KnownRow { vid: 0x38A6, pid: 0x0020, family: Family::Blk, name: Some("AULA A8"), cable: false },
    KnownRow { vid: 0x38A6, pid: 0x0002, family: Family::Blk, name: Some("AULA A7"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xF016, family: Family::Xiberia, name: Some("XIBERIA K03S"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xF001, family: Family::Xiberia, name: Some("XIBERIA T10 Wireless"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xF002, family: Family::Xiberia, name: Some("XIBERIA K06S Wireless"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xF008, family: Family::Xiberia, name: Some("crociris T7"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xF009, family: Family::Xiberia, name: Some("crociris T7 GT"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xF027, family: Family::Xiberia, name: Some("XIBERIA K03S V2 PRO"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xC004, family: Family::Xiberia, name: Some("XIBERIA DM01 MAX"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xC006, family: Family::Xiberia, name: Some("XIBERIA WG600S"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xC007, family: Family::Xiberia, name: Some("XIBERIA WG800"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xC009, family: Family::Xiberia, name: Some("XIBERIA K03S"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xC010, family: Family::Xiberia, name: Some("XIBERIA K03S"), cable: false },
    KnownRow { vid: 0x36F9, pid: 0xD009, family: Family::Xiberia, name: Some("XIBERIA WG550"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA008, family: Family::Hecate, name: Some("HECATE G5 Wireless"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA226, family: Family::Hecate, name: Some("HECATE G3 Max Wireless"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA22B, family: Family::Hecate, name: Some("HECATE G3 Max"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA22D, family: Family::Hecate, name: Some("HECATE G4 Max"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA239, family: Family::Hecate, name: Some("HECATE G2 Max Wireless"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA213, family: Family::Hecate, name: Some("HECATE AIR 3"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA217, family: Family::Hecate, name: Some("HECATE GX03 Ultra"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA220, family: Family::Hecate, name: Some("HECATE G3 Wireless"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA221, family: Family::Hecate, name: Some("HECATE GX05 Master"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA228, family: Family::Hecate, name: Some("HECATE G5 Max"), cable: false },
    KnownRow { vid: 0x35BB, pid: 0xA250, family: Family::Hecate, name: Some("HECATE SX50"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0014, family: Family::NearLink, name: Some("L8 Max 8K"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0023, family: Family::NearLink, name: Some("Thunderobot ML903"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0044, family: Family::NearLink, name: Some("L8 Max"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0144, family: Family::NearLink, name: Some("L8 Max"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x00B3, family: Family::NearLink, name: Some("Metapanda P1"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0184, family: Family::NearLink, name: Some("IQUNIX Q101 MS"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0304, family: Family::NearLink, name: Some("BlackShark mouse"), cable: false },
    KnownRow { vid: 0x363C, pid: 0xED00, family: Family::NearLink, name: Some("AJAZZ wireless mouse"), cable: false },
    KnownRow { vid: 0x363C, pid: 0xFF93, family: Family::NearLink, name: Some("G04 Air"), cable: false },
    KnownRow { vid: 0x363C, pid: 0xFF99, family: Family::NearLink, name: Some("G03 Pro 8K"), cable: false },
    KnownRow { vid: 0x363C, pid: 0xFF9B, family: Family::NearLink, name: Some("G04 Pro 8K"), cable: false },
    KnownRow { vid: 0x363C, pid: 0xFF9D, family: Family::NearLink, name: Some("G04 Ultra 8K"), cable: false },
    KnownRow { vid: 0x363C, pid: 0xFF9F, family: Family::NearLink, name: Some("G03 Ultra 8K"), cable: false },
    KnownRow { vid: 0x24AE, pid: 0x186A, family: Family::NearLink, name: Some("Rapoo NearLink mouse"), cable: false },
    KnownRow { vid: 0x12D1, pid: 0x10D8, family: Family::NearLink, name: Some("HUAWEI Mouse CD26-R"), cable: false },
    KnownRow { vid: 0x3973, pid: 0x0213, family: Family::NearLink, name: Some("X7s Pro Max"), cable: false },
    KnownRow { vid: 0xA8A9, pid: 0x2222, family: Family::NearLink, name: Some("AJAZZ wireless mouse"), cable: false },
    KnownRow { vid: 0x046A, pid: 0x01D3, family: Family::NearLink, name: Some("CHERRY M50 Wireless"), cable: false },
    KnownRow { vid: 0x3770, pid: 0x0300, family: Family::Compx, name: Some("Hitscan 8K mouse"), cable: false },
    KnownRow { vid: 0x373B, pid: 0x129E, family: Family::Bitmouse, name: Some("ATK ZERO+"), cable: false },
    KnownRow { vid: 0x046A, pid: 0x0133, family: Family::Holtek, name: Some("CHERRY MW 5500"), cable: false },
    KnownRow { vid: 0x0DB0, pid: 0xE52E, family: Family::Launcher, name: Some("MSI VERSA WIRELESS MLG"), cable: false },
    KnownRow { vid: 0x145F, pid: 0x0320, family: Family::Sinowealth, name: Some("Trust REDEX V2"), cable: false },
    KnownRow { vid: 0x12D1, pid: 0x10D1, family: Family::EvisionMouse, name: Some("HUAWEI Mouse CD26 SE"), cable: false },
    KnownRow { vid: 0x38EE, pid: 0x0028, family: Family::EvisionMouse, name: Some("Akko 8K wireless mouse"), cable: false },
    KnownRow { vid: 0x0DB0, pid: 0xCBE2, family: Family::SemicoMouse, name: Some("MSI VERSA 300 WIRELESS"), cable: false },
    KnownRow { vid: 0x17EF, pid: 0x61E7, family: Family::SemicoMouse, name: Some("Lenovo MK9 Pro"), cable: false },
    KnownRow { vid: 0x3662, pid: 0x2012, family: Family::Pwnage, name: Some("PUC Pro Symm 3 Wireless Mouse"), cable: false },
    // Thunderobot ML903 NearLink (ml903_nearlink.cpp)
    KnownRow { vid: 0x369B, pid: 0x0024, family: Family::NearLink, name: Some("Thunderobot ML903"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0114, family: Family::NearLink, name: Some("Thunderobot ML903"), cable: false },
    KnownRow { vid: 0x369B, pid: 0x0134, family: Family::NearLink, name: Some("Thunderobot ML903"), cable: false },
];

fn is_keyboard(family: Family) -> bool {
    matches!(family, Family::Evision | Family::Iqunix | Family::Semico)
}

fn kind_of(row: &KnownRow) -> Kind {
    if is_keyboard(row.family) {
        Kind::Keyboard
    } else if matches!(row.family, Family::Blk | Family::Xiberia | Family::Hecate) {
        Kind::Headset
    } else if row.family == Family::Raigor
        && row.name.is_some_and(|n| n.to_ascii_lowercase().contains("keyboard"))
    {
        Kind::Keyboard
    } else {
        Kind::Mouse
    }
}

/// True when this module owns the exact USB id (used by the Kysona driver to avoid sending its
/// 17-byte mouse frames to the BitMouse / HECATE / Hitscan receivers listed here).
pub fn covers(vid: u16, pid: u16) -> bool {
    KNOWN.iter().any(|r| r.vid == vid && r.pid == pid)
}

fn key(vid: u16, pid: u16) -> String {
    format!("known:{vid:04x}:{pid:04x}")
}

struct Pace {
    next_ask: Option<Instant>,
    misses: u32,
    answered: bool,
    last: Option<Observation>,
}

#[derive(Default)]
pub struct KnownReceivers {
    paces: HashMap<(u16, u16), Pace>,
    seq: u16,
}

impl KnownReceivers {
    pub fn scan(&mut self, api: &HidApi) -> Vec<Observation> {
        let mut out = Vec::new();
        let mut present: HashSet<(u16, u16)> = HashSet::new();
        for row in KNOWN {
            let id = (row.vid, row.pid);
            let colls: Vec<_> = api
                .device_list()
                .filter(|d| d.vendor_id() == row.vid && d.product_id() == row.pid)
                .collect();
            if colls.is_empty() {
                self.paces.remove(&id);
                continue;
            }
            present.insert(id);
            let now = Instant::now();
            let pace = self.paces.entry(id).or_insert(Pace {
                next_ask: None,
                misses: 0,
                answered: false,
                last: None,
            });
            if pace.next_ask.is_some_and(|at| now < at) {
                if let Some(last) = &pace.last {
                    let mut o = last.clone();
                    if !matches!(o.state, State::Battery { .. }) {
                        o.state = State::Unreachable;
                    }
                    out.push(o);
                }
                continue;
            }

            let mut result: Option<(String, Kind, QueryReply)> = None;
            for info in colls {
                let Ok(dev) = api.open_path(info.path()) else { continue };
                let Some(desc) = probe::descriptor(&dev) else { continue };
                if !matches(row.family, info, &desc) {
                    continue;
                }
                if let Some(reply) = read_family(row.family, &dev, row.vid, &mut self.seq) {
                    let product = info.product_string().unwrap_or("").trim().to_string();
                    let kind = kind_of(row);
                    let name = match row.name {
                        Some(name) => name.to_string(),
                        None if !product.is_empty() => product,
                        None => fallback_name(row.family, kind).to_string(),
                    };
                    result = Some((name, kind, reply));
                    break;
                }
            }

            match result {
                Some((name, kind, QueryReply::Battery { percent, charging })) => {
                    let o = Observation {
                        id: key(row.vid, row.pid),
                        name: Some(name),
                        kind: Some(kind),
                        state: State::Battery { percent, charging },
                    };
                    pace.misses = 0;
                    pace.answered = true;
                    pace.next_ask = is_keyboard(row.family).then(|| Instant::now() + SLOW_INTERVAL);
                    pace.last = Some(o.clone());
                    out.push(o);
                }
                Some((name, kind, QueryReply::Unreachable)) => {
                    pace.misses = pace.misses.saturating_add(1);
                    if is_keyboard(row.family)
                        && (pace.answered || pace.misses >= FIRST_TRIES)
                    {
                        pace.next_ask = Some(Instant::now() + SLOW_INTERVAL);
                    }
                    let o = Observation {
                        id: key(row.vid, row.pid),
                        name: Some(name),
                        kind: Some(kind),
                        state: State::Unreachable,
                    };
                    if pace.answered {
                        pace.last = Some(o.clone());
                    }
                    out.push(o);
                }
                None => {
                    pace.misses = pace.misses.saturating_add(1);
                    if is_keyboard(row.family) && (pace.answered || pace.misses >= FIRST_TRIES) {
                        pace.next_ask = Some(Instant::now() + SLOW_INTERVAL);
                    }
                    if pace.answered && let Some(last) = &pace.last {
                        let mut o = last.clone();
                        o.state = State::Unreachable;
                        out.push(o);
                    }
                }
            }
        }
        self.paces.retain(|id, _| present.contains(id));
        out
    }
}

enum QueryReply {
    Battery { percent: u8, charging: bool },
    Unreachable,
}

fn fallback_name(family: Family, kind: Kind) -> &'static str {
    if kind == Kind::Keyboard || is_keyboard(family) {
        "Wireless keyboard"
    } else {
        "Wireless mouse"
    }
}

/// Windows HIDP_CAPS report lengths include the report-id byte; probe::*_len returns the
/// descriptor payload length and includes the id only for numbered reports.
fn caps(len: Option<usize>, id: u8) -> usize {
    len.map_or(0, |n| n + usize::from(id == 0))
}

fn matches(family: Family, info: &hidapi::DeviceInfo, desc: &[u8]) -> bool {
    let page = info.usage_page();
    let usage = info.usage();
    match family {
        Family::Compx => {
            page == 0xFF02
                && usage == 0x0002
                && probe::output_len(desc, 0x08) == Some(17)
                && probe::input_len(desc, 0x08) == Some(17)
        }
        Family::Bitmouse => {
            page == 0xFF05
                && usage == 0x0001
                && probe::output_len(desc, 0x08) == Some(64)
                && probe::input_len(desc, 0x08) == Some(64)
        }
        Family::Holtek => {
            page == 0xFF10
                && usage == 0x0001
                && caps(probe::input_len(desc, 0), 0) == 65
                && caps(probe::output_len(desc, 0), 0) == 65
                && caps(probe::feature_len(desc, 0), 0) == 9
        }
        Family::DriverCore => {
            page == 0xFFFF
                && usage == 0
                && probe::feature_len(desc, 0).is_some_and(|n| n >= 64)
                && probe::input_len(desc, 0).is_none()
                && probe::output_len(desc, 0).is_none()
        }
        Family::Launcher => {
            page == 0xFF0A
                && usage == 0x0001
                && caps(probe::input_len(desc, 0), 0) == 65
                && caps(probe::output_len(desc, 0), 0) == 65
        }
        Family::Icarus => {
            page == 0xFFB2
                && usage == 0x0001
                && probe::input_len(desc, 0x06) == Some(64)
                && probe::output_len(desc, 0x06) == Some(64)
        }
        Family::Raigor => {
            page == 0xFFB5
                && usage == 0x0001
                && probe::input_len(desc, 0xB5) == Some(8)
                && probe::output_len(desc, 0xB5) == Some(8)
        }
        Family::Telink => {
            page == 0x008C
                && usage == 0x0001
                && caps(probe::input_len(desc, 0), 0) == 33
                && caps(probe::output_len(desc, 0), 0) == 33
                && probe::feature_len(desc, 0x51).is_some_and(|n| n >= 21)
        }
        Family::Sinowealth => {
            info.interface_number() == 1
                && page == 0xFF00
                && usage == 0x0001
                && probe::feature_len(desc, 0x05).is_some_and(|n| n >= 8)
                && probe::input_len(desc, 0).is_none()
                && probe::output_len(desc, 0).is_none()
        }
        Family::Feature09 => {
            info.interface_number() == 1
                && page == 0xFF02
                && usage == 0x0002
                && probe::feature_len(desc, 0x09).is_some_and(|n| n >= 512)
        }
        Family::Evision | Family::Iqunix | Family::EvisionMouse => {
            page == 0xFF1C
                && usage == 0x0092
                && probe::input_len(desc, 0x04) == Some(64)
                && probe::output_len(desc, 0x04) == Some(64)
        }
        Family::Semico | Family::SemicoMouse => {
            info.interface_number() == 0
                && page == 0xFF02
                && usage == 0x0002
                && caps(probe::input_len(desc, 0), 0) == 65
                && caps(probe::output_len(desc, 0), 0) == 65
        }
        Family::NearLink => {
            page == 0xFFA0
                && usage == 0x0002
                && probe::input_len(desc, 0xA1).is_some_and(|n| n == 64 || n == 256)
                && probe::output_len(desc, 0xA0).is_some_and(|n| n == 64 || n == 256)
        }
        Family::Xiberia => {
            matches!(page, 0xFF90 | 0xFF82 | 0xFF00)
                && usage == 0x0001
                && probe::input_len(desc, 0x55) == Some(64)
                && probe::output_len(desc, 0x55) == Some(64)
        }
        Family::Blk => {
            page == 0xFF90
                && usage == 0x0001
                && probe::input_len(desc, 0x55) == Some(64)
                && probe::output_len(desc, 0x55) == Some(64)
        }
        Family::Hecate => {
            page == 0xFF02
                && usage == 0x0002
                && probe::input_len(desc, 0xD0).is_some_and(|n| n >= 64)
                    || page == 0xFF02
                        && usage == 0x0002
                        && probe::input_len(desc, 0xE0).is_some_and(|n| n >= 64)
        }
        Family::Yjx => {
            page == 0xFF01
                && usage == 0x0010
                && caps(probe::input_len(desc, 0), 0) == 65
                && caps(probe::output_len(desc, 0), 0) == 65
        }
        Family::Pwnage => {
            info.interface_number() == 1
                && page == 0xFF02
                && usage == 0x0002
                && probe::input_len(desc, 0x08) == Some(17)
                && probe::output_len(desc, 0x08) == Some(17)
        }
    }
}

fn read_family(family: Family, dev: &HidDevice, vid: u16, seq: &mut u16) -> Option<QueryReply> {
    match family {
        Family::Compx => read_compx(dev),
        Family::Bitmouse => read_bitmouse(dev),
        Family::Holtek => read_holtek(dev),
        Family::DriverCore => read_driver_core(dev),
        Family::Launcher => read_launcher(dev),
        Family::Icarus => read_icarus(dev),
        Family::Raigor => read_raigor(dev),
        Family::Telink => read_telink(dev, vid),
        Family::Sinowealth => read_sinowealth(dev),
        Family::Feature09 => read_feature09(dev),
        Family::Evision => read_evision(dev, seq),
        Family::Iqunix => read_iqunix(dev),
        Family::EvisionMouse => read_evision_mouse(dev, seq),
        Family::Semico | Family::SemicoMouse => read_semico(dev),
        Family::NearLink => read_nearlink(dev),
        Family::Xiberia => read_xiberia(dev),
        Family::Blk => read_blk(dev),
        Family::Hecate => read_hecate(dev),
        Family::Yjx => read_yjx(dev),
        Family::Pwnage => read_pwnage(dev),
    }
}

// ---------------------------------------------------------------- Compx 17-byte protocol

fn compx_query(dev: &HidDevice, out_len: usize, cmd: u8) -> HidResult<Option<[u8; 17]>> {
    let mut req = vec![0u8; out_len.max(17)];
    req[0] = 0x08;
    req[1] = cmd;
    req[16] = sum55(&req[..16]);
    let mut buf = [0u8; 64];
    hidutil::drain(dev);
    dev.write(&req)?;
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => break,
            Ok(n) if n >= 17 && buf[0] == 0x08 && buf[1] == cmd && sum55(&buf[..16]) == buf[16] => {
                let mut r = [0u8; 17];
                r.copy_from_slice(&buf[..17]);
                return Ok(Some(r));
            }
            Ok(_) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn read_compx(dev: &HidDevice) -> Option<QueryReply> {
    let out_len = probe::output_len(&probe::descriptor(dev)?, 0x08).unwrap_or(17);
    let link = compx_query(dev, out_len, 0x03).ok().flatten();
    let mut connected = link.map(|r| r[6] != 0);
    let battery = compx_query(dev, out_len, 0x04).ok().flatten();
    if let Some(r) = battery {
        connected = Some(true);
        let percent = r[6].min(100);
        let charging = r[7] != 0;
        if connected == Some(true) {
            return Some(QueryReply::Battery { percent, charging });
        }
    }
    match connected {
        Some(false) | Some(true) => Some(QueryReply::Unreachable),
        None => None,
    }
}

// ---------------------------------------------------------------- ATK BitMouse / Holtek

fn bitmouse_query(dev: &HidDevice, cmd: u8) -> Option<u8> {
    let mut req = [0u8; 64];
    req[0] = 0x08;
    req[2] = 0x72;
    req[3] = 0x02;
    req[5] = 0x01;
    req[6] = cmd;
    req[7] = 0x01;
    let sum: u32 = req[2..].iter().map(|b| u32::from(*b)).sum();
    req[1] = sum as u8;
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(700);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => return None,
            Ok(n) if n >= 8 && buf[0] == 0x08 && buf[1] == 0x72 => {
                if buf[5] != cmd {
                    continue;
                }
                if buf[2] == 0xFF {
                    return None;
                }
                return Some(buf[7]);
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn read_bitmouse(dev: &HidDevice) -> Option<QueryReply> {
    let level = bitmouse_query(dev, 0x07)?;
    if !(1..=100).contains(&level) {
        return Some(QueryReply::Unreachable);
    }
    let charging = bitmouse_query(dev, 0x0F) == Some(1);
    Some(QueryReply::Battery { percent: level, charging })
}

fn read_holtek(dev: &HidDevice) -> Option<QueryReply> {
    hidutil::drain(dev);
    dev.send_feature_report(&[0x00, 0x82]).ok()?;
    let deadline = Instant::now() + Duration::from_millis(700);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => return None,
            Ok(n) if n >= 10 && buf[0] == 0x82 => {
                let link = buf[9];
                if link == 0 {
                    return Some(QueryReply::Unreachable);
                }
                let level = buf[8] & 0x7F;
                if !(1..=100).contains(&level) {
                    return Some(QueryReply::Unreachable);
                }
                return Some(QueryReply::Battery { percent: level, charging: buf[8] & 0x80 != 0 });
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

// ---------------------------------------------------------------- EVision / IQUNIX keyboards and mice

fn evision_query(dev: &HidDevice, seq: u16, mode: u8, out_len: usize, timeout_ms: u64) -> HidResult<Option<(u8, bool)>> {
    let mut req = vec![0u8; out_len.max(32)];
    req[0] = 0x04;
    req[1] = seq as u8;
    req[2] = (seq >> 8) as u8;
    req[3] = 0x1A;
    req[4] = mode;
    hidutil::drain(dev);
    dev.write(&req)?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => {}
            Ok(n) if n >= 10
                && buf[0] == 0x04
                && buf[1] == seq as u8
                && buf[2] == (seq >> 8) as u8
                && buf[3] == 0x1A
                && buf[5] == 0
                && buf[6] == 0
                && buf[8] <= 100
                && buf[9] <= 2 =>
            {
                return Ok(Some((buf[8], buf[9] != 0)));
            }
            Ok(_) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn read_evision(dev: &HidDevice, seq: &mut u16) -> Option<QueryReply> {
    *seq = seq.wrapping_add(1).max(1);
    let out_len = probe::output_len(&probe::descriptor(dev)?, 0x04).unwrap_or(64);
    match evision_query(dev, *seq, 0x00, out_len, 1000) {
        Ok(Some((percent, charging))) => Some(QueryReply::Battery { percent, charging }),
        Ok(None) => Some(QueryReply::Unreachable),
        Err(_) => None,
    }
}

fn read_iqunix(dev: &HidDevice) -> Option<QueryReply> {
    let mut req = [0u8; 64];
    req[0] = 0x04;
    req[3] = 0x1A;
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(1000);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => {}
            Ok(n)
                if n >= 10
                    && buf[0] == 0x04
                    && buf[3] == 0x1A
                    && buf[5] == 0
                    && buf[6] == 0
                    && buf[8] <= 100 =>
            {
                return Some(QueryReply::Battery { percent: buf[8], charging: false });
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    Some(QueryReply::Unreachable)
}

fn read_evision_mouse(dev: &HidDevice, seq: &mut u16) -> Option<QueryReply> {
    *seq = seq.wrapping_add(1).max(1);
    let id = *seq;
    let mut req = [0u8; 64];
    req[0] = 0x04;
    req[1] = id as u8;
    req[2] = (id >> 8) as u8;
    req[3] = 0x1A;
    req[4] = 0x02;
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(1000);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => {}
            Ok(n)
                if n >= 10
                    && buf[0] == 0x04
                    && buf[1] == id as u8
                    && buf[2] == (id >> 8) as u8
                    && buf[3] == 0x1A
                    && buf[5] == 0
                    && buf[6] == 0
                    && (1..=100).contains(&buf[8])
                    && buf[9] <= 2 =>
            {
                return Some(QueryReply::Battery { percent: buf[8], charging: buf[9] != 0 });
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- Semico keyboards / mice

fn read_semico(dev: &HidDevice) -> Option<QueryReply> {
    let mut req = [0u8; 65];
    req[1..6].copy_from_slice(&[0xAA, 0x55, 0xCC, 0x33, 0x0E]);
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(600);
    let mut buf = [0u8; 65];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => {}
            Ok(n) if n >= 7 => {
                let start = if buf[0] == 0 { 1 } else { 0 };
                let r = &buf[start..n];
                if r.len() >= 7 && r.starts_with(&[0xAA, 0x55, 0xCC, 0x33, 0x0E]) {
                    let (percent, state) = (r[5], r[6]);
                    if state == 0 {
                        return Some(QueryReply::Unreachable);
                    }
                    if state <= 3 && percent <= 100 {
                        return Some(QueryReply::Battery { percent, charging: false });
                    }
                }
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- DriverCore feature 0x83

fn read_driver_core(dev: &HidDevice) -> Option<QueryReply> {
    let mut req = [0u8; 65];
    req[3] = 0x02;
    req[4] = 0x02;
    req[6] = 0x83;
    dev.send_feature_report(&req).ok()?;
    std::thread::sleep(Duration::from_millis(100));
    let mut buf = [0u8; 65];
    buf[0] = 0x00;
    let n = dev.get_feature_report(&mut buf).ok()?;
    let r = &buf[..n];
    let (charging, percent) = if r.len() >= 10 && r[1] == 0xA1 && r[4] == 0x02 && r[6] == 0x83 {
        (r[7], r[8])
    } else if r.len() >= 9 && r[0] == 0xA1 && r[3] == 0x02 && r[5] == 0x83 {
        (r[6], r[7])
    } else {
        return Some(QueryReply::Unreachable);
    };
    if percent > 100 {
        return None;
    }
    if percent == 0 {
        return Some(QueryReply::Unreachable);
    }
    Some(QueryReply::Battery { percent, charging: charging == 1 })
}

// ---------------------------------------------------------------- Nordic Launcher (Darmoshark / WAIZOWL)

fn read_launcher(dev: &HidDevice) -> Option<QueryReply> {
    let mut req = [0u8; 65];
    req[1] = 0x41;
    req[3] = 0x81;
    req[4] = 0x01;
    req[64] = 0xA1u8.wrapping_sub(byte_sum(&req[1..64]));
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(600);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => {}
            Ok(n) if n == 64 && buf[0] == 0x41 && (buf[2] == 0x8C || buf[2] == 0x8E) && buf[3] == 0x01 => {
                if buf[63] == 0xA1u8.wrapping_sub(byte_sum(&buf[..63])) && buf[6] <= 100 {
                    return Some(QueryReply::Battery { percent: buf[6], charging: buf[5] != 0 });
                }
            }
            Ok(_) => {}
            Err(_) => return Some(QueryReply::Unreachable),
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- Icarus / NearLink

fn read_icarus(dev: &HidDevice) -> Option<QueryReply> {
    let mut req = [0u8; 64];
    req[0] = 0x06;
    req[1] = 0x05;
    hidutil::drain(dev);
    if dev.send_output_report(&req).is_err() && dev.write(&req).is_err() {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut buf = [0u8; 128];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => break,
            Ok(n) if n >= 14 && buf[0] == 0x06 && buf[1] == 0x05 && buf[2] == 0x26 && buf[13] <= 100 => {
                return Some(QueryReply::Battery { percent: buf[13], charging: false });
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    Some(QueryReply::Unreachable)
}

fn read_nearlink(dev: &HidDevice) -> Option<QueryReply> {
    // Out length from the descriptor of the open handle is not available here; the collection is
    // either 64 or 256 bytes. Try 64 first; a 256-byte receiver accepts the 64-byte request too.
    for out_len in [64usize, 256] {
        let mut req = vec![0u8; out_len];
        req[0] = 0xA0;
        req[1] = 0x02;
        hidutil::drain(dev);
        if dev.write(&req).is_err() {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(1000);
        let mut buf = [0u8; 256];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                Ok(0) => break,
                Ok(n) if n >= 23 && buf[0] == 0xA1 && buf[1] == 0x02 && buf[20] == 0x02 && buf[21] == 0x25 => {
                    if (1..=100).contains(&buf[22]) {
                        return Some(QueryReply::Battery { percent: buf[22], charging: false });
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- Raigor FFB5 status page

fn read_raigor(dev: &HidDevice) -> Option<QueryReply> {
    let req = [0xB5, 0x05, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(1200);
    let mut buf = [0u8; 8];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 200) as i32) {
            Ok(8) if buf[0] == 0xB5 => {
                if buf[1] == 0x05 && buf[2] == 0x94 && buf[3] == 0x04 && (1..=100).contains(&buf[6]) {
                    return Some(QueryReply::Battery { percent: buf[6], charging: false });
                }
                if buf[1] == 0x67 && (1..=100).contains(&buf[7]) {
                    return Some(QueryReply::Battery { percent: buf[7], charging: false });
                }
            }
            Ok(_) => {}
            Err(_) => return Some(QueryReply::Unreachable),
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- Telink feature 51 command 06

fn read_telink(dev: &HidDevice, vid: u16) -> Option<QueryReply> {
    let mut req = [0u8; 21];
    req[0] = 0x51;
    req[1] = 0x06;
    dev.send_feature_report(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        let mut buf = [0u8; 64];
        buf[0] = 0x51;
        let Ok(n) = dev.get_feature_report(&mut buf) else { continue };
        let r = &buf[..n];
        if n < 13 || r[0] != 0x51 || r[1] != 0x06 || r[2] != 0x01 {
            continue;
        }
        if u16::from_le_bytes([r[4], r[5]]) != vid {
            continue;
        }
        let mode = r[10] & 7;
        if mode > 1 {
            continue;
        }
        let connected = mode == 0 || r[10] & 8 != 0;
        if !connected {
            return Some(QueryReply::Unreachable);
        }
        if r[11] > 100 || r[12] > 1 {
            continue;
        }
        return Some(QueryReply::Battery { percent: r[11], charging: r[12] == 1 });
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- Sinowealth feature 05

fn sinowealth_req(dev: &HidDevice, command: u8) -> Option<[u8; 8]> {
    let mut req = [0u8; 8];
    req[0] = 0x05;
    req[1] = command;
    dev.send_feature_report(&req).ok()?;
    std::thread::sleep(Duration::from_millis(100));
    let mut reply = [0u8; 8];
    reply[0] = 0x05;
    let n = dev.get_feature_report(&mut reply).ok()?;
    (n == 8 && reply[0] == 0x05 && reply[1] == command).then_some(reply)
}

fn read_sinowealth(dev: &HidDevice) -> Option<QueryReply> {
    let link = sinowealth_req(dev, 0x80)?;
    if link[2] != 1 {
        return Some(QueryReply::Unreachable);
    }
    let battery = sinowealth_req(dev, 0x90)?;
    if battery[2] == 0x11 && battery[3] <= 100 {
        return Some(QueryReply::Battery { percent: battery[3], charging: false });
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- EWEADN 258A:0138 feature 09

fn read_feature09(dev: &HidDevice) -> Option<QueryReply> {
    let request = [0x09u8, 0x0C, 0x09, 0x01, 0x01, 0x00, 0x01, 0x00];
    let mut send = [0u8; 520];
    send[..8].copy_from_slice(&request);
    dev.send_feature_report(&send).ok()?;
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(60));
        let mut buf = vec![0u8; 520];
        buf[0] = 0x09;
        let Ok(n) = dev.get_feature_report(&mut buf) else { continue };
        if n < 9 || buf[..8] != request {
            continue;
        }
        if (1..=100).contains(&buf[8]) {
            return Some(QueryReply::Battery { percent: buf[8], charging: false });
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- XIBERIA / BLK / HECATE

fn read_xiberia(dev: &HidDevice) -> Option<QueryReply> {
    // Shape A: ActHID battery query 55 65 00 00.
    let mut req = [0u8; 64];
    req[0] = 0x55;
    req[1] = 0x65;
    hidutil::drain(dev);
    if dev.write(&req).is_ok() {
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut buf = [0u8; 64];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                Ok(0) => break,
                Ok(64) if buf[0] == 0x55 && buf[1] == 0x65 && buf[2] == 0x00 => {
                    if (1..=100).contains(&buf[3]) {
                        return Some(QueryReply::Battery { percent: buf[3], charging: false });
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    // Shape B: status handshake 55 10 01.
    let mut req = [0u8; 64];
    req[0] = 0x55;
    req[1] = 0x10;
    req[2] = 0x01;
    hidutil::drain(dev);
    if dev.write(&req).is_ok() {
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut buf = [0u8; 64];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                Ok(0) => break,
                Ok(64) if buf[0] == 0x55 && buf[1] == 0x10 && buf[2] == 0x01 => {
                    if buf[4] == 0x01 {
                        let level = buf[7] & 0x7F;
                        if level <= 100 {
                            return Some(QueryReply::Battery { percent: level, charging: false });
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    Some(QueryReply::Unreachable)
}

enum BlkReply {
    Off,
    Level { percent: u8, charging: bool },
    None,
}

fn blk_parse(r: &[u8]) -> BlkReply {
    if r.len() >= 2 && r[0] == 0x55 && r[1] == 0x0A {
        return BlkReply::Off;
    }
    if r.len() < 4 || r[0] != 0x55 || r[1] != 0x65 {
        return BlkReply::None;
    }
    let state = r[3];
    if state == 26 {
        return BlkReply::Off;
    }
    if !matches!(state, 2 | 3 | 4) || r[2] > 100 {
        return BlkReply::None;
    }
    BlkReply::Level { percent: r[2], charging: state == 3 }
}

fn read_blk(dev: &HidDevice) -> Option<QueryReply> {
    for _ in 0..2 {
        hidutil::drain(dev);
        let mut req = [0u8; 64];
        req[0] = 0x55;
        req[1] = 0x65;
        req[2] = 0x01;
        if dev.write(&req).is_err() {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(1000);
        let mut buf = [0u8; 64];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
                Ok(0) => break,
                Ok(n) => match blk_parse(&buf[..n]) {
                    BlkReply::Level { percent, charging } => return Some(QueryReply::Battery { percent, charging }),
                    BlkReply::Off => return Some(QueryReply::Unreachable),
                    BlkReply::None => {}
                },
                Err(_) => break,
            }
        }
    }
    Some(QueryReply::Unreachable)
}

fn read_hecate(dev: &HidDevice) -> Option<QueryReply> {
    let desc = probe::descriptor(dev)?;
    for (report, kind) in [(0xD0u8, 0x0Au8), (0xE0, 0x07)] {
        if probe::input_len(&desc, report).is_none() || probe::output_len(&desc, report).is_none() {
            continue;
        }
        let out_len = probe::output_len(&desc, report).unwrap_or(64).max(8);
        let mut req = vec![0u8; out_len];
        req[..4].copy_from_slice(&[report, 0x35, 0xBB, 0x01]);
        hidutil::drain(dev);
        if dev.write(&req).is_err() {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(600);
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
                        && buf[4] == 0x00
                        && buf[5] == 0x01
                        && (1..=100).contains(&buf[6]) =>
                {
                    return Some(QueryReply::Battery { percent: buf[6], charging: buf[7] != 0 });
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    Some(QueryReply::Unreachable)
}

// ---------------------------------------------------------------- MCHOSE G3 / YJX 65-byte feature

fn read_pwnage(dev: &HidDevice) -> Option<QueryReply> {
    fn checksum(p: &[u8]) -> u8 {
        let sum: u32 = p.iter().map(|b| u32::from(*b)).sum();
        (85u32.wrapping_sub(sum & 0xFF).wrapping_sub(8) & 0xFF) as u8
    }
    let mut req = [0u8; 17];
    req[0] = 0x08;
    req[1] = 0x04;
    req[16] = checksum(&req[1..16]);
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(1000);
    let mut buf = [0u8; 64];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => break,
            Ok(n) if n >= 17 && buf[0] == 0x08 && buf[1] == 0x04 && buf[2] == 0 && buf[3] == 0 && buf[4] == 0 && buf[5] == 2 => {
                if buf[16] == checksum(&buf[1..16]) && buf[6] <= 100 && buf[7] <= 1 {
                    return Some(QueryReply::Battery { percent: buf[6], charging: buf[7] != 0 });
                }
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    Some(QueryReply::Unreachable)
}

fn read_yjx(dev: &HidDevice) -> Option<QueryReply> {
    let mut req = [0u8; 65];
    req[..11].copy_from_slice(&[0x00, 0x55, 0x30, 0xA5, 0x0B, 0x2E, 0x01, 0x01, 0x01, 0x00, 0x00]);
    hidutil::drain(dev);
    dev.write(&req).ok()?;
    let deadline = Instant::now() + Duration::from_millis(1000);
    let mut buf = [0u8; 65];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match dev.read_timeout(&mut buf, left.as_millis().clamp(1, 100) as i32) {
            Ok(0) => break,
            Ok(n) if n >= 10 => {
                let r = if buf[0] == 0 { &buf[1..n] } else { &buf[..n] };
                if r.len() >= 10 && r[0] == 0xAA && r[1] == 0x30 {
                    if r[8] == 0 || r[8] > 100 {
                        return None;
                    }
                    return Some(QueryReply::Battery { percent: r[8], charging: r[9] == 1 });
                }
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    Some(QueryReply::Unreachable)
}
