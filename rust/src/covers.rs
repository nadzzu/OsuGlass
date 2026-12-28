//! Beatmap cover thumbnails for the maps panel.
//!
//! Covers come from the official osu! asset host (`assets.ppy.sh`, the
//! `list@2x` / `list` entries of the catalog `covers` object). They are fetched
//! in the background with `curl.exe` into a per-process temp folder, cropped to
//! a centered square, resized to a small texture and decoded to RGBA for egui.
//! Nothing is written to the downloads folder.

use eframe::egui::ColorImage;
use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use url::Url;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WORKERS: usize = 3;
const MAX_COVER_BYTES: u64 = 2 * 1024 * 1024;
pub const THUMB_PIXELS: u32 = 160;
const ALLOWED_COVER_FILES: [&str; 8] = [
    "cover.jpg",
    "cover@2x.jpg",
    "card.jpg",
    "card@2x.jpg",
    "list.jpg",
    "list@2x.jpg",
    "slimcover.jpg",
    "slimcover@2x.jpg",
];

pub fn default_url(id: u64) -> String {
    format!("https://assets.ppy.sh/beatmaps/{id}/covers/list@2x.jpg")
}

/// Only the official osu! asset host may be contacted for cover images.
pub fn official_cover_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    if !url
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("assets.ppy.sh"))
    {
        return false;
    }
    if let Some(query) = url.query() {
        if query.is_empty() || !query.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
    }
    let segments: Vec<&str> = url.path().split('/').collect();
    segments.len() == 5
        && segments[0].is_empty()
        && segments[1] == "beatmaps"
        && !segments[2].is_empty()
        && segments[2].bytes().all(|byte| byte.is_ascii_digit())
        && segments[3] == "covers"
        && ALLOWED_COVER_FILES.contains(&segments[4])
}

/// Prefers the catalog cover links (`list@2x`, then `list`) when they point to
/// the official asset host, otherwise falls back to the canonical URL.
pub fn resolve_url<'a>(id: u64, candidates: impl IntoIterator<Item = Option<&'a str>>) -> String {
    candidates
        .into_iter()
        .flatten()
        .find(|url| official_cover_url(url))
        .map(str::to_owned)
        .unwrap_or_else(|| default_url(id))
}

/// Decodes JPEG/PNG bytes, center-crops to a square and resizes to a small RGBA
/// thumbnail ready for `egui::Context::load_texture`.
pub fn decode_thumbnail(bytes: &[u8]) -> Option<ColorImage> {
    let image = image::load_from_memory(bytes).ok()?;
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return None;
    }
    let side = width.min(height);
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    let cropped = image::imageops::crop_imm(&image.to_rgba8(), x, y, side, side).to_image();
    let resized = image::imageops::resize(
        &cropped,
        THUMB_PIXELS,
        THUMB_PIXELS,
        image::imageops::FilterType::CatmullRom,
    );
    Some(ColorImage::from_rgba_unmultiplied(
        [THUMB_PIXELS as usize, THUMB_PIXELS as usize],
        resized.as_raw(),
    ))
}

// ---------------------------------------------------------------------------
// Background loader
// ---------------------------------------------------------------------------

pub trait CoverBackend: Send + Sync {
    /// Downloads (if needed) and decodes one cover thumbnail. `None` on failure
    /// or cancellation (`stop`).
    fn load(&self, id: u64, url: &str, seq: u64, stop: &AtomicBool) -> Option<ColorImage>;
}

struct Job {
    id: u64,
    url: String,
    seq: u64,
}

struct Shared {
    queue: Mutex<VecDeque<Job>>,
    ready: Condvar,
    stop: AtomicBool,
    backend: Arc<dyn CoverBackend>,
}

pub struct CoverManager {
    shared: Arc<Shared>,
    results: Receiver<(u64, Option<ColorImage>)>,
    requested: HashSet<u64>,
    next_seq: u64,
    workers: Vec<JoinHandle<()>>,
}

impl Default for CoverManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverManager {
    pub fn new() -> Self {
        Self::with_backend(Arc::new(SystemBackend::new()))
    }

