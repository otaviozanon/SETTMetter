//! Settings window: the custom-painted, single-style replacement for the classic right-click
//! menu. One generic row model renders every page; a page is data, not layout code.

use std::ffi::c_void;
use std::mem::size_of;

use winaudio::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use winaudio::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint, GetMonitorInfoW,
    HDC, HFONT, HGDIOBJ, IntersectClipRect, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT, RestoreDC, SRCCOPY, SaveDC,
};
use winaudio::Win32::System::LibraryLoader::GetModuleHandleW;
use winaudio::Win32::UI::Controls::WM_MOUSELEAVE;
use winaudio::Win32::UI::HiDpi::GetDpiForWindow;
use winaudio::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_MENU, VK_RETURN,
};
use winaudio::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DI_NORMAL,
    DrawIconEx, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, HICON, HTCLIENT,
    IDC_ARROW, IDC_HAND, IDC_SIZEALL, IsWindow, LoadCursorW, LoadIconW, MINMAXINFO, RegisterClassW,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, WHEEL_DELTA, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_PAINT, WM_SIZE, WM_SETCURSOR, WNDCLASSW, WS_CLIPCHILDREN, WS_EX_APPWINDOW,
    WS_OVERLAPPEDWINDOW,
};
use winaudio::Win32::UI::WindowsAndMessaging::GetCursorPos;
use winaudio::core::PCWSTR;

use crate::ui::paint::{
    Canvas, FontCache, FontRole, IconKind, RectPx, TextAlign, create_glyph_font, draw_text,
    draw_wrapped_text, measure_text_width, px,
};
use crate::ui::theme::{self, Color, Theme, ThemeMode};
use crate::ui::{DibBackbuffer, apply_dwm_chrome, apply_dwm_titlebar};

use super::{WM_APP_EXIT, WM_APP_MENU, menu, raw_snapshot, readings, redraw, sys_snapshot, wake};
use crate::{settings, sysmonitor, update};
use crate::audio::model::{AppAction, AppState, DeviceFlow};

const CLASS_NAME: &str = "SETTMetterSettings";
const W_LOGICAL: f32 = 940.0;
const H_LOGICAL: f32 = 660.0;
const SIDEBAR_W: f32 = 236.0;
const TITLE_Y: f32 = 26.0;
const SUBTITLE_Y: f32 = 66.0;
const TOP: f32 = 104.0;

const ACCENT: Color = Color::rgb(0xE8791E);
const ACCENT_SOFT: Color = Color::rgba(0xE8791E26);
const ACCENT_FAINT: Color = Color::rgba(0xE8791E1A);
const ON_ACCENT: Color = Color::rgb(0x1A0D04);
const BLUE: Color = Color::rgb(0x4EA8FF);
const BLUE_FAINT: Color = Color::rgba(0x4EA8FF26);
const VIOLET: Color = Color::rgb(0xA78BFA);
const GREEN: Color = Color::rgb(0x4ADE80);
const GREEN_FAINT: Color = Color::rgba(0x4ADE801F);
const RED: Color = Color::rgb(0xFF6B6B);
const GOLD: Color = Color::rgb(0xF2C94C);
const GOLD_SOFT: Color = Color::rgba(0xF2C94C2E);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Sensors,
    Display,
    Alerts,
    Devices,
    AudioGeneral,
    AudioOutput,
    AudioInput,
    AudioProfile,
    AudioSettings,
    Overlay,
    General,
}

const PAGES: [(&str, &str, Page); 11] = [
    ("Sensors", "\u{E9D9}", Page::Sensors),
    ("Display", "\u{E7F4}", Page::Display),
    ("Alerts", "\u{E7BA}", Page::Alerts),
    ("Devices", "\u{E962}", Page::Devices),
    ("Audio General", "\u{E720}", Page::AudioGeneral),
    ("Audio Output", "\u{E767}", Page::AudioOutput),
    ("Audio Input", "\u{E720}", Page::AudioInput),
    ("Audio Profile", "\u{E74E}", Page::AudioProfile),
    ("Audio Settings", "\u{E713}", Page::AudioSettings),
    ("Game overlay", "\u{E7FC}", Page::Overlay),
    ("General", "\u{E713}", Page::General),
];

const GROUPS: [(&str, &[Page]); 3] = [
    (
        "SYSTEM",
        &[Page::Sensors, Page::Display, Page::Alerts, Page::Devices],
    ),
    (
        "AUDIO",
        &[
            Page::AudioGeneral,
            Page::AudioOutput,
            Page::AudioInput,
            Page::AudioProfile,
            Page::AudioSettings,
        ],
    ),
    ("APP", &[Page::Overlay, Page::General]),
];

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Sensors => "Live CPU, RAM, GPU and temperature readings.",
        Page::Display => "What the taskbar widget shows and where.",
        Page::Alerts => "Low-battery and temperature notifications.",
        Page::Devices => "Choose which devices appear on the taskbar and rename them.",
        Page::AudioGeneral => "Microphone, mute sound and shortcuts.",
        Page::AudioOutput => "Playback devices, defaults, volume and enhancements.",
        Page::AudioInput => "Microphones, listen routing and mute.",
        Page::AudioProfile => "Save and switch audio setups.",
        Page::AudioSettings => "Locking, automatic device handling and tools.",
        Page::Overlay => "Battery levels over full-screen games.",
        Page::General => "Startup, updates and tools.",
    }
}

/// What a row does when clicked; also the identity used by hover and slider drags.
#[derive(Clone, PartialEq, Eq)]
enum Id {
    PowerOff,
    Page(Page),
    Preset(usize),
    Sensor(usize),
    GpuUsage(usize),
    GpuTemp(usize),
    GpuVram(usize),
    Icon(usize),
    Interval(u32),
    Screen(u32),
    Offset,
    OffsetReset,
    Spacing,
    CpuThreshold,
    GpuThreshold,
    LowBattery,
    Autostart,
    Refresh,
    History,
    Update,
    Pawnio,
    Diagnostics,
    Probe,
    AudioMic,
    AudioMuteOutput,
    MuteShortcut,
    AudioMuteShortcut,
    MuteSound(u32),
    MuteVolume,
    ShowMic,
    ShowVolume,
    AudioLock,
    AudioSeparate,
    AudioAutoEnh,
    AudioAutoUnused,
    AudioReenableAll,
    AudioReenableEnhancements,
    AudioRestartService,
    AudioDefault {
        flow: DeviceFlow,
        device_id: String,
    },
    AudioComms {
        flow: DeviceFlow,
        device_id: String,
    },
    AudioVolume(String),
    AudioMute(String),
    AudioEnhancements(String),
    AudioDisabled(String),
    AudioKeepAlive(String),
    AudioPinned(String),
    AudioListenEnabled(String),
    AudioListenTarget(String),
    AudioProfileApply(String),
    AudioProfileDelete(String),
    AudioSaveProfile,
    Device(String),
    DeviceRename(String),
    OverlayOn,
    OverlayPreview,
    OverlayTopLeft,
    OverlayTopRight,
    OverlayMove,
    OverlayFullscreen,
    OverlayAlways,
    OverlaySize(usize),
    OverlayOpacity,
    OverlayHideCapture,
    OverlayNames,
    OverlayLowOnly,
    OverlayStat(u32),
    ClassicMenu,
    Exit,
}

/// One compact switch row inside an audio device card.
struct AudioSwitchLayout {
    id: Id,
    rect: RectPx,
    switch_rect: RectPx,
    label_rect: RectPx,
    text: String,
    checked: bool,
    enabled: bool,
}

/// Compact audio device card: name + role pills, volume + mute, and inline switches.
struct AudioCardLayout {
    device_id: String,
    flow: DeviceFlow,
    rect: RectPx,
    title_rect: RectPx,
    title: String,
    default_pill: RectPx,
    comms_pill: Option<RectPx>,
    default_active: bool,
    comms_active: bool,
    slider: RectPx,
    volume: i32,
    muted: bool,
    disabled: bool,
    mute_btn: RectPx,
    pct_rect: RectPx,
    switches: Vec<AudioSwitchLayout>,
    pin_btn: RectPx,
    pinned: bool,
    target_btn: Option<RectPx>,
    target_text: String,
    target_has: bool,
}

/// A page row, before it becomes a rectangle.
enum Row {
    Section(String),
    AudioCard {
        id: String,
        flow: DeviceFlow,
        title: String,
        is_default: bool,
        is_comms: bool,
        show_comms: bool,
        volume: i32,
        muted: bool,
        disabled: bool,
        enhancements_disabled: bool,
        keep_alive: bool,
        pinned: bool,
        auto_disable_unused: bool,
        listen_enabled: bool,
        listen_target: String,
        listen_has_target: bool,
    },
    /// Two independent lists side by side; the row is as tall as the taller column.
    Split {
        left: Vec<Row>,
        right: Vec<Row>,
    },
    Toggle {
        id: Id,
        label: String,
        value: Option<String>,
        checked: bool,
        enabled: bool,
    },
    /// Device row on the Devices page: visibility switch plus a rename button.
    Device {
        id: String,
        name: String,
        status: String,
        checked: bool,
    },
    /// Icon + label with the checkbox on the right; used by the Display icon grid.
    IconCheck {
        id: Id,
        glyph: &'static str,
        label: String,
        checked: bool,
    },
    Radio {
        id: Id,
        label: String,
        value: Option<String>,
        selected: bool,
    },
    Pill {
        options: Vec<(&'static str, Id)>,
        selected: usize,
    },
    Slider {
        id: Id,
        label: String,
        value: i32,
        min: i32,
        max: i32,
        step: i32,
        unit: &'static str,
    },
    Action {
        id: Id,
        label: String,
        danger: bool,
        enabled: bool,
    },
    Shortcut {
        id: Id,
        label: String,
        hint: String,
        keys: Vec<String>,
        active: bool,
        capturing: bool,
    },
    Note(String),
}

/// Which system-wide shortcut the user is currently recording.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShortcutTarget {
    Microphone,
    Audio,
}

/// A laid-out row: the rectangles the paint and hit-test passes need.
enum RowLayout {
    /// Background card grouping the rows of one section; painted before its rows.
    Card {
        rect: RectPx,
    },
    AudioCard(AudioCardLayout),
    Section {
        rect: RectPx,
        label: String,
    },
    Toggle {
        id: Id,
        rect: RectPx,
        box_rect: RectPx,
        label: RectPx,
        value: Option<RectPx>,
        text: String,
        value_text: Option<String>,
        checked: bool,
        radio: bool,
        enabled: bool,
    },
    Device {
        id: String,
        rect: RectPx,
        box_rect: RectPx,
        rename_rect: RectPx,
        label_rect: RectPx,
        value_rect: RectPx,
        text: String,
        value_text: String,
        checked: bool,
    },
    IconCheck {
        id: Id,
        rect: RectPx,
        glyph_rect: RectPx,
        label_rect: RectPx,
        box_rect: RectPx,
        glyph: &'static str,
        text: String,
        checked: bool,
    },
    Pill {
        rect: RectPx,
        options: Vec<(Id, RectPx, &'static str, bool)>,
    },
    Slider {
        id: Id,
        rect: RectPx,
        track: RectPx,
        label: RectPx,
        value_rect: RectPx,
        text: String,
        value: i32,
        unit: &'static str,
        min: i32,
        max: i32,
        step: i32,
    },
    Action {
        id: Id,
        rect: RectPx,
        label: RectPx,
        text: String,
        danger: bool,
        enabled: bool,
    },
    Shortcut {
        id: Id,
        rect: RectPx,
        label_rect: RectPx,
        hint_rect: RectPx,
        label: String,
        hint: String,
        keys: Vec<(RectPx, String)>,
        active: bool,
        capturing: bool,
    },
    Note {
        rect: RectPx,
        text: String,
    },
}

struct CardDrag {
    device_id: String,
    flow: DeviceFlow,
    disabled: bool,
    start_x: i32,
    start_y: i32,
    active: bool,
}

struct Data {
    controller: isize,
    scale: f32,
    width: i32,
    height: i32,
    theme: Theme,
    dwm_border_ok: bool,
    fonts: FontCache,
    icon_font: HFONT,
    app_icon: HICON,
    measure_dc: HDC,
    backbuffer: DibBackbuffer,
    page: Page,
    scroll: i32,
    max_scroll: i32,
    content: RectPx,
    tabs: Vec<(Page, RectPx)>,
    group_labels: Vec<(&'static str, RectPx)>,
    power_btn: RectPx,
    /// Power button armed by the first click; the next one exits.
    quit_armed: bool,
    /// Shortcut currently being recorded; key presses bind it.
    capturing_shortcut: Option<ShortcutTarget>,
    /// Device whose name is being edited inline on the Devices page, plus the draft text.
    editing_device: Option<String>,
    edit_text: String,
    edit_selected_all: bool,
    pending_high_surrogate: Option<u16>,
    rows: Vec<RowLayout>,
    hover: Option<Id>,
    hover_tab: Option<Page>,
    drag: Option<Id>,
    card_drag: Option<CardDrag>,
    card_drop: Option<usize>,
    tracking: bool,
}

impl Drop for Data {
    fn drop(&mut self) {
        if !self.measure_dc.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.measure_dc);
            }
        }
        if !self.icon_font.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.icon_font.0));
            }
        }
        if !self.app_icon.0.is_null() {
            unsafe {
                let _ = DestroyIcon(self.app_icon);
            }
        }
    }
}

/// Handle kept in the widget's `App`; the window itself lives in its own HWND.
pub(super) struct SettingsWindow(HWND);

impl SettingsWindow {
    pub(super) fn is_alive(&self) -> bool {
        unsafe { IsWindow(Some(self.0)).as_bool() }
    }

    pub(super) fn focus(&self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_SHOW);
            let _ = SetForegroundWindow(self.0);
        }
        self.invalidate();
    }

    pub(super) fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.0), None, false);
        }
    }

    pub(super) fn show_page(&self, page: Page) {
        unsafe {
            let ptr = GetWindowLongPtrW(self.0, GWLP_USERDATA) as *mut Data;
            if ptr.is_null() {
                return;
            }
            let data = &mut *ptr;
            if data.page != page {
                data.page = page;
                data.scroll = 0;
                data.hover = None;
                data.relayout();
            }
        }
        self.invalidate();
    }
}/// `MAKEINTRESOURCEW(1)`: the embedded app icon (resource id 1, see build.rs).
#[allow(clippy::manual_dangling_ptr)]
fn app_icon_resource() -> PCWSTR {
    PCWSTR(1 as *const u16)
}

fn register_class() {
    // Idempotent: Windows fails the duplicate register with ERROR_CLASS_ALREADY_EXISTS, harmless.
    let class = crate::audio::win32::to_wide(CLASS_NAME);
    let hinstance = unsafe { GetModuleHandleW(None) }.ok();
    // Embedded app icon (resource id 1, see build.rs): title bar, Alt+Tab and taskbar.
    let icon = unsafe { LoadIconW(hinstance.map(Into::into), app_icon_resource()) }
        .unwrap_or_default();
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance.map(Into::into).unwrap_or_default(),
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class.as_ptr()),
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }
}

