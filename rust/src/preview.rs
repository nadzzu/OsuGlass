//! Beatmap preview playback for the maps panel.
//!
//! Previews are the official 10-second osu! track snippets (`preview_url` from
//! the catalog, hosted on `b.ppy.sh`). They are fetched into a per-process temp
//! folder, decoded from Ogg Vorbis to PCM by the pure-Rust `lewton` decoder and
//! played through the default output device via WASAPI shared mode. Nothing is
//! written to the downloads folder and the beatmap archive is not touched.

use crate::i18n::tr;
use std::{
    fs,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use url::Url;
use windows::Win32::{
    Foundation::E_FAIL,
    Media::Audio::{
        eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVE_FORMAT_PCM,
    },
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    },
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024;
const MIN_PREVIEW_BYTES: u64 = 1_000;
const MAX_PCM_BYTES: usize = 64 * 1024 * 1024;
const HEADER_PROBE_BYTES: usize = 64 * 1024;

pub fn default_url(id: u64) -> String {
    format!("https://b.ppy.sh/preview/{id}.mp3")
}

/// Only the official osu! preview host may be contacted for preview audio.
pub fn official_preview_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    if !url
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("b.ppy.sh"))
    {
        return false;
    }
    let Some(stem) = url
        .path()
        .strip_prefix("/preview/")
        .and_then(|rest| rest.strip_suffix(".mp3"))
    else {
        return false;
    };
    !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_digit())
}

/// Uses the preview link from the catalog when it points to the official host,
/// otherwise falls back to the canonical `https://b.ppy.sh/preview/{id}.mp3`.
pub fn resolve_url(id: u64, candidate: Option<&str>) -> String {
    candidate
        .filter(|url| official_preview_url(url))
        .map(str::to_owned)
        .unwrap_or_else(|| default_url(id))
}

/// Checks the Ogg Vorbis signature (`OggS` page + `\x01vorbis` packet header).
pub fn is_ogg_vorbis(bytes: &[u8]) -> bool {
    bytes.len() >= 64
        && bytes.starts_with(b"OggS")
        && bytes.windows(7).any(|window| window == b"\x01vorbis")
}

fn valid_preview_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || !(MIN_PREVIEW_BYTES..=MAX_PREVIEW_BYTES).contains(&metadata.len()) {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = vec![0u8; (metadata.len() as usize).min(HEADER_PROBE_BYTES)];
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    is_ogg_vorbis(&head)
}

// ---------------------------------------------------------------------------
// Errors and state shared with the UI
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewError {
    pub cancelled: bool,
    pub message: String,
}