    pub fn with_backend(backend: Arc<dyn CoverBackend>) -> Self {
        let (sender, results) = mpsc::channel();
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            stop: AtomicBool::new(false),
            backend,
        });
        let workers = (0..WORKERS)
            .map(|_| {
                let shared = Arc::clone(&shared);
                let sender = sender.clone();
                thread::spawn(move || worker_loop(shared, sender))
            })
            .collect();
        Self {
            shared,
            results,
            requested: HashSet::new(),
            next_seq: 0,
            workers,
        }
    }

    /// Queues a cover once; repeated calls while it is requested are ignored.
    pub fn request(&mut self, id: u64, url: String) {
        if !official_cover_url(&url) || !self.requested.insert(id) {
            return;
        }
        self.next_seq += 1;
        let job = Job {
            id,
            url,
            seq: self.next_seq,
        };
        {
            let mut queue = lock_queue(&self.shared.queue);
            queue.push_back(job);
        }
        self.shared.ready.notify_one();
    }

    /// Non-blocking poll of finished covers (`None` image means a load failure).
    pub fn poll(&self) -> Vec<(u64, Option<ColorImage>)> {
        self.results.try_iter().collect()
    }

    /// Lets covers that are no longer on screen be requested again later.
    pub fn retain(&mut self, keep: &HashSet<u64>) {
        self.requested.retain(|id| keep.contains(id));
    }
}

impl Drop for CoverManager {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.ready.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn lock_queue(queue: &Mutex<VecDeque<Job>>) -> MutexGuard<'_, VecDeque<Job>> {
    queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn worker_loop(shared: Arc<Shared>, sender: Sender<(u64, Option<ColorImage>)>) {
    loop {
        let job = {
            let mut queue = lock_queue(&shared.queue);
            loop {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(job) = queue.pop_front() {
                    break job;
                }
                let (guard, _) = shared
                    .ready
                    .wait_timeout(queue, Duration::from_millis(50))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                queue = guard;
            }
        };
        let image = shared.backend.load(job.id, &job.url, job.seq, &shared.stop);
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        if sender.send((job.id, image)).is_err() {
            return;
        }
    }
}

// ---------------------------------------------------------------------------
// System backend: curl download -> cached JPEG -> square thumbnail
// ---------------------------------------------------------------------------

static NEXT_CACHE: AtomicU64 = AtomicU64::new(0);

struct SystemBackend {
    cache: PathBuf,
}

impl SystemBackend {
    fn new() -> Self {
        let serial = NEXT_CACHE.fetch_add(1, Ordering::Relaxed);
        Self {
            cache: std::env::temp_dir()
                .join(format!("osuglass-covers-{}-{serial}", std::process::id())),
        }
    }
}

impl Drop for SystemBackend {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.cache);
    }
}

impl CoverBackend for SystemBackend {
    fn load(&self, id: u64, url: &str, seq: u64, stop: &AtomicBool) -> Option<ColorImage> {
        if !official_cover_url(url) || stop.load(Ordering::Relaxed) {
            return None;
        }
        let _ = fs::create_dir_all(&self.cache);
        let cached = self.cache.join(format!("{id}.jpg"));
        if let Ok(bytes) = fs::read(&cached) {
            if let Some(image) = decode_thumbnail(&bytes) {
                return Some(image);
            }
            let _ = fs::remove_file(&cached);
        }
        let part = self.cache.join(format!("{id}.{seq}.part"));
        let result = match fetch_cover(url, &part, stop) {
            Ok(200) => fs::read(&part)
                .ok()
                .and_then(|bytes| decode_thumbnail(&bytes)),
            _ => None,
        };
        if result.is_some() {
            let _ = fs::rename(&part, &cached);
        }
        let _ = fs::remove_file(&part);
        result
    }
}