fn window_rect(anchor: (i32, i32), scale: f32) -> (i32, i32, i32, i32) {
    let monitor = unsafe {
        MonitorFromPoint(
            POINT {
                x: anchor.0,
                y: anchor.1,
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut win_w = px(W_LOGICAL, scale);
    let mut win_h = px(H_LOGICAL, scale);
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return (anchor.0 - win_w / 2, anchor.1 - win_h / 2, win_w, win_h);
    }
    // Small screens: never taller/wider than the work area. The page scrolls.
    let work = info.rcWork;
    let margin = px(12.0, scale);
    win_w = win_w.min(work.right - work.left - margin * 2);
    win_h = win_h.min(work.bottom - work.top - margin * 2);
    let x = work.left + (work.right - work.left - win_w) / 2;
    let y = work.top + (work.bottom - work.top - win_h) / 2;
    (x.max(work.left + margin), y.max(work.top + margin), win_w, win_h)
}

/// Opens the window at the cursor, or brings the existing one forward.
pub(super) fn open() {
    open_at(None);
}

/// Opens the existing (or new) window directly on the Audio General page.
pub(super) fn open_audio() {
    open_at(Some(Page::AudioGeneral));
}

pub(super) fn open_audio_input() {
    open_at(Some(Page::AudioInput));
}

pub(super) fn open_audio_output() {
    open_at(Some(Page::AudioOutput));
}

fn open_at(page: Option<Page>) {
    // Keep `App` unborrowed across the Win32 calls below: focusing a window dispatches messages
    // that come back into the widget procs, which borrow it again.
    if let Some(window) = super::with(|a| a.settings.take())
        && window.is_alive()
    {
        if let Some(page) = page {
            window.show_page(page);
        }
        window.focus();
        super::with(|a| a.settings = Some(window));
        return;
    }
    let Some(window) = create(page.unwrap_or(Page::Sensors)) else { return };
    super::with(|a| a.settings = Some(window));
}

fn create(initial_page: Page) -> Option<SettingsWindow> {
    register_class();

    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let dpi = unsafe {
        let base = super::with(|a| if a.widget.is_null() { a.controller } else { a.widget });
        GetDpiForWindow(HWND(base))
    }
    .max(96);
    let scale = f32::from(dpi as u16) / 96.0;
    let (x, y, w, h) = window_rect((cursor.x, cursor.y), scale);

    let class = crate::audio::win32::to_wide(CLASS_NAME);
    let title = crate::audio::win32::to_wide("SETTMetter");
    let hinstance = unsafe { GetModuleHandleW(None) }.ok();
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            hinstance.map(Into::into),
            None,
        )
    }
    .ok()?;
    let mut client = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut client);
    }
    let (client_w, client_h) = (client.right.max(1), client.bottom.max(1));

    let measure_dc = unsafe { CreateCompatibleDC(None) };
    let theme = theme::current();
    let dwm_ok = apply_dwm_chrome(hwnd, theme.border_strong);
    apply_dwm_titlebar(hwnd, theme.mode == ThemeMode::Dark, theme.bg_elev, theme.text);

    let mut data = Box::new(Data {
        controller: super::with(|a| a.controller) as isize,
        scale,
        width: client_w,
        height: client_h,
        theme,
        dwm_border_ok: dwm_ok,
        fonts: FontCache::new(scale),
        icon_font: create_glyph_font("Segoe Fluent Icons", 13.0, scale),
        app_icon: unsafe { LoadIconW(GetModuleHandleW(None).ok().map(Into::into), app_icon_resource()) }
            .unwrap_or_default(),
        measure_dc,
        backbuffer: DibBackbuffer::empty(),
        page: initial_page,
        scroll: 0,
        max_scroll: 0,
        content: RectPx::default(),
        tabs: Vec::new(),
        group_labels: Vec::new(),
        power_btn: RectPx::default(),
        quit_armed: false,
        capturing_shortcut: None,
        editing_device: None,
        edit_text: String::new(),
        edit_selected_all: false,
        pending_high_surrogate: None,
        rows: Vec::new(),
        hover: None,
        hover_tab: None,
        drag: None,
        card_drag: None,
        card_drop: None,
        tracking: false,
    });
    data.relayout();

    let ptr = Box::into_raw(data);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    Some(SettingsWindow(hwnd))
}

// ---------------------------------------------------------------- layout

impl Data {
    fn relayout(&mut self) {
        let s = self.scale;
        let sidebar = px(SIDEBAR_W, s);
        let nav_x = px(10.0, s);
        let nav_w = sidebar - px(20.0, s);
        let nav_h = px(30.0, s);
        let mut nav_y = px(78.0, s);

        self.tabs.clear();
        self.group_labels.clear();
        for (group, pages) in GROUPS {
            self.group_labels.push((
                group,
                RectPx::from_xywh(px(20.0, s), nav_y, sidebar - px(28.0, s), px(16.0, s)),
            ));
            nav_y += px(18.0, s);
            for page in pages {
                self.tabs.push((
                    *page,
                    RectPx::from_xywh(nav_x, nav_y, nav_w, nav_h),
                ));
                nav_y += px(33.0, s);
            }
            nav_y += px(6.0, s);
        }

        let button = px(40.0, s);
        self.power_btn = RectPx::from_xywh(
            self.width - px(24.0, s) - button,
            px(18.0, s),
            button,
            button,
        );

        let scroll_w = px(10.0, s);
        self.content = RectPx::new(
            sidebar + px(28.0, s),
            px(TOP, s),
            self.width - px(28.0, s) - scroll_w,
            self.height - px(24.0, s),
        );

        let (_, total) = layout_rows(page_rows(self.page, self.capturing_shortcut), self.content, s, 0, self.measure_dc, &self.fonts);
        let max_scroll = (total - self.content.height()).max(0);
        self.max_scroll = max_scroll;
        self.scroll = self.scroll.clamp(0, max_scroll);
        let (rows, _) = layout_rows(
            page_rows(self.page, self.capturing_shortcut),
            self.content,
            s,
            self.scroll,
            self.measure_dc,
            &self.fonts,
        );
        self.rows = rows;
    }

    fn scroll_by(&mut self, delta: i32) {
        self.scroll = (self.scroll + delta).clamp(0, self.max_scroll);
        self.relayout();
    }

