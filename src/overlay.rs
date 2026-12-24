//! Game overlay: small battery lines over full-screen games (or always on top), drawn in a
//! layered, click-through, never-activated popup window of our own process. It never reads or
//! injects into the game: only window rectangles and class names are looked at to find a
//! full-screen window, and Windows' compositor draws the overlay above it.
//!
//! Settings live under HKCU\Software\SETTMetter (OverlayOn, OverlayCorner, OverlayWhen,
//! OverlaySize, OverlayOpacity, OverlayHideCapture, OverlayNames, OverlayLowOnly,
//! OverlayStats, OverlayPosition). Ported from Wireless-Device-Battery-Monitor (src/game_overlay.cpp).

use crate::device::Kind;
use crate::wide;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: &str = "SETTMetterOverlay";
const SETTINGS_KEY: &str = r"Software\SETTMetter";
const PREVIEW_MS: u64 = 4000;
const MOVE_MS: u64 = 20000;
const PLACE_SCALE: i32 = 10000;
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;

pub const STAT_CPU: u32 = 1 << 0;
pub const STAT_CPU_TEMP: u32 = 1 << 1;
pub const STAT_GPU: u32 = 1 << 2;
pub const STAT_GPU_TEMP: u32 = 1 << 3;
pub const STAT_VRAM: u32 = 1 << 4;
pub const STAT_RAM: u32 = 1 << 5;
pub const STAT_SSD_TEMP: u32 = 1 << 6;
pub const ALL_STATS: u32 = (1 << 7) - 1;
/// (label, bit) in overlay settings order.
pub const STAT_NAMES: [(&str, u32); 7] = [
    ("CPU usage", STAT_CPU),
    ("CPU temperature", STAT_CPU_TEMP),
    ("GPU usage", STAT_GPU),
    ("GPU temperature", STAT_GPU_TEMP),
    ("VRAM", STAT_VRAM),
    ("RAM usage", STAT_RAM),
    ("SSD temperature", STAT_SSD_TEMP),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub on: bool,
    /// 0 = top left, 1 = top right.
    pub corner: u8,
    /// 0 = only over full-screen windows, 1 = always on top.
    pub when: u8,
    /// 0 small, 1 normal, 2 large.
    pub size: u8,
    /// Plate opacity in percent, 10..=100, or 0 for no background (outline only).
    pub opacity: u8,
    pub hide_capture: bool,
    pub names: bool,
    pub low_only: bool,
    /// System-monitor readings to draw under the devices; bits from `STAT_*`.
    pub stats: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: false,
            corner: 1,
            when: 0,
            size: 1,
            opacity: 80,
            hide_capture: false,
            names: false,
            low_only: false,
            stats: 0,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    pub percent: u8,
    pub charging: bool,
    pub low: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Stat {
    glyph: u16,
    name: String,
    value: String,
    hot: bool,
}

#[derive(Clone)]
struct Line {
    glyph: u16,
    text: String,
    level: String,
    glyph_color: u32,
    text_color: u32,
}

struct Overlay {
    hwnd: HWND,
    settings: Settings,
    place: Option<(i32, i32)>,
    items: Vec<Item>,
    stats: Vec<Stat>,
    shown: bool,
    moving: bool,
    dragging: bool,
    move_until: Option<Instant>,
    preview_until: Option<Instant>,
    dirty: bool,
    dpi: u32,
    w: i32,
    h: i32,
    pos: (i32, i32),
    mem_dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
}

impl Overlay {
    fn empty() -> Self {
        Self {
            hwnd: null_mut(),
            settings: Settings::default(),
            place: None,
            items: Vec::new(),
            stats: Vec::new(),
            shown: false,
            moving: false,
            dragging: false,
            move_until: None,
            preview_until: None,
            dirty: true,
            dpi: 0,
            w: 0,
            h: 0,
            pos: (0, 0),
            mem_dc: null_mut(),
            bmp: null_mut(),
            old_bmp: null_mut(),
        }
    }

    fn free_bitmap(&mut self) {
        unsafe {
            if !self.mem_dc.is_null() {
                if !self.old_bmp.is_null() {
                    SelectObject(self.mem_dc, self.old_bmp);
                }
                DeleteDC(self.mem_dc);
                self.mem_dc = null_mut();
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
                self.bmp = null_mut();
            }
            self.old_bmp = null_mut();
        }
        self.w = 0;
        self.h = 0;
    }
}

thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

fn with_overlay<R>(f: impl FnOnce(&mut Option<Overlay>) -> R) -> R {
    OVERLAY.with(|cell| f(&mut cell.borrow_mut()))
}

// ---------------------------------------------------------------- registry

fn read_dword(name: &str) -> Option<u32> {
    let (k, n) = (wide(SETTINGS_KEY), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            n.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut value as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    (r == ERROR_SUCCESS).then_some(value)
}

fn write_dword(name: &str, value: u32) {
    let (k, n) = (wide(SETTINGS_KEY), wide(name));
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_DWORD, &value as *const u32 as *const c_void, 4);
    }
}