impl PreviewError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            cancelled: false,
            message: message.into(),
        }
    }

    pub fn cancelled() -> Self {
        Self {
            cancelled: true,
            message: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackEvent {
    Started { duration: Duration },
    Progress { elapsed: Duration },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewState {
    Idle,
    Loading {
        id: u64,
    },
    Playing {
        id: u64,
        elapsed: Duration,
        duration: Duration,
    },
    Failed {
        id: u64,
        message: String,
    },
}

impl PreviewState {
    pub fn id(&self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Loading { id } | Self::Playing { id, .. } | Self::Failed { id, .. } => Some(*id),
        }
    }
}

pub trait PreviewBackend: Send + Sync {
    /// Fetches (if needed) and plays one preview until it ends, is cancelled or fails.
    fn play(
        &self,
        id: u64,
        url: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(PlaybackEvent),
    ) -> Result<(), PreviewError>;

    /// Sets the output volume in percent (0..=100) for the current and the
    /// next previews. Backends that produce no sound may keep the default no-op.
    fn set_volume(&self, _percent: f32) {}
}

// ---------------------------------------------------------------------------
// Background controller
// ---------------------------------------------------------------------------

enum PreviewCommand {
    Play { id: u64, url: String },
    Stop,
    Shutdown,
}

struct Active {
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

pub struct PreviewManager {
    shared: Arc<Mutex<PreviewState>>,
    commands: Sender<PreviewCommand>,
    controller: Option<JoinHandle<()>>,
    backend: Arc<dyn PreviewBackend>,
}

impl Default for PreviewManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewManager {
    pub fn new() -> Self {
        Self::with_backend(Arc::new(SystemBackend::new()))
    }

    pub fn with_backend(backend: Arc<dyn PreviewBackend>) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(PreviewState::Idle));
        let controller_shared = Arc::clone(&shared);
        let controller_backend = Arc::clone(&backend);
        let controller = thread::spawn(move || {
            controller_loop(command_rx, controller_shared, controller_backend)
        });
        Self {
            shared,
            commands,
            controller: Some(controller),
            backend,
        }
    }

    pub fn play(&self, id: u64, url: String) {
        let _ = self.commands.send(PreviewCommand::Play { id, url });
    }

    /// Sets the playback volume in percent (0..=100); affects the currently
    /// playing preview immediately and is remembered for the next ones.
    pub fn set_volume(&self, percent: f32) {
        self.backend.set_volume(percent.clamp(0., 100.));
    }

    pub fn stop(&self) {
        let _ = self.commands.send(PreviewCommand::Stop);
    }

    pub fn stop_if_active(&self) {
        if self.state() != PreviewState::Idle {
            self.stop();
        }
    }

    pub fn state(&self) -> PreviewState {
        lock_state(&self.shared).clone()
    }
}

impl Drop for PreviewManager {
    fn drop(&mut self) {
        let _ = self.commands.send(PreviewCommand::Shutdown);
        if let Some(controller) = self.controller.take() {
            let _ = controller.join();
        }
    }
}

fn lock_state(shared: &Mutex<PreviewState>) -> MutexGuard<'_, PreviewState> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn cancel_active(active: &mut Option<Active>) {
    if let Some(active) = active.take() {
        active.cancel.store(true, Ordering::Relaxed);
        let _ = active.worker.join();
    }
}