    fn hit(&self, x: i32, y: i32) -> Option<Id> {
        if self.power_btn.contains(x, y) {
            return Some(Id::PowerOff);
        }
        for (page, rect) in &self.tabs {
            if rect.contains(x, y) {
                return Some(Id::Page(*page));
            }
        }
        if !self.content.contains(x, y) {
            return None;
        }
        for row in &self.rows {
            match row {
                RowLayout::Toggle {
                    id,
                    rect,
                    enabled,
                    ..
                } if *enabled && rect.contains(x, y) => {
                    return Some(id.clone());
                }
                RowLayout::Action {
                    id,
                    rect,
                    enabled,
                    ..
                } if *enabled && rect.contains(x, y) => {
                    return Some(id.clone());
                }
                RowLayout::Device {
                    id,
                    rect,
                    rename_rect,
                    ..
                } if rect.contains(x, y) => {
                    return Some(if rename_rect.contains(x, y) {
                        Id::DeviceRename(id.clone())
                    } else {
                        Id::Device(id.clone())
                    });
                }
                RowLayout::Shortcut { id, rect, .. } if rect.contains(x, y) => {
                    return Some(id.clone());
                }
                RowLayout::Slider { id, rect, .. } if rect.contains(x, y) => {
                    return Some(id.clone());
                }
                RowLayout::IconCheck { id, rect, .. } if rect.contains(x, y) => {
                    return Some(id.clone());
                }
                RowLayout::Pill { options, .. } => {
                    for (id, rect, _, _) in options {
                        if rect.contains(x, y) {
                            return Some(id.clone());
                        }
                    }
                }
                RowLayout::AudioCard(card) if card.rect.contains(x, y) => {
                    if card.default_pill.contains(x, y) {
                        return Some(Id::AudioDefault {
                            flow: card.flow,
                            device_id: card.device_id.clone(),
                        });
                    }
                    if let Some(comms) = card.comms_pill
                        && comms.contains(x, y)
                    {
                        return Some(Id::AudioComms {
                            flow: card.flow,
                            device_id: card.device_id.clone(),
                        });
                    }
                    if card.mute_btn.contains(x, y) {
                        return Some(Id::AudioMute(card.device_id.clone()));
                    }
                    if card.slider.contains(x, y) {
                        return Some(Id::AudioVolume(card.device_id.clone()));
                    }
                    for sw in &card.switches {
                        if sw.enabled && sw.rect.contains(x, y) {
                            return Some(sw.id.clone());
                        }
                    }
                    if card.pin_btn.contains(x, y) {
                        return Some(Id::AudioPinned(card.device_id.clone()));
                    }
                    if let Some(target) = card.target_btn
                        && target.contains(x, y)
                    {
                        return Some(Id::AudioListenTarget(card.device_id.clone()));
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn audio_card_at(&self, x: i32, y: i32) -> Option<(String, DeviceFlow, bool)> {
        if !self.content.contains(x, y) {
            return None;
        }
        self.rows.iter().find_map(|row| match row {
            RowLayout::AudioCard(card) if card.rect.contains(x, y) => {
                Some((card.device_id.clone(), card.flow, card.disabled))
            }
            _ => None,
        })
    }

    fn card_drop_index(&self, y: i32, drag: &CardDrag) -> Option<usize> {
        let cards: Vec<&AudioCardLayout> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                RowLayout::AudioCard(card)
                    if card.flow == drag.flow && card.disabled == drag.disabled =>
                {
                    Some(card)
                }
                _ => None,
            })
            .collect();
        if cards.is_empty() {
            return None;
        }
        let mut index = cards.len();
        for (i, card) in cards.iter().enumerate() {
            if y < card.rect.top + card.rect.height() / 2 {
                index = i;
                break;
            }
        }
        Some(index)
    }

    fn commit_card_drag(&mut self, drag: &CardDrag, drop: usize) {
        let mut full: Vec<(String, bool)> = Vec::new();
        for row in &self.rows {
            if let RowLayout::AudioCard(card) = row
                && card.flow == drag.flow
            {
                full.push((card.device_id.clone(), card.disabled));
            }
        }
        let Some(ids) = reordered_card_ids(&full, &drag.device_id, drag.disabled, drop) else {
            return;
        };
        if let Some(engine) = crate::audio::engine() {
            engine.apply_action(AppAction::ReorderDevices {
                flow: drag.flow,
                device_ids: ids,
            });
        }
        self.relayout();
    }
}

fn reordered_card_ids(
    full: &[(String, bool)],
    dragged: &str,
    disabled: bool,
    drop: usize,
) -> Option<Vec<String>> {
    let group_positions: Vec<usize> = full
        .iter()
        .enumerate()
        .filter(|(_, (_, is_disabled))| *is_disabled == disabled)
        .map(|(i, _)| i)
        .collect();
    let mut group_ids: Vec<String> = group_positions.iter().map(|&i| full[i].0.clone()).collect();
    let from = group_ids.iter().position(|id| id == dragged)?;
    if drop > group_ids.len() {
        return None;
    }
    group_ids.remove(from);
    let target = if from < drop { drop - 1 } else { drop };
    let target = target.min(group_ids.len());
    if target == from {
        return None;
    }
    group_ids.insert(target, dragged.to_string());
    let mut ids: Vec<String> = full.iter().map(|(id, _)| id.clone()).collect();
    for (k, &pos) in group_positions.iter().enumerate() {
        ids[pos] = group_ids[k].clone();
    }
    Some(ids)
}

fn layout_rows(
    items: Vec<Row>,
    content: RectPx,
    s: f32,
    scroll: i32,
    dc: HDC,
    fonts: &FontCache,
) -> (Vec<RowLayout>, i32) {
    let start = content.top - scroll;
    let (rows, end_y) = layout_cards(items, content, s, start, dc, fonts);
    (rows, end_y - start)
}

fn has_section(items: &[Row]) -> bool {
    items.iter().any(|r| matches!(r, Row::Section(_)))
}

/// Lays a page out as SETTPixel-style cards: each Section is a heading above a rounded card
/// holding the rows up to the next Section. A Split whose sides have their own Sections (the
/// Sensors page) is laid out as two independent columns.
fn layout_cards(
    items: Vec<Row>,
    content: RectPx,
    s: f32,
    start_y: i32,
    dc: HDC,
    fonts: &FontCache,
) -> (Vec<RowLayout>, i32) {
    let heading_h = px(32.0, s);
    let card_gap = px(14.0, s);
    let pad_x = px(16.0, s);
    let pad_y = px(8.0, s);
    let mut rows = Vec::new();
    let mut y = start_y;
    let mut it = items.into_iter().peekable();
    while let Some(item) = it.next() {
        match item {
            Row::Section(label) => {
                rows.push(RowLayout::Section {
                    rect: RectPx::from_xywh(content.left, y, content.width(), heading_h),
                    label,
                });
                y += heading_h;
                let mut group = Vec::new();
                while let Some(next) = it.peek() {
                    match next {
                        Row::Section(_) | Row::AudioCard { .. } => break,
                        Row::Split { left, right } if has_section(left) || has_section(right) => break,
                        _ => group.push(it.next().unwrap()),
                    }
                }
                if group.is_empty() {
                    y += px(2.0, s);
                } else {
                    let card_top = y;
                    let inner = RectPx::new(content.left + pad_x, card_top + pad_y, content.right - pad_x, content.bottom);
                    let (mut laid, end_y) = layout_plain(group, inner, s, card_top + pad_y, dc, fonts, true);
                    let card = RectPx::new(content.left, card_top, content.right, end_y + pad_y - px(2.0, s));
                    rows.push(RowLayout::Card { rect: card });
                    rows.append(&mut laid);
                    y = card.bottom + card_gap;
                }
            }
            Row::Split { left, right } if has_section(&left) || has_section(&right) => {
                let split_gap = px(16.0, s);
                let width = (content.width() - split_gap) / 2;
                let left_rect = RectPx::new(content.left, y, content.left + width, content.bottom);
                let right_rect = RectPx::new(content.left + width + split_gap, y, content.right, content.bottom);
                let (mut lrows, lend) = layout_cards(left, left_rect, s, y, dc, fonts);
                let (mut rrows, rend) = layout_cards(right, right_rect, s, y, dc, fonts);
                rows.append(&mut lrows);
                rows.append(&mut rrows);
                y = lend.max(rend);
            }
            card @ Row::AudioCard { .. } => {
                let (mut laid, end_y) = layout_plain(vec![card], content, s, y, dc, fonts, false);
                rows.append(&mut laid);
                y = end_y;
            }
            other => {
                let (mut laid, end_y) = layout_plain(vec![other], content, s, y, dc, fonts, false);
                rows.append(&mut laid);
                y = end_y + px(6.0, s);
            }
        }
    }
    (rows, y)
}

fn layout_plain(
    items: Vec<Row>,
    content: RectPx,
    s: f32,
    start_y: i32,
    dc: HDC,
    fonts: &FontCache,
    in_card: bool,
) -> (Vec<RowLayout>, i32) {
    let gap = if in_card { px(2.0, s) } else { px(6.0, s) };
    let mut rows = Vec::with_capacity(items.len());
    let mut y = start_y;

    for item in items {
        match item {
            Row::Split { left, right } => {
                let split_gap = px(12.0, s);
                let width = (content.width() - split_gap) / 2;
                let left_rect = RectPx::new(content.left, y, content.left + width, content.bottom);
                let right_rect = RectPx::new(content.left + width + split_gap, y, content.right, content.bottom);
                // A nested plain split (inside a card) has no nested cards: layout the rows inline.
                let (mut lrows, lend) = layout_plain(left, left_rect, s, y, dc, fonts, in_card);
                let (mut rrows, rend) = layout_plain(right, right_rect, s, y, dc, fonts, in_card);
                rows.append(&mut lrows);
                rows.append(&mut rrows);
                y = lend.max(rend);
            }
            Row::Section(label) => {
                let h = px(28.0, s);
                rows.push(RowLayout::Section {
                    rect: RectPx::from_xywh(content.left, y, content.width(), h),
                    label,
                });
                y += h;
            }
            Row::Toggle {
                id,
                label,
                value,
                checked,
                enabled,
            } => {
                let h = px(46.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let sw_w = px(40.0, s);
                let sw_h = px(22.0, s);
                let box_rect = RectPx::from_xywh(
                    rect.right - px(4.0, s) - sw_w,
                    rect.top + (h - sw_h) / 2,
                    sw_w,
                    sw_h,
                );
                let value_w = value
                    .as_ref()
                    .map(|v| measure_text_width(dc, fonts.get(FontRole::Body11_5Semi), v) + px(8.0, s))
                    .unwrap_or(0)
                    .min(content.width() / 2);
                let value_rect = (value_w > 0).then(|| {
                    RectPx::new(
                        box_rect.left - px(12.0, s) - value_w,
                        rect.top,
                        box_rect.left - px(12.0, s),
                        rect.bottom,
                    )
                });
                let label_right = value_rect.map(|v| v.left - px(8.0, s)).unwrap_or(box_rect.left - px(12.0, s));
                rows.push(RowLayout::Toggle {
                    id,
                    rect,
                    box_rect,
                    label: RectPx::new(rect.left + px(4.0, s), rect.top, label_right, rect.bottom),
                    value: value_rect,
                    text: label,
                    value_text: value,
                    checked,
                    radio: false,
                    enabled,
                });
                y += h + gap;
            }
            Row::Device {
                id,
                name,
                status,
                checked,
            } => {
                let h = px(46.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let sw_w = px(40.0, s);
                let sw_h = px(22.0, s);
                let box_rect = RectPx::from_xywh(
                    rect.right - px(4.0, s) - sw_w,
                    rect.top + (h - sw_h) / 2,
                    sw_w,
                    sw_h,
                );
                let btn_size = px(26.0, s);
                let rename_rect = RectPx::from_xywh(
                    box_rect.left - px(8.0, s) - btn_size,
                    rect.top + (h - btn_size) / 2,
                    btn_size,
                    btn_size,
                );
                let value_w = measure_text_width(dc, fonts.get(FontRole::Body11_5Semi), &status)
                    .min(content.width() / 3);
                let value_rect = RectPx::new(
                    rename_rect.left - px(10.0, s) - value_w,
                    rect.top,
                    rename_rect.left - px(10.0, s),
                    rect.bottom,
                );
                rows.push(RowLayout::Device {
                    id,
                    rect,
                    box_rect,
                    rename_rect,
                    label_rect: RectPx::new(
                        rect.left + px(4.0, s),
                        rect.top,
                        value_rect.left - px(8.0, s),
                        rect.bottom,
                    ),
                    value_rect,
                    text: name,
                    value_text: status,
                    checked,
                });
                y += h + gap;
            }
            Row::IconCheck {
                id,
                glyph,
                label,
                checked,
            } => {
                let h = px(44.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let glyph_size = px(20.0, s);
                let glyph_rect = RectPx::from_xywh(
                    rect.left + px(4.0, s),
                    rect.top + (h - glyph_size) / 2,
                    glyph_size,
                    glyph_size,
                );
                let box_size = px(18.0, s);
                let box_rect = RectPx::from_xywh(
                    rect.right - px(4.0, s) - box_size,
                    rect.top + (h - box_size) / 2,
                    box_size,
                    box_size,
                );
                let label_rect = RectPx::new(
                    glyph_rect.right + px(10.0, s),
                    rect.top,
                    box_rect.left - px(8.0, s),
                    rect.bottom,
                );
                rows.push(RowLayout::IconCheck {
                    id,
                    rect,
                    glyph_rect,
                    label_rect,
                    box_rect,
                    glyph,
                    text: label,
                    checked,
                });
                y += h + gap;
            }
            Row::Radio {
                id,
                label,
                value,
                selected,
            } => {
                let h = px(44.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let box_size = px(18.0, s);
                let box_rect = RectPx::from_xywh(
                    rect.left + px(4.0, s),
                    rect.top + (h - box_size) / 2,
                    box_size,
                    box_size,
                );
                let text_left = box_rect.right + px(12.0, s);
                let value_rect = value.as_ref().map(|v| {
                    let w = (measure_text_width(dc, fonts.get(FontRole::Body11_5Semi), v) + px(4.0, s))
                        .min(content.width() / 2);
                    RectPx::new(rect.right - px(4.0, s) - w, rect.top, rect.right - px(4.0, s), rect.bottom)
                });
                let label_right = value_rect.map(|v| v.left - px(8.0, s)).unwrap_or(rect.right - px(4.0, s));
                rows.push(RowLayout::Toggle {
                    id,
                    rect,
                    box_rect,
                    label: RectPx::new(text_left, rect.top, label_right, rect.bottom),
                    value: value_rect,
                    text: label,
                    value_text: value,
                    checked: selected,
                    radio: true,
                    enabled: true,
                });
                y += h + gap;
            }
            Row::Pill { options, selected } => {
                let pad = px(4.0, s);
                let opt_gap = px(3.0, s);
                let opt_h = px(26.0, s);
                let h = px(34.0, s);
                let font = fonts.get(FontRole::Body11_5Med);
                let count = options.len().max(1);
                let avail = (content.width() - pad * 2 - opt_gap * (count as i32 - 1)).max(1);
                let natural: Vec<i32> = options
                    .iter()
                    .map(|(label, _)| (measure_text_width(dc, font, label) + px(22.0, s)).max(px(56.0, s)))
                    .collect();
                let total: i32 = natural.iter().sum();
                let cell = (avail / count as i32).max(px(20.0, s));
                let widths: Vec<i32> = if total > avail {
                    vec![cell; count]
                } else {
                    natural
                };
                let group_w = (pad * 2 + widths.iter().sum::<i32>() + opt_gap * (count as i32 - 1))
                    .min(content.width());
                let rect = RectPx::from_xywh(content.left, y, group_w, h);
                let mut laid = Vec::with_capacity(count);
                let mut x = rect.left + pad;
                for (i, (label, id)) in options.into_iter().enumerate() {
                    let w = widths.get(i).copied().unwrap_or(cell);
                    let r = RectPx::from_xywh(x, rect.top + (h - opt_h) / 2, w, opt_h);
                    x += w + opt_gap;
                    laid.push((id, r, label, i == selected));
                }
                rows.push(RowLayout::Pill { rect, options: laid });
                y += h + gap;
            }
            Row::Slider {
                id,
                label,
                value,
                min,
                max,
                step,
                unit,
            } => {
                let h = px(64.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let label_rect = RectPx::new(
                    rect.left + px(4.0, s),
                    rect.top + px(8.0, s),
                    rect.right - px(96.0, s),
                    rect.top + px(28.0, s),
                );
                let value_rect = RectPx::new(
                    rect.right - px(92.0, s),
                    rect.top + px(8.0, s),
                    rect.right - px(4.0, s),
                    rect.top + px(28.0, s),
                );
                let track = RectPx::from_xywh(
                    rect.left + px(8.0, s),
                    rect.bottom - px(22.0, s),
                    rect.width() - px(16.0, s),
                    px(6.0, s),
                );
                rows.push(RowLayout::Slider {
                    id,
                    rect,
                    track,
                    label: label_rect,
                    value_rect,
                    text: label,
                    value,
                    unit,
                    min,
                    max,
                    step,
                });
                y += h + gap;
            }
            Row::Action {
                id,
                label,
                danger,
                enabled,
            } => {
                let h = px(44.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let label_rect = RectPx::new(
                    rect.left + px(8.0, s),
                    rect.top,
                    rect.right - px(8.0, s),
                    rect.bottom,
                );
                rows.push(RowLayout::Action {
                    id,
                    rect,
                    label: label_rect,
                    text: label,
                    danger,
                    enabled,
                });
                y += h + gap;
            }
            Row::Shortcut {
                id,
                label,
                hint,
                keys,
                active,
                capturing,
            } => {
                let h = px(48.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                let pad_x = px(10.0, s);
                let key_h = px(28.0, s);
                let key_top = rect.top + (h - key_h) / 2;
                let key_pad = px(12.0, s);
                let min_key_w = px(32.0, s);
                let plus_w = px(18.0, s);
                let key_font = fonts.get(FontRole::Body11_5Semi);
                let avail = (rect.width() - pad_x * 2).max(px(80.0, s));
                let mut widths: Vec<i32> = keys
                    .iter()
                    .map(|key| (measure_text_width(dc, key_font, key) + key_pad * 2).max(min_key_w))
                    .collect();
                let mut total: i32 = widths.iter().sum::<i32>()
                    + plus_w * keys.len().saturating_sub(1) as i32;
                if total > avail && !widths.is_empty() {
                    let count = widths.len() as i32;
                    let plus_total = plus_w * (count - 1);
                    let each = ((avail - plus_total) / count).max(px(14.0, s));
                    widths.fill(each);
                    total = each * count + plus_total;
                }
                let hint_w = if hint.is_empty() {
                    0
                } else {
                    measure_text_width(dc, fonts.get(FontRole::Body11_5Reg), &hint) + px(14.0, s)
                };
                let key_x = rect.right - pad_x - total;
                let hint_right = key_x - px(10.0, s);
                let hint_rect = RectPx::new(
                    (hint_right - hint_w).max(rect.left + pad_x),
                    rect.top,
                    hint_right.max(rect.left + pad_x),
                    rect.bottom,
                );
                let label_right = if hint_w > 0 {
                    hint_rect.left - px(8.0, s)
                } else {
                    key_x - px(16.0, s)
                };
                let label_rect = RectPx::new(
                    rect.left + pad_x,
                    rect.top,
                    label_right.max(rect.left + pad_x + px(40.0, s)),
                    rect.bottom,
                );
                let mut laid = Vec::new();
                let mut x = key_x;
                for (key, w) in keys.into_iter().zip(widths) {
                    laid.push((RectPx::from_xywh(x, key_top, w, key_h), key));
                    x += w + plus_w;
                }
                rows.push(RowLayout::Shortcut {
                    id,
                    rect,
                    label_rect,
                    hint_rect,
                    label,
                    hint,
                    keys: laid,
                    active,
                    capturing,
                });
                y += h + gap;
            }
            Row::AudioCard {
                id,
                flow,
                title,
                is_default,
                is_comms,
                show_comms,
                volume,
                muted,
                disabled,
                enhancements_disabled,
                keep_alive,
                pinned,
                auto_disable_unused,
                listen_enabled,
                listen_target,
                listen_has_target,
            } => {
                let pad_x = px(12.0, s);
                let inner_l = content.left + pad_x;
                let inner_r = content.right - pad_x;
                let card_h = px(70.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), card_h);

                let pill_h = px(18.0, s);
                let pill_gap = px(4.0, s);
                let pill_font = fonts.get(FontRole::Sub10_5Med);
                let def_w = measure_text_width(dc, pill_font, "Default") + px(12.0, s);
                let comms_w = measure_text_width(dc, pill_font, "Comms") + px(12.0, s);
                let pill_y = rect.top + px(7.0, s);
                let (default_pill, comms_pill) = if show_comms {
                    let comms = RectPx::from_xywh(inner_r - comms_w, pill_y, comms_w, pill_h);
                    let def = RectPx::from_xywh(
                        comms.left - pill_gap - def_w,
                        pill_y,
                        def_w,
                        pill_h,
                    );
                    (def, Some(comms))
                } else {
                    (RectPx::from_xywh(inner_r - def_w, pill_y, def_w, pill_h), None)
                };
                let title_rect = RectPx::new(
                    inner_l,
                    rect.top + px(7.0, s),
                    (default_pill.left - px(8.0, s)).max(inner_l),
                    rect.top + px(25.0, s),
                );

                let slider_y = rect.top + px(28.0, s);
                let slider_h = px(16.0, s);
                let mute_btn = RectPx::from_xywh(inner_l, slider_y, px(22.0, s), slider_h);
                let pct_w = px(48.0, s);
                let pct_rect =
                    RectPx::new(inner_r - pct_w, slider_y, inner_r, slider_y + slider_h);
                let track_l = inner_l + px(26.0, s);
                let track_r = (inner_r - pct_w - px(8.0, s)).max(track_l + px(40.0, s));
                let slider = RectPx::new(track_l, slider_y, track_r, slider_y + slider_h);

                let row_y = rect.top + px(48.0, s);
                let row_h = px(16.0, s);
                let sw_w = px(22.0, s);
                let sw_h = px(12.0, s);
                let sw_y = row_y + (row_h - sw_h) / 2;
                let sw_gap = px(5.0, s);
                let item_gap = px(10.0, s);
                let label_font = fonts.get(FontRole::Body11Med);
                let pin_w =
                    (measure_text_width(dc, fonts.get(FontRole::Sub10_5Med), "Pinned") + px(16.0, s))
                        .max(px(46.0, s));
                let pin_btn =
                    RectPx::from_xywh(inner_r - pin_w, row_y, pin_w, row_h);

                let mut switches = Vec::new();
                let mut x = inner_l;
                let add_switch =
                    |switches: &mut Vec<AudioSwitchLayout>,
                     x: &mut i32,
                     id: Id,
                     text: &str,
                     checked: bool,
                     enabled: bool| {
                        let tw = measure_text_width(dc, label_font, text);
                        let w = sw_w + sw_gap + tw;
                        let switch_rect = RectPx::from_xywh(*x, sw_y, sw_w, sw_h);
                        let label_rect = RectPx::new(
                            switch_rect.right + sw_gap,
                            row_y,
                            switch_rect.right + sw_gap + tw,
                            row_y + row_h,
                        );
                        switches.push(AudioSwitchLayout {
                            id,
                            rect: RectPx::new(*x, row_y, *x + w, row_y + row_h),
                            switch_rect,
                            label_rect,
                            text: text.to_string(),
                            checked,
                            enabled,
                        });
                        *x += w + item_gap;
                    };
                add_switch(
                    &mut switches,
                    &mut x,
                    Id::AudioEnhancements(id.clone()),
                    "Enhancements off",
                    enhancements_disabled,
                    true,
                );
                add_switch(
                    &mut switches,
                    &mut x,
                    Id::AudioDisabled(id.clone()),
                    "Disabled",
                    disabled,
                    !auto_disable_unused,
                );
                if flow == DeviceFlow::Output {
                    add_switch(
                        &mut switches,
                        &mut x,
                        Id::AudioKeepAlive(id.clone()),
                        "Keep awake",
                        keep_alive,
                        true,
                    );
                }
                if flow == DeviceFlow::Input {
                    add_switch(
                        &mut switches,
                        &mut x,
                        Id::AudioListenEnabled(id.clone()),
                        "Listen",
                        listen_enabled,
                        true,
                    );
                }
                let target_btn = if flow == DeviceFlow::Input {
                    let max_right = pin_btn.left - px(8.0, s);
                    let avail = max_right - x;
                    if avail >= px(48.0, s) {
                        let desired = measure_text_width(
                            dc,
                            fonts.get(FontRole::Sub10_5Med),
                            &format!("Target: {listen_target}"),
                        ) + px(14.0, s);
                        let w = desired.min(avail);
                        Some(RectPx::from_xywh(x, row_y, w, row_h))
                    } else {
                        None
                    }
                } else {
                    None
                };

                rows.push(RowLayout::AudioCard(AudioCardLayout {
                    device_id: id,
                    flow,
                    rect,
                    title_rect,
                    title,
                    default_pill,
                    comms_pill,
                    default_active: is_default,
                    comms_active: is_comms,
                    slider,
                    volume,
                    muted,
                    disabled,
                    mute_btn,
                    pct_rect,
                    switches,
                    pin_btn,
                    pinned,
                    target_btn,
                    target_text: format!("Target: {listen_target}"),
                    target_has: listen_has_target,
                }));
                y += card_h + px(4.0, s);
            }
            Row::Note(text) => {
                let h = px(48.0, s);
                let rect = RectPx::from_xywh(content.left, y, content.width(), h);
                rows.push(RowLayout::Note {
                    rect: RectPx::new(
                        rect.left + px(4.0, s),
                        rect.top + px(4.0, s),
                        rect.right - px(4.0, s),
                        rect.bottom,
                    ),
                    text,
                });
                y += h + gap;
            }
        }
    }
    (rows, y)
}

// ---------------------------------------------------------------- rows

fn page_rows(page: Page, capturing_shortcut: Option<ShortcutTarget>) -> Vec<Row> {
    match page {
        Page::Sensors => sensors_page(),
        Page::Display => display_page(),
        Page::Alerts => alerts_page(),
        Page::Devices => devices_page(),
        Page::AudioGeneral => audio_general_page(capturing_shortcut),
        Page::AudioOutput => audio_devices_page(DeviceFlow::Output),
        Page::AudioInput => audio_devices_page(DeviceFlow::Input),
        Page::AudioProfile => audio_profile_page(),
        Page::AudioSettings => audio_settings_page(),
        Page::Overlay => overlay_page(),
        Page::General => general_page(),
    }
}

fn overlay_page() -> Vec<Row> {
    let s = crate::overlay::settings();
    let placed = crate::overlay::place().is_some() || crate::overlay::is_moving();
    let position = if placed {
        2
    } else if s.corner == 0 {
        0
    } else {
        1
    };
    vec![
        Row::Section("GAME OVERLAY".to_string()),
        Row::Toggle {
            id: Id::OverlayOn,
            label: "Show over games".to_string(),
            value: None,
            checked: s.on,
            enabled: true,
        },
        Row::Action {
            id: Id::OverlayPreview,
            label: "Preview for a few seconds".to_string(),
            danger: false,
            enabled: true,
        },
        Row::Section("POSITION".to_string()),
        Row::Pill {
            options: vec![
                ("Top left", Id::OverlayTopLeft),
                ("Top right", Id::OverlayTopRight),
                ("Custom", Id::OverlayMove),
            ],
            selected: position,
        },
        Row::Note(
            "Custom starts move mode: drag the overlay where you want it, then right-click or double-click to finish."
                .to_string(),
        ),
        Row::Section("WHEN".to_string()),
        Row::Pill {
            options: vec![
                ("Full-screen games", Id::OverlayFullscreen),
                ("Always on top", Id::OverlayAlways),
            ],
            selected: s.when as usize,
        },
        Row::Section("LOOK".to_string()),
        Row::Pill {
            options: vec![
                ("Small", Id::OverlaySize(0)),
                ("Normal", Id::OverlaySize(1)),
                ("Large", Id::OverlaySize(2)),
            ],
            selected: s.size as usize,
        },
        Row::Slider {
            id: Id::OverlayOpacity,
            label: "Background opacity (0 = outline only)".to_string(),
            value: i32::from(s.opacity),
            min: 0,
            max: 100,
            step: 10,
            unit: "%",
        },
        Row::Toggle {
            id: Id::OverlayHideCapture,
            label: "Hide from screenshots and streams".to_string(),
            value: None,
            checked: s.hide_capture,
            enabled: true,
        },
        Row::Section("WHAT IT SHOWS".to_string()),
        Row::Toggle {
            id: Id::OverlayNames,
            label: "Device names".to_string(),
            value: None,
            checked: s.names,
            enabled: true,
        },
        Row::Toggle {
            id: Id::OverlayLowOnly,
            label: "Only devices with a low battery".to_string(),
            value: None,
            checked: s.low_only,
            enabled: true,
        },
        Row::Section("SYSTEM STATS".to_string()),
    ]
    .into_iter()
    .chain(
        crate::overlay::STAT_NAMES
            .iter()
            .map(|(label, bit)| Row::Toggle {
                id: Id::OverlayStat(*bit),
                label: (*label).to_string(),
                value: overlay_stat_value(raw_snapshot().as_ref(), *bit),
                checked: s.stats & bit != 0,
                enabled: true,
            }),
    )
    .collect()
}

fn overlay_stat_value(snap: Option<&sysmonitor::Snapshot>, bit: u32) -> Option<String> {
    use crate::overlay::{STAT_CPU, STAT_CPU_TEMP, STAT_GPU, STAT_GPU_TEMP, STAT_RAM, STAT_SSD_TEMP, STAT_VRAM};
    let snap = snap?;
    let pct = |v: f64| format!("{v:.0}%");
    let temp = |v: f64| format!("{v:.0} \u{b0}C");
    match bit {
        STAT_CPU => snap.cpu_pct.map(pct),
        STAT_CPU_TEMP => snap.cpu_temp.map(temp),
        STAT_GPU => snap.gpus.first().and_then(|g| g.pct).map(pct),
        STAT_GPU_TEMP => snap.gpus.first().and_then(|g| g.temp).map(temp),
        STAT_VRAM => snap.gpus.first().and_then(|g| g.vram_pct).map(pct),
        STAT_RAM => snap.ram_pct.map(pct),
        STAT_SSD_TEMP => snap.disk_temp.map(temp),
        _ => None,
    }
}

fn sensors_page() -> Vec<Row> {
    let snap = sys_snapshot().unwrap_or_default();
    let mask = settings::sensor_mask();
    let hidden_gpu = settings::hidden_gpu_sensors();
    let multi = snap.gpus.len() > 1;
    let mut rows = vec![Row::Section("PRESETS".to_string())];

    for (i, (name, _, _, _)) in menu::PRESETS.iter().enumerate() {
        rows.push(Row::Action {
            id: Id::Preset(i),
            label: name.to_string(),
            danger: false,
            enabled: true,
        });
    }

    let mut system = vec![Row::Section("SYSTEM".to_string())];
    for (i, (name, bit)) in sysmonitor::SENSOR_NAMES.iter().enumerate() {
        let value = match *bit {
            sysmonitor::BIT_CPU => snap.cpu_pct.map(|v| format!("{v:.0}%")),
            sysmonitor::BIT_CPU_TEMP => snap.cpu_temp.map(|v| format!("{v:.0} \u{b0}C")),
            sysmonitor::BIT_RAM => snap.ram_pct.map(|v| format!("{v:.0}%")),
            sysmonitor::BIT_DISK_TEMP => snap.disk_temp.map(|v| format!("{v:.0} \u{b0}C")),
            _ => None,
        };
        system.push(Row::Toggle {
            id: Id::Sensor(i),
            label: (*name).to_string(),
            value,
            checked: mask & bit != 0,
            enabled: true,
        });
    }

    let mut graphics = vec![Row::Section("GRAPHICS".to_string())];
    for (i, gpu) in snap.gpus.iter().enumerate() {
        let prefix = if multi {
            format!("GPU {} ", i + 1)
        } else {
            "GPU ".to_string()
        };
        graphics.push(Row::Toggle {
            id: Id::GpuUsage(i),
            label: format!("{prefix}usage"),
            value: gpu.pct.map(|v| format!("{v:.0}%")),
            checked: !hidden_gpu.iter().any(|h| h == &format!("gpu{i}")),
            enabled: true,
        });
        graphics.push(Row::Toggle {
            id: Id::GpuTemp(i),
            label: format!("{prefix}temperature"),
            value: gpu.temp.map(|v| format!("{v:.0} \u{b0}C")),
            checked: !hidden_gpu.iter().any(|h| h == &format!("gputemp{i}")),
            enabled: true,
        });
        graphics.push(Row::Toggle {
            id: Id::GpuVram(i),
            label: if multi {
                format!("VRAM {}", i + 1)
            } else {
                "VRAM".to_string()
            },
            value: Some(format!("{:.1} / {:.0} GB", gpu.vram_used_gb, gpu.vram_total_gb)),
            checked: !hidden_gpu.iter().any(|h| h == &format!("vram{i}")),
            enabled: true,
        });
    }

    if snap.gpus.is_empty() {
        rows.append(&mut system);
    } else {
        rows.push(Row::Split {
            left: system,
            right: graphics,
        });
    }

    rows
}

fn display_page() -> Vec<Row> {
    let icon_mask = settings::icon_mask();
    let bit = |index: usize| sysmonitor::ICON_NAMES.get(index).map(|(_, bit)| *bit).unwrap_or(0);
    let entry = |index: usize, glyph: &'static str, label: &str| Row::IconCheck {
        id: Id::Icon(index),
        glyph,
        label: label.to_string(),
        checked: icon_mask & bit(index) != 0,
    };
    // Same glyphs the widget draws on the taskbar (Segoe Fluent Icons).
    let mut rows = vec![
        Row::Section("ICONS".to_string()),
        Row::Split {
            left: vec![
                entry(0, "\u{E9D9}", "CPU"),
                entry(2, "\u{EEA0}", "RAM"),
                entry(4, "\u{EDA2}", "SSD"),
            ],
            right: vec![
                entry(1, "\u{E950}", "GPU"),
                entry(3, "\u{E964}", "VRAM"),
            ],
        },
    ];

    rows.push(Row::Section("REFRESH RATE".to_string()));
    let interval = settings::refresh_interval_ms();
    let selected = match interval {
        1000 => 0,
        5000 => 2,
        _ => 1,
    };
    rows.push(Row::Pill {
        options: vec![
            ("1 second", Id::Interval(1000)),
            ("2 seconds", Id::Interval(2000)),
            ("5 seconds", Id::Interval(5000)),
        ],
        selected,
    });

    let screens = unsafe { super::screens() };
    rows.push(Row::Section("SCREEN".to_string()));
    if screens.is_empty() {
        rows.push(Row::Note("No taskbar found.".to_string()));
    } else {
        let current = settings::screen();
        let selected = if screens.iter().any(|(number, _)| *number == current) {
            current
        } else {
            screens
                .iter()
                .find(|(_, primary)| *primary)
                .map(|(number, _)| *number)
                .unwrap_or(0)
        };
        for (number, primary) in screens {
            rows.push(Row::Radio {
                id: Id::Screen(number),
                label: format!("Screen {number}"),
                value: primary.then(|| "primary".to_string()),
                selected: number == selected,
            });
        }
    }

    rows.push(Row::Section("POSITION".to_string()));
    rows.push(Row::Slider {
        id: Id::Offset,
        label: "Offset".to_string(),
        value: settings::widget_offset(),
        min: -800,
        max: 800,
        step: 16,
        unit: " px",
    });
    let offset = settings::widget_offset();
    rows.push(Row::Action {
        id: Id::OffsetReset,
        label: "Reset offset".to_string(),
        danger: false,
        enabled: offset != 0,
    });

    rows.push(Row::Section("SPACING".to_string()));
    rows.push(Row::Slider {
        id: Id::Spacing,
        label: "Gaps between readings".to_string(),
        value: settings::widget_spacing(),
        min: settings::SPACING_MIN,
        max: settings::SPACING_MAX,
        step: 10,
        unit: "%",
    });

    rows
}

fn alerts_page() -> Vec<Row> {
    vec![
        Row::Section("LOW BATTERY".to_string()),
        Row::Toggle {
            id: Id::LowBattery,
            label: "Low battery alerts".to_string(),
            value: None,
            checked: settings::alerts_enabled(),
            enabled: true,
        },
        Row::Section("TEMPERATURE ALERTS".to_string()),
        Row::Slider {
            id: Id::CpuThreshold,
            label: "CPU alert threshold".to_string(),
            value: settings::cpu_alert_threshold() as i32,
            min: 60,
            max: 95,
            step: 5,
            unit: " \u{b0}C",
        },
        Row::Slider {
            id: Id::GpuThreshold,
            label: "GPU alert threshold".to_string(),
            value: settings::gpu_alert_threshold() as i32,
            min: 60,
            max: 95,
            step: 5,
            unit: " \u{b0}C",
        },
        Row::Note(
            "Alerts fire once when the reading crosses the threshold, and re-arm after it drops 5 \u{b0}C."
                .to_string(),
        ),
    ]
}

fn devices_page() -> Vec<Row> {
    let hidden = settings::hidden_devices();
    let devices = readings();
    let mut rows = vec![Row::Section("SHOWN ON THE TASKBAR".to_string())];
    if devices.is_empty() {
        rows.push(Row::Note("No devices found.".to_string()));
        return rows;
    }
    for device in devices {
        rows.push(Row::Device {
            id: device.id.clone(),
            name: device.name,
            status: device.status.to_string(),
            checked: !hidden.contains(&device.id),
        });
    }
    rows.push(Row::Note(
        "Use the pencil to rename a device; leave the name blank to restore the original."
            .to_string(),
    ));
    rows
}

fn audio_state() -> Option<AppState> {
    crate::audio::engine().map(|engine| engine.snapshot())
}

fn shortcut_row(
    id: Id,
    label: &str,
    shortcut: Option<(u32, u32)>,
    capturing: bool,
) -> Row {
    let parts = crate::hotkey::shortcut_parts(shortcut);
    let (keys, active, hint) = if capturing {
        (vec!["Press a key...".to_string()], true, "Esc removes")
    } else if parts.is_empty() {
        (vec!["Not set".to_string()], false, "")
    } else {
        (parts, true, "")
    };
    Row::Shortcut {
        id,
        label: label.to_string(),
        hint: hint.to_string(),
        keys,
        active,
        capturing,
    }
}

fn audio_general_page(capturing_shortcut: Option<ShortcutTarget>) -> Vec<Row> {
    let state = audio_state();
    let mut rows = vec![Row::Section("MICROPHONE".to_string())];
    if let Some(state) = &state {
        let mic = state.device(&state.roles.default_input_id);
        rows.push(Row::Toggle {
            id: Id::AudioMic,
            label: "Mute microphone".to_string(),
            value: mic.map(|d| d.name.clone()),
            checked: mic.is_some_and(|d| d.muted),
            enabled: mic.is_some(),
        });
    } else {
        rows.push(Row::Note("The audio engine is not running.".to_string()));
    }
    rows.push(Row::Toggle {
        id: Id::ShowMic,
        label: "Show microphone in the widget".to_string(),
        value: None,
        checked: settings::show_mic(),
        enabled: true,
    });
    rows.push(Row::Section("PLAYBACK".to_string()));
    if let Some(state) = &state {
        let output = state.device(&state.roles.default_output_id);
        rows.push(Row::Toggle {
            id: Id::AudioMuteOutput,
            label: "Mute audio".to_string(),
            value: output.map(|d| d.name.clone()),
            checked: state.are_active_outputs_muted(),
            enabled: output.is_some(),
        });
    } else {
        rows.push(Row::Note("The audio engine is not running.".to_string()));
    }
    rows.push(Row::Toggle {
        id: Id::ShowVolume,
        label: "Show volume in the widget".to_string(),
        value: None,
        checked: settings::show_volume(),
        enabled: true,
    });
    rows.push(Row::Section("SHORTCUTS".to_string()));
    rows.push(shortcut_row(
        Id::MuteShortcut,
        "Mute microphone shortcut",
        settings::mute_shortcut(),
        capturing_shortcut == Some(ShortcutTarget::Microphone),
    ));
    rows.push(Row::Note(
        "System-wide. The same key as Discord's mute toggles both; clicking the mic sends it too."
            .to_string(),
    ));
    rows.push(shortcut_row(
        Id::AudioMuteShortcut,
        "Mute audio shortcut",
        settings::audio_mute_shortcut(),
        capturing_shortcut == Some(ShortcutTarget::Audio),
    ));
    rows.push(Row::Note(
        "Toggles mute on the active default and communications outputs.".to_string(),
    ));
    rows.push(Row::Section("MUTE SOUND".to_string()));
    rows.push(Row::Pill {
        options: crate::sound::NAMES
            .iter()
            .enumerate()
            .map(|(i, name)| (*name, Id::MuteSound(i as u32)))
            .collect(),
        selected: settings::mute_sound() as usize,
    });
    rows.push(Row::Slider {
        id: Id::MuteVolume,
        label: "Sound volume".to_string(),
        value: settings::mute_volume(),
        min: crate::sound::VOLUME_MIN,
        max: crate::sound::VOLUME_MAX,
        step: 5,
        unit: "%",
    });
    rows
}

fn audio_devices_page(flow: DeviceFlow) -> Vec<Row> {
    let Some(state) = audio_state() else {
        return vec![Row::Note("The audio engine is not running.".to_string())];
    };
    let devices: Vec<_> = state.devices.iter().filter(|d| d.flow == flow).collect();
    if devices.is_empty() {
        return vec![Row::Note("No audio devices found.".to_string())];
    }
    let is_output = flow == DeviceFlow::Output;
    let card = |dev: &crate::audio::model::AudioDevice| {
        let title = if dev.subtitle.is_empty() {
            dev.name.clone()
        } else {
            format!("{}  \u{00b7}  {}", dev.name, dev.subtitle)
        };
        let listen = dev.listen.clone().unwrap_or_default();
        Row::AudioCard {
            id: dev.id.clone(),
            flow,
            title,
            is_default: state.is_default(dev),
            is_comms: state.is_comms(dev),
            show_comms: state.separate_comms_role,
            volume: i32::from(dev.volume.min(100)),
            muted: dev.muted,
            disabled: dev.disabled,
            enhancements_disabled: state.are_enhancements_disabled(dev),
            keep_alive: dev.keep_alive,
            pinned: dev.pinned,
            auto_disable_unused: state.auto_disable_unused_devices,
            listen_enabled: listen.enabled,
            listen_target: state.listen_target_label(listen.target_device_id.as_deref()),
            listen_has_target: listen.target_device_id.is_some(),
        }
    };
    let active: Vec<_> = devices.iter().copied().filter(|d| !d.disabled).collect();
    let disabled: Vec<_> = devices.iter().copied().filter(|d| d.disabled).collect();
    let mut rows = vec![Row::Section(if is_output {
        "OUTPUT DEVICES".to_string()
    } else {
        "INPUT DEVICES".to_string()
    })];
    if active.is_empty() {
        rows.push(Row::Note("No active devices.".to_string()));
    }
    for dev in active {
        rows.push(card(dev));
    }
    if !disabled.is_empty() {
        rows.push(Row::Section("DISABLED".to_string()));
        for dev in disabled {
            rows.push(card(dev));
        }
    }
    rows
}

fn audio_profile_page() -> Vec<Row> {
    let Some(state) = audio_state() else {
        return vec![Row::Note("The audio engine is not running.".to_string())];
    };
    let mut rows = vec![Row::Section("SAVED PROFILES".to_string())];
    if state.profiles.is_empty() {
        rows.push(Row::Note(
            "No profiles yet. Save the current setup below.".to_string(),
        ));
    }
    for profile in &state.profiles {
        let active = state.active_profile_id.as_deref() == Some(profile.id.as_str());
        let label = if active {
            format!("{} (active)", profile.name)
        } else {
            profile.name.clone()
        };
        rows.push(Row::Split {
            left: vec![Row::Action {
                id: Id::AudioProfileApply(profile.id.clone()),
                label,
                danger: false,
                enabled: true,
            }],
            right: vec![Row::Action {
                id: Id::AudioProfileDelete(profile.id.clone()),
                label: "Delete".to_string(),
                danger: true,
                enabled: true,
            }],
        });
    }
    rows.push(Row::Section("SAVE CURRENT SETUP".to_string()));
    rows.push(Row::Action {
        id: Id::AudioSaveProfile,
        label: format!("Save as Profile {}", state.profiles.len() + 1),
        danger: false,
        enabled: true,
    });
    rows.push(Row::Note(
        "Profiles store default devices, volumes, mutes, pins, enhancements and listen routing."
            .to_string(),
    ));
    rows
}

fn audio_settings_page() -> Vec<Row> {
    let Some(state) = audio_state() else {
        return vec![Row::Note("The audio engine is not running.".to_string())];
    };
    let mut rows = vec![
        Row::Section("DEFAULTS".to_string()),
        Row::Toggle {
            id: Id::AudioLock,
            label: "Lock default devices".to_string(),
            value: None,
            checked: state.lock_enabled,
            enabled: true,
        },
        Row::Toggle {
            id: Id::AudioSeparate,
            label: "Separate Default & Communications".to_string(),
            value: None,
            checked: state.separate_comms_role,
            enabled: true,
        },
        Row::Section("AUTOMATION".to_string()),
        Row::Toggle {
            id: Id::AudioAutoEnh,
            label: "Automatically disable enhancements".to_string(),
            value: None,
            checked: state.auto_disable_enhancements,
            enabled: true,
        },
    ];
    if !state.auto_disable_enhancements {
        rows.push(Row::Action {
            id: Id::AudioReenableEnhancements,
            label: "Re-enable enhancements".to_string(),
            danger: false,
            enabled: true,
        });
    }
    rows.push(Row::Toggle {
        id: Id::AudioAutoUnused,
        label: "Automatically disable unused devices".to_string(),
        value: None,
        checked: state.auto_disable_unused_devices,
        enabled: true,
    });
    if !state.auto_disable_unused_devices {
        rows.push(Row::Action {
            id: Id::AudioReenableAll,
            label: "Re-enable all devices".to_string(),
            danger: false,
            enabled: true,
        });
    }
    rows.push(Row::Section("TOOLS".to_string()));
    rows.push(Row::Action {
        id: Id::AudioRestartService,
        label: "Restart Windows audio service".to_string(),
        danger: false,
        enabled: true,
    });
    rows.push(Row::Note(
        "Volumes, profiles, pins, listen routing and per-device controls live in the Audio Output, Audio Input and Audio Profile pages."
            .to_string(),
    ));
    rows
}

fn general_page() -> Vec<Row> {
    let mut rows = vec![
        Row::Section("STARTUP".to_string()),
        Row::Toggle {
            id: Id::Autostart,
            label: "Start with Windows".to_string(),
            value: None,
            checked: settings::autostart_enabled(),
            enabled: true,
        },
        Row::Section("UPDATES".to_string()),
        Row::Action {
            id: Id::Update,
            label: match update::available() {
                Some(version) => format!("Update to v{version}"),
                None => "Check for updates".to_string(),
            },
            danger: false,
            enabled: true,
        },
        Row::Section("TOOLS".to_string()),
        Row::Action {
            id: Id::Refresh,
            label: "Refresh devices now".to_string(),
            danger: false,
            enabled: true,
        },
        Row::Action {
            id: Id::History,
            label: "Show usage history graph".to_string(),
            danger: false,
            enabled: true,
        },
        Row::Action {
            id: Id::Diagnostics,
            label: "Copy diagnostics".to_string(),
            danger: false,
            enabled: true,
        },
        Row::Action {
            id: Id::Probe,
            label: "Probe an unsupported device (60 s)".to_string(),
            danger: false,
            enabled: !menu::probing(),
        },
    ];
    if sys_snapshot().is_some_and(|s| s.cpu_temp.is_none())
        && settings::sensor_mask() & sysmonitor::BIT_CPU_TEMP != 0
    {
        rows.push(Row::Action {
            id: Id::Pawnio,
            label: "Install CPU temperature driver".to_string(),
            danger: false,
            enabled: true,
        });
    }
    rows.push(Row::Section("APP".to_string()));
    rows.push(Row::Action {
        id: Id::ClassicMenu,
        label: "Classic menu".to_string(),
        danger: false,
        enabled: true,
    });
    rows.push(Row::Action {
        id: Id::Exit,
        label: "Exit SETTMetter".to_string(),
        danger: true,
        enabled: true,
    });
    rows.push(Row::Note(format!(
        "SETTMetter {} \u{b7} {}",
        env!("CARGO_PKG_VERSION"),
        settings::windows_version()
    )));
    rows
}

// ---------------------------------------------------------------- interaction

impl Data {
    fn apply_slider(&mut self, id: &Id, x: i32) {
        let params = self.rows.iter().find_map(|row| match row {
            RowLayout::Slider {
                id: row_id,
                track,
                min,
                max,
                step,
                ..
            } if row_id == id => Some((*track, *min, *max, *step)),
            RowLayout::AudioCard(card)
                if matches!(id, Id::AudioVolume(device_id) if device_id == &card.device_id) =>
            {
                Some((card.slider, 0, 100, 1))
            }
            _ => None,
        });
        let Some((track, min, max, step)) = params else {
            return;
        };
        let value = slider_value(x, track, min, max, step);
        match id {
            Id::CpuThreshold => {
                if settings::cpu_alert_threshold() != value as u32 {
                    settings::set_cpu_alert_threshold(value as u32);
                }
            }
            Id::GpuThreshold => {
                if settings::gpu_alert_threshold() != value as u32 {
                    settings::set_gpu_alert_threshold(value as u32);
                }
            }
            Id::Offset if settings::widget_offset() != value => {
                settings::set_widget_offset(value);
                unsafe { super::place() };
            }
            Id::Spacing if settings::widget_spacing() != value => {
                settings::set_widget_spacing(value);
                unsafe { redraw() };
            }
            Id::MuteVolume if settings::mute_volume() != value => {
                settings::set_mute_volume(value);
            }
            Id::OverlayOpacity => {
                crate::overlay::set_opacity(value.clamp(0, 100) as u8);
            }
            Id::AudioVolume(device_id) => {
                if let Some(engine) = crate::audio::engine() {
                    let state = engine.snapshot();
                    if let Some(dev) = state.device(device_id) {
                        let volume = value.clamp(0, 100) as u8;
                        if dev.muted && volume > 0 {
                            engine.apply_action(AppAction::SetMute {
                                device_id: device_id.clone(),
                                muted: false,
                            });
                        }
                        if dev.volume.min(100) != volume {
                            engine.apply_action(AppAction::SetVolume {
                                device_id: device_id.clone(),
                                volume,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
        self.relayout();
    }
}

impl Data {
    fn device_row_contains(&self, id: &str, x: i32, y: i32) -> bool {
        self.rows.iter().any(|row| {
            matches!(row, RowLayout::Device { id: rid, rect, .. } if rid == id && rect.contains(x, y))
        })
    }

    fn begin_rename(&mut self, id: String) {
        let current = readings()
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.name)
            .unwrap_or_default();
        self.edit_text = current;
        self.edit_selected_all = true;
        self.pending_high_surrogate = None;
        self.editing_device = Some(id);
    }

    fn cancel_rename(&mut self) {
        self.editing_device = None;
        self.edit_text.clear();
        self.edit_selected_all = false;
        self.pending_high_surrogate = None;
    }

    fn commit_rename(&mut self) {
        let Some(id) = self.editing_device.take() else { return };
        let name = self.edit_text.trim();
        let value = (!name.is_empty()).then_some(name);
        settings::set_device_name(&id, value);
        self.edit_text.clear();
        self.edit_selected_all = false;
        self.pending_high_surrogate = None;
        unsafe { redraw() };
    }

    fn edit_key(&mut self, vk: u16) -> bool {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        match vk {
            v if v == VK_ESCAPE.0 => self.cancel_rename(),
            v if v == VK_RETURN.0 => self.commit_rename(),
            v if v == VK_BACK.0 => {
                if self.edit_selected_all {
                    self.edit_text.clear();
                } else {
                    self.edit_text.pop();
                }
                self.edit_selected_all = false;
            }
            v if ctrl && v == 0x41 => {
                if !self.edit_text.is_empty() {
                    self.edit_selected_all = true;
                }
            }
            v if ctrl && v == VK_DELETE.0 => {
                if self.edit_selected_all {
                    self.edit_text.clear();
                    self.edit_selected_all = false;
                }
            }
            _ => return false,
        }
        true
    }

    fn edit_char(&mut self, code_unit: u16) {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
        if ctrl || alt {
            self.pending_high_surrogate = None;
            return;
        }
        let ch = if (0xD800..=0xDBFF).contains(&code_unit) {
            self.pending_high_surrogate = Some(code_unit);
            return;
        } else if (0xDC00..=0xDFFF).contains(&code_unit) {
            let Some(high) = self.pending_high_surrogate.take() else { return };
            let point = 0x10000 + (((u32::from(high) - 0xD800) << 10) | (u32::from(code_unit) - 0xDC00));
            let Some(ch) = char::from_u32(point) else { return };
            ch
        } else {
            self.pending_high_surrogate = None;
            let Some(ch) = char::from_u32(u32::from(code_unit)) else { return };
            ch
        };
        if ch.is_control() {
            return;
        }
        if self.edit_selected_all {
            self.edit_text.clear();
            self.edit_selected_all = false;
        }
        if self.edit_text.chars().count() < settings::DEVICE_NAME_MAX {
            self.edit_text.push(ch);
        }
    }
}

fn slider_value(x: i32, track: RectPx, min: i32, max: i32, step: i32) -> i32 {
    let width = track.width().max(1);
    let t = f32::from((x - track.left).clamp(0, width) as i16) / width as f32;
    let raw = min as f32 + t * (max - min) as f32;
    let steps = ((raw - min as f32) / step as f32).round() as i32;
    (min + steps * step).clamp(min, max)
}

fn activate(data: &mut Data, id: Id) -> bool {
    let controller = data.controller;
    if id != Id::PowerOff {
        data.quit_armed = false;
    }
    match id {
        Id::PowerOff => {
            if data.quit_armed {
                post(controller, WM_APP_EXIT);
                return true;
            }
            data.quit_armed = true;
        }
        Id::Page(page) => {
            if data.page != page {
                data.page = page;
                data.scroll = 0;
                data.hover = None;
                data.relayout();
            }
        }
        Id::Preset(index) => {
            menu::apply_preset(index);
            unsafe { redraw() };
        }
        Id::Sensor(index) => {
            if let Some((_, bit)) = sysmonitor::SENSOR_NAMES.get(index) {
                settings::toggle_sensor(*bit);
                unsafe { redraw() };
            }
        }
        Id::GpuUsage(i) => {
            settings::toggle_gpu_sensor(&format!("gpu{i}"));
            unsafe { redraw() };
        }
        Id::GpuTemp(i) => {
            settings::toggle_gpu_sensor(&format!("gputemp{i}"));
            unsafe { redraw() };
        }
        Id::GpuVram(i) => {
            settings::toggle_gpu_sensor(&format!("vram{i}"));
            unsafe { redraw() };
        }
        Id::Icon(i) => {
            if let Some((_, bit)) = sysmonitor::ICON_NAMES.get(i) {
                settings::toggle_icon(*bit);
                unsafe { redraw() };
            }
        }
        Id::Interval(ms) => {
            settings::set_refresh_interval(ms);
            unsafe { redraw() };
        }
        Id::Screen(number) => unsafe { super::select_screen(number) },
        Id::OffsetReset => {
            settings::set_widget_offset(0);
            unsafe { super::place() };
        }
        Id::Offset
        | Id::CpuThreshold
        | Id::GpuThreshold
        | Id::Spacing
        | Id::MuteVolume
        | Id::AudioVolume(_) => {}
        Id::LowBattery => settings::set_alerts(!settings::alerts_enabled()),
        Id::Autostart => settings::set_autostart(!settings::autostart_enabled()),
        Id::Refresh => wake(),
        Id::History => crate::history::toggle_open(),
        Id::Update => super::update_action(controller as usize),
        Id::Pawnio => super::install_pawnio_driver(controller as usize),
        Id::Diagnostics => {
            unsafe { menu::copy_diagnostics(controller as *mut c_void) };
            return true;
        }
        Id::Probe => menu::start_probe(),
        Id::ShowMic => {
            settings::set_show_mic(!settings::show_mic());
            unsafe { redraw() };
        }
        Id::ShowVolume => {
            settings::set_show_volume(!settings::show_volume());
            unsafe { redraw() };
        }
        Id::MuteShortcut => {
            data.capturing_shortcut = Some(ShortcutTarget::Microphone);
        }
        Id::AudioMuteShortcut => {
            data.capturing_shortcut = Some(ShortcutTarget::Audio);
        }
        Id::AudioMuteOutput => {
            if let Some(engine) = crate::audio::engine() {
                engine.toggle_active_outputs_mute();
            }
            unsafe { redraw() };
        }
        Id::MuteSound(sound) => {
            settings::set_mute_sound(sound);
            crate::sound::preview(sound);
        }
        Id::AudioMic => {
            if let Some(engine) = crate::audio::engine() {
                engine.toggle_active_mics_mute();
            }
            unsafe { redraw() };
        }
        Id::AudioLock | Id::AudioSeparate | Id::AudioAutoEnh | Id::AudioAutoUnused => {
            let Some(engine) = crate::audio::engine() else {
                return false;
            };
            let state = engine.snapshot();
            let action = match id {
                Id::AudioLock => AppAction::SetLockEnabled(!state.lock_enabled),
                Id::AudioSeparate => AppAction::SetSeparateCommsRole(!state.separate_comms_role),
                Id::AudioAutoEnh => {
                    AppAction::SetAutoDisableEnhancements(!state.auto_disable_enhancements)
                }
                _ => AppAction::SetAutoDisableUnusedDevices(!state.auto_disable_unused_devices),
            };
            engine.apply_action(action);
            unsafe { redraw() };
        }
        Id::AudioRestartService => crate::audio::restart_audio_service(),
        Id::AudioReenableAll => {
            if let Some(engine) = crate::audio::engine() {
                engine.apply_action(AppAction::ReenableAllDevices);
            }
            unsafe { redraw() };
        }
        Id::AudioReenableEnhancements => {
            if let Some(engine) = crate::audio::engine() {
                engine.apply_action(AppAction::ReenableAllEnhancements);
            }
            unsafe { redraw() };
        }
        Id::AudioDefault { flow, device_id } => {
            if let Some(engine) = crate::audio::engine() {
                engine.apply_action(AppAction::SetDefault { flow, device_id });
            }
            unsafe { redraw() };
        }
        Id::AudioComms { flow, device_id } => {
            if let Some(engine) = crate::audio::engine() {
                engine.apply_action(AppAction::SetComms { flow, device_id });
            }
            unsafe { redraw() };
        }
        Id::AudioMute(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                let next = !state.device(&device_id).is_some_and(|d| d.muted);
                if state.device(&device_id).is_some() {
                    engine.apply_action(AppAction::SetMute {
                        device_id,
                        muted: next,
                    });
                }
            }
            unsafe { redraw() };
        }
        Id::AudioEnhancements(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                if let Some(dev) = state.device(&device_id) {
                    let next = !state.are_enhancements_disabled(dev);
                    engine.apply_action(AppAction::SetEnhancementsDisabled {
                        device_id,
                        disabled: next,
                    });
                }
            }
            unsafe { redraw() };
        }
        Id::AudioDisabled(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                if state.auto_disable_unused_devices {
                    return false;
                }
                if let Some(dev) = state.device(&device_id) {
                    let next = !dev.disabled;
                    if next
                        && state
                            .devices
                            .iter()
                            .filter(|d| d.flow == dev.flow && !d.disabled)
                            .count()
                            <= 1
                    {
                        return false;
                    }
                    engine.apply_action(AppAction::SetDeviceDisabled {
                        device_id,
                        disabled: next,
                    });
                }
            }
            unsafe { redraw() };
        }
        Id::AudioKeepAlive(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                if let Some(dev) = state.device(&device_id) {
                    engine.apply_action(AppAction::SetDeviceKeepAlive {
                        device_id,
                        keep_alive: !dev.keep_alive,
                    });
                }
            }
            unsafe { redraw() };
        }
        Id::AudioPinned(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                if let Some(dev) = state.device(&device_id) {
                    engine.apply_action(AppAction::SetDevicePinned {
                        device_id,
                        pinned: !dev.pinned,
                    });
                }
            }
            unsafe { redraw() };
        }
        Id::AudioListenEnabled(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                if let Some(dev) = state.device(&device_id) {
                    let current = dev.listen.as_ref().is_some_and(|l| l.enabled);
                    engine.apply_action(AppAction::SetListenEnabled {
                        device_id,
                        enabled: !current,
                    });
                }
            }
            unsafe { redraw() };
        }
        Id::AudioListenTarget(device_id) => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                let current = state
                    .device(&device_id)
                    .and_then(|d| d.listen.as_ref())
                    .and_then(|l| l.target_device_id.clone());
                let mut options: Vec<Option<String>> = vec![None];
                options.extend(
                    state
                        .devices
                        .iter()
                        .filter(|d| d.flow == DeviceFlow::Output)
                        .map(|d| Some(d.id.clone())),
                );
                let index = options.iter().position(|o| *o == current).unwrap_or(0);
                let next = options[(index + 1) % options.len()].clone();
                engine.apply_action(AppAction::SetListenTarget {
                    device_id,
                    target_device_id: next,
                });
            }
            unsafe { redraw() };
        }
        Id::AudioProfileApply(profile_id) => {
            if let Some(engine) = crate::audio::engine() {
                engine.apply_action(AppAction::ApplyProfile { profile_id });
            }
            unsafe { redraw() };
        }
        Id::AudioProfileDelete(profile_id) => {
            if let Some(engine) = crate::audio::engine() {
                engine.apply_action(AppAction::DeleteProfile { profile_id });
            }
            unsafe { redraw() };
        }
        Id::AudioSaveProfile => {
            if let Some(engine) = crate::audio::engine() {
                let state = engine.snapshot();
                let mut n = state.profiles.len() + 1;
                let name = loop {
                    let candidate = format!("Profile {n}");
                    if !state.profiles.iter().any(|p| p.name == candidate) {
                        break candidate;
                    }
                    n += 1;
                };
                engine.apply_action(AppAction::SaveProfile { name });
            }
            unsafe { redraw() };
        }
        Id::DeviceRename(device_id) => {
            data.begin_rename(device_id);
        }
        Id::Device(device_id) => {
            settings::toggle_hidden(&device_id);
            unsafe { redraw() };
        }
        Id::OverlayOn => {
            let on = crate::overlay::settings().on;
            crate::overlay::set_on(!on);
        }
        Id::OverlayPreview => crate::overlay::preview(),
        Id::OverlayTopLeft => crate::overlay::set_corner(0),
        Id::OverlayTopRight => crate::overlay::set_corner(1),
        Id::OverlayMove => crate::overlay::start_move(),
        Id::OverlayFullscreen => crate::overlay::set_when(0),
        Id::OverlayAlways => crate::overlay::set_when(1),
        Id::OverlaySize(i) => crate::overlay::set_size(i as u8),
        Id::OverlayOpacity => {}
        Id::OverlayHideCapture => {
            let v = crate::overlay::settings().hide_capture;
            crate::overlay::set_hide_capture(!v);
        }
        Id::OverlayNames => {
            let v = crate::overlay::settings().names;
            crate::overlay::set_names(!v);
        }
        Id::OverlayLowOnly => {
            let v = crate::overlay::settings().low_only;
            crate::overlay::set_low_only(!v);
        }
        Id::OverlayStat(bit) => crate::overlay::toggle_stat(bit),
        Id::ClassicMenu => {
            post(controller, WM_APP_MENU);
            return true;
        }
        Id::Exit => {
            post(controller, WM_APP_EXIT);
            return true;
        }
    }
    data.relayout();
    false
}

// ---------------------------------------------------------------- painting

fn paint(hwnd: HWND, data: &mut Data) {
    data.relayout();

    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.is_invalid() || data.width <= 0 || data.height <= 0 {
        unsafe {
            let _ = EndPaint(hwnd, &ps);
        }
        return;
    }
    if !data.backbuffer.ensure(hdc, data.width, data.height) {
        unsafe {
            let _ = EndPaint(hwnd, &ps);
        }
        return;
    }

    let (width, height) = (data.width, data.height);
    let mem_dc = data.backbuffer.mem_dc;
    let pixels_ptr = data.backbuffer.pixels.cast::<u8>();
    let byte_len = (width as usize) * (height as usize) * 4;
    let theme = data.theme;

    unsafe {
        let _ = winaudio::Win32::Graphics::Gdi::GdiFlush();
    }
    {
        let pixels = unsafe { std::slice::from_raw_parts_mut(pixels_ptr, byte_len) };
        let mut canvas = Canvas::new(pixels, width, height);
        paint_shapes(&mut canvas, data, &theme);
    }
    paint_text(mem_dc, data, &theme);
    paint_app_icon(mem_dc, data);

    unsafe {
        let _ = BitBlt(hdc, 0, 0, width, height, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn inset(rect: RectPx, x: i32, y: i32) -> RectPx {
    RectPx::new(rect.left + x, rect.top + y, rect.right - x, rect.bottom - y)
}

fn paint_switch(
    canvas: &mut Canvas<'_>,
    rect: RectPx,
    checked: bool,
    enabled: bool,
    on_color: Color,
    theme: Theme,
    s: f32,
) {
    let bw = s.max(1.0);
    let r = rect.height() as f32 * 0.5;
    let knob = (rect.height() - px(3.0, s)).max(4);
    if checked {
        canvas.fill_round_rect(
            rect,
            r,
            Some(if enabled { on_color } else { theme.text_muted }),
            None,
        );
        let knob_rect = RectPx::from_xywh(
            rect.right - px(1.5, s) - knob,
            rect.top + (rect.height() - knob) / 2,
            knob,
            knob,
        );
        canvas.fill_round_rect(knob_rect, knob as f32 * 0.5, Some(ON_ACCENT), None);
    } else {
        let (fill, border) = if enabled {
            (theme.bg_hover, theme.check_border)
        } else {
            (theme.bg_recess, theme.border)
        };
        canvas.fill_round_rect(rect, r, Some(fill), Some((border, bw)));
        let knob_rect = RectPx::from_xywh(
            rect.left + px(1.5, s),
            rect.top + (rect.height() - knob) / 2,
            knob,
            knob,
        );
        canvas.fill_round_rect(
            knob_rect,
            knob as f32 * 0.5,
            Some(if enabled { theme.text_sec } else { theme.text_muted }),
            None,
        );
    }
}

fn paint_shapes(canvas: &mut Canvas<'_>, data: &Data, theme: &Theme) {
    let s = data.scale;
    let bw = s.max(1.0);
    canvas.fill_all(theme.bg);

    let sidebar = px(SIDEBAR_W, s);
    canvas.fill_rect(RectPx::from_xywh(0, 0, sidebar, data.height), theme.bg_elev);
    canvas.vline(sidebar, 0, data.height, 1.max(px(1.0, s)), theme.border);
    if !data.dwm_border_ok {
        canvas.stroke_rect_1px(RectPx::new(0, 0, data.width, data.height), theme.border_strong);
    }

    // Sidebar navigation: a soft rounded highlight for the chosen page and a short accent bar.
    for (page, rect) in &data.tabs {
        if data.page == *page {
            canvas.fill_round_rect(*rect, 9.0 * s, Some(ACCENT_SOFT), None);
            let bar_w = px(3.0, s);
            let bar_h = px(16.0, s);
            let bar = RectPx::from_xywh(rect.left, rect.top + (rect.height() - bar_h) / 2, bar_w, bar_h);
            canvas.fill_round_rect(bar, bar_w as f32 * 0.5, Some(ACCENT), None);
        } else if data.hover_tab == Some(*page) {
            canvas.fill_round_rect(*rect, 9.0 * s, Some(theme.bg_hover), None);
        }
    }

    // Power button: one larger round soft button at the right of the header.
    let power_hover = data.hover == Some(Id::PowerOff);
    let power_fill = if data.quit_armed {
        Some(ACCENT)
    } else if power_hover {
        Some(theme.bg_hover)
    } else {
        None
    };
    if let Some(fill) = power_fill {
        canvas.fill_round_rect(
            data.power_btn,
            data.power_btn.height() as f32 * 0.5,
            Some(fill),
            None,
        );
    }
    canvas.draw_icon_centered(
        IconKind::Power,
        data.power_btn,
        14.0 * s,
        if data.quit_armed {
            ON_ACCENT
        } else if power_hover {
            theme.text
        } else {
            theme.text_sec
        },
    );

    // Rows, clipped so scrolled content never paints over the header.
    canvas.push_clip(RectPx::new(data.content.left - px(4.0, s), data.content.top - px(4.0, s), data.content.right + px(6.0, s), data.height));
    for row in &data.rows {
        match row {
            RowLayout::Card { rect } => {
                canvas.fill_round_rect(*rect, 12.0 * s, Some(theme.bg_elev), Some((theme.border, bw)));
            }
            RowLayout::Section { .. } | RowLayout::Note { .. } => {}
            RowLayout::Toggle {
                id,
                rect,
                box_rect,
                checked,
                radio,
                enabled,
                ..
            } => {
                let hovered = data.hover.as_ref() == Some(id) && *enabled;
                if hovered {
                    canvas.fill_round_rect(inset(*rect, px(4.0, s), px(2.0, s)), 8.0 * s, Some(Color::rgba(0xFFFFFF0A)), None);
                }
                if *radio {
                    let border = if *checked {
                        ACCENT
                    } else if *enabled {
                        theme.check_border
                    } else {
                        theme.border
                    };
                    let r = box_rect.height() as f32 * 0.5;
                    canvas.fill_round_rect(*box_rect, r, Some(theme.bg), Some((border, bw * 1.2)));
                    if *checked {
                        let dot = px(8.0, s);
                        let inner = RectPx::from_xywh(
                            box_rect.left + (box_rect.width() - dot) / 2,
                            box_rect.top + (box_rect.height() - dot) / 2,
                            dot,
                            dot,
                        );
                        canvas.fill_round_rect(inner, dot as f32 * 0.5, Some(ACCENT), None);
                    }
                } else {
                    let r = box_rect.height() as f32 * 0.5;
                    if *checked {
                        canvas.fill_round_rect(*box_rect, r, Some(ACCENT), None);
                        let knob = box_rect.height() - px(4.0, s);
                        let knob_rect = RectPx::from_xywh(
                            box_rect.right - px(2.0, s) - knob,
                            box_rect.top + px(2.0, s),
                            knob,
                            knob,
                        );
                        canvas.fill_round_rect(knob_rect, knob as f32 * 0.5, Some(ON_ACCENT), None);
                    } else {
                        let (fill, border) = if *enabled {
                            (theme.bg_hover, theme.check_border)
                        } else {
                            (theme.bg_recess, theme.border)
                        };
                        canvas.fill_round_rect(*box_rect, r, Some(fill), Some((border, bw)));
                        let knob = box_rect.height() - px(4.0, s);
                        let knob_rect = RectPx::from_xywh(
                            box_rect.left + px(2.0, s),
                            box_rect.top + px(2.0, s),
                            knob,
                            knob,
                        );
                        canvas.fill_round_rect(knob_rect, knob as f32 * 0.5, Some(if *enabled { theme.text_sec } else { theme.text_muted }), None);
                    }
                }
            }
            RowLayout::Device {
                id,
                rect,
                box_rect,
                rename_rect,
                label_rect,
                checked,
                ..
            } => {
                let editing = data.editing_device.as_deref() == Some(id.as_str());
                let rename_hover = data.hover.as_ref() == Some(&Id::DeviceRename(id.clone()));
                let row_hover = data.hover.as_ref() == Some(&Id::Device(id.clone()));
                if (row_hover || rename_hover) && !editing {
                    canvas.fill_round_rect(inset(*rect, px(4.0, s), px(2.0, s)), 8.0 * s, Some(Color::rgba(0xFFFFFF0A)), None);
                }
                paint_switch(canvas, *box_rect, *checked, true, ACCENT, *theme, s);
                if editing {
                    let field = RectPx::new(
                        label_rect.left,
                        rect.top + px(8.0, s),
                        box_rect.left - px(12.0, s),
                        rect.bottom - px(8.0, s),
                    );
                    canvas.fill_round_rect(field, 6.0 * s, Some(theme.bg_recess), Some((ACCENT, bw)));
                    let text_rect = inset(field, px(9.0, s), 0);
                    let text_w = measure_text_width(data.measure_dc, data.fonts.get(FontRole::Body13Reg), &data.edit_text);
                    let caret_w = px(1.5, s).max(1);
                    if data.edit_selected_all && !data.edit_text.is_empty() {
                        let sel_w = (text_w + px(4.0, s)).min(text_rect.width());
                        let sel_h = px(17.0, s).min(field.height() - px(8.0, s));
                        canvas.fill_round_rect(
                            RectPx::from_xywh(
                                text_rect.left - px(2.0, s),
                                field.top + (field.height() - sel_h) / 2,
                                sel_w + px(2.0, s),
                                sel_h,
                            ),
                            3.0 * s,
                            Some(theme.inv_bg),
                            None,
                        );
                    } else {
                        let caret_h = px(15.0, s).min(field.height() - px(6.0, s));
                        let cx = (text_rect.left + text_w + px(1.0, s))
                            .min(text_rect.right - caret_w)
                            .max(text_rect.left);
                        canvas.fill_rect(
                            RectPx::from_xywh(cx, field.top + (field.height() - caret_h) / 2, caret_w, caret_h),
                            theme.text,
                        );
                    }
                } else if rename_hover {
                    canvas.fill_round_rect(*rename_rect, 6.0 * s, Some(theme.bg_hover), None);
                }
            }
            RowLayout::AudioCard(card) => {
                canvas.fill_round_rect(
                    card.rect,
                    12.0 * s,
                    Some(if card.disabled { theme.bg_recess } else { theme.bg_elev }),
                    Some((theme.border, bw)),
                );
                let pill = |canvas: &mut Canvas<'_>,
                            rect: RectPx,
                            active: bool,
                            hovered: bool,
                            color: Color,
                            faint: Color| {
                    let (fill, border) = if active {
                        (Some(color), None)
                    } else if hovered {
                        (Some(faint), Some((color, bw)))
                    } else {
                        (None, Some((theme.border, bw)))
                    };
                    canvas.fill_round_rect(rect, rect.height() as f32 * 0.5, fill, border);
                };
                let def_hover = matches!(
                    &data.hover,
                    Some(Id::AudioDefault { flow, device_id })
                        if *flow == card.flow && device_id == &card.device_id
                );
                pill(
                    canvas,
                    card.default_pill,
                    card.default_active,
                    def_hover,
                    ACCENT,
                    ACCENT_FAINT,
                );
                if let Some(comms) = card.comms_pill {
                    let com_hover = matches!(
                        &data.hover,
                        Some(Id::AudioComms { flow, device_id })
                            if *flow == card.flow && device_id == &card.device_id
                    );
                    pill(
                        canvas,
                        comms,
                        card.comms_active,
                        com_hover,
                        BLUE,
                        BLUE_FAINT,
                    );
                }

                // Volume slider: thin track, knob and percent at the right.
                let track_h = px(4.0, s).max(2);
                let track = RectPx::from_xywh(
                    card.slider.left,
                    card.slider.top + (card.slider.height() - track_h) / 2,
                    card.slider.width(),
                    track_h,
                );
                let hovered_slider =
                    data.hover.as_ref() == Some(&Id::AudioVolume(card.device_id.clone()));
                canvas.fill_round_rect(track, track_h as f32 * 0.5, Some(theme.border_strong), None);
                let filled_w =
                    ((track.width() as f32) * (f32::from(card.volume.min(100) as u8) / 100.0)) as i32;
                if filled_w > 0 {
                    canvas.fill_round_rect(
                        RectPx::from_xywh(track.left, track.top, filled_w, track_h),
                        track_h as f32 * 0.5,
                        Some(if card.muted || card.disabled {
                            theme.text_muted
                        } else {
                            ACCENT
                        }),
                        None,
                    );
                }
                let knob = px(12.0, s);
                let center_x = (track.left + filled_w).clamp(track.left, track.right);
                canvas.fill_round_rect(
                    RectPx::from_xywh(
                        center_x - knob / 2,
                        track.top + (track_h - knob) / 2,
                        knob,
                        knob,
                    ),
                    knob as f32 * 0.5,
                    Some(if hovered_slider {
                        theme.text
                    } else if card.muted || card.disabled {
                        theme.text_muted
                    } else {
                        ACCENT
                    }),
                    None,
                );
                let mute_hover =
                    data.hover.as_ref() == Some(&Id::AudioMute(card.device_id.clone()));
                if mute_hover && !card.disabled {
                    canvas.fill_round_rect(card.mute_btn, 5.0 * s, Some(theme.bg_hover), None);
                }
                let mute_icon = match (card.flow, card.muted) {
                    (DeviceFlow::Output, false) => IconKind::Volume,
                    (DeviceFlow::Output, true) => IconKind::VolumeMuted,
                    (DeviceFlow::Input, false) => IconKind::Mic,
                    (DeviceFlow::Input, true) => IconKind::MicMuted,
                };
                canvas.draw_icon_centered(
                    mute_icon,
                    card.mute_btn,
                    13.0 * s,
                    if card.disabled {
                        theme.text_muted
                    } else if card.muted {
                        theme.text_sec
                    } else {
                        theme.text
                    },
                );

                for sw in &card.switches {
                    let on_color = match &sw.id {
                        Id::AudioEnhancements(_) => VIOLET,
                        Id::AudioDisabled(_) => RED,
                        Id::AudioKeepAlive(_) | Id::AudioListenEnabled(_) => GREEN,
                        _ => ACCENT,
                    };
                    paint_switch(canvas, sw.switch_rect, sw.checked, sw.enabled, on_color, *theme, s);
                }

                let pin_hover =
                    data.hover.as_ref() == Some(&Id::AudioPinned(card.device_id.clone()));
                let pin_fill = if card.pinned {
                    Some(GOLD_SOFT)
                } else if pin_hover {
                    Some(theme.bg_hover)
                } else {
                    None
                };
                let pin_border = if card.pinned {
                    Some((GOLD, bw))
                } else if pin_hover {
                    Some((theme.border_strong, bw))
                } else {
                    Some((theme.border, bw))
                };
                canvas.fill_round_rect(card.pin_btn, 9.0 * s, pin_fill, pin_border);

                if let Some(target) = card.target_btn {
                    let hover = data.hover.as_ref() == Some(&Id::AudioListenTarget(card.device_id.clone()));
                    let (fill, border) = if hover {
                        (Some(theme.bg_hover), theme.border_strong)
                    } else if card.target_has {
                        (Some(GREEN_FAINT), GREEN)
                    } else {
                        (Some(theme.bg_recess), theme.border)
                    };
                    canvas.fill_round_rect(target, 9.0 * s, fill, Some((border, bw)));
                }
            }
            RowLayout::Pill { rect, options } => {
                canvas.fill_round_rect(*rect, 8.0 * s, Some(theme.bg_recess), Some((theme.border, bw)));
                for (_, option, _, selected) in options {
                    if *selected {
                        canvas.fill_round_rect(*option, 6.0 * s, Some(ACCENT), None);
                    }
                }
            }
            RowLayout::Slider {
                id,
                rect,
                track,
                value,
                min,
                max,
                ..
            } => {
                let _ = id;
                let hovered = data.hover.as_ref() == Some(id);
                let t = if *max > *min {
                    (*value - *min) as f32 / (*max - *min) as f32
                } else {
                    0.0
                };
                let track_r = track.height() as f32 * 0.5;
                canvas.fill_round_rect(*track, track_r, Some(theme.border_strong), None);
                let filled_w = ((track.width() as f32) * t.clamp(0.0, 1.0)) as i32;
                if filled_w > 0 {
                    canvas.fill_round_rect(
                        RectPx::from_xywh(track.left, track.top, filled_w, track.height()),
                        track_r,
                        Some(ACCENT),
                        None,
                    );
                }
                let knob = px(16.0, s);
                let center_x = (track.left + filled_w).clamp(track.left, track.right);
                let knob_rect = RectPx::from_xywh(
                    center_x - knob / 2,
                    track.top + (track.height() - knob) / 2,
                    knob,
                    knob,
                );
                canvas.fill_round_rect(knob_rect, knob as f32 * 0.5, Some(if hovered { theme.text } else { ACCENT }), None);
                let _ = rect;
            }
            RowLayout::Action {
                id,
                rect,
                danger,
                enabled,
                ..
            } => {
                let hovered = data.hover.as_ref() == Some(id) && *enabled;
                if hovered {
                    let fill = if *danger {
                        Color::rgba(0xFF6B6B24)
                    } else {
                        Color::rgba(0xE8791E1F)
                    };
                    canvas.fill_round_rect(inset(*rect, px(4.0, s), px(2.0, s)), 8.0 * s, Some(fill), None);
                }
            }
            RowLayout::Shortcut {
                id,
                rect,
                keys,
                active,
                capturing,
                ..
            } => {
                let hovered = data.hover.as_ref() == Some(id);
                if *capturing {
                    canvas.fill_round_rect(
                        inset(*rect, px(4.0, s), px(2.0, s)),
                        10.0 * s,
                        Some(Color::rgba(0xE8791E1A)),
                        Some((ACCENT, bw)),
                    );
                } else if hovered {
                    canvas.fill_round_rect(
                        inset(*rect, px(4.0, s), px(2.0, s)),
                        10.0 * s,
                        Some(Color::rgba(0xFFFFFF0A)),
                        None,
                    );
                }
                for (key_rect, _) in keys {
                    if *capturing {
                        canvas.fill_round_rect(*key_rect, 7.0 * s, Some(ACCENT), None);
                    } else if *active {
                        let border = if hovered { ACCENT } else { theme.border_strong };
                        canvas.fill_round_rect(
                            *key_rect,
                            7.0 * s,
                            Some(if hovered { theme.bg_hover } else { theme.bg_pill }),
                            Some((border, bw)),
                        );
                    } else {
                        let border = if hovered { ACCENT } else { theme.border };
                        canvas.fill_round_rect(
                            *key_rect,
                            7.0 * s,
                            Some(theme.bg_recess),
                            Some((border, bw)),
                        );
                    }
                }
            }
            RowLayout::IconCheck {
                id,
                rect,
                box_rect,
                checked,
                ..
            } => {
                let hovered = data.hover.as_ref() == Some(id);
                if hovered {
                    canvas.fill_round_rect(inset(*rect, px(4.0, s), px(2.0, s)), 8.0 * s, Some(Color::rgba(0xFFFFFF0A)), None);
                }
                if *checked {
                    canvas.fill_round_rect(*box_rect, 5.0 * s, Some(ACCENT), None);
                    canvas.draw_icon_centered(IconKind::Check, *box_rect, 10.0 * s, ON_ACCENT);
                } else {
                    canvas.fill_round_rect(*box_rect, 5.0 * s, None, Some((theme.check_border, bw)));
                }
            }
        }
    }
    if let Some(drag) = &data.card_drag
        && drag.active
    {
        let cards: Vec<&AudioCardLayout> = data
            .rows
            .iter()
            .filter_map(|row| match row {
                RowLayout::AudioCard(card)
                    if card.flow == drag.flow && card.disabled == drag.disabled =>
                {
                    Some(card)
                }
                _ => None,
            })
            .collect();
        if let Some(card) = cards.iter().find(|card| card.device_id == drag.device_id) {
            canvas.stroke_round_rect(card.rect, 12.0 * s, ACCENT, 1.5 * s);
        }
        if let Some(drop) = data.card_drop {
            let y = if drop < cards.len() {
                cards[drop].rect.top - px(2.0, s)
            } else if let Some(last) = cards.last() {
                last.rect.bottom + px(2.0, s)
            } else {
                data.content.top
            };
            canvas.fill_round_rect(
                RectPx::from_xywh(
                    data.content.left + px(8.0, s),
                    y,
                    data.content.width() - px(16.0, s),
                    px(2.0, s).max(2),
                ),
                s,
                Some(ACCENT),
                None,
            );
        }
    }
    canvas.pop_clip();

    if data.max_scroll > 0 {
        let bar_w = px(4.0, s);
        let track = RectPx::new(
            data.content.right + px(4.0, s),
            data.content.top,
            data.content.right + px(4.0, s) + bar_w,
            data.content.bottom,
        );
        canvas.fill_round_rect(track, bar_w as f32 * 0.5, Some(theme.bg_elev), None);
        let visible = data.content.height() as f32 / (data.content.height() + data.max_scroll) as f32;
        let thumb_h = ((track.height() as f32) * visible).max(px(24.0, s) as f32) as i32;
        let span = (track.height() - thumb_h).max(0);
        let pos = if data.max_scroll > 0 {
            (span as f32 * (data.scroll as f32 / data.max_scroll as f32)) as i32
        } else {
            0
        };
        canvas.fill_round_rect(
            RectPx::from_xywh(track.left, track.top + pos, bar_w, thumb_h),
            bar_w as f32 * 0.5,
            Some(ACCENT),
            None,
        );
    }
}

fn paint_app_icon(hdc: HDC, data: &Data) {
    if data.app_icon.0.is_null() {
        return;
    }
    let s = data.scale;
    let size = px(28.0, s);
    let x = px(20.0, s);
    let y = px(20.0, s);
    unsafe {
        let _ = DrawIconEx(hdc, x, y, data.app_icon, size, size, 0, None, DI_NORMAL);
    }
}

fn paint_text(hdc: HDC, data: &Data, theme: &Theme) {
    let s = data.scale;
    let fonts = &data.fonts;

    // Sidebar header.
    draw_text(
        hdc,
        fonts.get(FontRole::Title20Semi),
        "SETTMetter",
        RectPx::from_xywh(px(58.0, s), px(22.0, s), px(SIDEBAR_W - 66.0, s), px(28.0, s)),
        theme.text,
        TextAlign::Left,
        true,
    );
    draw_text(
        hdc,
        fonts.get(FontRole::Sub10_5Reg),
        "Settings",
        RectPx::from_xywh(px(58.0, s), px(52.0, s), px(SIDEBAR_W - 66.0, s), px(18.0, s)),
        theme.text_muted,
        TextAlign::Left,
        true,
    );

    for (label, rect) in &data.group_labels {
        draw_text(
            hdc,
            fonts.get(FontRole::Tiny10Semi),
            label,
            *rect,
            theme.text_muted,
            TextAlign::Left,
            false,
        );
    }

    for (page, rect) in &data.tabs {
        let selected = data.page == *page;
        let hovered = data.hover_tab == Some(*page);
        if let Some((label, glyph, _)) = PAGES.iter().find(|(_, _, p)| p == page) {
            let ink = if selected {
                theme.text
            } else if hovered {
                theme.text
            } else {
                theme.text_sec
            };
            let icon_ink = if selected { ACCENT } else { ink };
            draw_text(
                hdc,
                data.icon_font,
                glyph,
                RectPx::from_xywh(rect.left + px(14.0, s), rect.top, px(22.0, s), rect.height()),
                icon_ink,
                TextAlign::Center,
                false,
            );
            draw_text(
                hdc,
                fonts.get(if selected { FontRole::Body11_5Semi } else { FontRole::Body11_5Med }),
                label,
                RectPx::new(rect.left + px(46.0, s), rect.top, rect.right - px(8.0, s), rect.bottom),
                ink,
                TextAlign::Left,
                true,
            );
        }
    }

    draw_text(
        hdc,
        fonts.get(FontRole::Tiny10Reg),
        &format!("SETTMetter {}", env!("CARGO_PKG_VERSION")),
        RectPx::from_xywh(px(22.0, s), data.height - px(34.0, s), px(SIDEBAR_W - 32.0, s), px(18.0, s)),
        theme.text_muted,
        TextAlign::Left,
        true,
    );

    // Page title and subtitle.
    let title_w = (data.width - data.content.left - px(110.0, s)).max(px(120.0, s));
    let (page_title, _, _) = PAGES.iter().find(|(_, _, p)| *p == data.page).unwrap();
    draw_text(
        hdc,
        fonts.get(FontRole::Title28Semi),
        page_title,
        RectPx::from_xywh(data.content.left, px(TITLE_Y, s), title_w, px(38.0, s)),
        theme.text,
        TextAlign::Left,
        true,
    );
    draw_text(
        hdc,
        fonts.get(FontRole::Body13Reg),
        page_subtitle(data.page),
        RectPx::from_xywh(data.content.left, px(SUBTITLE_Y, s), title_w, px(20.0, s)),
        theme.text_sec,
        TextAlign::Left,
        true,
    );

    let saved = unsafe { SaveDC(hdc) };
    unsafe {
        IntersectClipRect(
            hdc,
            data.content.left,
            data.content.top - px(4.0, s),
            data.content.right + px(8.0, s),
            data.content.bottom,
        );
    }

    for row in &data.rows {
        match row {
            RowLayout::Card { .. } => {}
            RowLayout::Section { rect, label } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body11_5Semi),
                    label,
                    RectPx::new(rect.left + px(4.0, s), rect.top, rect.right, rect.bottom),
                    theme.text_sec,
                    TextAlign::Left,
                    false,
                );
            }
            RowLayout::AudioCard(card) => {
                if !row_intersects(data, card.rect) {
                    continue;
                }
                draw_text(
                    hdc,
                    fonts.get(FontRole::Name13Semi),
                    &card.title,
                    card.title_rect,
                    if card.disabled {
                        theme.text_sec
                    } else {
                        theme.text
                    },
                    TextAlign::Left,
                    true,
                );
                draw_text(
                    hdc,
                    fonts.get(if card.default_active {
                        FontRole::Sub10_5Semi
                    } else {
                        FontRole::Sub10_5Med
                    }),
                    "Default",
                    card.default_pill,
                    if card.default_active {
                        ON_ACCENT
                    } else {
                        theme.text_sec
                    },
                    TextAlign::Center,
                    false,
                );
                if let Some(comms) = card.comms_pill {
                    draw_text(
                        hdc,
                        fonts.get(if card.comms_active {
                            FontRole::Sub10_5Semi
                        } else {
                            FontRole::Sub10_5Med
                        }),
                        "Comms",
                        comms,
                        if card.comms_active {
                            ON_ACCENT
                        } else {
                            theme.text_sec
                        },
                        TextAlign::Center,
                        false,
                    );
                }
                let pct = if card.muted {
                    "Muted".to_string()
                } else {
                    format!("{}%", card.volume)
                };
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body11_5Semi),
                    &pct,
                    card.pct_rect,
                    if card.muted || card.disabled {
                        theme.text_muted
                    } else {
                        theme.text
                    },
                    TextAlign::Right,
                    false,
                );
                for sw in &card.switches {
                    let checked_color = match &sw.id {
                        Id::AudioEnhancements(_) => VIOLET,
                        Id::AudioDisabled(_) => RED,
                        Id::AudioKeepAlive(_) | Id::AudioListenEnabled(_) => GREEN,
                        _ => ACCENT,
                    };
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body11Med),
                        &sw.text,
                        sw.label_rect,
                        if !sw.enabled {
                            theme.text_muted
                        } else if sw.checked {
                            checked_color
                        } else {
                            theme.text_sec
                        },
                        TextAlign::Left,
                        true,
                    );
                }
                draw_text(
                    hdc,
                    fonts.get(if card.pinned {
                        FontRole::Sub10_5Semi
                    } else {
                        FontRole::Sub10_5Med
                    }),
                    if card.pinned { "Pinned" } else { "Pin" },
                    card.pin_btn,
                    if card.pinned { GOLD } else { theme.text_sec },
                    TextAlign::Center,
                    false,
                );
                if let Some(target) = card.target_btn {
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Sub10_5Med),
                        &card.target_text,
                        RectPx::new(
                            target.left + px(7.0, s),
                            target.top,
                            target.right - px(7.0, s),
                            target.bottom,
                        ),
                        if card.target_has { GREEN } else { theme.text_sec },
                        TextAlign::Left,
                        true,
                    );
                }
            }
            RowLayout::Device {
                id,
                rect,
                box_rect,
                rename_rect,
                label_rect,
                value_rect,
                text,
                value_text,
                ..
            } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                if data.editing_device.as_deref() == Some(id.as_str()) {
                    let field = RectPx::new(
                        label_rect.left,
                        rect.top + px(8.0, s),
                        box_rect.left - px(12.0, s),
                        rect.bottom - px(8.0, s),
                    );
                    let selected = data.edit_selected_all && !data.edit_text.is_empty();
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body13Reg),
                        &data.edit_text,
                        inset(field, px(9.0, s), 0),
                        if selected { theme.inv_text } else { theme.text },
                        TextAlign::Left,
                        true,
                    );
                } else {
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body13Reg),
                        text,
                        *label_rect,
                        theme.text,
                        TextAlign::Left,
                        true,
                    );
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body11_5Semi),
                        value_text,
                        *value_rect,
                        theme.text_sec,
                        TextAlign::Right,
                        true,
                    );
                    let rename_hover = data.hover.as_ref() == Some(&Id::DeviceRename(id.clone()));
                    draw_text(
                        hdc,
                        data.icon_font,
                        "\u{E70F}",
                        *rename_rect,
                        if rename_hover { theme.text } else { theme.text_muted },
                        TextAlign::Center,
                        false,
                    );
                }
            }
            RowLayout::Toggle {
                label,
                value,
                text,
                value_text,
                enabled,
                rect,
                ..
            } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body13Reg),
                    text,
                    *label,
                    if *enabled { theme.text } else { theme.text_muted },
                    TextAlign::Left,
                    true,
                );
                if let (Some(rect), Some(value)) = (value, value_text) {
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body11_5Semi),
                        value,
                        *rect,
                        if *enabled { theme.text_sec } else { theme.text_muted },
                        TextAlign::Right,
                        true,
                    );
                }
            }
            RowLayout::Pill { options, .. } => {
                for (_, option, label, selected) in options {
                    draw_text(
                        hdc,
                        fonts.get(if *selected {
                            FontRole::Body11_5Semi
                        } else {
                            FontRole::Body11_5Med
                        }),
                        label,
                        *option,
                        if *selected { ON_ACCENT } else { theme.text_sec },
                        TextAlign::Center,
                        true,
                    );
                }
            }
            RowLayout::Slider {
                rect,
                label,
                value_rect,
                text,
                value,
                unit,
                ..
            } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body13Reg),
                    text,
                    *label,
                    theme.text,
                    TextAlign::Left,
                    true,
                );
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body11_5Semi),
                    &format!("{value}{unit}"),
                    *value_rect,
                    theme.text_sec,
                    TextAlign::Right,
                    false,
                );
            }
            RowLayout::IconCheck {
                rect,
                glyph_rect,
                label_rect,
                glyph,
                text,
                ..
            } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                draw_text(
                    hdc,
                    data.icon_font,
                    glyph,
                    *glyph_rect,
                    theme.text_sec,
                    TextAlign::Center,
                    false,
                );
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body13Reg),
                    text,
                    *label_rect,
                    theme.text,
                    TextAlign::Left,
                    true,
                );
            }
            RowLayout::Action {
                label,
                text,
                danger,
                enabled,
                rect,
                id,
            } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                let hovered = data.hover.as_ref() == Some(id) && *enabled;
                let color = if !*enabled {
                    theme.text_muted
                } else if *danger {
                    if hovered { Color::rgb(0xFF8A80) } else { theme.text }
                } else if hovered {
                    ACCENT
                } else {
                    theme.text
                };
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body13Reg),
                    text,
                    *label,
                    color,
                    TextAlign::Left,
                    true,
                );
            }
            RowLayout::Shortcut {
                id,
                rect,
                label_rect,
                hint_rect,
                label,
                hint,
                keys,
                active,
                capturing,
            } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                let hovered = data.hover.as_ref() == Some(id);
                draw_text(
                    hdc,
                    fonts.get(FontRole::Body13Reg),
                    label,
                    *label_rect,
                    theme.text,
                    TextAlign::Left,
                    true,
                );
                if !hint.is_empty() {
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body11_5Reg),
                        hint,
                        *hint_rect,
                        if *capturing { ACCENT } else { theme.text_muted },
                        TextAlign::Right,
                        true,
                    );
                }
                let mut previous_right = None;
                for (key_rect, key) in keys {
                    if let Some(right) = previous_right {
                        draw_text(
                            hdc,
                            fonts.get(FontRole::Body11_5Med),
                            "+",
                            RectPx::new(right, key_rect.top, key_rect.left, key_rect.bottom),
                            theme.text_muted,
                            TextAlign::Center,
                            false,
                        );
                    }
                    draw_text(
                        hdc,
                        fonts.get(FontRole::Body11_5Semi),
                        key,
                        *key_rect,
                        if *capturing {
                            ON_ACCENT
                        } else if *active {
                            theme.text
                        } else if hovered {
                            theme.text_sec
                        } else {
                            theme.text_muted
                        },
                        TextAlign::Center,
                        true,
                    );
                    previous_right = Some(key_rect.right);
                }
            }
            RowLayout::Note { rect, text } => {
                if !row_intersects(data, *rect) {
                    continue;
                }
                draw_wrapped_text(hdc, fonts.get(FontRole::Sub10_5Reg), text, *rect, theme.text_muted);
            }
        }
    }
    unsafe {
        let _ = RestoreDC(hdc, saved);
    }
}

