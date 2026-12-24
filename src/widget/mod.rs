//! Window plumbing.
//!
//! - A hidden top-level "controller" window receives broadcasts (TaskbarCreated after an
//!   Explorer restart, theme changes, device changes), owns the timer and the context menu.
//! - The visible "widget" is a layered child window of the taskbar (Shell_TrayWnd), placed
//!   just left of the notification area. It dies with Explorer and gets recreated.
//! - A worker thread scans devices and posts WM_APP_UPDATE to the controller.

mod menu;
mod settings_ui;
mod tray;

use crate::device::{Reading, Status, Tracker};
use crate::{
    airpods, airoha, akko, alienware, arbiter, armorx, areson, astro, asus, asus_rog, atk_bitmouse, atk_mercury, atk_serial,
    aula_headset, aula_keyboard, aula_mouse, barracuda_pro,
    bluetooth, cherry, chimera, coolermaster, corsair, corsair_compx, corsair_slipstream, crociris, dareu, darkrim,
    darmoshark, delux, device, diag, eightbitdo, endgame, evision, eweadn, fastpair, finalmouse, fractal, galaxy_buds,
    gamebooster, gamepads, gamesir_ble, gamesir_sapjoy, glorious, hyperx, ikf, jabra, jbl, jbl_speaker,
    headsetcontrol, hid_battery, history, init_com, keychron, known_receivers, kysona, lamzu, logitech, logitech_g435,
    overlay,
    logitech_g435_jieli, logitech_g735, machenike, maono, marshall, mchose, mchose_extra, mchose_keyboard, mchose_mouse, misc_mice, misc_mice_extra, moondrop, msi, niceboy, ninjutso,
    nothing_ear, notify, nuphy, nuphy_halo96, nzxt, phonelink, piao, plantronics, playstation, playstation_link, pressplay, pulsar, raigor, rapoo, rawm, razer,
    razer_headset, render, roccat, royal_kludge, royuan, scyrox, scuf, semico, settings, sinowealth, sonix, sony_headphones, sony_inzone, sony_inzone_serial, soundcore, sprime,
    steelseries, steelseries_elite, steelseries_headset, steam_controller, switch_pro, sysmonitor, turtlebeach,
    update, vaxee, vgn, vgn_client, via_dongle, wide, wobkey, xbox, zebronics, zenith,
    zhuaudio, zowie,
};
use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_APP_UPDATE: u32 = WM_APP + 1;
const WM_APP_MENU: u32 = WM_APP + 2;
/// Posted by the audio worker (src/audio/win32.rs) when devices, defaults or mutes change.
const WM_APP_AUDIO: u32 = 0x0401;
/// Close this instance after a successful driver install; a relaunched one is already waiting.
const WM_APP_EXIT: u32 = WM_APP + 3;
/// Opens the custom settings window (right-click on the widget or the fallback tray icon).
const WM_APP_SETTINGS: u32 = WM_APP + 4;
const TIMER_PLACE: usize = 1;
const TIMER_OVERLAY: usize = 2;
/// WM_POWERBROADCAST: resumed from sleep/hibernate.
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
/// Win11 secondary taskbars draw the clock with no HWND and have no TrayNotifyWnd, so the
/// widget reserves this width (at 100% DPI) instead of measuring one.
const CLOCK_RESERVE: i32 = 88;

/// HID++ is cheap to poll. Bluetooth reads wake the device's radio and HeadsetControl spawns
/// a process, so poll those less often.
const POLL_LOGITECH: Duration = Duration::from_secs(15);
const POLL_BLUETOOTH: Duration = Duration::from_secs(60);
/// COM ports, SetupAPI enumeration and RFCOMM/BLE reads can block for seconds; they do not
/// need the 15 s device poll.
const POLL_SLOW: Duration = Duration::from_secs(60);

static READINGS: Mutex<Option<Vec<Reading>>> = Mutex::new(None);
static SYS_SNAPSHOT: Mutex<Option<crate::sysmonitor::Snapshot>> = Mutex::new(None);
static WAKE: OnceLock<Sender<()>> = OnceLock::new();

struct App {
    controller: HWND,
    widget: HWND,
    tooltip: HWND,
    taskbar_created: u32,
    light: bool,
    /// Rendered widget size; (0, 0) when there is nothing to show.
    size: (i32, i32),
    /// Taskbar layout the current bitmap was rendered for.
    layout: Option<render::Layout>,
    /// Clickable rect of the microphone segment from the last render, in widget coordinates.
    mic: Option<(i32, i32, i32, i32)>,
    /// Clickable rect of the output-volume segment from the last render.
    volume: Option<(i32, i32, i32, i32)>,
    /// The main window; recreated on demand, kept across focus changes.
    settings: Option<settings_ui::SettingsWindow>,
}

thread_local! {
    static APP: RefCell<App> = const {
        RefCell::new(App {
            controller: null_mut(),
            widget: null_mut(),
            tooltip: null_mut(),
            taskbar_created: 0,
            light: false,
            size: (0, 0),
            layout: None,
            mic: None,
            volume: None,
            settings: None,
        })
    };
}

/// Short borrows only; never hold one across a Win32 call that can dispatch messages.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|a| f(&mut a.borrow_mut()))
}