fn delete_value(name: &str) {
    let (k, n) = (wide(SETTINGS_KEY), wide(name));
    unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr());
    }
}

fn load_settings() -> Settings {
    Settings {
        on: read_dword("OverlayOn") == Some(1),
        corner: read_dword("OverlayCorner").filter(|v| *v <= 1).unwrap_or(1) as u8,
        when: read_dword("OverlayWhen").filter(|v| *v <= 1).unwrap_or(0) as u8,
        size: read_dword("OverlaySize").filter(|v| *v <= 2).unwrap_or(1) as u8,
        opacity: read_dword("OverlayOpacity")
            .map(|v| v.min(100) as u8)
            .filter(|v| *v == 0 || *v >= 10)
            .unwrap_or(80),
        hide_capture: read_dword("OverlayHideCapture") == Some(1),
        names: read_dword("OverlayNames") == Some(1),
        low_only: read_dword("OverlayLowOnly") == Some(1),
        stats: read_dword("OverlayStats").unwrap_or(0) & ALL_STATS,
    }
}

fn save_settings(s: &Settings) {
    write_dword("OverlayOn", u32::from(s.on));
    write_dword("OverlayCorner", u32::from(s.corner));
    write_dword("OverlayWhen", u32::from(s.when));
    write_dword("OverlaySize", u32::from(s.size));
    write_dword("OverlayOpacity", u32::from(s.opacity));
    write_dword("OverlayHideCapture", u32::from(s.hide_capture));
    write_dword("OverlayNames", u32::from(s.names));
    write_dword("OverlayLowOnly", u32::from(s.low_only));
    write_dword("OverlayStats", s.stats & ALL_STATS);
}

fn load_place() -> Option<(i32, i32)> {
    let v = read_dword("OverlayPosition")?;
    let (x, y) = (((v >> 16) & 0xFFFF) as i32, (v & 0xFFFF) as i32);
    (x <= PLACE_SCALE && y <= PLACE_SCALE).then_some((x, y))
}

fn save_place(place: Option<(i32, i32)>) {
    match place {
        Some((x, y)) => write_dword("OverlayPosition", ((x as u32) << 16) | (y as u32 & 0xFFFF)),
        None => delete_value("OverlayPosition"),
    }
}

pub fn settings() -> Settings {
    with_overlay(|o| o.as_ref().map(|o| o.settings).unwrap_or_else(load_settings))
}

fn update_settings(change: impl FnOnce(&mut Settings)) {
    with_overlay(|slot| {
        let Some(o) = slot.as_mut() else { return };
        let mut s = o.settings;
        change(&mut s);
        if s == o.settings {
            return;
        }
        o.settings = s;
        save_settings(&s);
        apply_affinity(o);
        o.dirty = true;
        if s.on {
            o.preview_until = Some(Instant::now() + Duration::from_millis(PREVIEW_MS));
        }
    });
    tick();
}

pub fn set_on(on: bool) {
    update_settings(|s| s.on = on);
}
pub fn set_corner(corner: u8) {
    set_place(None);
    update_settings(|s| s.corner = corner.min(1));
}
pub fn set_when(when: u8) {
    update_settings(|s| s.when = when.min(1));
}
pub fn set_size(size: u8) {
    update_settings(|s| s.size = size.min(2));
}
pub fn set_opacity(opacity: u8) {
    let opacity = if opacity < 10 { 0 } else { opacity.min(100) };
    update_settings(|s| s.opacity = opacity);
}
pub fn set_hide_capture(on: bool) {
    update_settings(|s| s.hide_capture = on);
}
pub fn set_names(on: bool) {
    update_settings(|s| s.names = on);
}
pub fn set_low_only(on: bool) {
    update_settings(|s| s.low_only = on);
}
pub fn stats() -> u32 {
    settings().stats
}
pub fn toggle_stat(bit: u32) {
    update_settings(|s| s.stats = (s.stats ^ bit) & ALL_STATS);
}

pub fn place() -> Option<(i32, i32)> {
    with_overlay(|o| o.as_ref().and_then(|o| o.place))
}

pub fn set_place(place: Option<(i32, i32)>) {
    with_overlay(|slot| {
        if let Some(o) = slot.as_mut() {
            o.place = place;
            save_place(place);
            o.dirty = true;
        }
    });
    tick();
}

