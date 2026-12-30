//! Holds a shared, silent WASAPI stream open on every output the user marked "Keep awake",
//! so devices that sleep when no stream exists don't delay the next play.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use winaudio::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_NOPERSIST, IAudioClient, IAudioRenderClient,
    IMMDeviceEnumerator, MMDeviceEnumerator,
};
use winaudio::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use winaudio::core::PCWSTR;

use super::ComMtaGuard;
use super::win32;

const BUFFER_DURATION: i64 = 5_000_000; // 500 ms in 100 ns units
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const RETRY_DELAY: Duration = Duration::from_secs(1);

pub(super) struct KeepAliveHandle {
    workers: Mutex<HashMap<String, Sender<()>>>,
}

impl KeepAliveHandle {
    pub(super) fn start() -> Self {
        Self {
            workers: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn set_devices(&self, device_ids: Vec<String>) {
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|id, _| device_ids.contains(id));
        for device_id in device_ids {
            if workers.contains_key(&device_id) {
                continue;
            }
            let (tx, rx) = mpsc::channel();
            let thread_id = device_id.clone();
            if thread::Builder::new()
                .name("audio-keepalive".into())
                .spawn(move || run(thread_id, rx))
                .is_ok()
            {
                workers.insert(device_id, tx);
            }
        }
    }
}

impl Drop for KeepAliveHandle {
    fn drop(&mut self) {
        self.workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

fn run(device_id: String, stop: Receiver<()>) {
    let _com = ComMtaGuard::init();
    loop {
        if stopped(&stop) {
            return;
        }
        if let Some(stream) = KeepAliveStream::open(&device_id)
            && !pump(&stream, &stop)
        {
            return;
        }
        match stop.recv_timeout(RETRY_DELAY) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Returns true when the worker's stop channel was closed by `set_devices`.
fn stopped(stop: &Receiver<()>) -> bool {
    match stop.try_recv() {
        Ok(()) | Err(TryRecvError::Disconnected) => true,
        Err(TryRecvError::Empty) => false,
    }
}

/// Feeds silence to an open stream. Returns false when the worker should stop.
fn pump(stream: &KeepAliveStream, stop: &Receiver<()>) -> bool {
    loop {
        match stop.recv_timeout(POLL_INTERVAL) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return false,
            Err(RecvTimeoutError::Timeout) => {
                if !stream.pump_silence() {
                    return true;
                }
            }
        }
    }
}

struct KeepAliveStream {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_frames: u32,
    block_align: usize,
}

impl KeepAliveStream {
    fn open(device_id: &str) -> Option<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()? };
        let wide = win32::to_wide(device_id);
        let device = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())).ok()? };
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None).ok()? };
        let mix = unsafe { client.GetMixFormat().ok()? };
        if mix.is_null() {
            return None;
        }
        let block_align = unsafe { (*mix).nBlockAlign as usize };
        let init = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_NOPERSIST,
                BUFFER_DURATION,
                0,
                mix,
                None,
            )
        };
        unsafe { CoTaskMemFree(Some(mix.cast())) };
        init.ok()?;
        let buffer_frames = unsafe { client.GetBufferSize().ok()? };
        if buffer_frames == 0 || block_align == 0 {
            return None;
        }
        let render: IAudioRenderClient = unsafe { client.GetService().ok()? };
        unsafe { client.Start().ok()? };
        Some(Self {
            client,
            render,
            buffer_frames,
            block_align,
        })
    }

    fn pump_silence(&self) -> bool {
        let Ok(padding) = (unsafe { self.client.GetCurrentPadding() }) else {
            return false;
        };
        let available = self.buffer_frames.saturating_sub(padding);
        if available == 0 {
            return true;
        }
        let Ok(ptr) = (unsafe { self.render.GetBuffer(available) }) else {
            return false;
        };
        if ptr.is_null() {
            return false;
        }
        unsafe {
            std::ptr::write_bytes(ptr, 0, available as usize * self.block_align);
        }
        unsafe { self.render.ReleaseBuffer(available, 0) }.is_ok()
    }
}

impl Drop for KeepAliveStream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_sender_marks_worker_stopped() {
        let (tx, rx) = mpsc::channel();
        assert!(!stopped(&rx));
        drop(tx);
        assert!(stopped(&rx));
    }
}