fn controller_loop(
    commands: Receiver<PreviewCommand>,
    shared: Arc<Mutex<PreviewState>>,
    backend: Arc<dyn PreviewBackend>,
) {
    let mut active: Option<Active> = None;
    loop {
        if active.as_ref().is_some_and(|job| job.worker.is_finished()) {
            if let Some(job) = active.take() {
                if job.worker.join().is_err() {
                    *lock_state(&shared) = PreviewState::Idle;
                }
            }
        }
        match commands.recv_timeout(Duration::from_millis(15)) {
            Ok(PreviewCommand::Play { id, url }) => {
                cancel_active(&mut active);
                *lock_state(&shared) = PreviewState::Loading { id };
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_backend = Arc::clone(&backend);
                let worker_cancel = Arc::clone(&cancel);
                let worker_shared = Arc::clone(&shared);
                let worker = thread::spawn(move || {
                    preview_worker(worker_backend, id, url, worker_cancel, worker_shared)
                });
                active = Some(Active { cancel, worker });
            }
            Ok(PreviewCommand::Stop) => {
                cancel_active(&mut active);
                *lock_state(&shared) = PreviewState::Idle;
            }
            Ok(PreviewCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                cancel_active(&mut active);
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn preview_worker(
    backend: Arc<dyn PreviewBackend>,
    id: u64,
    url: String,
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<PreviewState>>,
) {
    let mut on_event = |event: PlaybackEvent| {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let mut state = lock_state(&shared);
        match event {
            PlaybackEvent::Started { duration } => {
                if matches!(*state, PreviewState::Loading { id: current } if current == id) {
                    *state = PreviewState::Playing {
                        id,
                        elapsed: Duration::ZERO,
                        duration,
                    };
                }
            }
            PlaybackEvent::Progress { elapsed } => {
                if let PreviewState::Playing {
                    id: current,
                    elapsed: current_elapsed,
                    ..
                } = &mut *state
                {
                    if *current == id {
                        *current_elapsed = elapsed;
                    }
                }
            }
        }
    };
    let result = backend.play(id, &url, &cancel, &mut on_event);
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let mut state = lock_state(&shared);
    match result {
        Ok(()) => *state = PreviewState::Idle,
        Err(error) if error.cancelled => *state = PreviewState::Idle,
        Err(error) => {
            *state = PreviewState::Failed {
                id,
                message: error.message,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// System backend: curl download -> Media Foundation decode -> WASAPI playback
// ---------------------------------------------------------------------------

struct SystemBackend {
    cache: PathBuf,
    /// Output gain (0.0..=1.0) stored as `f32` bits so the UI can change it
    /// while the worker thread is writing audio frames.
    gain: Arc<AtomicU32>,
}

impl SystemBackend {
    fn new() -> Self {
        Self {
            cache: std::env::temp_dir().join(format!("osuglass-preview-{}", std::process::id())),
            gain: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
        }
    }
}

fn gain_from_percent(percent: f32) -> f32 {
    if percent.is_finite() {
        (percent / 100.).clamp(0., 1.)
    } else {
        1.
    }
}

fn current_gain(gain: &AtomicU32) -> f32 {
    f32::from_bits(gain.load(Ordering::Relaxed)).clamp(0., 1.)
}

impl Drop for SystemBackend {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.cache);
    }
}

impl PreviewBackend for SystemBackend {
    fn play(
        &self,
        id: u64,
        url: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(PlaybackEvent),
    ) -> Result<(), PreviewError> {
        if !official_preview_url(url) {
            return Err(PreviewError::new(tr("Некорректный адрес превью.")));
        }
        let path = ensure_cached(id, url, &self.cache, cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(PreviewError::cancelled());
        }
        if !valid_preview_file(&path) {
            let _ = fs::remove_file(&path);
            return Err(PreviewError::new(tr(
                "Не удалось подготовить файл превью. Попробуйте ещё раз.",
            )));
        }
        play_file(&path, &self.gain, cancel, on_event)
    }

    fn set_volume(&self, percent: f32) {
        self.gain
            .store(gain_from_percent(percent).to_bits(), Ordering::Relaxed);
    }
}

fn ensure_cached(
    id: u64,
    url: &str,
    cache: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, PreviewError> {
    let cached = cache.join(format!("{id}.ogg"));
    if valid_preview_file(&cached) {
        return Ok(cached);
    }
    let _ = fs::remove_file(&cached);
    fs::create_dir_all(cache).map_err(|error| {
        PreviewError::new(crate::loc_format!(
            "Не удалось подготовить папку для превью: {error}",
            "Could not prepare preview folder: {error}",
            "Vorschauordner konnte nicht vorbereitet werden: {error}"
        ))
    })?;
    let part = cache.join(format!("{id}.ogg.part"));
    let _ = fs::remove_file(&part);
    let code = match fetch_preview(url, &part, cancel) {
        Ok(code) => code,
        Err(error) => {
            let _ = fs::remove_file(&part);
            return Err(error);
        }
    };
    if code != 200 {
        let _ = fs::remove_file(&part);
        return Err(match code {
            403 | 404 | 410 => PreviewError::new(tr("Превью для этой карты недоступно.")),
            429 => PreviewError::new(tr(
                "Сервис превью временно ограничил запросы. Повторите чуть позже.",
            )),
            _ => PreviewError::new(crate::loc_format!(
                "Сервис превью ответил ошибкой (HTTP {code}). Повторите попытку позже.",
                "Preview service returned an error (HTTP {code}). Try again later.",
                "Vorschaudienst meldet einen Fehler (HTTP {code}). Versuche es später erneut."
            )),
        });
    }
    if !valid_preview_file(&part) {
        let _ = fs::remove_file(&part);
        return Err(PreviewError::new(tr(
            "Сервис превью вернул повреждённый аудиофайл.",
        )));
    }
    fs::rename(&part, &cached).map_err(|error| {
        let _ = fs::remove_file(&part);
        PreviewError::new(crate::loc_format!(
            "Не удалось сохранить превью во временную папку: {error}",
            "Could not save preview to temporary folder: {error}",
            "Vorschau konnte nicht im temporären Ordner gespeichert werden: {error}"
        ))
    })?;
    Ok(cached)
}

fn fetch_preview(url: &str, destination: &Path, cancel: &AtomicBool) -> Result<u16, PreviewError> {
    let max_filesize = MAX_PREVIEW_BYTES.to_string();
    let mut child = Command::new("curl.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "3",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "8",
            "--max-time",
            "25",
            "--max-filesize",
            &max_filesize,
            "--user-agent",
            crate::downloads::USER_AGENT,
            "--header",
            "Accept: audio/ogg, audio/*;q=0.8",
            "--output",
        ])
        .arg(destination)
        .args(["--write-out", "%{http_code}", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| PreviewError::new(tr("Не удалось запустить сетевой запрос (curl.exe).")))?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PreviewError::cancelled());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PreviewError::new(crate::loc_format!(
                    "Ошибка сетевого процесса: {error}",
                    "Network process error: {error}",
                    "Netzwerkprozessfehler: {error}"
                )));
            }
        }
    };
    let mut stdout = String::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut stdout);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(PreviewError::cancelled());
    }
    let code = stdout.trim().parse::<u16>().unwrap_or(0);
    if code == 0 || (!status.success() && code == 200) {
        return Err(PreviewError::new(tr(
            "Не удалось загрузить превью. Проверьте подключение к интернету и повторите попытку.",
        )));
    }
    Ok(code)
}