pub fn preview() {
    with_overlay(|slot| {
        if let Some(o) = slot.as_mut() {
            o.preview_until = Some(Instant::now() + Duration::from_millis(PREVIEW_MS));
            o.dirty = true;
        }
    });
    tick();
}

pub fn is_moving() -> bool {
    with_overlay(|o| o.as_ref().is_some_and(|o| o.moving))
}

pub fn start_move() {
    with_overlay(|slot| {
        if let Some(o) = slot.as_mut() {
            if o.hwnd.is_null() {
                return;
            }
            o.moving = true;
            o.move_until = Some(Instant::now() + Duration::from_millis(MOVE_MS));
            set_click_through(o.hwnd, false);
            o.dirty = true;
        }
    });
    tick();
}

fn end_move() {
    with_overlay(|slot| {
        if let Some(o) = slot.as_mut() {
            if !o.moving {
                return;
            }
            o.moving = false;
            o.dragging = false;
            if !o.hwnd.is_null() {
                set_click_through(o.hwnd, true);
            }
            o.dirty = true;
        }
    });
    tick();
}

fn set_click_through(hwnd: HWND, through: bool) {
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let new = if through { ex | WS_EX_TRANSPARENT } else { ex & !WS_EX_TRANSPARENT };
        SetWindowLongW(hwnd, GWL_EXSTYLE, new as i32);
    }
}

fn apply_affinity(o: &Overlay) {
    if o.hwnd.is_null() {
        return;
    }
    unsafe {
        SetWindowDisplayAffinity(o.hwnd, if o.settings.hide_capture { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
    }
}

// ---------------------------------------------------------------- window

pub fn init(hinst: HINSTANCE) {
    with_overlay(|slot| {
        if slot.is_some() {
            return;
        }
        let mut o = Overlay::empty();
        o.settings = load_settings();
        o.place = load_place();
        unsafe {
            let class = wide(CLASS_NAME);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(proc_),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                hinst,
                null_mut(),
            );
            if hwnd.is_null() {
                return;
            }
            o.hwnd = hwnd;
            apply_affinity(&o);
        }
        *slot = Some(o);
    });
}

pub fn shutdown() {
    with_overlay(|slot| {
        if let Some(mut o) = slot.take() {
            o.free_bitmap();
            if !o.hwnd.is_null() {
                unsafe {
                    DestroyWindow(o.hwnd);
                }
            }
        }
    });
}

pub fn set_items(items: Vec<Item>, stats: Vec<Stat>) {
    with_overlay(|slot| {
        if let Some(o) = slot.as_mut() {
            if o.items == items && o.stats == stats {
                return;
            }
            o.items = items;
            o.stats = stats;
            o.dirty = true;
        }
    });
    tick();
}

fn glyph_for(kind: Kind) -> u16 {
    match kind {
        Kind::Headset => 0xE7F6,
        Kind::Earbuds => 0xE7F6,
        Kind::Mouse => 0xE962,
        Kind::Keyboard => 0xE765,
        Kind::Gamepad => 0xE7FC,
        Kind::Other => 0xE83F,
    }
}

/// Formats the enabled system-monitor readings into overlay lines (same glyphs the taskbar uses).
pub fn stats_from(snap: &crate::sysmonitor::Snapshot, mask: u32) -> Vec<Stat> {
    const CPU: u16 = 0xE9D9;
    const GPU: u16 = 0xE950;
    const RAM: u16 = 0xEEA0;
    const VRAM: u16 = 0xE964;
    const SSD: u16 = 0xEDA2;
    const HOT: f64 = 85.0;
    let mut out = Vec::new();
    let mut push = |glyph: u16, name: String, value: String, hot: bool| {
        out.push(Stat { glyph, name, value, hot });
    };
    if mask & STAT_CPU != 0
        && let Some(p) = snap.cpu_pct
    {
        push(CPU, "CPU".into(), format!("{p:.0}%"), false);
    }
    if mask & STAT_CPU_TEMP != 0
        && let Some(t) = snap.cpu_temp
    {
        push(CPU, "CPU temp".into(), format!("{t:.0} \u{b0}C"), t >= HOT);
    }
    if mask & STAT_RAM != 0
        && let Some(p) = snap.ram_pct
    {
        push(RAM, "RAM".into(), format!("{p:.0}%"), false);
    }
    let multi = snap.gpus.len() > 1;
    for (i, g) in snap.gpus.iter().enumerate() {
        let gpu = if multi { format!("GPU {}", i + 1) } else { "GPU".to_string() };
        if mask & STAT_GPU != 0
            && let Some(p) = g.pct
        {
            push(GPU, gpu.clone(), format!("{p:.0}%"), false);
        }
        if mask & STAT_GPU_TEMP != 0
            && let Some(t) = g.temp
        {
            push(GPU, format!("{gpu} temp"), format!("{t:.0} \u{b0}C"), t >= HOT);
        }
        if mask & STAT_VRAM != 0
            && let Some(p) = g.vram_pct
        {
            let name = if multi { format!("VRAM {}", i + 1) } else { "VRAM".to_string() };
            push(VRAM, name, format!("{p:.0}%"), false);
        }
    }
    if mask & STAT_SSD_TEMP != 0
        && let Some(t) = snap.disk_temp
    {
        push(SSD, "SSD".into(), format!("{t:.0} \u{b0}C"), t >= HOT);
    }
    out
}

fn build_lines(o: &Overlay, moving: bool) -> Vec<Line> {
    let s = o.settings;
    // A preview ignores the low-battery filter so it is visible with any settings.
    let previewing = !moving && o.preview_until.is_some_and(|t| Instant::now() < t);
    let mut lines = Vec::new();
    for item in &o.items {
        if s.low_only && !item.low && !previewing {
            continue;
        }
        let low_color = 0xFF8A80u32;
        let dim_color = 0xB4B4BDu32;
        let mut text_color = if item.low { low_color } else { 0xFFFFFFu32 };
        let mut glyph_color = if item.low { low_color } else { 0xFFFFFFu32 };
        if item.charging && !item.low {
            glyph_color = 0x4ADE80;
        }
        if item.percent == 0 && !item.charging {
            text_color = dim_color;
            glyph_color = dim_color;
        }
        lines.push(Line {
            glyph: glyph_for(item.kind),
            text: if s.names { item.name.clone() } else { String::new() },
            level: format!("{}%", item.percent),
            glyph_color,
            text_color,
        });
    }
    for stat in &o.stats {
        let color = if stat.hot { 0xFF8A80 } else { 0xFFFFFF };
        lines.push(Line {
            glyph: stat.glyph,
            text: stat.name.clone(),
            level: stat.value.clone(),
            glyph_color: color,
            text_color: color,
        });
    }
    if moving {
        lines.push(Line {
            glyph: 0,
            text: "Drag to move, right-click when done".into(),
            level: String::new(),
            glyph_color: 235 | 0xEB_0000,
            text_color: 0xEBEBEB,
        });
    } else if previewing && lines.is_empty() {
        lines.push(Line {
            glyph: 0,
            text: "No battery devices to preview".into(),
            level: String::new(),
            glyph_color: 0xEBEBEB,
            text_color: 0xEBEBEB,
        });
    }
    lines
}

fn make_dib(dc: HDC, w: i32, h: i32) -> Option<(HBITMAP, *mut u32)> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { zeroed() }
        },
        ..unsafe { zeroed() }
    };
    let mut bits: *mut c_void = null_mut();
    let bmp = unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    if bmp.is_null() || bits.is_null() {
        return None;
    }
    Some((bmp, bits.cast::<u32>()))
}