fn row_intersects(data: &Data, rect: RectPx) -> bool {
    rect.bottom > data.content.top && rect.top < data.content.bottom
}

// ---------------------------------------------------------------- window plumbing

fn data_ptr(hwnd: HWND) -> *mut Data {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Data }
}

fn request_close(hwnd: HWND) {
    // Deferred: destroying here would free the WindowData while a handler still holds it
    // (opening the audio flyout takes the foreground, which sends us WM_ACTIVATE from inside
    // that same click).
    unsafe {
        let _ = winaudio::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(hwnd),
            WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
        );
    }
}


unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = data_ptr(hwnd);
    match msg {
        WM_PAINT => {
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                paint(hwnd, data);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_SIZE => {
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                let w = (lp.0 & 0xFFFF) as u16 as i32;
                let h = ((lp.0 >> 16) & 0xFFFF) as u16 as i32;
                if w > 0 && h > 0 && (w != data.width || h != data.height) {
                    data.width = w;
                    data.height = h;
                    data.backbuffer = DibBackbuffer::empty();
                    data.relayout();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_GETMINMAXINFO => {
            let info = lp.0 as *mut MINMAXINFO;
            if !info.is_null() {
                let scale = if ptr.is_null() {
                    1.0
                } else {
                    unsafe { (*ptr).scale }
                };
                unsafe {
                    (*info).ptMinTrackSize.x = px(820.0, scale);
                    (*info).ptMinTrackSize.y = px(640.0, scale);
                }
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let new_dpi = (wp.0 & 0xFFFF) as u32;
            let scale = if new_dpi > 0 {
                new_dpi as f32 / 96.0
            } else {
                1.0
            };
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                data.scale = scale;
                data.fonts = FontCache::new(scale);
                if !data.icon_font.is_invalid() {
                    unsafe {
                        let _ = DeleteObject(HGDIOBJ(data.icon_font.0));
                    }
                }
                data.icon_font = create_glyph_font("Segoe Fluent Icons", 13.0, scale);
                let suggested = lp.0 as *const RECT;
                if !suggested.is_null() {
                    let rc = unsafe { *suggested };
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            rc.left,
                            rc.top,
                            (rc.right - rc.left).max(1),
                            (rc.bottom - rc.top).max(1),
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    let mut client = RECT::default();
                    unsafe {
                        let _ = GetClientRect(hwnd, &mut client);
                    }
                    data.width = client.right.max(1);
                    data.height = client.bottom.max(1);
                }
                data.backbuffer = DibBackbuffer::empty();
                data.relayout();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            return LRESULT(0);
        }
        WM_ACTIVATE => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        WM_MOUSEMOVE => {
            if ptr.is_null() {
                return LRESULT(0);
            }
            let data = unsafe { &mut *ptr };
            let (x, y) = lparam_point(lp);
            if !data.tracking {
                data.tracking = true;
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            let hit = data.hit(x, y);
            let mut repaint = false;
            if hit != data.hover {
                data.hover = hit.clone();
                repaint = true;
            }
            let tab = data
                .tabs
                .iter()
                .find(|(_, rect)| rect.contains(x, y))
                .map(|(page, _)| *page);
            if tab != data.hover_tab {
                data.hover_tab = tab;
                repaint = true;
            }
            if data.drag.is_some()
                && let Some(id) = data.drag.clone()
            {
                data.apply_slider(&id, x);
                repaint = true;
            }
            if data.card_drag.is_some() {
                let slop = px(4.0, data.scale);
                let active_now = if let Some(drag) = data.card_drag.as_mut() {
                    if !drag.active
                        && ((x - drag.start_x).abs() >= slop || (y - drag.start_y).abs() >= slop)
                    {
                        drag.active = true;
                    }
                    drag.active
                } else {
                    false
                };
                if active_now {
                    let next = data
                        .card_drag
                        .as_ref()
                        .and_then(|drag| data.card_drop_index(y, drag));
                    if next != data.card_drop {
                        data.card_drop = next;
                        repaint = true;
                    }
                }
            }
            if repaint {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                data.tracking = false;
                if data.hover.is_some() || data.hover_tab.is_some() {
                    data.hover = None;
                    data.hover_tab = None;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if ptr.is_null() {
                return LRESULT(0);
            }
            let data = unsafe { &mut *ptr };
            let (x, y) = lparam_point(lp);
            if let Some(id) = data.editing_device.clone() {
                if data.device_row_contains(&id, x, y) {
                    return LRESULT(0);
                }
                data.commit_rename();
                data.relayout();
            }
            let hit = data.hit(x, y);
            if let Some(id) = hit {
                let is_slider = matches!(id, Id::AudioVolume(_))
                    || data
                        .rows
                        .iter()
                        .any(|row| matches!(row, RowLayout::Slider { id: rid, .. } if *rid == id));
                if is_slider {
                    data.drag = Some(id.clone());
                    data.apply_slider(&id, x);
                    unsafe {
                        SetCapture(hwnd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            } else if let Some((device_id, flow, disabled)) = data.audio_card_at(x, y) {
                data.card_drag = Some(CardDrag {
                    device_id,
                    flow,
                    disabled,
                    start_x: x,
                    start_y: y,
                    active: false,
                });
                data.card_drop = None;
                unsafe {
                    SetCapture(hwnd);
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if ptr.is_null() {
                return LRESULT(0);
            }
            let data = unsafe { &mut *ptr };
            let (x, y) = lparam_point(lp);
            if data
                .editing_device
                .as_deref()
                .is_some_and(|id| data.device_row_contains(id, x, y))
            {
                return LRESULT(0);
            }
            if let Some(drag) = data.card_drag.take() {
                let drop = data.card_drop.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                if drag.active
                    && let Some(drop) = drop
                {
                    data.commit_card_drag(&drag, drop);
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if let Some(id) = data.drag.take() {
                if id == Id::MuteVolume {
                    crate::sound::preview(settings::mute_sound());
                }
                unsafe {
                    let _ = ReleaseCapture();
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if let Some(id) = data.hit(x, y)
                && activate(data, id)
            {
                request_close(hwnd);
                return LRESULT(0);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                let dropped = data.card_drag.take().is_some();
                data.card_drop = None;
                let slider = data.drag.take().is_some();
                if dropped || slider {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if ptr.is_null() {
                return LRESULT(0);
            }
            let data = unsafe { &mut *ptr };
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            let step = px(72.0, data.scale) * if delta > 0 { -1 } else { 1 };
            data.scroll_by(step);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                if data.editing_device.is_some() {
                    data.edit_key(vk);
                    data.relayout();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if let Some(target) = data.capturing_shortcut {
                    if vk == VK_ESCAPE.0 {
                        // Esc removes the binding instead of closing the window.
                        match target {
                            ShortcutTarget::Microphone => settings::set_mute_shortcut(None),
                            ShortcutTarget::Audio => settings::set_audio_mute_shortcut(None),
                        }
                        data.capturing_shortcut = None;
                        crate::hotkey::uninstall();
                        if settings::mute_shortcut().is_some()
                            || settings::audio_mute_shortcut().is_some()
                        {
                            crate::hotkey::install(data.controller);
                        }
                    } else if !crate::hotkey::is_modifier(vk) {
                        let mods = crate::hotkey::current_modifiers();
                        match target {
                            ShortcutTarget::Microphone => {
                                settings::set_mute_shortcut(Some((vk as u32, mods)))
                            }
                            ShortcutTarget::Audio => {
                                settings::set_audio_mute_shortcut(Some((vk as u32, mods)))
                            }
                        }
                        data.capturing_shortcut = None;
                        crate::hotkey::install(data.controller);
                    }
                    data.relayout();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
            }
            if vk == VK_ESCAPE.0 {
                request_close(hwnd);
            }
            let _ = WHEEL_DELTA;
            return LRESULT(0);
        }
        WM_CHAR => {
            if !ptr.is_null() {
                let data = unsafe { &mut *ptr };
                if data.editing_device.is_some() {
                    data.edit_char((wp.0 & 0xFFFF) as u16);
                    data.relayout();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                let dragging_card = !ptr.is_null()
                    && unsafe { &*ptr }
                        .card_drag
                        .as_ref()
                        .is_some_and(|drag| drag.active);
                let cursor_id = if dragging_card { IDC_SIZEALL } else { IDC_HAND };
                let cursor = unsafe { LoadCursorW(None, cursor_id) }.unwrap_or_default();
                unsafe {
                    SetCursor(Some(cursor));
                }
                return LRESULT(1);
            }
        }
        WM_NCDESTROY => {
            if !ptr.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn lparam_point(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn post(controller: isize, message: u32) {
    unsafe {
        let _ = winaudio::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(HWND(controller as *mut c_void)),
            message,
            WPARAM(0),
            LPARAM(0),
        );
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// A measure DC and the font set, so the tests exercise the real value-column widths.
    fn fonts() -> (HDC, FontCache) {
        (unsafe { CreateCompatibleDC(None) }, FontCache::new(1.0))
    }

    fn toggle(id: u8) -> Row {
        Row::Toggle {
            id: Id::Sensor(id as usize),
            label: "x".to_string(),
            value: None,
            checked: false,
            enabled: true,
        }
    }

    #[test]
    fn audio_card_reorder_moves_within_its_group() {
        let full = vec![
            ("a".to_string(), false),
            ("b".to_string(), false),
            ("c".to_string(), false),
            ("x".to_string(), true),
            ("y".to_string(), true),
        ];
        assert_eq!(
            reordered_card_ids(&full, "a", false, 3),
            Some(vec!["b", "c", "a", "x", "y"].into_iter().map(String::from).collect())
        );
        assert_eq!(
            reordered_card_ids(&full, "c", false, 0),
            Some(vec!["c", "a", "b", "x", "y"].into_iter().map(String::from).collect())
        );
        assert_eq!(
            reordered_card_ids(&full, "x", true, 2),
            Some(vec!["a", "b", "c", "y", "x"].into_iter().map(String::from).collect())
        );
        assert_eq!(reordered_card_ids(&full, "b", false, 2), None);
    }

    #[test]
    fn slider_value_quantizes_and_clamps() {
        let track = RectPx::from_xywh(0, 0, 100, 6);
        assert_eq!(slider_value(-40, track, 60, 95, 5), 60);
        assert_eq!(slider_value(0, track, 60, 95, 5), 60);
        assert_eq!(slider_value(50, track, 60, 95, 5), 80);
        assert_eq!(slider_value(100, track, 60, 95, 5), 95);
        assert_eq!(slider_value(500, track, 60, 95, 5), 95);

        let offset = RectPx::from_xywh(0, 0, 100, 6);
        assert_eq!(slider_value(0, offset, -800, 800, 16), -800);
        assert_eq!(slider_value(50, offset, -800, 800, 16), 0);
        assert_eq!(slider_value(100, offset, -800, 800, 16), 800);
    }

    #[test]
    fn layout_rows_stacks_rows_and_reports_total_height() {
        let content = RectPx::from_xywh(0, 10, 200, 100);
        let (dc, fonts) = fonts();
        let (rows, total) = layout_rows(vec![Row::Section("A".to_string()), toggle(0)], content, 1.0, 0, dc, &fonts);
        // Heading 32, card top pad 8, toggle 46 + 2 gap, card bottom pad 6, next card gap 14.
        assert_eq!(total, 32 + 8 + 46 + 2 + 6 + 14);
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], RowLayout::Section { .. }));
        assert!(matches!(rows[1], RowLayout::Card { .. }));
        match &rows[2] {
            RowLayout::Toggle { rect, .. } => {
                assert_eq!(rect.top, 10 + 32 + 8);
                assert_eq!(rect.height(), 46);
            }
            _ => panic!("expected a toggle"),
        }
    }

    #[test]
    fn scrolling_shifts_rows_up() {
        let content = RectPx::from_xywh(0, 10, 200, 100);
        let (dc, fonts) = fonts();
        let (rows, _) = layout_rows(vec![toggle(0)], content, 1.0, 12, dc, &fonts);
        match &rows[0] {
            RowLayout::Toggle { rect, .. } => assert_eq!(rect.top, -2),
            _ => panic!("expected a toggle"),
        }
    }

    #[test]
    fn split_columns_start_together_and_take_the_taller_height() {
        let content = RectPx::from_xywh(0, 10, 400, 300);
        let (dc, fonts) = fonts();
        let split = Row::Split {
            left: vec![Row::Section("L".to_string()), toggle(0), toggle(1)],
            right: vec![Row::Section("R".to_string()), toggle(2)],
        };
        let (rows, total) = layout_rows(vec![split], content, 1.0, 0, dc, &fonts);
        // Left column: heading 32, card pad 8 + two 46px toggles + two 2px gaps + card pad 6, gap 14.
        assert_eq!(total, 32 + 8 + 46 + 2 + 46 + 2 + 6 + 14);
        let mut left_rows = 0;
        let mut right_rows = 0;
        for row in &rows {
            if let RowLayout::Toggle { rect, .. } = row {
                if rect.left < 200 {
                    left_rows += 1;
                } else {
                    right_rows += 1;
                }
            }
        }
        assert_eq!(left_rows, 2);
        assert_eq!(right_rows, 1);
        match rows.iter().find(|r| matches!(r, RowLayout::Section { .. })).unwrap() {
            RowLayout::Section { rect, .. } => {
                assert_eq!(rect.left, 0);
                assert_eq!(rect.width(), 192);
            }
            _ => unreachable!(),
        }
    }
}
