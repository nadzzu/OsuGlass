use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::Interface,
    Win32::{
        Media::Audio::{
            eRender, Endpoints::IAudioMeterInformation, IAudioSessionControl2,
            IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
        },
    },
};

pub struct AudioMeter {
    target: Arc<AtomicU32>,
    peak: Arc<AtomicU32>,
}

impl AudioMeter {
    pub fn new() -> Self {
        let target = Arc::new(AtomicU32::new(0));
        let peak = Arc::new(AtomicU32::new(0));
        let worker_target = Arc::clone(&target);
        let worker_peak = Arc::clone(&peak);
        thread::spawn(move || {
            if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_err() } {
                return;
            }
            let mut meters = Vec::new();
            let mut current = 0;
            let mut refresh = Instant::now();
            loop {
                let pid = worker_target.load(Ordering::Relaxed);
                if pid == u32::MAX {
                    break;
                }
                if pid != current {
                    current = pid;
                    meters.clear();
                    refresh = Instant::now();
                    worker_peak.store(0, Ordering::Relaxed);
                }
                if pid == 0 {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if Instant::now() >= refresh {
                    meters = unsafe { process_meters(pid) }.unwrap_or_default();
                    refresh = Instant::now() + Duration::from_secs(2);
                }
                let value = meters
                    .iter()
                    .filter_map(|meter| unsafe { meter.GetPeakValue().ok() })
                    .filter(|value| value.is_finite())
                    .fold(0.0_f32, f32::max)
                    .clamp(0.0, 1.0);
                worker_peak.store(value.to_bits(), Ordering::Relaxed);
                thread::sleep(Duration::from_millis(16));
            }
            drop(meters);
            unsafe {
                CoUninitialize();
            }
        });
        Self { target, peak }
    }

    pub fn target(&self, pid: u32) {
        if self.target.swap(pid, Ordering::Relaxed) != pid {
            self.peak.store(0, Ordering::Relaxed);
        }
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }
}

impl Drop for AudioMeter {
    fn drop(&mut self) {
        self.target.store(u32::MAX, Ordering::Relaxed);
    }
}

unsafe fn process_meters(pid: u32) -> windows::core::Result<Vec<IAudioMeterInformation>> {
    // Audio sessions expose peak levels per process without reading or saving any samples.
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut meters = Vec::new();
    for index in 0..devices.GetCount()? {
        let Ok(device) = devices.Item(index) else {
            continue;
        };
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            continue;
        };
        let Ok(sessions) = manager.GetSessionEnumerator() else {
            continue;
        };
        let Ok(count) = sessions.GetCount() else {
            continue;
        };
        for session_index in 0..count {
            let Ok(session) = sessions.GetSession(session_index) else {
                continue;
            };
            let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if control.GetProcessId().ok() == Some(pid) {
                if let Ok(meter) = session.cast::<IAudioMeterInformation>() {
                    meters.push(meter);
                }
            }
        }
    }
    Ok(meters)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_osu_audio_session_if_requested() {
        if std::env::var_os("OSUGLASS_TEST_LIVE_AUDIO").is_none() {
            return;
        }
        let Some(game) = crate::platform::game() else {
            println!("No foreground osu! session; live check skipped");
            return;
        };
        let meter = AudioMeter::new();
        meter.target(game.pid);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if meter.level() > 0.001 {
                println!("Per-process audio peak received");
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        panic!("No audio peak received during the live check");
    }
}