fn create_font(px: i32, face: &str) -> HFONT {
    let face = wide(face);
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            DEFAULT_PITCH as u32,
            face.as_ptr(),
        )
    }
}

fn colorref(rgb: u32) -> COLORREF {
    let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
    r | (g << 8) | (b << 16)
}

fn measure(dc: HDC, text: &[u16], font: HFONT) -> i32 {
    unsafe {
        let old = SelectObject(dc, font);
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        DrawTextW(dc, text.as_ptr(), (text.len().saturating_sub(1)) as i32, &mut r, DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT);
        SelectObject(dc, old);
        r.right
    }
}

fn render(o: &mut Overlay, dpi: u32) {
    o.dirty = false;
    o.dpi = dpi;
    o.free_bitmap();
    let lines = build_lines(o, o.moving);
    if lines.is_empty() {
        return;
    }
    let sizes = [0.85f64, 1.0, 1.3];
    let s = dpi as f64 / 96.0 * sizes[o.settings.size.min(2) as usize];
    let px = |v: f64| (v * s).round() as i32;
    let pad_x = px(11.0);
    let pad_y = px(7.0);
    let line_h = px(22.0);
    let glyph_w = px(24.0);
    let max_text = px(340.0);
    let radius = px(8.0);
    let text_font = create_font(px(14.0), "Segoe UI");
    let glyph_font = create_font(px(15.0), "Segoe Fluent Icons");
    let screen = unsafe { GetDC(null_mut()) };
    let tmp_dc = unsafe { CreateCompatibleDC(screen) };

    // Measure names and levels.
    let mut level_w = 0;
    let mut name_w = 0;
    for l in &lines {
        let lv = wide(&l.level);
        level_w = level_w.max(measure(tmp_dc, &lv, text_font).min(max_text));
        if !l.text.is_empty() {
            let nm = wide(&l.text);
            name_w = name_w.max(measure(tmp_dc, &nm, text_font).min(max_text) + px(10.0));
        }
    }
    let w = pad_x * 2 + glyph_w + name_w + level_w;
    let h = pad_y * 2 + line_h * lines.len() as i32;
    if w <= 0 || h <= 0 {
        unsafe {
            DeleteDC(tmp_dc);
            ReleaseDC(null_mut(), screen);
            DeleteObject(text_font);
            DeleteObject(glyph_font);
        }
        return;
    }

    let Some((mask_bmp, mask_bits)) = make_dib(tmp_dc, w, h) else {
        unsafe {
            DeleteDC(tmp_dc);
            ReleaseDC(null_mut(), screen);
            DeleteObject(text_font);
            DeleteObject(glyph_font);
        }
        return;
    };
    let Some((color_bmp, color_bits)) = make_dib(tmp_dc, w, h) else {
        unsafe {
            DeleteObject(mask_bmp);
            DeleteDC(tmp_dc);
            ReleaseDC(null_mut(), screen);
            DeleteObject(text_font);
            DeleteObject(glyph_font);
        }
        return;
    };
    let mask_bits = mask_bits as usize;
    let color_bits = color_bits as usize;

    // Keep the text font selected across both passes; selecting a bitmap underneath a font
    // deselects the bitmap, which left the layered bitmap blank.
    let old_font = unsafe { SelectObject(tmp_dc, text_font) };
    for pass in 0..2 {
        unsafe {
            let bmp = if pass == 0 { mask_bmp } else { color_bmp };
            let bits = if pass == 0 { mask_bits } else { color_bits } as *mut u32;
            let old = SelectObject(tmp_dc, bmp);
            std::ptr::write_bytes(bits, 0, (w * h) as usize);
            SetBkMode(tmp_dc, TRANSPARENT as i32);
            let mut y = pad_y;
            for l in &lines {
                let mut x = pad_x;
                if l.glyph != 0 {
                    let g = [l.glyph];
                    let old_glyph = SelectObject(tmp_dc, glyph_font);
                    SetTextColor(tmp_dc, if pass == 0 { 0x00FFFFFF } else { colorref(l.glyph_color) });
                    let mut gr = RECT { left: x, top: y, right: x + glyph_w - px(6.0), bottom: y + line_h };
                    DrawTextW(tmp_dc, g.as_ptr(), 1, &mut gr, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
                    SelectObject(tmp_dc, old_glyph);
                }
                x += glyph_w;
                if !l.text.is_empty() {
                    let t = wide(&l.text);
                    SetTextColor(tmp_dc, if pass == 0 { 0x00FFFFFF } else { colorref(l.text_color) });
                    let mut tr = RECT { left: x, top: y, right: x + name_w - px(10.0), bottom: y + line_h };
                    DrawTextW(tmp_dc, t.as_ptr(), (t.len() - 1) as i32, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
                }
                x += name_w;
                let lv = wide(&l.level);
                SetTextColor(tmp_dc, if pass == 0 { 0x00FFFFFF } else { colorref(l.text_color) });
                let mut lr = RECT { left: x, top: y, right: w - pad_x, bottom: y + line_h };
                DrawTextW(tmp_dc, lv.as_ptr(), (lv.len() - 1) as i32, &mut lr, DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX);
                y += line_h;
            }
            GdiFlush();
            SelectObject(tmp_dc, old);
        }
    }
    unsafe {
        SelectObject(tmp_dc, old_font);
    }

    // Compose plate/outline into the final premultiplied bitmap.
    let mut final_dib = std::ptr::null_mut();
    let mut final_bits: *mut u32 = null_mut();
    if let Some((bmp, bits)) = make_dib(screen, w, h) {
        final_dib = bmp;
        final_bits = bits;
    }
    if final_dib.is_null() {
        unsafe {
            DeleteObject(mask_bmp);
            DeleteObject(color_bmp);
            DeleteDC(tmp_dc);
            ReleaseDC(null_mut(), screen);
            DeleteObject(text_font);
            DeleteObject(glyph_font);
        }
        return;
    }
    let opacity = if o.moving { 235 } else { i32::from(o.settings.opacity) };
    let no_plate = opacity == 0 && !o.moving;
    let plate_a = if no_plate { 0 } else if o.moving { 235 } else { opacity * 255 / 100 };
    let (bg_r, bg_g, bg_b) = if o.moving {
        (166, 86, 22)
    } else if no_plate {
        (0, 0, 0)
    } else {
        (18, 18, 22)
    };
    let mut outline: Vec<u8> = Vec::new();
    if no_plate {
        let rr = (1.4 * s).round().max(1.0) as i32;
        outline.resize((w * h) as usize, 0);
        for y in 0..h {
            for x in 0..w {
                let mut best = 0u8;
                for oy in (y - rr).max(0)..=(y + rr).min(h - 1) {
                    for ox in (x - rr).max(0)..=(x + rr).min(w - 1) {
                        let v = ((unsafe { *((mask_bits as *const u32).add((oy * w + ox) as usize)) } >> 16) & 0xFF) as u8;
                        if v > best {
                            best = v;
                        }
                    }
                }
                outline[(y * w + x) as usize] = (best as u32 * 210 / 255) as u8;
            }
        }
    }
    let bits = final_bits;
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            let bg_a = if no_plate {
                i32::from(outline[idx])
            } else {
                let mut cov = 1.0f64;
                let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let (wf, hf, rf) = (f64::from(w), f64::from(h), f64::from(radius));
                let dx = if cx < rf { rf - cx } else if cx > wf - rf { cx - (wf - rf) } else { 0.0 };
                let dy = if cy < rf { rf - cy } else if cy > hf - rf { cy - (hf - rf) } else { 0.0 };
                if dx > 0.0 && dy > 0.0 {
                    cov = (rf - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
                }
                (plate_a as f64 * cov) as i32
            };
            let m = unsafe { *((mask_bits as *const u32).add(idx)) };
            let c = unsafe { *((color_bits as *const u32).add(idx)) };
            let k = ((m >> 16) & 0xFF) as i32;
            let under = bg_a * (255 - k) / 255;
            let a = k + under;
            let mut r = ((c >> 16) & 0xFF) as i32 + bg_r * under / 255;
            let mut g = ((c >> 8) & 0xFF) as i32 + bg_g * under / 255;
            let mut b = (c & 0xFF) as i32 + bg_b * under / 255;
            r = r.min(a);
            g = g.min(a);
            b = b.min(a);
            unsafe {
                *bits.add(idx) = ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32;
            }
        }
    }

    let mem_dc = unsafe { CreateCompatibleDC(screen) };
    unsafe {
        DeleteObject(mask_bmp);
        DeleteObject(color_bmp);
        DeleteDC(tmp_dc);
        ReleaseDC(null_mut(), screen);
        DeleteObject(text_font);
        DeleteObject(glyph_font);
    }
    let old_bmp = unsafe { SelectObject(mem_dc, final_dib) };
    o.mem_dc = mem_dc;
    o.bmp = final_dib;
    o.old_bmp = old_bmp;
    o.w = w;
    o.h = h;
}

fn is_ignored_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "ApplicationFrameWindow"
            | "Chrome_WidgetWin_1"
            | "MozillaWindowClass"
            | "XamlExplorerHostIslandWindow"
            | "ForegroundStaging"
            | "LockScreenControllerProxyWindow"
    )
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// The monitor rectangle showing a full-screen foreground window, if there is one.
unsafe fn fullscreen_monitor() -> Option<(HMONITOR, RECT)> {
    let fg = GetForegroundWindow();
    if fg.is_null() || IsWindowVisible(fg) == 0 {
        return None;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(fg, &mut pid);
    if pid == GetCurrentProcessId() {
        return None;
    }
    let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONULL);
    if mon.is_null() {
        return None;
    }
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return None;
    }
    let mut r: RECT = zeroed();
    if GetWindowRect(fg, &mut r) == 0 {
        return None;
    }
    let covers = r.left <= mi.rcMonitor.left
        && r.top <= mi.rcMonitor.top
        && r.right >= mi.rcMonitor.right
        && r.bottom >= mi.rcMonitor.bottom;
    if !covers {
        return None;
    }
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    if style & WS_CAPTION == WS_CAPTION {
        return None;
    }
    if is_ignored_class(&class_of(fg)) {
        return None;
    }
    Some((mon, mi.rcMonitor))
}