fn fetch_cover(url: &str, destination: &Path, stop: &AtomicBool) -> Result<u16, ()> {
    let max_filesize = MAX_COVER_BYTES.to_string();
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
            "20",
            "--max-filesize",
            &max_filesize,
            "--user-agent",
            crate::downloads::USER_AGENT,
            "--header",
            "Accept: image/jpeg, image/*;q=0.8",
            "--output",
        ])
        .arg(destination)
        .args(["--write-out", "%{http_code}", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ())?;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(());
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(());
            }
        }
    }
    let mut stdout = String::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut stdout);
    }
    if stop.load(Ordering::Relaxed) {
        return Err(());
    }
    Ok(stdout.trim().parse::<u16>().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn cover_urls_are_limited_to_official_assets() {
        assert_eq!(
            default_url(2428794),
            "https://assets.ppy.sh/beatmaps/2428794/covers/list@2x.jpg"
        );
        assert!(official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/list@2x.jpg"
        ));
        assert!(official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/list@2x.jpg?1798447670"
        ));
        assert!(official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/card.jpg"
        ));
        assert!(!official_cover_url(
            "http://assets.ppy.sh/beatmaps/2428794/covers/list@2x.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh.evil.example/beatmaps/2428794/covers/list.jpg"
        ));
        assert!(!official_cover_url(
            "https://evil.example/beatmaps/2428794/covers/list.jpg"
        ));
        assert!(!official_cover_url(
            "https://user@assets.ppy.sh/beatmaps/2428794/covers/list.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh:444/beatmaps/2428794/covers/list.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/abc/covers/list.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/secret.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/list.png"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/list.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/../list.jpg"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/list.jpg?x=1"
        ));
        assert!(!official_cover_url(
            "https://assets.ppy.sh/beatmaps/2428794/covers/list.jpg#frag"
        ));
        assert_eq!(
            resolve_url(
                7,
                [
                    Some("https://assets.ppy.sh/beatmaps/7/covers/list@2x.jpg?a=1"),
                    Some("https://assets.ppy.sh/beatmaps/7/covers/list.jpg")
                ]
            ),
            "https://assets.ppy.sh/beatmaps/7/covers/list.jpg"
        );
        assert_eq!(
            resolve_url(
                7,
                [
                    Some("https://evil.example/beatmaps/7/covers/list@2x.jpg"),
                    Some("https://assets.ppy.sh/beatmaps/7/covers/list@2x.jpg")
                ]
            ),
            "https://assets.ppy.sh/beatmaps/7/covers/list@2x.jpg"
        );
        assert_eq!(
            resolve_url(7, [None, None]),
            "https://assets.ppy.sh/beatmaps/7/covers/list@2x.jpg"
        );
    }

    fn encoded_test_image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut image = image::RgbImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.put_pixel(x, y, image::Rgb(pixel(x, y)));
            }
        }
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    fn is_red_ish(image: &ColorImage, x: usize, y: usize) -> bool {
        let pixel = image.pixels[y * THUMB_PIXELS as usize + x];
        pixel.r() > 180 && pixel.g() < 80 && pixel.b() < 80 && pixel.a() == 255
    }

    #[test]
    fn decodes_and_center_crops_to_square() {
        // Wide image: red | green | blue columns; the centered square must be green.
        let wide = encoded_test_image(400, 140, |x, _| {
            if x < 100 {
                [220, 20, 20]
            } else if x < 300 {
                [20, 200, 20]
            } else {
                [20, 20, 220]
            }
        });
        let thumb = decode_thumbnail(&wide).expect("wide thumbnail");
        assert_eq!(thumb.size, [THUMB_PIXELS as usize, THUMB_PIXELS as usize]);
        let corner = thumb.pixels[0];
        assert!(corner.g() > 150 && corner.r() < 80 && corner.a() == 255);
        assert!(thumb.pixels[thumb.pixels.len() - 1].g() > 150);

        // Tall image: red top, green middle, blue bottom; the center must be green.
        let tall = encoded_test_image(120, 360, |_, y| {
            if y < 120 {
                [220, 20, 20]
            } else if y < 240 {
                [20, 200, 20]
            } else {
                [20, 20, 220]
            }
        });
        let thumb = decode_thumbnail(&tall).expect("tall thumbnail");
        assert_eq!(thumb.size, [THUMB_PIXELS as usize, THUMB_PIXELS as usize]);
        let corner = thumb.pixels[0];
        assert!(corner.g() > 150 && corner.r() < 80 && corner.a() == 255);

        // Square image: left red, rest green keeps red at the left edge after crop.
        let left_red =
            encoded_test_image(
                160,
                160,
                |x, _| {
                    if x < 30 {
                        [220, 20, 20]
                    } else {
                        [20, 200, 20]
                    }
                },
            );
        let thumb = decode_thumbnail(&left_red).expect("left red thumbnail");
        assert!(is_red_ish(&thumb, 0, 80));
        assert!(!is_red_ish(&thumb, 100, 80));

        assert!(decode_thumbnail(b"not an image").is_none());
        assert!(decode_thumbnail(&[]).is_none());
    }

    struct FakeBackend {
        calls: Mutex<Vec<(u64, String)>>,
        failing: Mutex<HashSet<u64>>,
    }

    impl FakeBackend {
        fn new(failing: &[u64]) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                failing: Mutex::new(failing.iter().copied().collect()),
            })
        }

        fn calls(&self) -> Vec<(u64, String)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CoverBackend for FakeBackend {
        fn load(&self, id: u64, url: &str, _seq: u64, stop: &AtomicBool) -> Option<ColorImage> {
            self.calls.lock().unwrap().push((id, url.to_owned()));
            if stop.load(Ordering::Relaxed) || self.failing.lock().unwrap().contains(&id) {
                return None;
            }
            Some(ColorImage::from_rgba_unmultiplied([2, 2], &[255u8; 16]))
        }
    }

    fn wait_for(manager: &CoverManager, count: usize) -> Vec<(u64, Option<ColorImage>)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = Vec::new();
        loop {
            found.extend(manager.poll());
            if found.len() >= count {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "cover results did not arrive: {found:?}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn manager_deduplicates_requests_and_reports_failures() {
        let backend = FakeBackend::new(&[2]);
        let mut manager = CoverManager::with_backend(Arc::clone(&backend) as Arc<dyn CoverBackend>);
        // Invalid URLs are not queued at all.
        manager.request(
            99,
            "https://evil.example/beatmaps/99/covers/list.jpg".into(),
        );
        manager.request(1, default_url(1));
        manager.request(1, default_url(1));
        manager.request(2, default_url(2));
        let mut results = wait_for(&manager, 2);
        results.sort_by_key(|(id, _)| *id);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, 1);
        assert!(results[0].1.is_some());
        assert_eq!(results[1].0, 2);
        assert!(results[1].1.is_none());
        let mut calls = backend.calls();
        calls.sort_by_key(|(id, _)| *id);
        assert_eq!(calls, vec![(1, default_url(1)), (2, default_url(2))]);

        // Keeping id 2 and evicting id 1 lets only the evicted cover be requested again.
        let mut keep = HashSet::new();
        keep.insert(2);
        manager.retain(&keep);
        manager.request(2, default_url(2));
        manager.request(1, default_url(1));
        let results = wait_for(&manager, 1);
        assert_eq!(results[0].0, 1);
        assert!(results[0].1.is_some());
        let calls = backend.calls();
        assert_eq!(calls.iter().filter(|(id, _)| *id == 1).count(), 2);
        assert_eq!(calls.iter().filter(|(id, _)| *id == 2).count(), 1);
    }

    #[test]
    fn live_cover_download_if_requested() {
        let Ok(raw) = std::env::var("OSUGLASS_TEST_LIVE_COVER") else {
            return;
        };
        let id: u64 = raw.trim().parse().unwrap_or(2428794);
        let mut manager = CoverManager::new();
        manager.request(id, default_url(id));
        let deadline = Instant::now() + Duration::from_secs(25);
        let image = loop {
            if let Some((got, image)) = manager.poll().into_iter().next() {
                assert_eq!(got, id);
                break image.expect("live cover failed to download or decode");
            }
            assert!(Instant::now() < deadline, "live cover #{id} timed out");
            thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(image.size, [THUMB_PIXELS as usize, THUMB_PIXELS as usize]);
        assert!(image.pixels.iter().all(|pixel| pixel.a() == 255));
        assert!(image
            .pixels
            .iter()
            .any(|pixel| pixel.r() > 0 || pixel.g() > 0 || pixel.b() > 0));
        println!("Cover #{id} loaded: {}x{}", image.size[0], image.size[1]);
    }
}