// ---------------------------------------------------------------------------
// Ogg Vorbis decode (lewton, pure Rust)
// ---------------------------------------------------------------------------

struct Pcm {
    format: WAVEFORMATEX,
    data: Vec<u8>,
}

fn decode_error(error: &lewton::VorbisError) -> PreviewError {
    PreviewError::new(crate::loc_format!(
        "Не удалось декодировать превью: {error}",
        "Could not decode preview: {error}",
        "Vorschau konnte nicht dekodiert werden: {error}"
    ))
}

fn play_file(
    path: &Path,
    gain: &AtomicU32,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(PlaybackEvent),
) -> Result<(), PreviewError> {
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = decode_ogg(path, cancel).and_then(|pcm| {
            if cancel.load(Ordering::Relaxed) {
                Err(PreviewError::cancelled())
            } else {
                play_pcm(&pcm, gain, cancel, on_event)
            }
        });
        if initialized {
            CoUninitialize();
        }
        result
    }
}

fn decode_ogg(path: &Path, cancel: &AtomicBool) -> Result<Pcm, PreviewError> {
    let file = fs::File::open(path).map_err(|error| {
        PreviewError::new(crate::loc_format!(
            "Не удалось открыть файл превью: {error}",
            "Could not open preview file: {error}",
            "Vorschaudatei konnte nicht geöffnet werden: {error}"
        ))
    })?;
    let mut stream = lewton::inside_ogg::OggStreamReader::new(std::io::BufReader::new(file))
        .map_err(|error| decode_error(&error))?;
    let channels = stream.ident_hdr.audio_channels as u16;
    let rate = stream.ident_hdr.audio_sample_rate;
    if channels == 0 || rate == 0 {
        return Err(PreviewError::new(tr("Некорректный формат аудио превью.")));
    }
    let block_align = channels.saturating_mul(2);
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: channels,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate.saturating_mul(block_align as u32),
        nBlockAlign: block_align,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut data = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(PreviewError::cancelled());
        }
        let Some(samples) = stream
            .read_dec_packet_itl()
            .map_err(|error| decode_error(&error))?
        else {
            break;
        };
        if samples.is_empty() {
            continue;
        }
        let bytes_len = samples.len().saturating_mul(2);
        if data.len() + bytes_len > MAX_PCM_BYTES {
            return Err(PreviewError::new(tr("Превью слишком длинное.")));
        }
        data.reserve(bytes_len);
        for sample in samples {
            data.extend_from_slice(&sample.to_le_bytes());
        }
    }
    if data.is_empty() {
        return Err(PreviewError::new(tr("Превью не содержит звука.")));
    }
    Ok(Pcm { format, data })
}

// ---------------------------------------------------------------------------
// WASAPI shared-mode playback (the audio engine converts to the device format)
// ---------------------------------------------------------------------------

/// Scales 16-bit little-endian PCM samples by `gain` (0..=1) into `dest`.
/// Shared between the WASAPI renderer and unit tests.
fn write_scaled_pcm(source: &[u8], dest: &mut [i16], gain: f32) {
    let gain = gain.clamp(0., 1.);
    for (out, bytes) in dest.iter_mut().zip(source.chunks_exact(2)) {
        let sample = i16::from_le_bytes([bytes[0], bytes[1]]);
        *out = (sample as f32 * gain).round().clamp(-32768., 32767.) as i16;
    }
}