unsafe fn monitor_rect(mon: HMONITOR) -> Option<RECT> {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    (GetMonitorInfoW(mon, &mut mi) != 0).then_some(mi.rcMonitor)
}

fn monitor_dpi(mon: HMONITOR) -> u32 {
    let mut mi: MONITORINFOEXW = unsafe { zeroed() };
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(mon, &mut mi.monitorInfo as *mut MONITORINFO) } == 0 {
        return 96;
    }
    let hwnd = unsafe { FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()) };
    if !hwnd.is_null() {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            return dpi;
        }
    }
    96
}

fn hide(o: &mut Overlay) {
    if !o.hwnd.is_null() && o.shown {
        unsafe {
            ShowWindow(o.hwnd, SW_HIDE);
        }
    }
    o.shown = false;
}

fn fraction_of(pos: i32, start: i32, len: i32, size: i32) -> i32 {
    let room = i64::from(len - size);
    if room <= 0 {
        return 0;
    }
    let f = (i64::from(pos - start) * i64::from(PLACE_SCALE) + room / 2) / room;
    f.clamp(0, i64::from(PLACE_SCALE)) as i32
}

fn place_at(start: i32, len: i32, size: i32, frac: i32) -> i32 {
    let room = i64::from(len - size).max(0);
    start + ((room * i64::from(frac) + i64::from(PLACE_SCALE / 2)) / i64::from(PLACE_SCALE)) as i32
}

