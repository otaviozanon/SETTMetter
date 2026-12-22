//! Short cues for muting/unmuting the microphone: synthesized tones or a spoken word.
//!
//! Tones are built as a WAV in memory and played with `PlaySoundW` on its own thread. The voice
//! option uses the built-in Windows speech synthesizer (SAPI). The UI thread never blocks.

use std::f32::consts::PI;
use std::sync::Mutex;

use windows::core::PCWSTR as WinPCWSTR;
use windows::Win32::Media::Speech::{ISpVoice, SpVoice};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use winaudio::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
use winaudio::core::PCWSTR;

const SAMPLE_RATE: u32 = 44_100;

pub const NAMES: [&str; 4] = ["Off", "Soft", "Crisp", "Voice"];
pub const SOUND_COUNT: u32 = NAMES.len() as u32;
pub const DEFAULT_SOUND: u32 = 1;
const VOICE: u32 = 3;

pub const VOLUME_MIN: i32 = 0;
pub const VOLUME_MAX: i32 = 100;
pub const DEFAULT_VOLUME: i32 = 35;

static SPEECH_LOCK: Mutex<()> = Mutex::new(());

/// Plays the configured cue for the new microphone state.
pub fn play_mute_state(muted: bool) {
    play(crate::settings::mute_sound(), muted, crate::settings::mute_volume());
}

/// Plays the unmute cue for a sound choice, used when selecting it or releasing the volume slider.
pub fn preview(choice: u32) {
    play(choice, false, crate::settings::mute_volume());
}

fn play(choice: u32, muted: bool, volume: i32) {
    let volume = volume.clamp(VOLUME_MIN, VOLUME_MAX);
    if volume == 0 {
        return;
    }
    if choice == VOICE {
        let text = if muted { "Muted" } else { "Unmuted" };
        std::thread::spawn(move || speak(text, volume));
        return;
    }
    let Some(wav) = render(choice, muted, volume) else {
        return;
    };
    std::thread::spawn(move || unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr().cast()),
            None,
            SND_MEMORY | SND_SYNC | SND_NODEFAULT,
        );
    });
}

fn speak(text: &'static str, volume: i32) {
    let _guard = SPEECH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_ok() {
            if let Ok(voice) =
                CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_INPROC_SERVER)
            {
                let _ = voice.SetVolume(volume.clamp(0, 100) as u16);
                let wide = crate::wide(text);
                let _ = voice.Speak(WinPCWSTR(wide.as_ptr()), 0, None);
                drop(voice);
            }
            CoUninitialize();
        }
    }
}

fn render(choice: u32, muted: bool, volume: i32) -> Option<Vec<u8>> {
    let volume = volume.clamp(VOLUME_MIN, VOLUME_MAX);
    if volume == 0 {
        return None;
    }
    let gain = volume as f32 / VOLUME_MAX as f32;
    let mut samples = Vec::new();
    match choice {
        1 => {
            let freq = if muted { 392.0 } else { 587.0 };
            tone(&mut samples, freq, 110, 0.32 * gain, false);
        }
        2 => {
            let (first, second) = if muted { (440.0, 330.0) } else { (440.0, 660.0) };
            tone(&mut samples, first, 55, 0.28 * gain, true);
            silence(&mut samples, 35);
            tone(&mut samples, second, 80, 0.28 * gain, true);
        }
        _ => return None,
    }
    Some(wav(&samples))
}

fn silence(out: &mut Vec<i16>, ms: u32) {
    out.resize(out.len() + (u64::from(SAMPLE_RATE) * u64::from(ms) / 1000) as usize, 0);
}

fn tone(out: &mut Vec<i16>, freq: f32, ms: u32, amp: f32, bright: bool) {
    let count = (u64::from(SAMPLE_RATE) * u64::from(ms) / 1000) as usize;
    if count == 0 {
        return;
    }
    let fade = ((SAMPLE_RATE / 250) as usize).min(count / 2).max(1);
    for i in 0..count {
        let phase = 2.0 * PI * freq * i as f32 / SAMPLE_RATE as f32;
        let raw = if bright {
            (phase.sin() + 0.35 * (2.0 * phase).sin()) / 1.35
        } else {
            phase.sin()
        };
        let envelope = if i < fade {
            i as f32 / fade as f32
        } else if i + fade >= count {
            (count - i) as f32 / fade as f32
        } else {
            1.0
        };
        out.push((raw * amp * envelope * f32::from(i16::MAX)) as i16);
    }
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(wav: &[u8]) -> i32 {
        wav[44..]
            .chunks_exact(2)
            .map(|c| i32::from(i16::from_le_bytes([c[0], c[1]])).abs())
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn each_tone_renders_a_valid_wav_and_off_is_silent() {
        assert!(render(0, false, 100).is_none());
        assert!(render(VOICE, false, 100).is_none());
        for choice in 1..VOICE {
            for muted in [true, false] {
                let wav = render(choice, muted, 100).expect("sound should render");
                assert_eq!(&wav[..4], b"RIFF");
                assert_eq!(&wav[8..12], b"WAVE");
                assert_eq!(&wav[36..40], b"data");
                let len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
                assert_eq!(len, wav.len() - 44);
                assert!(len > 0);
            }
        }
    }

    #[test]
    fn mute_and_unmute_cues_differ() {
        for choice in 1..VOICE {
            assert_ne!(render(choice, true, 100), render(choice, false, 100));
        }
    }

    #[test]
    fn volume_scales_amplitude_and_zero_is_silent() {
        assert!(render(1, false, 0).is_none());
        let low = peak(&render(1, false, 25).unwrap());
        let high = peak(&render(1, false, 100).unwrap());
        assert!(low > 0);
        assert!(high > low * 3);
    }
}