unsafe fn play_pcm(
    pcm: &Pcm,
    gain: &AtomicU32,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(PlaybackEvent),
) -> Result<(), PreviewError> {
    let format = pcm.format;
    let block = format.nBlockAlign as usize;
    let channels = format.nChannels as usize;
    let rate = format.nSamplesPerSec;
    if block == 0 || rate == 0 {
        return Err(PreviewError::new(tr("Некорректный формат аудио превью.")));
    }
    let total_frames = (pcm.data.len() / block) as u64;
    if total_frames == 0 {
        return Err(PreviewError::new(tr("Превью не содержит звука.")));
    }
    let duration = Duration::from_secs_f64(total_frames as f64 / rate as f64);
    let result = (|| -> windows::core::Result<()> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            2_000_000,
            0,
            &format,
            None,
        )?;
        let buffer_frames = client.GetBufferSize()?;
        if buffer_frames == 0 {
            return Err(windows::core::Error::new(
                E_FAIL,
                tr("нулевой размер буфера устройства вывода"),
            ));
        }
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;
        on_event(PlaybackEvent::Started { duration });
        let mut written = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let padding = client.GetCurrentPadding()?;
            let available = buffer_frames.saturating_sub(padding);
            let remaining = total_frames - written;
            let count = available.min(remaining.min(u32::MAX as u64) as u32);
            if count > 0 {
                let bytes = count as usize * block;
                let offset = written as usize * block;
                let pointer = render.GetBuffer(count)?;
                if !pointer.is_null() {
                    // Apply the current volume to every chunk so moving the
                    // slider changes the sound of an already playing preview.
                    let dest = std::slice::from_raw_parts_mut(
                        pointer as *mut i16,
                        count as usize * channels,
                    );
                    write_scaled_pcm(&pcm.data[offset..offset + bytes], dest, current_gain(gain));
                    render.ReleaseBuffer(count, 0)?;
                    written += count as u64;
                }
            }
            let played = written.saturating_sub(padding as u64).min(total_frames);
            on_event(PlaybackEvent::Progress {
                elapsed: Duration::from_secs_f64(played as f64 / rate as f64),
            });
            if written >= total_frames && padding == 0 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = client.Stop();
        Ok(())
    })();
    result.map_err(|error| {
        PreviewError::new(crate::loc_format!(
            "Не удалось воспроизвести превью: {}",
            "Could not play preview: {}",
            "Vorschau konnte nicht abgespielt werden: {}",
            error.message()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_urls_are_limited_to_official_host() {
        assert_eq!(default_url(2356114), "https://b.ppy.sh/preview/2356114.mp3");
        assert!(official_preview_url("https://b.ppy.sh/preview/2356114.mp3"));
        assert!(!official_preview_url("http://b.ppy.sh/preview/2356114.mp3"));
        assert!(!official_preview_url(
            "https://b.ppy.sh.evil.example/preview/1.mp3"
        ));
        assert!(!official_preview_url("https://evil.example/preview/1.mp3"));
        assert!(!official_preview_url("https://b.ppy.sh/preview/abc.mp3"));
        assert!(!official_preview_url("https://b.ppy.sh/preview/1.exe"));
        assert!(!official_preview_url("https://b.ppy.sh/1.mp3"));
        assert!(!official_preview_url("https://user@b.ppy.sh/preview/1.mp3"));
        assert!(!official_preview_url("https://b.ppy.sh/preview/1.mp3?x=1"));
        assert_eq!(
            resolve_url(7, Some("https://b.ppy.sh/preview/7.mp3")),
            "https://b.ppy.sh/preview/7.mp3"
        );
        assert_eq!(
            resolve_url(7, Some("https://evil.example/preview/7.mp3")),
            "https://b.ppy.sh/preview/7.mp3"
        );
        assert_eq!(resolve_url(7, None), "https://b.ppy.sh/preview/7.mp3");
    }

    #[test]
    fn recognizes_only_ogg_vorbis_payloads() {
        let mut ogg = b"OggS".to_vec();
        ogg.extend_from_slice(&[0u8; 24]);
        ogg.extend_from_slice(b"\x01vorbis");
        ogg.resize(128, 0);
        assert!(is_ogg_vorbis(&ogg));
        assert!(!is_ogg_vorbis(b"<!DOCTYPE html><html>404</html>"));
        let mut mp3 = b"ID3".to_vec();
        mp3.resize(128, 0);
        assert!(!is_ogg_vorbis(&mp3));
        let mut opus = b"OggS".to_vec();
        opus.extend_from_slice(&[0u8; 24]);
        opus.extend_from_slice(b"OpusHead");
        opus.resize(128, 0);
        assert!(!is_ogg_vorbis(&opus));
        assert!(!is_ogg_vorbis(b"OggS"));
    }

    struct FakeBackend {
        calls: Mutex<Vec<(u64, String)>>,
        notify: Mutex<Option<Sender<u64>>>,
        finish: AtomicBool,
        fail: Mutex<Option<String>>,
        volume: Mutex<Option<f32>>,
    }

    impl FakeBackend {
        fn new() -> (Arc<Self>, Receiver<u64>) {
            let (tx, rx) = mpsc::channel();
            (
                Arc::new(Self {
                    calls: Mutex::new(Vec::new()),
                    notify: Mutex::new(Some(tx)),
                    finish: AtomicBool::new(false),
                    fail: Mutex::new(None),
                    volume: Mutex::new(None),
                }),
                rx,
            )
        }

        fn calls(&self) -> Vec<(u64, String)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl PreviewBackend for FakeBackend {
        fn play(
            &self,
            id: u64,
            url: &str,
            cancel: &AtomicBool,
            on_event: &mut dyn FnMut(PlaybackEvent),
        ) -> Result<(), PreviewError> {
            self.calls.lock().unwrap().push((id, url.to_owned()));
            if let Some(tx) = self.notify.lock().unwrap().take() {
                let _ = tx.send(id);
            }
            if let Some(message) = self.fail.lock().unwrap().clone() {
                return Err(PreviewError::new(message));
            }
            on_event(PlaybackEvent::Started {
                duration: Duration::from_secs(10),
            });
            on_event(PlaybackEvent::Progress {
                elapsed: Duration::from_secs(2),
            });
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(PreviewError::cancelled());
                }
                if self.finish.load(Ordering::Relaxed) {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(2));
            }
        }

        fn set_volume(&self, percent: f32) {
            *self.volume.lock().unwrap() = Some(percent);
        }
    }

    #[test]
    fn preview_volume_scales_pcm_samples_and_forwards_to_backend() {
        let samples = [0i16, 1000, -1000, 32767, -32768];
        let mut source = Vec::new();
        for sample in samples {
            source.extend_from_slice(&sample.to_le_bytes());
        }
        let mut dest = [0i16; 5];
        write_scaled_pcm(&source, &mut dest, 1.0);
        assert_eq!(dest, samples);
        write_scaled_pcm(&source, &mut dest, 0.5);
        assert_eq!(dest, [0, 500, -500, 16384, -16384]);
        write_scaled_pcm(&source, &mut dest, 0.0);
        assert_eq!(dest, [0; 5]);
        assert_eq!(gain_from_percent(70.0), 0.7);
        assert_eq!(gain_from_percent(-5.0), 0.0);
        assert_eq!(gain_from_percent(150.0), 1.0);
        assert_eq!(gain_from_percent(f32::NAN), 1.0);
        let atomic = AtomicU32::new(gain_from_percent(25.0).to_bits());
        assert_eq!(current_gain(&atomic), 0.25);
        let system = SystemBackend::new();
        assert_eq!(current_gain(&system.gain), 1.0);
        system.set_volume(40.0);
        assert!((current_gain(&system.gain) - 0.4).abs() < 1e-6);

        let (backend, _) = FakeBackend::new();
        let manager = PreviewManager::with_backend(Arc::clone(&backend) as Arc<dyn PreviewBackend>);
        manager.set_volume(35.0);
        assert_eq!(*backend.volume.lock().unwrap(), Some(35.0));
        manager.set_volume(-10.0);
        assert_eq!(*backend.volume.lock().unwrap(), Some(0.0));
        manager.set_volume(200.0);
        assert_eq!(*backend.volume.lock().unwrap(), Some(100.0));
    }

    fn wait_for(manager: &PreviewManager, ready: impl Fn(&PreviewState) -> bool) -> PreviewState {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let state = manager.state();
            if ready(&state) {
                return state;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "preview state did not settle: {state:?}"
            );
            thread::sleep(Duration::from_millis(4));
        }
    }

    #[test]
    fn manager_switches_tracks_stops_and_reports_errors() {
        let (backend, _started) = FakeBackend::new();
        let manager = PreviewManager::with_backend(Arc::clone(&backend) as Arc<dyn PreviewBackend>);
        assert_eq!(manager.state(), PreviewState::Idle);

        manager.play(7, default_url(7));
        let state = wait_for(&manager, |state| {
            matches!(
                state,
                PreviewState::Playing {
                    id: 7,
                    duration,
                    ..
                } if *duration == Duration::from_secs(10)
            ) && matches!(state, PreviewState::Playing { elapsed, .. } if *elapsed == Duration::from_secs(2))
        });
        assert!(matches!(state, PreviewState::Playing { id: 7, .. }));

        // Starting another preview cancels the first one.
        manager.play(8, default_url(8));
        wait_for(&manager, |state| {
            matches!(state, PreviewState::Playing { id: 8, .. })
        });
        assert_eq!(
            backend.calls(),
            vec![(7, default_url(7)), (8, default_url(8)),]
        );

        // Explicit stop returns to Idle.
        manager.stop();
        wait_for(&manager, |state| *state == PreviewState::Idle);

        // Natural completion returns to Idle.
        manager.play(9, default_url(9));
        wait_for(&manager, |state| {
            matches!(state, PreviewState::Playing { id: 9, .. })
        });
        backend.finish.store(true, Ordering::Relaxed);
        wait_for(&manager, |state| *state == PreviewState::Idle);

        // Failures stay visible on the card until dismissed or replaced.
        backend.finish.store(false, Ordering::Relaxed);
        *backend.fail.lock().unwrap() = Some("Превью для этой карты недоступно.".into());
        manager.play(10, default_url(10));
        let state = wait_for(&manager, |state| {
            matches!(state, PreviewState::Failed { id: 10, .. })
        });
        assert_eq!(
            state,
            PreviewState::Failed {
                id: 10,
                message: "Превью для этой карты недоступно.".into()
            }
        );
        assert_eq!(state.id(), Some(10));

        // Panel close / stop clears the error.
        manager.stop_if_active();
        wait_for(&manager, |state| *state == PreviewState::Idle);
        manager.stop_if_active();
        assert_eq!(manager.state(), PreviewState::Idle);
        assert_eq!(backend.calls().last(), Some(&(10, default_url(10))));
    }

    #[test]
    fn live_preview_playback_if_requested() {
        let Ok(raw) = std::env::var("OSUGLASS_TEST_LIVE_PREVIEW") else {
            return;
        };
        let id: u64 = raw.trim().parse().unwrap_or(2356114);
        let manager = PreviewManager::new();
        let started = std::time::Instant::now();
        manager.play(id, default_url(id));
        loop {
            match manager.state() {
                PreviewState::Loading { .. } | PreviewState::Playing { .. } => break,
                PreviewState::Failed { message, .. } => panic!("live preview failed: {message}"),
                PreviewState::Idle => {
                    assert!(
                        started.elapsed() < Duration::from_secs(5),
                        "preview did not start"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        loop {
            match manager.state() {
                PreviewState::Idle => break,
                PreviewState::Failed { message, .. } => panic!("live preview failed: {message}"),
                PreviewState::Loading { .. } | PreviewState::Playing { .. } => {
                    if started.elapsed() > Duration::from_secs(40) {
                        panic!("live preview timed out: {:?}", manager.state());
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
        println!(
            "Preview #{id} finished in {:.1}s",
            started.elapsed().as_secs_f64()
        );
    }
}