fn dropped() {
    let hwnd = with_overlay(|o| o.as_ref().map(|o| o.hwnd).unwrap_or(null_mut()));
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let mut r: RECT = zeroed();
        if GetWindowRect(hwnd, &mut r) == 0 {
            return;
        }
        let mon = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
        let Some(area) = monitor_rect(mon) else { return };
        let fx = fraction_of(r.left, area.left, area.right - area.left, r.right - r.left);
        let fy = fraction_of(r.top, area.top, area.bottom - area.top, r.bottom - r.top);
        with_overlay(|slot| {
            if let Some(o) = slot.as_mut() {
                o.place = Some((fx, fy));
                save_place(o.place);
                o.pos = (r.left, r.top);
                o.move_until = Some(Instant::now() + Duration::from_millis(MOVE_MS));
                o.dirty = true;
            }
        });
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let moving = with_overlay(|o| o.as_ref().is_some_and(|o| o.moving));
            if moving { HTCAPTION as LRESULT } else { HTTRANSPARENT as LRESULT }
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR => {
            let moving = with_overlay(|o| o.as_ref().is_some_and(|o| o.moving));
            if moving {
                unsafe {
                    SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                }
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_ENTERSIZEMOVE => {
            with_overlay(|slot| {
                if let Some(o) = slot.as_mut() {
                    o.dragging = true;
                }
            });
            0
        }
        WM_EXITSIZEMOVE => {
            with_overlay(|slot| {
                if let Some(o) = slot.as_mut() {
                    o.dragging = false;
                    if o.moving {
                        set_click_through(o.hwnd, false);
                    }
                }
            });
            dropped();
            0
        }
        WM_NCRBUTTONUP | WM_NCLBUTTONDBLCLK => {
            let moving = with_overlay(|o| o.as_ref().is_some_and(|o| o.moving));
            if moving {
                end_move();
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_NCRBUTTONDOWN => {
            let moving = with_overlay(|o| o.as_ref().is_some_and(|o| o.moving));
            if moving {
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with_overlay(|slot| {
                if let Some(o) = slot.as_mut() {
                    o.dirty = true;
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn tick() {
    let now = Instant::now();
    with_overlay(|slot| {
        let Some(o) = slot.as_mut() else { return };
        if o.dragging {
            return; // Windows is moving the window: leave it where the mouse puts it
        }
        if o.moving && !o.dragging && o.move_until.is_some_and(|t| now >= t) {
            o.moving = false;
            if !o.hwnd.is_null() {
                set_click_through(o.hwnd, true);
            }
            o.dirty = true;
        }
        let preview_now = o.preview_until.is_some_and(|t| now < t);
        let preview = preview_now || o.moving;
        let s = o.settings;
        if !(s.on || preview || o.moving) {
            hide(o);
            return;
        }
        // Find the monitor to draw over.
        let target: Option<(HMONITOR, RECT)> = unsafe {
            if o.moving && o.shown && !o.hwnd.is_null() {
                let r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                let mon = MonitorFromWindow(o.hwnd, MONITOR_DEFAULTTONEAREST);
                monitor_rect(mon).map(|area| (mon, area))
                    .or_else(|| {
                        let _ = r;
                        let fg = GetForegroundWindow();
                        (!fg.is_null()).then(|| MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)).and_then(|m| monitor_rect(m).map(|a| (m, a)))
                    })
            } else if preview_now {
                // Preview works anywhere, independent of "always on top" / full-screen rules.
                let mut pt = POINT { x: 0, y: 0 };
                let cursor_ok = GetCursorPos(&mut pt) != 0;
                let fg = GetForegroundWindow();
                let mut mon = if cursor_ok {
                    MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
                } else if !fg.is_null() {
                    MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
                } else {
                    null_mut()
                };
                if mon.is_null() {
                    mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                }
                monitor_rect(mon).map(|area| (mon, area))
            } else if s.when == 1 {
                let fg = GetForegroundWindow();
                let mon = if !fg.is_null() { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) } else { null_mut() };
                let mon = if mon.is_null() { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) } else { mon };
                monitor_rect(mon).map(|area| (mon, area))
            } else {
                fullscreen_monitor()
            }
        };
        let Some((mon, area)) = target else {
            hide(o);
            return;
        };
        let dpi = monitor_dpi(mon);
        if o.dirty || dpi != o.dpi || o.mem_dc.is_null() {
            render(o, dpi);
        }
        if o.mem_dc.is_null() || o.w <= 0 || o.h <= 0 || o.hwnd.is_null() {
            hide(o);
            return;
        }
        let margin = (14i64 * i64::from(dpi) / 96) as i32;
        let (x, y) = if let Some((fx, fy)) = o.place {
            (
                place_at(area.left, area.right - area.left, o.w, fx),
                place_at(area.top, area.bottom - area.top, o.h, fy),
            )
        } else if s.corner == 0 {
            (area.left + margin, area.top + margin)
        } else {
            (area.right - margin - o.w, area.top + margin)
        };
        unsafe {
            let pos = POINT { x, y };
            let size = SIZE { cx: o.w, cy: o.h };
            let zero = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let ok = UpdateLayeredWindow(o.hwnd, null_mut(), &pos, &size, o.mem_dc, &zero, 0, &blend, ULW_ALPHA);
            if ok == 0 {
                return;
            }
            SetWindowPos(o.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW);
            o.pos = (x, y);
            o.shown = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_follow_the_overlay_mask() {
        let snap = crate::sysmonitor::Snapshot {
            cpu_pct: Some(42.0),
            cpu_temp: Some(90.0),
            ram_pct: Some(55.0),
            gpus: vec![crate::sysmonitor::GpuReading {
                pct: Some(30.0),
                temp: Some(70.0),
                vram_pct: Some(25.0),
                vram_used_gb: 1.0,
                vram_total_gb: 4.0,
            }],
            disk_temp: Some(40.0),
            ..Default::default()
        };
        let all = stats_from(&snap, ALL_STATS);
        assert_eq!(all.len(), 7);
        assert!(all.iter().any(|s| s.name == "CPU temp" && s.hot));
        assert!(!all.iter().any(|s| s.name == "GPU temp" && s.hot));
        let mask = STAT_GPU | STAT_RAM;
        let picked: Vec<_> = stats_from(&snap, mask).into_iter().map(|s| s.name).collect();
        assert_eq!(picked, vec!["RAM", "GPU"]);
    }

    #[test]
    fn render_draws_nonzero_pixels() {
        let mut o = Overlay::empty();
        o.settings = Settings::default();
        o.items = vec![Item {
            kind: Kind::Mouse,
            name: "Test Mouse".into(),
            percent: 55,
            charging: false,
            low: false,
        }];
        render(&mut o, 96);
        assert!(o.w > 0 && o.h > 0 && !o.bmp.is_null() && !o.mem_dc.is_null());
        let mut ds: DIBSECTION = unsafe { zeroed() };
        let got = unsafe {
            GetObjectW(
                o.bmp,
                size_of::<DIBSECTION>() as i32,
                &mut ds as *mut DIBSECTION as *mut c_void,
            )
        };
        assert_eq!(got, size_of::<DIBSECTION>() as i32);
        assert!(!ds.dsBm.bmBits.is_null());
        let pixels = unsafe {
            std::slice::from_raw_parts(ds.dsBm.bmBits.cast::<u32>(), (o.w * o.h) as usize)
        };
        let any_visible = pixels.iter().any(|p| (p >> 24) != 0);
        o.free_bitmap();
        assert!(any_visible);
    }

    #[test]
    fn preview_shows_the_overlay_window() {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        unsafe {
            init(GetModuleHandleW(null_mut()) as HINSTANCE);
        }
        // Preview must not depend on Always-on-top or the low-battery-only filter.
        set_when(0);
        set_low_only(true);
        set_items(vec![Item {
            kind: Kind::Mouse,
            name: "Test Mouse".into(),
            percent: 75,
            charging: false,
            low: false,
        }], Vec::new());
        preview();
        let hwnd = with_overlay(|o| o.as_ref().map(|o| o.hwnd).unwrap_or(null_mut()));
        assert!(!hwnd.is_null());
        assert_ne!(unsafe { IsWindowVisible(hwnd) }, 0, "overlay window is hidden");
        let mut rect: RECT = unsafe { zeroed() };
        assert_ne!(unsafe { GetWindowRect(hwnd, &mut rect) }, 0);
        assert!(rect.right > rect.left && rect.bottom > rect.top);
        let lines = with_overlay(|o| o.as_ref().map(|o| build_lines(o, false)).unwrap_or_default());
        assert_eq!(lines.len(), 1, "preview must ignore the low-only filter");
        shutdown();
    }
}
