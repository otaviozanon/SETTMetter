<div align="center">

<img src="assets/icon-64.png" width="88" alt="SETTMetter icon">

# SETTMetter

**Battery levels for your wireless devices and live system monitoring — right on the Windows 11 taskbar.**

Small native Rust app: no installer, no web view, no runtime, no background service.

</div>

SETTMetter lives next to the notification area as a compact, theme-aware taskbar widget. It reads supported wireless mice, keyboards, headsets, controllers and audio devices, shows CPU/RAM/GPU/VRAM usage and temperatures beside them, and opens a full settings window on right-click to control everything — including a matching audio panel and a game overlay.

The only outbound network request is the update check against GitHub Releases.

## Features

- **Devices** — battery and status for a broad set of wireless gear:
  - **Mice** — Logitech (HID++, G435/G735/Centurion), Razer, Corsair, SteelSeries, Glorious, WLMouse, Hitscan, Lamzu, Arbiter, Endgame Gear, VAXEE, Zowie, MSI, Cooler Master, Pulsar, Scyrox, Ninjutso (Sora V2/V3), Sprime, Finalmouse, ATK/VXE, G-Wolves, Redragon, MCHOSE, DAREU, Delux, Kysona, Darmoshark, ASUS ROG, Rapoo, VGN Client, Incott/Wraith, and the shared-receiver table covering HATOR, ENDORFY, AJAZZ, CHERRY, Turtle Beach, Sony INZONE, Akko, XIBERIA, Semico, NearLink, C-Media, Pwnage and more.
  - **Keyboards** — Keychron, Evision (ATK/VGN/AULA/Redragon), SONiX, Rongyuan, DAREU, Royal Kludge, Wobkey, CHERRY, NuPhy and Semico.
  - **Headsets and audio** — HyperX, Astro, ROCCAT, NZXT, Plantronics, Alienware, MAONO, CROCIRIS, DARKRIM, Press Play, Fractal, AULA, Airoha-dongle headsets (Audeze Maxwell, AKG N9, ENDORFY Viro), Turtle Beach Stealth 600/700 Gen 3, Sony INZONE, PlayStation Link, JBL, Jabra, Soundcore, Marshall, Moondrop, Phone Link, AirPods/Beats, Galaxy Buds, Nothing Ear, Fast Pair, and optional [HeadsetControl](https://github.com/Sapd/HeadsetControl) devices.
  - **Controllers** — Xbox, PlayStation, Switch Pro, Steam, GameSir (Nova, Cyclone, G7 Pro), Flydigi, BEITONG, MOJHON, SCUF Nemesis, iKF, and generic USB HID.
- **Sensors** — CPU, RAM, GPU and VRAM usage plus CPU/GPU/SSD temperatures, each individually toggleable, including per-adapter GPU toggles.
- **Presets** — one-click sensor and icon combinations.
- **Alerts** — CPU/GPU temperature thresholds with hysteresis, and a low-battery notification when a device drops to 15%.
- **History** — a popup graph showing the last ~5 minutes of CPU/RAM/GPU usage.
- **Audio** — control audio from the same main window under five dedicated pages:
  - **Audio General** — mute microphone and output, show their icons in the widget, configure separate mute shortcuts, mute sound and volume.
  - **Audio Output** — per-device default, communications, volume, mute, enhancements, disable and pin controls.
  - **Audio Input** — the same controls plus _Listen to this device_ and listen target selection.
  - **Audio Profile** — save, load and delete audio profiles.
  - **Audio Settings** — lock default devices, separate Communications, automatic enhancement/unused-device disabling and audio service tools.
- **Microphone and volume indicators** — volume and mic glyphs sit at the end of the widget and turn red/slashed while the active outputs or microphones are muted. Left-click toggles mute; right-click opens the main window directly on **Audio Output** or **Audio Input**. Each icon can be hidden in **Audio General**, which also has separate **Mute microphone shortcut** (default `Break`) and **Mute audio shortcut** bindings; the mute sound cue uses synthesized or spoken feedback.
- **Game overlay** — shows battery levels over full-screen games or always on top, in a corner or dragged anywhere, with size, opacity, hide-from-capture, device names and low-battery-only options.
- **Native window** — the settings window uses a standard Windows frame (move, resize, minimize, maximize, close), a dark/light title bar matching the app theme, and the app icon in the title bar and taskbar.
- **SETTPixel-style layout** — grouped sidebar (System, Audio, App), cards, switches, segmented pills and sliders with an orange accent matching the app icon. Changes apply immediately.
- **Fallback tray icon** — keeps the settings menu reachable even when every device and sensor is hidden.
- **Updates** — checks GitHub Releases at launch and hourly; a newer version can be installed directly from the window and restarts automatically.
- **Private** — no accounts, no telemetry; only the update check leaves the machine.

## Download

Grab `SETTMetter.exe` from the [latest release](https://github.com/otaviozanon/SETTMetter/releases/latest) and run it. No install step: the widget attaches to the taskbar and stays there.

Requires Windows 11 x64. Administrator rights are required because the manifest requests elevation (needed for CPU temperature monitoring).

**Start with Windows** (off by default) registers a logon task with highest privileges, since Windows blocks elevated programs started from the Run key.

**CPU temperature** needs the [PawnIO](https://pawnio.eu) driver, a one-time signed install. Without it the reading falls back to Windows' ACPI thermal zone, which most desktop boards do not expose. SETTMetter can install it through `winget` (`namazso.PawnIO`) and reopen itself afterward; the same action remains available in **General**. **Copy diagnostics** reports which source answered, or why none did.

## Usage

Right-click the widget (or the fallback tray icon) to open the main window. Right-click the volume glyph for **Audio Output** or the microphone glyph for **Audio Input**.

| Page               | What it controls                                                                                                                                 |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Sensors**        | Live CPU/RAM/GPU/VRAM/SSD readings next to each checkbox, per-adapter GPU rows and quick presets.                                                |
| **Display**        | Taskbar icons, refresh rate, target monitor, manual offset, spacing and text scale.                                                              |
| **Alerts**         | Low-battery notifications and CPU/GPU temperature thresholds.                                                                                    |
| **Devices**        | Every detected device and its reading; uncheck to hide it from the taskbar.                                                                      |
| **Audio General**  | Microphone/output mute, widget icon visibility, separate mute shortcuts, mute sound and volume.                                                |
| **Audio Output**   | Playback devices: Default, Communications, volume, mute, enhancements, disable, pin.                                                             |
| **Audio Input**    | Recording devices with the same controls plus listen routing.                                                                                    |
| **Audio Profile**  | Save, apply and delete audio profiles.                                                                                                           |
| **Audio Settings** | Default-device lock, separate Communications, automatic device handling and service restart.                                                     |
| **Game overlay**   | Overlay toggle and preview, position (Top left / Top right / Custom drag), display condition, size, opacity, capture hiding and content filters. |
| **General**        | Start with Windows, updates, refresh, history, diagnostics, device probe, CPU driver, classic menu and exit.                                     |

**Mouse controls**

- Left-click the volume glyph: toggle mute on the active outputs; right-click: open **Audio Output**.
- Left-click the mic glyph: toggle microphone mute; right-click: open **Audio Input**.
- Left-click elsewhere on the widget: no action.
- Right-click the mic glyph: open the main window on **Audio Input**.
- Right-click elsewhere on the widget: open the main window on the last page.
- Hover the widget: full device names and status, top CPU/RAM/GPU processes and current audio defaults.

**Window controls**

- Use the native title bar to move, resize, minimize, maximize or close the window.
- The header **power** button exits SETTMetter; a second click confirms, same as **Exit SETTMetter**.
- For **Custom** overlay position: choose it, drag the overlay where you want it, then right-click or double-click to finish. Choosing Top left or Top right resets the custom position.

## How it works

- **Taskbar widget** — a transparent child window attached to the taskbar next to the notification area, drawn with per-pixel alpha text.
- **Main window** — one native-framed window with a single custom painter: 32-bit DIB back buffer, GDI text, rounded cards and the Windows light/dark theme.
- **Devices** — Logitech HID++ feature queries, Bluetooth LE GATT Battery Service, classic Bluetooth properties, Xbox controllers, raw input reports for DualSense/DualShock and vendor dongle protocols for the remaining brands.
- **Sensors** — PDH performance counters for CPU/RAM/disk, DXGI plus D3DKMT/NVML for GPU usage, VRAM and temperature, and a PawnIO-based MSR reader for CPU package temperature.
- **Audio** — the audio engine uses Core Audio and policy configuration for device locking, endpoint control, listen routing, per-app profiles and service management.
- **Game overlay** — a layered, click-through, never-activated topmost window rendered with `UpdateLayeredWindow` from a GDI mask/color pass; it never reads or injects into a game.
- **Settings** — hot-path values (hidden devices/sensors, masks, refresh interval) are cached in memory and reloaded after changes instead of reading the registry on every redraw.

## Credits

- [taskbar-battery](https://github.com/renanleonel/windows-taskbar-battery) by Renan Leonel — the base this project was forked from.
- [audio-lock](https://github.com/Paragon-Tweaks/audio-lock) by Paragon Tweaks — the audio device lock, microphone mute, profile manager and audio panel design (GPL-3.0).
- [PawnIO](https://pawnio.eu) by namazso — the MSR/SMN driver and the `IntelMSR`/`AMDFamily17` modules embedded in `assets/pawnio` (driver GPL-2.0, modules LGPL-2.1, see `assets/pawnio/COPYING.LGPL-2.1`).
- [Wireless-Device-Battery-Monitor](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor), [Solaar](https://github.com/pwr-Solaar/Solaar), [HeadsetControl](https://github.com/Sapd/HeadsetControl), [MchoseBatteryTray](https://github.com/HifumiDaisuki01/MchoseBatteryTray), [OpenRazer](https://github.com/openrazer/openrazer), [rivalcfg](https://github.com/flozz/rivalcfg), [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub), [Joule](https://github.com/DillanCidral/Joule), [TrafficMonitor](https://github.com/zhongyang219/TrafficMonitor) — protocol research, hardware validation and the taskbar placement technique.

Not affiliated with or endorsed by Logitech, Razer, Corsair, SteelSeries, MCHOSE, Delux, Compx, Redragon, Pulsar, Fallen, Sony, Apple, NVIDIA or Microsoft. All trademarks belong to their owners.

## Licence

This program is free software: you can redistribute it and/or modify it under the terms of the [GNU General Public License version 3](LICENSE) as published by the Free Software Foundation.

It is distributed in the hope that it will be useful, but **without any warranty**; without even the implied warranty of merchantability or fitness for a particular purpose. See the LICENSE file for details.