pub fn run() {
    unsafe {
        let mutex_name = wide(r"Local\SETTMetter");
        CreateMutexW(null(), 0, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return; // already running
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // For the Task Scheduler calls behind "Start with Windows" (menu runs on this thread).
        crate::init_com();
        settings::drop_legacy_autostart();
        crate::update::cleanup();
        settings::register_app_id();
        diag::start();

        let hinst = GetModuleHandleW(null());
        let ctrl_class = wide("SETTMetterController");
        register(hinst, &ctrl_class, controller_proc);
        register(hinst, &wide("SETTMetterWidget"), widget_proc);

        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let controller = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            ctrl_class.as_ptr(),
            ctrl_class.as_ptr(),
            WS_POPUP,
            0, 0, 0, 0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        with(|a| {
            a.controller = controller;
            a.taskbar_created = taskbar_created;
            a.light = settings::light_theme();
        });

        let (tx, rx) = mpsc::channel();
        let _ = WAKE.set(tx);
        let controller_addr = controller as usize;
        crate::audio::start(controller_addr as isize);
        if settings::mute_shortcut().is_some() || settings::audio_mute_shortcut().is_some() {
            crate::hotkey::install(controller as isize);
        }
        // Default stack: the Windows/COM call chains (WinRT Bluetooth, PDH, hidapi) overflow a
        // 64 KiB stack on some machines.
        let _ = std::thread::spawn(move || worker(controller_addr, rx));
        let _ = std::thread::spawn(move || sysmonitor_worker(controller_addr));
        // Checks start after the device sources settle, then repeat hourly.
        update::start();

        overlay::init(hinst);
        ensure_widget();
        SetTimer(controller, TIMER_PLACE, 1000, None);
        SetTimer(controller, TIMER_OVERLAY, 500, None);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn register(hinst: HINSTANCE, class: &[u16], proc_: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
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
}

/// Debug builds: `--demo` shows fixed fake readings covering every visual state.
pub static DEMO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn demo_readings() -> Vec<Reading> {
    use crate::device::Kind;
    let r = |name: &str, kind, percent, charging, stale| Reading {
        id: name.into(),
        name: name.into(),
        kind,
        status: Status::Battery { percent, charging, stale },
        missed: 0,
    };
    vec![
        r("Headset", Kind::Headset, 64, true, false),
        r("Earbuds", Kind::Earbuds, 12, false, false),
        r("Mouse", Kind::Mouse, 87, false, true),
        r("Keyboard", Kind::Keyboard, 45, false, false),
    ]
}

fn worker(controller: usize, rx: Receiver<()>) {
    if DEMO.load(std::sync::atomic::Ordering::Relaxed) {
        *READINGS.lock().unwrap() = Some(demo_readings());
        unsafe { PostMessageW(controller as HWND, WM_APP_UPDATE, 0, 0) };
        return;
    }
    init_com();
    let mut api = match hidapi::HidApi::new() {
        Ok(api) => api,
        Err(e) => {
            diag::event("hid", format!("hidapi failed to start: {e}"));
            return;
        }
    };
    let mut logi = logitech::Logitech::new();
    let mut logi_g435 = logitech_g435::LogitechG435::default();
    let mut logi_g435_jieli = logitech_g435_jieli::G435Jieli::default();
    let mut logi_g735 = logitech_g735::LogitechG735::default();
    let mut delux = delux::Delux::default();
    let mut areson = areson::Areson::default();
    let mut asus = asus::Asus::default();
    let mut asus_rog = asus_rog::AsusRog::default();
    let mut arbiter = arbiter::Arbiter::default();
    let mut lamzu = lamzu::Lamzu::default();
    let mut endgame = endgame::Endgame::default();
    let mut vaxee = vaxee::Vaxee::default();
    let mut scyrox = scyrox::Scyrox::default();
    let mut ninjutso = ninjutso::Ninjutso;
    let mut sprime = sprime::Sprime;
    let mut finalmouse = finalmouse::Finalmouse::default();
    let mut pulsar = pulsar::Pulsar::default();
    let mut atk_bitmouse = atk_bitmouse::AtkBitmouse::default();
    let mut msi = msi::Msi::default();
    let mut misc_mice = misc_mice::MiscMice::default();
    let mut misc_mice_extra = misc_mice_extra::MiscMiceExtra::default();
    let mut fantech_extra = misc_mice_extra::FantechExtra::default();
    let mut armorx = armorx::Armorx::default();
    let mut atk_serial = atk_serial::AtkSerial::default();
    let mut nuphy_halo96 = nuphy_halo96::NuphyHalo96::default();
    let mut coolermaster = coolermaster::CoolerMaster::default();
    let mut zowie = zowie::Zowie::default();
    let mut evision = evision::Evision::default();
    let mut eweadn = eweadn::Eweadn::default();
    let mut royal_kludge = royal_kludge::RoyalKludge::default();
    let mut sonix = sonix::Sonix;
    let mut royuan = royuan::Royuan::default();
    let mut dareu = dareu::Dareu;
    let mut keychron = keychron::Keychron;
    let mut known_receivers = known_receivers::KnownReceivers::default();
    let mut cherry = cherry::Cherry;
    let mut wobkey = wobkey::Wobkey::default();
    let mut nuphy = nuphy::Nuphy::default();
    let mut via_dongle = via_dongle::ViaDongle::default();
    let mut glorious = glorious::Glorious::default();
    let mut akko = akko::Akko::default();
    let mut chimera = chimera::Chimera::default();
    let mut darmoshark = darmoshark::Darmoshark::default();
    let mut fractal = fractal::Fractal::default();
    let mut gamebooster = gamebooster::Gamebooster::default();
    let mut gamepads = gamepads::Gamepads::default();
    let mut zhuaudio = zhuaudio::Zhuaudio::default();
    let mut scuf = scuf::Scuf::default();
    let mut ikf = ikf::Ikf::default();
    let mut gamesir_sapjoy = gamesir_sapjoy::GameSirSapjoy::default();
    let mut gamesir_ble = gamesir_ble::GameSirBle::default();
    let mut rapoo = rapoo::Rapoo::default();
    let mut vgn_client = vgn_client::VgnClient::default();
    let mut jabra = jabra::Jabra;
    let mut jbl = jbl::Jbl;
    let mut moondrop = moondrop::Moondrop;
    let mut eightbitdo = eightbitdo::EightBitDo::default();
    let mut machenike = machenike::Machenike::default();
    let mut niceboy = niceboy::Niceboy::default();
    let mut piao = piao::Piao::default();
    let mut raigor = raigor::Raigor::default();
    let mut rawm = rawm::Rawm::default();
    let mut semico = semico::Semico::default();
    let mut sinowealth = sinowealth::Sinowealth::default();
    let mut vgn = vgn::Vgn::default();
    let mut zebronics = zebronics::Zebronics::default();
    let mut zenith = zenith::Zenith::default();
    let mut kysona = kysona::Kysona::default();
    let mut airoha = airoha::Airoha::default();
    let mut hyperx = hyperx::Hyperx::default();
    let mut roccat = roccat::Roccat::default();
    let mut astro = astro::Astro::default();
    let mut nzxt = nzxt::Nzxt::default();
    let mut plantronics = plantronics::Plantronics::default();
    let mut alienware = alienware::Alienware::default();
    let mut maono = maono::Maono::default();
    let mut crociris = crociris::Crociris::default();
    let mut darkrim = darkrim::Darkrim::default();
    let mut aula_headset = aula_headset::AulaHeadset::default();
    let mut aula_keyboard = aula_keyboard::AulaKeyboard::default();
    let mut aula_mouse = aula_mouse::AulaMouse::default();
    let mut pressplay = pressplay::Pressplay::default();
    let mut turtlebeach = turtlebeach::Turtlebeach::default();
    let mut sony_inzone = sony_inzone::SonyInzone::default();
    let mut sony_inzone_serial = sony_inzone_serial::SonyInzoneSerial::default();
    let mut playstation_link = playstation_link::PlayStationLink::default();
    let mut mchose = mchose::Mchose::default();
    let mut mchose_extra = mchose_extra::MchoseExtra::default();
    let mut mchose_keyboard = mchose_keyboard::MchoseKeyboard::default();
    let mut atk_mercury = atk_mercury::AtkMercury::default();
    let mut mchose_mice = mchose_mouse::MchoseMice::default();
    let mut corsair = corsair::Corsair::default();
    let mut corsair_compx = corsair_compx::CorsairCompx::default();
    let mut corsair_slipstream = corsair_slipstream::CorsairSlipstream::default();
    let mut hid_battery = hid_battery::HidBattery::default();
    let mut razer_headset = razer_headset::RazerHeadset::default();
    let mut barracuda_pro = barracuda_pro::BarracudaPro::default();
    let mut razer = razer::Razer::default();
    let mut steelseries_elite = steelseries_elite::SteelSeriesElite::default();
    let mut steelseries_headset = steelseries_headset::SteelSeriesHeadset::default();
    let mut steelseries = steelseries::SteelSeries::default();
    let mut steam_controller = steam_controller::SteamController::default();
    let mut switch_pro = switch_pro::SwitchPro::default();
    let mut tracker = Tracker::default();
    let mut alerts = notify::LowBatteryAlerts::default();
    let mut airpods = airpods::AirPods;
    let mut galaxy_buds = galaxy_buds::GalaxyBuds;
    let mut nothing_ear = nothing_ear::NothingEar;
    let mut fastpair = fastpair::FastPair;
    let mut marshall = marshall::Marshall;
    let mut jbl_speaker = jbl_speaker::JblSpeaker;
    let mut phonelink = phonelink::PhoneLink;
    let mut soundcore = soundcore::Soundcore;
    let mut sony_headphones = sony_headphones::SonyHeadphones;
    let mut bt = Vec::new();
    let mut last_bt: Option<Instant> = None;
    let mut last_slow: Option<Instant> = None;
    let mut forced = true;

    loop {
        let _ = api.refresh_devices();
        let mut obs = logi_g435.scan(&api);
        obs.extend(logi_g735.scan(&api));
        obs.extend(logi.scan(&api));
        obs.extend(playstation::scan(&api));
        obs.extend(delux.scan(&api));
        obs.extend(areson.scan(&api));
        obs.extend(asus.scan(&api));
        obs.extend(asus_rog.scan(&api));
        obs.extend(arbiter.scan(&api));
        obs.extend(lamzu.scan(&api));
        obs.extend(endgame.scan(&api));
        obs.extend(vaxee.scan(&api));
        obs.extend(scyrox.scan(&api));
        obs.extend(ninjutso.scan(&api));
        obs.extend(sprime.scan(&api));
        obs.extend(finalmouse.scan(&api));
        obs.extend(pulsar.scan(&api));
        obs.extend(atk_bitmouse.scan(&api));
        obs.extend(msi.scan(&api));
        obs.extend(misc_mice.scan(&api));
        obs.extend(coolermaster.scan(&api));
        obs.extend(zowie.scan(&api));
        obs.extend(evision.scan(&api));
        obs.extend(eweadn.scan(&api));
        obs.extend(royal_kludge.scan(&api));
        obs.extend(sonix.scan(&api));
        obs.extend(royuan.scan(&api));
        obs.extend(dareu.scan(&api));
        obs.extend(keychron.scan(&api));
        obs.extend(known_receivers.scan(&api));
        obs.extend(cherry.scan(&api));
        obs.extend(wobkey.scan(&api));
        obs.extend(nuphy.scan(&api));
        obs.extend(via_dongle.scan(&api));
        obs.extend(glorious.scan(&api));
        obs.extend(akko.scan(&api));
        obs.extend(chimera.scan(&api));
        obs.extend(darmoshark.scan(&api));
        obs.extend(fractal.scan(&api));
        obs.extend(gamebooster.scan(&api));
        obs.extend(gamepads.scan(&api));
        obs.extend(gamesir_sapjoy.scan(&api));
        obs.extend(eightbitdo.scan(&api));
        obs.extend(machenike.scan(&api));
        obs.extend(niceboy.scan(&api));
        obs.extend(piao.scan(&api));
        obs.extend(raigor.scan(&api));
        obs.extend(rawm.scan(&api));
        obs.extend(semico.scan(&api));
        obs.extend(sinowealth.scan(&api));
        obs.extend(vgn.scan(&api));
        obs.extend(zebronics.scan(&api));
        obs.extend(zenith.scan(&api));
        obs.extend(kysona.scan(&api));
        obs.extend(airoha.scan(&api));
        obs.extend(hyperx.scan(&api));
        obs.extend(roccat.scan(&api));
        obs.extend(astro.scan(&api));
        obs.extend(nzxt.scan(&api));
        obs.extend(plantronics.scan(&api));
        obs.extend(alienware.scan(&api));
        obs.extend(maono.scan(&api));
        obs.extend(crociris.scan(&api));
        obs.extend(darkrim.scan(&api));
        obs.extend(aula_headset.scan(&api));
        obs.extend(aula_keyboard.scan(&api));
        obs.extend(aula_mouse.scan(&api));
        obs.extend(pressplay.scan(&api));
        obs.extend(turtlebeach.scan(&api));
        obs.extend(sony_inzone.scan(&api));
        obs.extend(playstation_link.scan(&api));
        obs.extend(mchose.scan(&api));
        obs.extend(mchose_extra.scan(&api));
        obs.extend(mchose_keyboard.scan(&api));
        obs.extend(atk_mercury.scan(&api));
        obs.extend(mchose_mice.scan(&api));
        obs.extend(zhuaudio.scan(&api));
        obs.extend(corsair.scan(&api));
        obs.extend(corsair_compx.scan(&api));
        obs.extend(razer.scan(&api));
        obs.extend(steelseries_elite.scan(&api));
        obs.extend(steelseries_headset.scan(&api));
        obs.extend(steelseries.scan(&api));
        obs.extend(steam_controller.scan(&api));
        obs.extend(switch_pro.scan(&api));
        obs.extend(corsair_slipstream.scan(&api));
        obs.extend(razer_headset.scan(&api));
        obs.extend(barracuda_pro.scan(&api));
        obs.extend(hid_battery.scan(&api));
        obs.extend(xbox::scan());
        if forced || last_slow.is_none_or(|t| t.elapsed() >= POLL_SLOW) {
            obs.extend(logi_g435_jieli.scan(&api));
            obs.extend(misc_mice_extra.scan(&api));
            obs.extend(fantech_extra.scan(&api));
            obs.extend(armorx.scan(&api));
            obs.extend(atk_serial.scan(&api));
            obs.extend(nuphy_halo96.scan(&api));
            obs.extend(gamesir_ble.scan(&api));
            obs.extend(rapoo.scan(&api));
            obs.extend(vgn_client.scan(&api));
            obs.extend(jabra.scan(&api));
            obs.extend(jbl.scan(&api));
            obs.extend(moondrop.scan(&api));
            obs.extend(sony_inzone_serial.scan(&api));
            obs.extend(scuf.scan(&api));
            obs.extend(ikf.scan(&api));
            last_slow = Some(Instant::now());
        }
        if forced || last_bt.is_none_or(|t| t.elapsed() >= POLL_BLUETOOTH) {
            bt = bluetooth::scan();
            bt.extend(airpods.scan());
            bt.extend(galaxy_buds.scan());
            bt.extend(nothing_ear.scan());
            bt.extend(fastpair.scan());
            bt.extend(jbl_speaker.scan());
            bt.extend(marshall.scan());
            bt.extend(phonelink.scan());
            bt.extend(soundcore.scan());
            bt.extend(sony_headphones.scan());
            if let Some(exe) = headsetcontrol::find() {
                bt.extend(headsetcontrol::scan(&exe, |pid| device::read_natively(&obs, pid)));
            }
            last_bt = Some(Instant::now());
        }
        // Re-feed the last Bluetooth results between Bluetooth scans so they don't look gone.
        obs.extend(bt.iter().cloned());
        let readings = tracker.update(obs);
        let mut named = readings.clone();
        settings::apply_device_names(&mut named);
        alerts.check(&named);
        *READINGS.lock().unwrap() = Some(readings);
        unsafe { PostMessageW(controller as HWND, WM_APP_UPDATE, 0, 0) };
        trim_working_set();

        forced = match rx.recv_timeout(POLL_LOGITECH) {
            Ok(()) => {
                // Device changes come in bursts; let things settle, then scan once.
                std::thread::sleep(Duration::from_millis(1500));
                while rx.try_recv().is_ok() {}
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

/// Polls CPU/RAM/GPU/VRAM usage and CPU/GPU/SSD temperatures once a second, and redraws on every
/// sample (usage changes fast enough to want it).
fn sysmonitor_worker(controller: usize) {
    if DEMO.load(Ordering::Relaxed) {
        return;
    }
    init_com(); // needed on this thread for the WinRT toast temperature alerts use
    let mut mon = sysmonitor::SysMonitor::new();
    let mut temp_alerts = notify::TempAlerts::default();
    loop {
        let overlay_stats = overlay::stats();
        // Skip GPU queries only when neither the taskbar nor the overlay shows them.
        let hidden_gpu: Vec<String> = settings::hidden_gpu_sensors()
            .into_iter()
            .filter(|h| {
                let wanted_by_overlay = if h.starts_with("gputemp") {
                    overlay_stats & overlay::STAT_GPU_TEMP != 0
                } else if h.starts_with("vram") {
                    overlay_stats & overlay::STAT_VRAM != 0
                } else if h.starts_with("gpu") {
                    overlay_stats & overlay::STAT_GPU != 0
                } else {
                    false
                };
                !wanted_by_overlay
            })
            .collect();
        let raw = mon.sample(&hidden_gpu);
        if raw.cpu_temp.is_none()
            && mon.pawnio_missing()
            && settings::sensor_mask() & sysmonitor::BIT_CPU_TEMP != 0
            && !settings::pawnio_prompted()
        {
            settings::set_pawnio_prompted();
            ask_pawnio_install(controller);
        }
        let gpu_temps: Vec<_> = raw.gpus.iter().map(|g| g.temp).collect();
        temp_alerts.check(raw.cpu_temp, &gpu_temps);
        history::push(&raw);
        *SYS_SNAPSHOT.lock().unwrap() = Some(raw);
        unsafe { PostMessageW(controller as HWND, WM_APP_UPDATE, 0, 0) };
        trim_working_set();
        std::thread::sleep(Duration::from_millis(settings::refresh_interval_ms()));
    }
}

fn raw_snapshot() -> Option<sysmonitor::Snapshot> {
    SYS_SNAPSHOT.lock().unwrap().clone()
}

fn sys_snapshot() -> Option<sysmonitor::Snapshot> {
    raw_snapshot().map(|s| s.apply(settings::sensor_mask(), &settings::hidden_gpu_sensors()))
}

/// One-time offer for CPU temperature, which needs the PawnIO kernel driver. Yes installs it
/// through winget (`namazso.PawnIO`, silent) and restarts the app; when winget is missing or
/// fails, the vendor's download page opens instead.
fn ask_pawnio_install(controller: usize) {
    let cpu = sysmonitor::cpu_brand();
    let cpu = if cpu.is_empty() { "This CPU".to_string() } else { cpu };
    let text = wide(&format!(
        "{cpu} can report its temperature only through the PawnIO driver (by namazso), which is not \
         installed on this PC.\n\n\
         Install it now through winget? It downloads the official signed installer (about 3 MB), runs it \
         silently, and reopens SETTMetter. If winget isn't available, the download page opens instead.\n\n\
         Choosing No leaves CPU temperature unavailable; the menu keeps an item to install it later."
    ));
    let caption = wide("CPU temperature");
    let answer =
        unsafe { MessageBoxW(null_mut(), text.as_ptr(), caption.as_ptr(), MB_YESNO | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST) };
    diag::event("cpu temp", format!("driver prompt: {}", if answer == IDYES { "install via winget" } else { "declined" }));
    if answer == IDYES {
        install_pawnio_driver(controller);
    } else {
        diag::event("cpu temp", "declined: CPU temperature stays unavailable");
    }
}

/// winget takes a while, so this runs off the polling thread. On success the app relaunches, so
/// the new process opens the driver from scratch; a failure (or no winget) falls back to the
/// vendor page.
pub(super) fn install_pawnio_driver(controller: usize) {
    std::thread::spawn(move || match sysmonitor::install_pawnio() {
        Ok(()) => {
            diag::event("cpu temp", "PawnIO installed via winget, restarting");
            restart(controller);
        }
        Err(e) => {
            diag::event("cpu temp", format!("PawnIO install failed: {e}"));
            open_pawnio_page();
        }
    });
}

/// Menu's update item: install the release a check already found, or run a check when none
/// was found yet.
pub(super) fn update_action(controller: usize) {
    std::thread::spawn(move || {
        init_com();
        if update::available().is_some() {
            match update::install() {
                Ok(()) => restart(controller),
                Err(e) => {
                    diag::event("update", format!("install failed: {e}"));
                    let _ = notify::show("Update failed", &e);
                }
            }
        } else {
            update::check(true);
        }
    });
}

/// Relaunches the app. The new process starts with `--restart`, which waits for this instance's
/// single-instance mutex to be released.
fn restart(controller: usize) {
    let Ok(exe) = std::env::current_exe() else { return };
    let pid = std::process::id().to_string();
    if std::process::Command::new(exe).args(["--restart", pid.as_str()]).spawn().is_err() {
        return; // keep running: the sample loop still retries the driver
    }
    unsafe { PostMessageW(controller as HWND, WM_APP_EXIT, 0, 0) };
}

/// Closes the tray icon and both windows, which ends the message loop.
pub(crate) unsafe fn shutdown(hwnd: HWND) {
    tray::set_tray_icon(false);
    overlay::shutdown();
    let widget = with(|a| a.widget);
    if !widget.is_null() {
        DestroyWindow(widget);
    }
    DestroyWindow(hwnd);
}

/// The official PawnIO download page, in the default browser.
fn open_pawnio_page() {
    let (op, url) = (wide("open"), wide("https://pawnio.eu/"));
    unsafe { ShellExecuteW(null_mut(), op.as_ptr(), url.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

/// The app is idle between scans, so hand its pages back to Windows until the next one.
/// They move to the standby list and come back cheaply when touched.
fn trim_working_set() {
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

fn wake() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.send(());
    }
}

fn readings() -> Vec<Reading> {
    let mut readings = READINGS.lock().unwrap().clone().unwrap_or_default();
    settings::apply_device_names(&mut readings);
    readings
}

/// Taskbar holding the widget: the one on the screen picked in the menu, or the primary one
/// when no screen was picked or the picked screen is gone (unplugged).
unsafe fn find_tray() -> HWND {
    let primary = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
    let wanted = settings::screen();
    if wanted == 0 {
        return primary;
    }
    taskbars()
        .into_iter()
        .find(|(number, _)| *number == wanted)
        .map_or(primary, |(_, tray)| tray)
}

/// Every taskbar on screen, with the Windows display number of its monitor. Secondary taskbars
/// only exist while "Show my taskbar on all displays" is on (Settings > Personalization > Taskbar).
unsafe fn taskbars() -> Vec<(u32, HWND)> {
    let mut trays = Vec::new();
    EnumWindows(Some(collect_tray_window), &mut trays as *mut _ as LPARAM);
    let mut screens: Vec<_> = trays
        .into_iter()
        .filter_map(|tray| Some((display_number(MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST))?, tray)))
        .collect();
    screens.sort_by_key(|(number, _)| *number);
    screens
}

unsafe extern "system" fn collect_tray_window(hwnd: HWND, data: LPARAM) -> BOOL {
    let mut class = [0u16; 32];
    let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
    let name = String::from_utf16_lossy(&class[..len]);
    if name == "Shell_TrayWnd" || name == "Shell_SecondaryTrayWnd" {
        (*(data as *mut Vec<HWND>)).push(hwnd);
    }
    1
}

/// Windows display number from a monitor handle, e.g. `1` for `\\.\DISPLAY1` (the number shown
/// in Settings > Display).
unsafe fn display_number(hmon: HMONITOR) -> Option<u32> {
    let mut info: MONITORINFOEXW = zeroed();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut info as *mut _ as *mut MONITORINFO) == 0 {
        return None;
    }
    let len = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
    let name = String::from_utf16_lossy(&info.szDevice[..len]);
    name.strip_prefix(r"\\.\DISPLAY")?.parse().ok()
}

/// Screens whose taskbar can host the widget, with whether each is the primary monitor.
pub(super) unsafe fn screens() -> Vec<(u32, bool)> {
    let primary = MonitorFromWindow(FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()), MONITOR_DEFAULTTONEAREST);
    taskbars()
        .into_iter()
        .map(|(number, tray)| (number, MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST) == primary))
        .collect()
}

/// Moves the widget (and its tooltip) to another screen's taskbar.
pub(super) unsafe fn select_screen(number: u32) {
    settings::set_screen(number);
    destroy_widget();
    ensure_widget();
}

unsafe fn destroy_widget() {
    let (widget, tooltip) = with(|a| {
        let (widget, tooltip) = (a.widget, a.tooltip);
        a.widget = null_mut();
        a.tooltip = null_mut();
        a.size = (0, 0);
        a.layout = None;
        (widget, tooltip)
    });
    if !tooltip.is_null() {
        DestroyWindow(tooltip);
    }
    if !widget.is_null() {
        DestroyWindow(widget);
    }
}

unsafe fn ensure_widget() {
    let tray = find_tray();
    let widget = with(|a| a.widget);
    // Still attached to the right taskbar? A taskbar restart or another screen recreates it.
    if !widget.is_null() && IsWindow(widget) != 0 && GetParent(widget) == tray {
        return;
    }
    destroy_widget();
    if tray.is_null() {
        return; // Explorer not up yet; the timer retries.
    }
    let class = wide("SETTMetterWidget");
    let w = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class.as_ptr(),
        null(),
        WS_CHILD | WS_CLIPSIBLINGS,
        0, 0, 1, 1,
        tray,
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    let controller = with(|a| a.controller);
    let tip = create_tooltip(controller, w);
    with(|a| {
        a.widget = w;
        a.tooltip = tip;
        a.size = (0, 0);
        a.layout = None;
    });
    redraw();
}

/// Hover tooltip listing each device's full name and status.
unsafe fn create_tooltip(owner: HWND, widget: HWND) -> HWND {
    let icc = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_WIN95_CLASSES };
    InitCommonControlsEx(&icc);
    let tip = CreateWindowExW(
        WS_EX_TOPMOST,
        wide("tooltips_class32").as_ptr(),
        null(),
        WS_POPUP | TTS_NOPREFIX | TTS_ALWAYSTIP,
        CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT,
        owner,
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    if tip.is_null() {
        return tip;
    }
    let mut text = wide("");
    let mut ti = tool_info(widget, owner, &mut text);
    SendMessageW(tip, TTM_ADDTOOLW, 0, &mut ti as *mut _ as LPARAM);
    SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, 600); // enables multi-line text
    tip
}

unsafe fn tool_info(widget: HWND, owner: HWND, text: &mut [u16]) -> TTTOOLINFOW {
    let mut ti: TTTOOLINFOW = zeroed();
    ti.cbSize = size_of::<TTTOOLINFOW>() as u32;
    ti.uFlags = TTF_IDISHWND | TTF_SUBCLASS;
    ti.hwnd = owner;
    ti.uId = widget as usize;
    ti.lpszText = text.as_mut_ptr();
    ti
}

unsafe fn set_tooltip_text(lines: &[String]) {
    let (tip, widget, controller) = with(|a| (a.tooltip, a.widget, a.controller));
    if tip.is_null() {
        return;
    }
    let mut text = wide(&lines.join("\r\n"));
    let ti = tool_info(widget, controller, &mut text);
    SendMessageW(tip, TTM_UPDATETIPTEXTW, 0, &ti as *const _ as LPARAM);
}

unsafe fn redraw() {
    let (widget, light) = with(|a| (a.widget, a.light));
    if widget.is_null() || IsWindow(widget) == 0 {
        return;
    }
    let tray = find_tray();
    if tray.is_null() {
        return;
    }
    let layout = taskbar_layout(tray);
    let dpi = GetDpiForWindow(tray).max(96);
    let hidden = settings::hidden_devices();
    // Disconnected devices drop off the bar (they stay listed in the right-click menu).
    let shown: Vec<_> = readings()
        .into_iter()
        .filter(|r| !hidden.contains(&r.id) && r.status != Status::NotConnected)
        .collect();
    let mut lines: Vec<String> = shown.iter().map(|r| format!("{}: {}", r.name, r.status)).collect();
    let items: Vec<_> = shown.iter().map(|r| (r.kind, r.status)).collect();
    let overlay_items: Vec<overlay::Item> = shown
        .iter()
        .filter_map(|r| match r.status {
            Status::Battery { percent, charging, .. } => Some(overlay::Item {
                kind: r.kind,
                name: r.name.clone(),
                percent,
                charging,
                low: percent <= 20 && !charging,
            }),
            Status::NotConnected => None,
        })
        .collect();
    let overlay_stats = raw_snapshot()
        .map(|raw| overlay::stats_from(&raw, overlay::stats()))
        .unwrap_or_default();
    overlay::set_items(overlay_items, overlay_stats);
    let sys = sys_snapshot();
    if let Some(s) = &sys {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        if let Some((name, pct)) = &s.top_cpu_process {
            lines.push(format!("Top CPU: {name} ({pct:.0}%)"));
        }
        if let Some((name, mb)) = &s.top_ram_process {
            lines.push(format!("Top RAM: {name} ({mb:.0} MB)"));
        }
        if let Some((name, pct)) = &s.top_gpu_process {
            lines.push(format!("Top GPU: {name} ({pct:.0}%)"));
        }
    }
    let audio = crate::audio::engine().map(|engine| engine.snapshot());
    if let Some(state) = &audio {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        let name_of = |id: &str| state.device(id).map(|d| d.name.clone()).unwrap_or_else(|| "none".to_string());
        lines.push(format!(
            "Output: {} ({}, {})",
            name_of(&state.roles.default_output_id),
            if state.lock_enabled { "locked" } else { "unlocked" },
            if state.are_active_outputs_muted() { "muted" } else { "live" }
        ));
        let mic = state.device(&state.roles.default_input_id);
        let mic_name = name_of(&state.roles.default_input_id);
        lines.push(format!("Mic: {mic_name} ({})", if mic.is_some_and(|d| d.muted) { "muted" } else { "live" }));
    }
    // `Some(muted)` when there is an active microphone to show and toggle. Always the Windows
    // endpoint state: with Discord sync on, Break (or our click) toggles this AND Discord.
    let mic = if settings::show_mic() {
        audio.as_ref().and_then(|state| {
            let has_mic = state.devices.iter().any(|d| {
                d.flow == crate::audio::model::DeviceFlow::Input
                    && (d.id == state.roles.default_input_id || d.id == state.roles.comms_input_id)
            });
            has_mic.then(|| state.are_active_mics_muted())
        })
    } else {
        None
    };
    let output_muted = if settings::show_volume() {
        audio.as_ref().and_then(|state| {
            let has_output = state.devices.iter().any(|d| {
                d.flow == crate::audio::model::DeviceFlow::Output
                    && (d.id == state.roles.default_output_id
                        || d.id == state.roles.comms_output_id)
            });
            has_output.then(|| state.are_active_outputs_muted())
        })
    } else {
        None
    };
    set_tooltip_text(&lines);
    let all_hidden = items.is_empty()
        && sys.as_ref().is_none_or(|s| s.all_hidden())
        && mic.is_none()
        && output_muted.is_none();
    tray::set_tray_icon(all_hidden);
    let rendered = if items.is_empty() && sys.is_none() && mic.is_none() && output_muted.is_none() {
        render::Rendered {
            size: (0, 0),
            mic: None,
            volume: None,
        }
    } else {
        render::draw(
            widget,
            &items,
            sys.as_ref(),
            settings::icon_mask(),
            dpi,
            layout,
            light,
            mic,
            output_muted,
            settings::widget_spacing(),
        )
    };
    let size = rendered.size;
    with(|a| {
        a.size = size;
        a.layout = Some(layout);
        a.mic = rendered.mic;
        a.volume = rendered.volume;
    });
    place();
}

/// A taskbar docked left/right is taller than wide; lay the widget out as a column there.
unsafe fn taskbar_layout(tray: HWND) -> render::Layout {
    let mut tr: RECT = zeroed();
    GetWindowRect(tray, &mut tr);
    let (w, h) = (tr.right - tr.left, tr.bottom - tr.top);
    if h > w {
        render::Layout::Column { width: w }
    } else {
        render::Layout::Row { height: h }
    }
}

/// Keeps the widget next to the notification area (left of it on a horizontal taskbar, above
/// it on a vertical one) and above the taskbar's XAML content.
pub(super) unsafe fn place() {
    let (widget, (width, height), rendered) = with(|a| (a.widget, a.size, a.layout));
    if widget.is_null() || IsWindow(widget) == 0 {
        return;
    }
    let tray = find_tray();
    if tray.is_null() {
        return;
    }
    // Taskbar moved to another edge or resized: the bitmap was drawn for the old shape.
    if rendered != Some(taskbar_layout(tray)) {
        redraw(); // sets the new layout, then calls back here
        return;
    }
    if width == 0 {
        ShowWindow(widget, SW_HIDE); // nothing to show
        return;
    }
    let mut tr: RECT = zeroed();
    GetWindowRect(tray, &mut tr);
    let mut nr: RECT = zeroed();
    let notify = FindWindowExW(tray, null_mut(), wide("TrayNotifyWnd").as_ptr(), null());
    // Win11 secondary taskbars have no TrayNotifyWnd; there the clock is rightmost, so keep the
    // widget left of it too.
    let clock = FindWindowExW(tray, null_mut(), wide("SystemTray.OmniButton").as_ptr(), null());
    let has_notify = !notify.is_null() && GetWindowRect(notify, &mut nr) != 0 && nr.right > nr.left;
    let has_clock = !has_notify && !clock.is_null() && GetWindowRect(clock, &mut nr) != 0 && nr.right > nr.left;
    let dpi = GetDpiForWindow(tray).max(96) as i32;
    let margin = 4 * dpi / 96;
    let offset = settings::widget_offset() * dpi / 96;
    let (x, y) = match rendered {
        Some(render::Layout::Column { .. }) => {
            let bottom = if has_notify || has_clock { nr.top } else { tr.bottom - CLOCK_RESERVE * dpi / 96 };
            (0, bottom - tr.top - height - margin - offset)
        }
        _ => {
            let right = if has_notify || has_clock { nr.left } else { tr.right - CLOCK_RESERVE * dpi / 96 };
            (right - tr.left - width - margin - offset, 0)
        }
    };

    let mut cur: RECT = zeroed();
    GetWindowRect(widget, &mut cur);
    let moved = cur.left - tr.left != x
        || cur.top - tr.top != y
        || cur.right - cur.left != width
        || cur.bottom - cur.top != height;
    let on_top = GetWindow(tray, GW_CHILD) == widget;
    if moved || !on_top || IsWindowVisible(widget) == 0 {
        SetWindowPos(widget, HWND_TOP, x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

unsafe extern "system" fn controller_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = with(|a| a.taskbar_created);
    match msg {
        WM_APP_UPDATE => {
            redraw();
            with_settings(|window| window.invalidate());
        }
        WM_APP_AUDIO => {
            redraw();
            with_settings(|window| window.invalidate());
        }
        WM_TIMER => {
            ensure_widget();
            place();
            overlay::tick();
        }
        WM_SETTINGCHANGE => {
            with(|a| a.light = settings::light_theme());
            redraw();
            overlay::tick();
        }
        WM_DEVICECHANGE => {
            wake();
            return 1;
        }
        WM_POWERBROADCAST => {
            if wp == PBT_APMRESUMEAUTOMATIC {
                wake(); // PC woke from sleep: devices may have changed meanwhile
            }
            return 1;
        }
        WM_APP_MENU => menu::show_menu(hwnd),
        crate::hotkey::WM_APP_MUTE_KEY => {
            // Physical shortcut: mute the Windows microphone. An app bound to the same key
            // (Discord) reacts on its own.
            if let Some(engine) = crate::audio::engine() {
                engine.toggle_active_mics_mute();
            }
            redraw();
        }
        crate::hotkey::WM_APP_AUDIO_MUTE_KEY => {
            if let Some(engine) = crate::audio::engine() {
                engine.toggle_active_outputs_mute();
            }
            redraw();
        }
        WM_APP_SETTINGS => {
            // The tray icon callback fires for every mouse message; only open on a real click.
            let mouse = lp as u32;
            if mouse == WM_LBUTTONUP || mouse == WM_RBUTTONUP {
                settings_ui::open();
            }
        }
        WM_APP_EXIT => shutdown(hwnd),
        WM_DESTROY => PostQuitMessage(0),
        m if m == taskbar_created && m != 0 => {
            // Explorer restarted: the old widget died with the old taskbar.
            with(|a| a.widget = null_mut());
            ensure_widget();
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

/// Opens the main window directly on the integrated Audio General page.
pub(super) fn open_flyout() {
    settings_ui::open_audio();
}

/// Runs `f` on the settings window with `App` not borrowed.
fn with_settings(f: impl FnOnce(&settings_ui::SettingsWindow)) {
    let Some(window) = with(|a| a.settings.take()) else {
        return;
    };
    f(&window);
    with(|a| a.settings = Some(window));
}

/// True when the click landed on the microphone segment of the widget.
fn on_mic(lp: LPARAM) -> bool {
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    with(|a| a.mic).is_some_and(|(mx, my, mw, mh)| {
        x >= mx && x < mx + mw && y >= my && y < my + mh
    })
}

/// True when the click landed on the volume segment of the widget.
fn on_volume(lp: LPARAM) -> bool {
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    with(|a| a.volume).is_some_and(|(vx, vy, vw, vh)| {
        x >= vx && x < vx + vw && y >= vy && y < vy + vh
    })
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONUP => {
            // Only the volume and microphone glyphs react to a left click.
            if on_volume(lp) {
                if let Some(engine) = crate::audio::engine() {
                    engine.toggle_active_outputs_mute();
                }
                redraw();
            } else if on_mic(lp) {
                if let Some((vk, mods)) = settings::mute_shortcut()
                    && crate::hotkey::discord_running()
                {
                    // Send the same key so an app bound to it (Discord) follows the click.
                    crate::hotkey::send_shortcut(vk, mods);
                }
                if let Some(engine) = crate::audio::engine() {
                    engine.toggle_active_mics_mute();
                }
                redraw();
            }
            0
        }
        WM_RBUTTONUP => {
            // Right click on the volume opens Audio Output, on the mic Audio Input; anywhere
            // else it opens the settings window.
            if on_volume(lp) {
                settings_ui::open_audio_output();
            } else if on_mic(lp) {
                settings_ui::open_audio_input();
            } else {
                settings_ui::open();
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
