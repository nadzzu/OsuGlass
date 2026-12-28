//! Direct beatmap downloads and local `.osz` helpers.
//!
//! Files come only from the documented hinai mirror API (mirror.hinamizawa.ai):
//! the cascade endpoint `GET /d/{id}` hands back a partner mirror URL and the
//! proxy endpoint `GET /api/v1/hinai/d/{id}` streams the archive itself. Both
//! are public, documented for programmatic use and need no osu!supporter.
//! Every archive is checked as a complete ZIP with at least one `.osu`
//! difficulty (including CRC and deflate integrity) before it is moved into
//! the user's download folder and handed to `osu!.exe`.

use crate::i18n::tr;
use flate2::read::DeflateDecoder;
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{Read, Seek, SeekFrom},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use url::Url;
use windows_sys::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath},
};

pub const USER_AGENT: &str = "OsuGlass/0.2.20 (Windows desktop overlay; beatmap downloader)";
const MIRROR: &str = "https://mirror.hinamizawa.ai";
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_UNCOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_CENTRAL_DIRECTORY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ACTIVE_DOWNLOADS: usize = 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn default_directory() -> Option<PathBuf> {
    unsafe {
        let mut value = std::ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut value) < 0
            || value.is_null()
        {
            return None;
        }
        let length = (0..).take_while(|i| *value.add(*i) != 0).count();
        let path = PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
            value, length,
        )));
        CoTaskMemFree(value.cast());
        Some(path)
    }
}

// ---------------------------------------------------------------------------
// Legacy browser-download tracking (kept for compatibility and existing tests)
// ---------------------------------------------------------------------------

fn matches_set(path: &Path, id: u64) -> bool {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("osz"))
    {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let prefix = id.to_string();
    stem.strip_prefix(&prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '(']))
}

type Fingerprint = (u64, Option<SystemTime>);

fn candidates(directory: &Path, id: u64) -> std::io::Result<HashMap<PathBuf, Fingerprint>> {
    Ok(fs::read_dir(directory)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if !matches_set(&path, id) || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some((path, (meta.len(), meta.modified().ok())))
        })
        .collect())
}

fn complete_archive(path: &Path) -> bool {
    // Browsers may keep a partially written archive open; require a complete ZIP directory.
    let Ok(mut file) = fs::OpenOptions::new().read(true).share_mode(0).open(path) else {
        return false;
    };
    let Ok(length) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if length < 22 {
        return false;
    }
    let mut magic = [0; 4];
    if file.read_exact(&mut magic).is_err() || magic != *b"PK\x03\x04" {
        return false;
    }
    let tail = length.min(65_557) as usize;
    let mut bytes = vec![0; tail];
    if file.seek(SeekFrom::End(-(tail as i64))).is_err() || file.read_exact(&mut bytes).is_err() {
        return false;
    }
    bytes.windows(22).enumerate().any(|(i, end)| {
        end[..4] == *b"PK\x05\x06"
            && i + 22 + u16::from_le_bytes([end[20], end[21]]) as usize == tail
    })
}

/// Finds the newest complete `.osz` for a beatmapset already present in a folder
/// (for example one downloaded earlier or manually).
pub fn available(directory: &Path, id: u64) -> Option<PathBuf> {
    candidates(directory, id)
        .ok()?
        .into_iter()
        .filter(|(path, _)| complete_archive(path))
        .max_by_key(|(_, fingerprint)| fingerprint.1)
        .map(|(path, _)| path)
}

pub struct PendingDownload {
    pub id: u64,
    directory: PathBuf,
    baseline: HashMap<PathBuf, Fingerprint>,
    started: Instant,
}

#[allow(dead_code)]
impl PendingDownload {
    pub fn new(id: u64, directory: PathBuf) -> std::io::Result<Self> {
        let baseline = candidates(&directory, id)?;
        Ok(Self {
            id,
            directory,
            baseline,
            started: Instant::now(),
        })
    }

    pub fn expired(&self) -> bool {
        self.started.elapsed() > Duration::from_secs(30 * 60)
    }

    pub fn ready(&self) -> Option<PathBuf> {
        candidates(&self.directory, self.id)
            .ok()?
            .into_iter()
            .find_map(|(path, fingerprint)| {
                (self.baseline.get(&path) != Some(&fingerprint) && complete_archive(&path))
                    .then_some(path)
            })
    }
}

// ---------------------------------------------------------------------------
// Strict `.osz` validation
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveInfo {
    pub entries: usize,
    pub difficulties: usize,
    pub bytes: u64,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn zip_error(reason: impl Into<String>) -> String {
    reason.into()
}

/// Fully verifies that `path` is a complete `.osz`: ZIP end-of-central-directory,
/// central directory, local headers, safe relative paths, only stored/deflated
/// members, CRC32 of every member and at least one `.osu` difficulty.
pub fn validate_osz(path: &Path) -> Result<ArchiveInfo, String> {
    let mut file = fs::File::open(path).map_err(|e| {
        zip_error(crate::loc_format!(
            "не удалось открыть файл ({e})",
            "could not open file ({e})",
            "Datei konnte nicht geöffnet werden ({e})"
        ))
    })?;
    let len = file
        .metadata()
        .map_err(|e| {
            zip_error(crate::loc_format!(
                "не удалось прочитать размер файла ({e})",
                "could not read file size ({e})",
                "Dateigröße konnte nicht gelesen werden ({e})"
            ))
        })?
        .len();
    if len < 22 {
        return Err(zip_error(tr("файл слишком короткий для ZIP-архива")));
    }
    if len > MAX_ARCHIVE_BYTES {
        return Err(zip_error(tr("архив превышает допустимый размер 512 МБ")));
    }
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).map_err(|e| {
        zip_error(crate::loc_format!(
            "не удалось прочитать начало архива ({e})",
            "could not read beginning of archive ({e})",
            "Archivanfang konnte nicht gelesen werden ({e})"
        ))
    })?;
    if magic != *b"PK\x03\x04" {
        return Err(zip_error(
            tr("файл не является ZIP-архивом (возможно, вместо карты получена веб-страница или ошибка сервера)"),
        ));
    }

    let tail_len = len.min(65_557) as usize;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::End(-(tail_len as i64)))
        .and_then(|_| file.read_exact(&mut tail))
        .map_err(|e| {
            zip_error(crate::loc_format!(
                "не удалось прочитать конец архива ({e})",
                "could not read end of archive ({e})",
                "Archivende konnte nicht gelesen werden ({e})"
            ))
        })?;
    let eocd_pos = tail
        .windows(4)
        .rposition(|w| {
            w == b"PK\x05\x06" && {
                let at = w.as_ptr() as usize - tail.as_ptr() as usize;
                at + 22 <= tail.len() && at + 22 + le16(&tail, at + 20) as usize == tail.len()
            }
        })
        .ok_or_else(|| {
            zip_error(tr(
                "не найден корректный конец ZIP-каталога (архив загружен не полностью)",
            ))
        })?;
    let eocd = &tail[eocd_pos..eocd_pos + 22];
    let disk = le16(eocd, 4);
    let cd_disk = le16(eocd, 6);
    let entries_disk = le16(eocd, 8);
    let entries = le16(eocd, 10) as usize;
    let cd_size = le32(eocd, 12) as u64;
    let cd_offset = le32(eocd, 16) as u64;
    if disk != 0 || cd_disk != 0 || entries_disk as usize != entries {
        return Err(zip_error(tr("многотомные ZIP-архивы не поддерживаются")));
    }
    if entries == 0 {
        return Err(zip_error(tr("архив пуст")));
    }
    if entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF {
        return Err(zip_error(tr("ZIP64-архивы не поддерживаются")));
    }
    if cd_size > MAX_CENTRAL_DIRECTORY_BYTES {
        return Err(zip_error(tr("слишком большой центральный каталог архива")));
    }
    let eocd_offset = len - tail_len as u64 + eocd_pos as u64;
    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > eocd_offset)
    {
        return Err(zip_error(tr(
            "центральный каталог выходит за границы файла",
        )));
    }

    file.seek(SeekFrom::Start(cd_offset)).map_err(|e| {
        zip_error(crate::loc_format!(
            "не удалось перейти к каталогу архива ({e})",
            "could not seek to archive directory ({e})",
            "Archivverzeichnis konnte nicht erreicht werden ({e})"
        ))
    })?;
    let mut central = vec![0u8; cd_size as usize];
    file.read_exact(&mut central).map_err(|e| {
        zip_error(crate::loc_format!(
            "не удалось прочитать каталог архива ({e})",
            "could not read archive directory ({e})",
            "Archivverzeichnis konnte nicht gelesen werden ({e})"
        ))
    })?;

    let mut position = 0usize;
    let mut difficulties = 0usize;
    let mut total_uncompressed = 0u64;
    for _ in 0..entries {
        if position + 46 > central.len() || &central[position..position + 4] != b"PK\x01\x02" {
            return Err(zip_error(tr("повреждена запись центрального каталога")));
        }
        let header = &central[position..position + 46];
        let flags = le16(header, 8);
        let method = le16(header, 10);
        let crc = le32(header, 16);
        let compressed = le32(header, 20) as u64;
        let uncompressed = le32(header, 24) as u64;
        let name_len = le16(header, 28) as usize;
        let extra_len = le16(header, 30) as usize;
        let comment_len = le16(header, 32) as usize;
        let local_offset = le32(header, 42) as u64;
        let name_start = position + 46;
        let name_end = name_start + name_len;
        let next = name_end + extra_len + comment_len;
        if next > central.len() {
            return Err(zip_error(tr("запись центрального каталога обрезана")));
        }
        if flags & 1 != 0 {
            return Err(zip_error(tr("архив защищён паролем")));
        }
        if compressed == 0xFFFF_FFFF || uncompressed == 0xFFFF_FFFF || local_offset == 0xFFFF_FFFF {
            return Err(zip_error(tr("ZIP64-архивы не поддерживаются")));
        }
        let name = String::from_utf8_lossy(&central[name_start..name_end]).replace('\\', "/");
        if name.is_empty()
            || name.starts_with('/')
            || name.contains('\0')
            || name.contains(':')
            || name.split('/').any(|part| part == ".." || part == ".")
        {
            return Err(zip_error(tr("архив содержит недопустимый путь внутри")));
        }
        if !matches!(method, 0 | 8) {
            return Err(zip_error(tr(
                "архив использует неподдерживаемый способ сжатия",
            )));
        }
        total_uncompressed = total_uncompressed
            .checked_add(uncompressed)
            .filter(|total| *total <= MAX_UNCOMPRESSED_BYTES)
            .ok_or_else(|| zip_error(tr("распакованный размер архива слишком велик")))?;

        if local_offset
            .checked_add(30)
            .is_none_or(|end| end > cd_offset)
        {
            return Err(zip_error(tr(
                "заголовок файла внутри архива выходит за границы",
            )));
        }
        let mut local = [0u8; 30];
        file.seek(SeekFrom::Start(local_offset))
            .and_then(|_| file.read_exact(&mut local))
            .map_err(|e| {
                zip_error(crate::loc_format!(
                    "не удалось прочитать локальный заголовок ({e})",
                    "could not read local header ({e})",
                    "Lokaler Dateikopf konnte nicht gelesen werden ({e})"
                ))
            })?;
        if &local[0..4] != b"PK\x03\x04" {
            return Err(zip_error(tr(
                "повреждён локальный заголовок файла внутри архива",
            )));
        }
        let local_flags = le16(&local, 6);
        let local_method = le16(&local, 8);
        let local_crc = le32(&local, 14);
        let local_compressed = le32(&local, 18) as u64;
        let local_uncompressed = le32(&local, 22) as u64;
        let local_name_len = le16(&local, 26) as u64;
        let local_extra_len = le16(&local, 28) as u64;
        if local_flags & 1 != 0 {
            return Err(zip_error(tr("архив защищён паролем")));
        }
        if local_method != method {
            return Err(zip_error(tr(
                "способ сжатия файла не совпадает с каталогом",
            )));
        }
        if local_flags & 8 == 0
            && (local_crc != crc
                || local_compressed != compressed
                || local_uncompressed != uncompressed)
        {
            return Err(zip_error(tr(
                "размеры или контрольная сумма файла не совпадают с каталогом",
            )));
        }
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data_end = data_start
            .checked_add(compressed)
            .ok_or_else(|| zip_error(tr("данные файла выходят за границы архива")))?;
        if data_end > cd_offset {
            return Err(zip_error(tr("данные файла выходят за границы архива")));
        }
        file.seek(SeekFrom::Start(data_start)).map_err(|e| {
            zip_error(crate::loc_format!(
                "не удалось перейти к данным файла ({e})",
                "could not seek to file data ({e})",
                "Dateidaten konnten nicht erreicht werden ({e})"
            ))
        })?;
        let mut hasher = crc32fast::Hasher::new();
        let mut written = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        let limited = (&mut file).take(compressed);
        if method == 0 {
            if compressed != uncompressed {
                return Err(zip_error(tr(
                    "размер несжатого файла не совпадает с каталогом",
                )));
            }
            let mut reader = limited;
            loop {
                let read = reader.read(&mut buffer).map_err(|e| {
                    zip_error(crate::loc_format!(
                        "не удалось прочитать данные файла ({e})",
                        "could not read file data ({e})",
                        "Dateidaten konnten nicht gelesen werden ({e})"
                    ))
                })?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
                written += read as u64;
            }
        } else {
            let mut decoder = DeflateDecoder::new(limited);
            loop {
                let read = decoder
                    .read(&mut buffer)
                    .map_err(|_| zip_error(tr("повреждены сжатые данные файла внутри архива")))?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
                written += read as u64;
                if written > uncompressed {
                    return Err(zip_error(tr(
                        "распакованный файл больше заявленного размера",
                    )));
                }
            }
        }
        if written != uncompressed {
            return Err(zip_error(tr("файл внутри архива обрезан")));
        }
        if hasher.finalize() != crc {
            return Err(zip_error(tr(
                "контрольная сумма файла внутри архива не совпадает",
            )));
        }
        if name.to_ascii_lowercase().ends_with(".osu") {
            difficulties += 1;
        }
        position = next;
    }
    if position != central.len() {
        return Err(zip_error(tr(
            "размер центрального каталога не совпадает с записями",
        )));
    }
    if difficulties == 0 {
        return Err(zip_error(tr("в архиве нет ни одного файла сложности .osu")));
    }
    Ok(ArchiveInfo {
        entries,
        difficulties,
        bytes: len,
    })
}

// ---------------------------------------------------------------------------
// Errors and progress
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Cancelled,
    Unavailable,
    InvalidArchive,
    RateLimited,
    Network,
    Storage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadError {
    pub kind: ErrorKind,
    pub message: String,
}

impl DownloadError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, tr("Загрузка отменена."))
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DownloadError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProgressSample {
    pub received: u64,
    pub total: Option<u64>,
    pub speed_bps: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub url: String,
    pub source: String,
    /// Proxy URL to try if the handed-out partner URL fails or is not a valid `.osz`.
    pub fallback: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DownloadJob {
    pub id: u64,
    pub title: String,
    pub directory: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Queued,
    Resolving,
    Downloading,
    Verifying,
    Completed,
    Failed { message: String },
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct DownloadInfo {
    pub id: u64,
    pub title: String,
    pub state: DownloadState,
    pub received: u64,
    pub total: Option<u64>,
    pub speed_bps: u64,
    pub attempts: u32,
    pub saved_path: Option<PathBuf>,
}

impl DownloadInfo {
    pub fn active(&self) -> bool {
        matches!(
            self.state,
            DownloadState::Queued
                | DownloadState::Resolving
                | DownloadState::Downloading
                | DownloadState::Verifying
        )
    }

    pub fn running(&self) -> bool {
        matches!(
            self.state,
            DownloadState::Resolving | DownloadState::Downloading | DownloadState::Verifying
        )
    }

    pub fn finished(&self) -> bool {
        matches!(
            self.state,
            DownloadState::Completed | DownloadState::Failed { .. } | DownloadState::Cancelled
        )
    }

    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.filter(|total| *total > 0)?;
        Some((self.received as f32 / total as f32).clamp(0.0, 1.0))
    }
}

// ---------------------------------------------------------------------------
// Transport (documented hinai mirror, curl.exe transport with live progress)
// ---------------------------------------------------------------------------

pub trait ArchiveTransport: Send + Sync {
    fn resolve(&self, id: u64, cancel: &AtomicBool) -> Result<Resolved, DownloadError>;

    fn download(
        &self,
        source: &Resolved,
        destination: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(ProgressSample),
    ) -> Result<(), DownloadError>;
}

/// Only the mirror hosts named in the hinai documentation (plus its local proxy)
/// may receive file requests.
pub fn allowed_download_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host == "mirror.hinamizawa.ai"
        || host == "osu.direct"
        || host.ends_with(".osu.direct")
        || host == "mirror.lisek.cc"
        || host.ends_with(".lisek.cc")
        || host == "catboy.best"
        || host.ends_with(".catboy.best")
}

pub fn parse_last_status(headers: &str) -> Option<u16> {
    headers
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("HTTP/")?;
            let mut parts = rest.split_whitespace();
            let _version = parts.next()?;
            parts.next()?.parse::<u16>().ok()
        })
        .last()
}

fn last_block_value(headers: &str, header_name: &str) -> Option<String> {
    let mut value = None;
    for line in headers.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with("HTTP/") {
            value = None;
        } else if let Some((name, rest)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case(header_name) {
                value = Some(rest.trim().to_owned());
            }
        }
    }
    value
}

pub fn parse_content_length(headers: &str) -> Option<u64> {
    last_block_value(headers, "content-length")?.parse().ok()
}

pub fn parse_retry_after(headers: &str) -> Option<u64> {
    last_block_value(headers, "retry-after")?.parse().ok()
}

fn temp_file(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "osuglass-{}-{}-{}.tmp",
        std::process::id(),
        tag,
        sequence
    ))
}

fn wait_child(
    child: &mut Child,
    cancel: &AtomicBool,
) -> Result<std::process::ExitStatus, DownloadError> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(DownloadError::cancelled());
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(30)),
            Err(error) => {
                return Err(DownloadError::new(
                    ErrorKind::Network,
                    crate::loc_format!(
                        "Ошибка сетевого процесса: {error}",
                        "Network process error: {error}",
                        "Netzwerkprozessfehler: {error}"
                    ),
                ))
            }
        }
    }
}

#[derive(Deserialize)]
struct CascadeReply {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    source: Option<String>,
}

pub struct HinaiTransport;

impl HinaiTransport {
    fn cascade_url(id: u64) -> String {
        format!("{MIRROR}/d/{id}?no_video=true")
    }

    fn proxy_url(id: u64) -> String {
        format!("{MIRROR}/api/v1/hinai/d/{id}?no_video=true")
    }

    fn cascade(&self, id: u64, cancel: &AtomicBool) -> Result<(u16, Vec<u8>), DownloadError> {
        let body_path = temp_file("cascade-body");
        let _ = fs::remove_file(&body_path);
        let mut child = Command::new("curl.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "--disable",
                "--silent",
                "--show-error",
                "--max-time",
                "20",
                "--max-filesize",
                "100000",
                "--user-agent",
                USER_AGENT,
                "--header",
                "Accept: application/json",
                "--output",
            ])
            .arg(&body_path)
            .args(["--write-out", "%{http_code}", &Self::cascade_url(id)])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                DownloadError::new(
                    ErrorKind::Network,
                    tr("Не удалось запустить сетевой запрос (curl.exe)."),
                )
            })?;
        let status = wait_child(&mut child, cancel);
        let mut stdout = String::new();
        if let Some(mut pipe) = child.stdout.take() {
            let _ = pipe.read_to_string(&mut stdout);
        }
        let body = fs::read(&body_path).unwrap_or_default();
        let _ = fs::remove_file(&body_path);
        let status = status?;
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::cancelled());
        }
        let http = stdout.trim().parse::<u16>().unwrap_or(0);
        if http == 0 {
            return Err(DownloadError::new(
                ErrorKind::Network,
                crate::loc_format!(
                    "Нет связи с источником карт (curl: {}).",
                    "Could not connect to beatmap source (curl: {}).",
                    "Keine Verbindung zur Beatmap-Quelle (curl: {}).",
                    status.code().unwrap_or(-1)
                ),
            ));
        }
        Ok((http, body))
    }
}

impl ArchiveTransport for HinaiTransport {
    fn resolve(&self, id: u64, cancel: &AtomicBool) -> Result<Resolved, DownloadError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::cancelled());
        }
        let proxy = Self::proxy_url(id);
        match self.cascade(id, cancel) {
            Ok((200, body)) => {
                let reply = serde_json::from_slice::<CascadeReply>(&body).ok();
                if let Some(reply) = reply.filter(|reply| reply.success) {
                    if let Some(url) = reply
                        .download_url
                        .as_deref()
                        .filter(|url| allowed_download_url(url))
                    {
                        return Ok(Resolved {
                            url: url.to_owned(),
                            source: reply.source.unwrap_or_else(|| "hinai".into()),
                            fallback: Some(proxy),
                        });
                    }
                }
                // The handoff was unusable or pointed outside the documented mirrors:
                // stream through the mirror's own proxy endpoint instead.
                Ok(Resolved {
                    url: proxy,
                    source: "hinai-proxy".into(),
                    fallback: None,
                })
            }
            Ok((429, _)) => Err(DownloadError::new(
                ErrorKind::RateLimited,
                tr("Источник временно ограничил частоту загрузок (HTTP 429). Повторите попытку позже."),
            )),
            Ok(_) => Ok(Resolved {
                url: proxy,
                source: "hinai-proxy".into(),
                fallback: None,
            }),
            Err(error) if error.kind == ErrorKind::Cancelled => Err(error),
            Err(_) => Ok(Resolved {
                url: proxy,
                source: "hinai-proxy".into(),
                fallback: None,
            }),
        }
    }

    fn download(
        &self,
        source: &Resolved,
        destination: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(ProgressSample),
    ) -> Result<(), DownloadError> {
        download_with_curl(&source.url, destination, cancel, progress)
    }
}

fn classify_curl_failure(code: Option<i32>, headers: &str, stderr: &str) -> DownloadError {
    let http = parse_last_status(headers);
    match (code, http) {
        (_, Some(404)) => DownloadError::new(
            ErrorKind::Unavailable,
            tr("Карта недоступна для прямого скачивания: файл не найден ни в одном разрешённом источнике (HTTP 404)."),
        ),
        (_, Some(429)) => {
            let message = match parse_retry_after(headers) {
                Some(seconds) if seconds > 0 => crate::loc_format!(
                    "Источник временно ограничил загрузки (HTTP 429). Повторите примерно через {seconds} с.", "Source is temporarily limiting downloads (HTTP 429). Retry in about {seconds} s.", "Quelle begrenzt Downloads vorübergehend (HTTP 429). Versuche es in etwa {seconds} s erneut."
                ),
                _ => tr("Источник временно ограничил загрузки (HTTP 429). Повторите попытку позже.").to_owned(),
            };
            DownloadError::new(ErrorKind::RateLimited, message)
        }
        (_, Some(503)) => DownloadError::new(
            ErrorKind::Network,
            tr("Зеркало карт временно недоступно (HTTP 503). Повторите попытку позже."),
        ),
        (_, Some(403)) => DownloadError::new(
            ErrorKind::Unavailable,
            tr("Источник отклонил загрузку карты (HTTP 403)."),
        ),
        (_, Some(status)) if status >= 500 => DownloadError::new(
            ErrorKind::Network,
            crate::loc_format!("Источник карт временно недоступен (HTTP {status}). Повторите попытку позже.", "Beatmap source temporarily unavailable (HTTP {status}). Please try again later.", "Beatmap-Quelle vorübergehend nicht verfügbar (HTTP {status}). Versuche es später erneut."),
        ),
        (_, Some(status)) if status >= 400 => DownloadError::new(
            ErrorKind::Unavailable,
            crate::loc_format!("Источник отклонил загрузку карты (HTTP {status}).", "Source rejected beatmap download (HTTP {status}).", "Quelle hat den Beatmap-Download abgelehnt (HTTP {status})."),
        ),
        (Some(28), _) => DownloadError::new(
            ErrorKind::Network,
            tr("Превышено время ожидания загрузки. Проверьте подключение и повторите попытку."),
        ),
        (Some(63), _) => DownloadError::new(
            ErrorKind::Unavailable,
            tr("Файл карты превышает допустимый размер 512 МБ."),
        ),
        _ => {
            let detail = stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(|line| line.chars().take(120).collect::<String>())
                .unwrap_or_default();
            let code = code.map_or_else(|| tr("нет").to_owned(), |code| code.to_string());
            if detail.is_empty() {
                DownloadError::new(
                    ErrorKind::Network,
                    crate::loc_format!("Не удалось скачать карту (curl: {code}). Проверьте подключение и повторите попытку.", "Could not download beatmap (curl: {code}). Check your connection and try again.", "Beatmap konnte nicht heruntergeladen werden (curl: {code}). Prüfe die Verbindung und versuche es erneut."),
                )
            } else {
                DownloadError::new(
                    ErrorKind::Network,
                    crate::loc_format!("Не удалось скачать карту (curl: {code}): {detail}", "Could not download beatmap (curl: {code}): {detail}", "Beatmap konnte nicht heruntergeladen werden (curl: {code}): {detail}"),
                )
            }
        }
    }
}

fn download_with_curl(
    url: &str,
    destination: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ProgressSample),
) -> Result<(), DownloadError> {
    let headers_path = temp_file("headers");
    let _ = fs::remove_file(destination);
    let _ = fs::remove_file(&headers_path);
    let max_filesize = MAX_ARCHIVE_BYTES.to_string();
    let mut child = Command::new("curl.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "15",
            "--max-time",
            "1800",
            "--speed-limit",
            "2048",
            "--speed-time",
            "30",
            "--max-filesize",
            &max_filesize,
            "--user-agent",
            USER_AGENT,
            "--header",
            "Accept: application/octet-stream",
            "--dump-header",
        ])
        .arg(&headers_path)
        .arg("--output")
        .arg(destination)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| {
            DownloadError::new(
                ErrorKind::Network,
                tr("Не удалось запустить сетевой запрос (curl.exe)."),
            )
        })?;

    let mut last_emit = Instant::now() - Duration::from_millis(100);
    let mut last_time = Instant::now();
    let mut last_bytes = 0u64;
    let mut last_speed = 0u64;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                let headers = fs::read_to_string(&headers_path).unwrap_or_default();
                let _ = fs::remove_file(&headers_path);
                let received = fs::metadata(destination)
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                if cancel.load(Ordering::Relaxed) {
                    let _ = fs::remove_file(destination);
                    return Err(DownloadError::cancelled());
                }
                if status.success() {
                    progress(ProgressSample {
                        received,
                        total: Some(received),
                        speed_bps: 0,
                    });
                    return Ok(());
                }
                let _ = fs::remove_file(destination);
                return Err(classify_curl_failure(status.code(), &headers, &stderr));
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&headers_path);
                let _ = fs::remove_file(destination);
                return Err(DownloadError::new(
                    ErrorKind::Network,
                    crate::loc_format!(
                        "Ошибка сетевого процесса: {error}",
                        "Network process error: {error}",
                        "Netzwerkprozessfehler: {error}"
                    ),
                ));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&headers_path);
            let _ = fs::remove_file(destination);
            return Err(DownloadError::cancelled());
        }
        let received = fs::metadata(destination)
            .map(|meta| meta.len())
            .unwrap_or(0);
        if received > MAX_ARCHIVE_BYTES {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&headers_path);
            let _ = fs::remove_file(destination);
            return Err(DownloadError::new(
                ErrorKind::Unavailable,
                tr("Файл карты превышает допустимый размер 512 МБ."),
            ));
        }
        if last_emit.elapsed() >= Duration::from_millis(100) {
            let total = fs::read_to_string(&headers_path)
                .ok()
                .and_then(|headers| parse_content_length(&headers));
            let now = Instant::now();
            let elapsed = now.duration_since(last_time).as_secs_f64();
            if elapsed >= 0.15 {
                last_speed = ((received.saturating_sub(last_bytes)) as f64 / elapsed) as u64;
                last_time = now;
                last_bytes = received;
            }
            progress(ProgressSample {
                received,
                total,
                speed_bps: last_speed,
            });
            last_emit = Instant::now();
        }
        thread::sleep(Duration::from_millis(40));
    }
}

// ---------------------------------------------------------------------------
// Download pipeline
// ---------------------------------------------------------------------------

pub fn archive_file_name(id: u64, title: &str) -> String {
    let mut clean = String::new();
    let mut pending_space = false;
    for character in title.chars() {
        let mapped = if character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            ) {
            ' '
        } else {
            character
        };
        if mapped.is_whitespace() {
            pending_space = !clean.is_empty();
        } else {
            if pending_space {
                clean.push(' ');
                pending_space = false;
            }
            clean.push(mapped);
        }
    }
    let clean: String = clean
        .trim_matches(|character: char| character == ' ' || character == '.')
        .chars()
        .take(80)
        .collect();
    let clean = clean.trim_end_matches(|character: char| character == ' ' || character == '.');
    if clean.is_empty() {
        format!("{id}.osz")
    } else {
        format!("{id} {clean}.osz")
    }
}

fn invalid_archive(reason: String) -> DownloadError {
    DownloadError::new(
        ErrorKind::InvalidArchive,
        crate::loc_format!(
            "Скачанный файл не является корректным архивом .osz: {reason}",
            "Downloaded file is not a valid .osz archive: {reason}",
            "Heruntergeladene Datei ist kein gültiges .osz-Archiv: {reason}"
        ),
    )
}

fn attempt_fetch(
    transport: &dyn ArchiveTransport,
    url: &str,
    part: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ProgressSample),
) -> Result<ArchiveInfo, DownloadError> {
    let source = Resolved {
        url: url.to_owned(),
        source: String::new(),
        fallback: None,
    };
    let _ = fs::remove_file(part);
    transport.download(&source, part, cancel, progress)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::cancelled());
    }
    validate_osz(part).map_err(invalid_archive)
}

fn fetch_with_fallback(
    transport: &dyn ArchiveTransport,
    resolved: &Resolved,
    part: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ProgressSample),
) -> Result<ArchiveInfo, DownloadError> {
    match attempt_fetch(transport, &resolved.url, part, cancel, progress) {
        Ok(info) => Ok(info),
        Err(error) if error.kind == ErrorKind::Cancelled => Err(error),
        Err(_) if cancel.load(Ordering::Relaxed) => Err(DownloadError::cancelled()),
        Err(primary_error) => {
            let _ = fs::remove_file(part);
            let Some(fallback) = resolved.fallback.as_deref() else {
                return Err(primary_error);
            };
            attempt_fetch(transport, fallback, part, cancel, progress).inspect_err(|_| {
                let _ = fs::remove_file(part);
            })
        }
    }
}

fn finalize_archive(part: &Path, destination: &Path) -> Result<(), DownloadError> {
    match fs::rename(part, destination) {
        Ok(()) => Ok(()),
        Err(first_error) => {
            if destination.exists() {
                fs::remove_file(destination).map_err(|error| {
                    DownloadError::new(
                        ErrorKind::Storage,
                        crate::loc_format!(
                            "Не удалось заменить существующий архив {}: {error}",
                            "Could not replace existing archive {}: {error}",
                            "Bestehendes Archiv {} konnte nicht ersetzt werden: {error}",
                            destination.display()
                        ),
                    )
                })?;
                fs::rename(part, destination).map_err(|error| {
                    DownloadError::new(
                        ErrorKind::Storage,
                        crate::loc_format!(
                            "Не удалось сохранить архив {}: {error}",
                            "Could not save archive {}: {error}",
                            "Archiv {} konnte nicht gespeichert werden: {error}",
                            destination.display()
                        ),
                    )
                })
            } else {
                Err(DownloadError::new(
                    ErrorKind::Storage,
                    crate::loc_format!(
                        "Не удалось сохранить архив {}: {first_error}",
                        "Could not save archive {}: {first_error}",
                        "Archiv {} konnte nicht gespeichert werden: {first_error}",
                        destination.display()
                    ),
                ))
            }
        }
    }
}

#[derive(Debug)]
pub struct CompletedDownload {
    pub path: PathBuf,
    pub archive: ArchiveInfo,
}

/// Runs one download synchronously: resolve source, stream to a `.part` file,
/// validate the archive, then atomically move it into place. On every failure or
/// cancellation the partial file is removed, so an existing archive is never
/// replaced by an incomplete download.
pub fn execute_download(
    transport: &dyn ArchiveTransport,
    job: &DownloadJob,
    cancel: &AtomicBool,
    on_state: &mut dyn FnMut(DownloadState),
    on_progress: &mut dyn FnMut(ProgressSample),
) -> Result<CompletedDownload, DownloadError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::cancelled());
    }
    fs::create_dir_all(&job.directory).map_err(|error| {
        DownloadError::new(
            ErrorKind::Storage,
            crate::loc_format!(
                "Не удалось открыть папку загрузок {}: {error}",
                "Could not open downloads folder {}: {error}",
                "Download-Ordner {} konnte nicht geöffnet werden: {error}",
                job.directory.display()
            ),
        )
    })?;
    let file_name = archive_file_name(job.id, &job.title);
    let destination = job.directory.join(&file_name);
    let part = job.directory.join(format!("{file_name}.part"));
    let _ = fs::remove_file(&part);

    on_state(DownloadState::Resolving);
    let resolved = match transport.resolve(job.id, cancel) {
        Ok(resolved) => resolved,
        Err(error) => return Err(error),
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::cancelled());
    }
    on_state(DownloadState::Downloading);
    let archive = match fetch_with_fallback(transport, &resolved, &part, cancel, on_progress) {
        Ok(archive) => archive,
        Err(error) => {
            let _ = fs::remove_file(&part);
            return Err(error);
        }
    };
    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&part);
        return Err(DownloadError::cancelled());
    }
    on_state(DownloadState::Verifying);
    if let Err(error) = finalize_archive(&part, &destination) {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    on_progress(ProgressSample {
        received: archive.bytes,
        total: Some(archive.bytes),
        speed_bps: 0,
    });
    Ok(CompletedDownload {
        path: destination,
        archive,
    })
}

// ---------------------------------------------------------------------------
// Background queue manager
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum DownloadEvent {
    Finished { id: u64, path: PathBuf },
}

enum ManagerCommand {
    Enqueue(DownloadJob),
    Cancel(u64),
    CancelAll,
    ClearFinished,
    Shutdown,
}

#[derive(Default)]
struct Store {
    order: Vec<u64>,
    items: HashMap<u64, DownloadInfo>,
}

impl Store {
    fn touch(&mut self, job: &DownloadJob) {
        if !self.items.contains_key(&job.id) {
            self.order.push(job.id);
        }
        let info = self.items.entry(job.id).or_insert_with(|| DownloadInfo {
            id: job.id,
            title: job.title.clone(),
            state: DownloadState::Queued,
            received: 0,
            total: None,
            speed_bps: 0,
            attempts: 0,
            saved_path: None,
        });
        info.title = job.title.clone();
        info.state = DownloadState::Queued;
        info.received = 0;
        info.total = None;
        info.speed_bps = 0;
        info.saved_path = None;
    }

    fn snapshot(&self) -> Vec<DownloadInfo> {
        self.order
            .iter()
            .filter_map(|id| self.items.get(id).cloned())
            .collect()
    }

    fn remove_finished(&mut self) {
        let keep: Vec<u64> = self
            .order
            .iter()
            .copied()
            .filter(|id| self.items.get(id).is_some_and(|info| !info.finished()))
            .collect();
        self.items.retain(|_, info| !info.finished());
        self.order = keep;
    }
}

fn lock_store(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct ActiveJob {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

pub struct DownloadManager {
    shared: Arc<Mutex<Store>>,
    commands: Sender<ManagerCommand>,
    events: Receiver<DownloadEvent>,
    controller: Option<JoinHandle<()>>,
}

impl Default for DownloadManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DownloadManager {
    pub fn new() -> Self {
        Self::with_transport(Arc::new(HinaiTransport))
    }

    pub fn with_transport(transport: Arc<dyn ArchiveTransport>) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Store::default()));
        let controller_shared = Arc::clone(&shared);
        let controller = thread::spawn(move || {
            controller_loop(command_rx, event_tx, controller_shared, transport)
        });
        Self {
            shared,
            commands,
            events,
            controller: Some(controller),
        }
    }

    pub fn enqueue(&self, job: DownloadJob) {
        let _ = self.commands.send(ManagerCommand::Enqueue(job));
    }

    pub fn cancel(&self, id: u64) {
        let _ = self.commands.send(ManagerCommand::Cancel(id));
    }

    pub fn cancel_all(&self) {
        let _ = self.commands.send(ManagerCommand::CancelAll);
    }

    pub fn clear_finished(&self) {
        let _ = self.commands.send(ManagerCommand::ClearFinished);
    }

    pub fn try_recv(&self) -> Result<DownloadEvent, mpsc::TryRecvError> {
        self.events.try_recv()
    }

    pub fn snapshot(&self) -> Vec<DownloadInfo> {
        lock_store(&self.shared).snapshot()
    }

    pub fn info(&self, id: u64) -> Option<DownloadInfo> {
        lock_store(&self.shared).items.get(&id).cloned()
    }
}

impl Drop for DownloadManager {
    fn drop(&mut self) {
        let _ = self.commands.send(ManagerCommand::Shutdown);
        if let Some(controller) = self.controller.take() {
            let _ = controller.join();
        }
    }
}

fn controller_loop(
    commands: Receiver<ManagerCommand>,
    events: Sender<DownloadEvent>,
    store: Arc<Mutex<Store>>,
    transport: Arc<dyn ArchiveTransport>,
) {
    let (done_tx, done_rx) = mpsc::channel::<(u64, u64)>();
    let mut pending: VecDeque<(u64, DownloadJob)> = VecDeque::new();
    let mut requeued: HashMap<u64, (u64, DownloadJob)> = HashMap::new();
    let mut active: HashMap<u64, ActiveJob> = HashMap::new();
    let mut generation = 0u64;

    loop {
        // Start jobs while there is a free worker slot.
        while active.len() < MAX_ACTIVE_DOWNLOADS {
            let Some((job_generation, job)) = pending.pop_front() else {
                break;
            };
            let id = job.id;
            let cancel = Arc::new(AtomicBool::new(false));
            active.insert(
                id,
                ActiveJob {
                    generation: job_generation,
                    cancel: Arc::clone(&cancel),
                },
            );
            let worker_transport = Arc::clone(&transport);
            let worker_store = Arc::clone(&store);
            let worker_events = events.clone();
            let worker_done = done_tx.clone();
            thread::spawn(move || {
                run_worker(worker_transport, job, cancel, worker_store, worker_events);
                let _ = worker_done.send((id, job_generation));
            });
        }

        let mut finished = false;
        while let Ok((id, done_generation)) = done_rx.try_recv() {
            if active
                .get(&id)
                .is_some_and(|job| job.generation == done_generation)
            {
                active.remove(&id);
                finished = true;
                if let Some((new_generation, job)) = requeued.remove(&id) {
                    pending.push_back((new_generation, job));
                }
            }
        }
        if finished {
            continue;
        }

        match commands.recv_timeout(Duration::from_millis(20)) {
            Ok(ManagerCommand::Enqueue(job)) => {
                let id = job.id;
                // Workers update the shared state just before reporting completion to
                // this controller, so an id may still be in `active` for a few
                // milliseconds after it already failed/completed/cancelled (or after
                // a cancel was requested). Such a new request is queued and started as
                // soon as the old worker is reaped. A genuinely running download or a
                // request already waiting in the queue is not duplicated.
                if let Some(active_job) = active.get(&id) {
                    let state = lock_store(&store)
                        .items
                        .get(&id)
                        .map(|info| info.state.clone());
                    let finished = matches!(
                        state,
                        Some(
                            DownloadState::Completed
                                | DownloadState::Failed { .. }
                                | DownloadState::Cancelled
                        )
                    );
                    if !finished && !active_job.cancel.load(Ordering::Relaxed) {
                        continue;
                    }
                }
                if pending.iter().any(|(_, pending_job)| pending_job.id == id)
                    || requeued.contains_key(&id)
                {
                    continue;
                }
                generation += 1;
                lock_store(&store).touch(&job);
                if active.contains_key(&id) {
                    requeued.insert(id, (generation, job));
                } else {
                    pending.push_back((generation, job));
                }
            }
            Ok(ManagerCommand::Cancel(id)) => {
                if let Some(job) = active.get(&id) {
                    job.cancel.store(true, Ordering::Relaxed);
                } else if let Some(index) = pending.iter().position(|(_, job)| job.id == id) {
                    pending.remove(index);
                    if let Some(info) = lock_store(&store).items.get_mut(&id) {
                        info.state = DownloadState::Cancelled;
                        info.speed_bps = 0;
                        info.received = 0;
                        info.total = None;
                    }
                }
                if let Some((_, job)) = requeued.remove(&id) {
                    if let Some(info) = lock_store(&store).items.get_mut(&job.id) {
                        info.state = DownloadState::Cancelled;
                        info.speed_bps = 0;
                    }
                }
            }
            Ok(ManagerCommand::CancelAll) => {
                for job in active.values() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
                let mut store_guard = lock_store(&store);
                while let Some((_, job)) = pending.pop_front() {
                    if let Some(info) = store_guard.items.get_mut(&job.id) {
                        info.state = DownloadState::Cancelled;
                        info.speed_bps = 0;
                        info.received = 0;
                        info.total = None;
                    }
                }
                for (_, (_, job)) in requeued.drain() {
                    if let Some(info) = store_guard.items.get_mut(&job.id) {
                        info.state = DownloadState::Cancelled;
                        info.speed_bps = 0;
                    }
                }
            }
            Ok(ManagerCommand::ClearFinished) => lock_store(&store).remove_finished(),
            Ok(ManagerCommand::Shutdown) => {
                for job in active.values() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn run_worker(
    transport: Arc<dyn ArchiveTransport>,
    job: DownloadJob,
    cancel: Arc<AtomicBool>,
    store: Arc<Mutex<Store>>,
    events: Sender<DownloadEvent>,
) {
    {
        let mut store_guard = lock_store(&store);
        if let Some(info) = store_guard.items.get_mut(&job.id) {
            info.state = DownloadState::Resolving;
            info.attempts = info.attempts.saturating_add(1);
            info.received = 0;
            info.total = None;
            info.speed_bps = 0;
            info.saved_path = None;
        }
    }
    let mut on_state = |state: DownloadState| {
        let mut store_guard = lock_store(&store);
        if let Some(info) = store_guard.items.get_mut(&job.id) {
            if matches!(state, DownloadState::Verifying) {
                info.speed_bps = 0;
            }
            info.state = state;
        }
    };
    let mut on_progress = |sample: ProgressSample| {
        let mut store_guard = lock_store(&store);
        if let Some(info) = store_guard.items.get_mut(&job.id) {
            info.received = sample.received;
            if sample.total.is_some() {
                info.total = sample.total;
            }
            info.speed_bps = sample.speed_bps;
        }
    };
    match execute_download(&*transport, &job, &cancel, &mut on_state, &mut on_progress) {
        Ok(done) => {
            {
                let mut store_guard = lock_store(&store);
                if let Some(info) = store_guard.items.get_mut(&job.id) {
                    info.state = DownloadState::Completed;
                    info.received = done.archive.bytes;
                    info.total = Some(done.archive.bytes);
                    info.speed_bps = 0;
                    info.saved_path = Some(done.path.clone());
                }
            }
            let _ = events.send(DownloadEvent::Finished {
                id: job.id,
                path: done.path,
            });
        }
        Err(error) if error.kind == ErrorKind::Cancelled => {
            let mut store_guard = lock_store(&store);
            if let Some(info) = store_guard.items.get_mut(&job.id) {
                info.state = DownloadState::Cancelled;
                info.received = 0;
                info.total = None;
                info.speed_bps = 0;
            }
        }
        Err(error) => {
            let mut store_guard = lock_store(&store);
            if let Some(info) = store_guard.items.get_mut(&job.id) {
                info.state = DownloadState::Failed {
                    message: error.message,
                };
                info.speed_bps = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::DeflateEncoder, Compression};
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

    fn temp_dir(tag: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "osuglass-test-{}-{}-{}",
            std::process::id(),
            tag,
            sequence
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_zip(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let crc = crc32fast::hash(data);
            let (method, payload): (u16, Vec<u8>) = if deflate {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(data).unwrap();
                (8, encoder.finish().unwrap())
            } else {
                (0, data.to_vec())
            };
            let name = name.as_bytes();
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&payload);

            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        let count = entries.len() as u16;
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn test_osz() -> Vec<u8> {
        build_zip(
            &[
                (
                    "Artist - Title (Mapper) [Insane].osu",
                    b"osu file format v14\n\n[HitObjects]\n",
                ),
                ("audio.mp3", b"ID3 fake audio payload for the test archive"),
                ("background.png", b"fake image"),
            ],
            false,
        )
    }

    fn write_temp(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    // ---- legacy test kept untouched ----
    #[test]
    fn only_new_complete_requested_archive_is_imported() {
        let dir = std::env::temp_dir().join(format!("glass-download-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut archive = b"PK\x03\x04".to_vec();
        archive.extend_from_slice(b"PK\x05\x06");
        archive.extend_from_slice(&[0; 18]);
        fs::write(dir.join("123 old.osz"), &archive).unwrap();
        let pending = PendingDownload::new(123, dir.clone()).unwrap();
        assert_eq!(available(&dir, 123), Some(dir.join("123 old.osz")));
        fs::write(dir.join("1234 unrelated.osz"), &archive).unwrap();
        fs::write(dir.join("123 new.osz"), b"PK\x03\x04").unwrap();
        assert!(pending.ready().is_none());
        let path = dir.join("123 new.osz");
        fs::write(&path, archive).unwrap();
        assert_eq!(pending.ready(), Some(path));
        fs::remove_file(dir.join("123 old.osz")).unwrap();
        fs::remove_file(dir.join("1234 unrelated.osz")).unwrap();
        fs::remove_file(dir.join("123 new.osz")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    // ---- archive validation ----
    #[test]
    fn validates_complete_stored_and_deflated_osz() {
        let dir = temp_dir("validate-ok");
        let stored = write_temp(&dir, "stored.osz", &test_osz());
        let info = validate_osz(&stored).unwrap();
        assert_eq!(info.entries, 3);
        assert_eq!(info.difficulties, 1);
        assert_eq!(info.bytes, test_osz().len() as u64);

        let deflated = build_zip(
            &[
                (
                    "Song (Mapper) [Hard].osu",
                    b"osu file format v14\n\n[HitObjects]\n1,2,3\n",
                ),
                (
                    "audio.mp3",
                    b"ID3 compressed audio payload repeated repeated repeated",
                ),
            ],
            true,
        );
        let deflated_path = write_temp(&dir, "deflated.osz", &deflated);
        let info = validate_osz(&deflated_path).unwrap();
        assert_eq!(info.entries, 2);
        assert_eq!(info.difficulties, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_truncated_corrupt_and_foreign_files() {
        let dir = temp_dir("validate-bad");
        let valid = test_osz();

        let truncated = write_temp(&dir, "truncated.osz", &valid[..valid.len() - 12]);
        assert!(validate_osz(&truncated).unwrap_err().contains("полностью"));

        let html = write_temp(
            &dir,
            "page.osz",
            b"<!DOCTYPE html><html><body>rate limited</body></html>",
        );
        assert!(validate_osz(&html).unwrap_err().contains("ZIP-архивом"));

        let mut corrupted = valid.clone();
        let audio_at = corrupted
            .windows(b"ID3 fake".len())
            .position(|w| w == b"ID3 fake")
            .unwrap();
        corrupted[audio_at + 4] ^= 0xFF;
        let corrupted_path = write_temp(&dir, "corrupted.osz", &corrupted);
        assert!(validate_osz(&corrupted_path)
            .unwrap_err()
            .contains("контрольная сумма"));

        let no_difficulty = write_temp(
            &dir,
            "no-osu.osz",
            &build_zip(&[("audio.mp3", b"only audio")], false),
        );
        assert!(validate_osz(&no_difficulty).unwrap_err().contains(".osu"));

        let traversal = write_temp(
            &dir,
            "traversal.osz",
            &build_zip(&[("../evil.osu", b"x")], false),
        );
        assert!(validate_osz(&traversal)
            .unwrap_err()
            .contains("недопустимый путь"));

        let empty = write_temp(&dir, "empty.osz", &build_zip(&[], false));
        assert!(validate_osz(&empty).is_err());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn builds_windows_safe_archive_names() {
        assert_eq!(
            archive_file_name(123, "Artist: A/B? - Title."),
            "123 Artist A B - Title.osz"
        );
        assert_eq!(archive_file_name(77, "   "), "77.osz");
        assert_eq!(archive_file_name(5, "  Song   Name  "), "5 Song Name.osz");
    }

    #[test]
    fn parses_redirect_headers_and_mirror_policy() {
        let headers = "HTTP/1.1 302 Found\r\nContent-Type: application/octet-stream\r\nLocation: https://storage.osu.direct/x\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 6355833\r\n\r\n";
        assert_eq!(parse_last_status(headers), Some(200));
        assert_eq!(parse_content_length(headers), Some(6_355_833));
        assert_eq!(
            parse_content_length("HTTP/2 200\r\ncontent-length: 10\r\n"),
            Some(10)
        );
        assert_eq!(
            parse_last_status("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 95\r\n"),
            Some(429)
        );
        assert_eq!(
            parse_retry_after("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 95\r\n"),
            Some(95)
        );
        assert_eq!(
            parse_content_length("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n"),
            None
        );

        assert!(allowed_download_url(
            "https://osu.direct/api/d/1000007?noVideo=true"
        ));
        assert!(allowed_download_url(
            "https://storage.osu.direct/bucket/map.osz"
        ));
        assert!(allowed_download_url(
            "https://mirror.hinamizawa.ai/api/v1/hinai/d/1"
        ));
        assert!(allowed_download_url("https://mirror.lisek.cc/d/1"));
        assert!(!allowed_download_url("http://osu.direct/api/d/1"));
        assert!(!allowed_download_url("https://evil.example/map.osz"));
        assert!(!allowed_download_url(
            "https://osu.direct.evil.example/map.osz"
        ));
        assert!(!allowed_download_url("file:///C:/map.osz"));
    }

    // ---- local transport for deterministic pipeline tests ----
    struct LocalTransport {
        archives: Mutex<HashMap<u64, Vec<u8>>>,
        failures: Mutex<HashMap<u64, usize>>,
        chunk: usize,
        delay: Duration,
        active: AtomicUsize,
        max_active: AtomicUsize,
    }

    impl LocalTransport {
        fn new(archives: &[(u64, Vec<u8>)], chunk: usize, delay: Duration) -> Self {
            Self {
                archives: Mutex::new(archives.iter().cloned().collect()),
                failures: Mutex::new(HashMap::new()),
                chunk,
                delay,
                active: AtomicUsize::new(0),
                max_active: AtomicUsize::new(0),
            }
        }

        fn fail_first(&self, id: u64, times: usize) {
            self.failures.lock().unwrap().insert(id, times);
        }
    }

    impl ArchiveTransport for LocalTransport {
        fn resolve(&self, id: u64, cancel: &AtomicBool) -> Result<Resolved, DownloadError> {
            if cancel.load(Ordering::Relaxed) {
                return Err(DownloadError::cancelled());
            }
            if !self.archives.lock().unwrap().contains_key(&id) {
                return Err(DownloadError::new(
                    ErrorKind::Unavailable,
                    format!("Карта #{id} недоступна для прямого скачивания в локальном источнике."),
                ));
            }
            Ok(Resolved {
                url: format!("local://{id}"),
                source: "local".into(),
                fallback: None,
            })
        }

        fn download(
            &self,
            source: &Resolved,
            destination: &Path,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(ProgressSample),
        ) -> Result<(), DownloadError> {
            let id = source
                .url
                .strip_prefix("local://")
                .and_then(|rest| rest.parse::<u64>().ok())
                .ok_or_else(|| {
                    DownloadError::new(ErrorKind::Network, "некорректный локальный адрес")
                })?;
            if let Some(remaining) = self.failures.lock().unwrap().get_mut(&id) {
                if *remaining > 0 {
                    *remaining -= 1;
                    return Err(DownloadError::new(
                        ErrorKind::Network,
                        "Временная сетевая ошибка (тест)",
                    ));
                }
            }
            let data = self
                .archives
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .ok_or_else(|| DownloadError::new(ErrorKind::Unavailable, "нет данных карты"))?;
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            struct Guard<'a>(&'a AtomicUsize);
            impl Drop for Guard<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _guard = Guard(&self.active);

            let mut file = fs::File::create(destination).map_err(|error| {
                DownloadError::new(
                    ErrorKind::Storage,
                    format!("не удалось создать файл: {error}"),
                )
            })?;
            let total = data.len() as u64;
            let mut received = 0usize;
            while received < data.len() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(DownloadError::cancelled());
                }
                let end = (received + self.chunk).min(data.len());
                file.write_all(&data[received..end]).map_err(|error| {
                    DownloadError::new(ErrorKind::Storage, format!("ошибка записи: {error}"))
                })?;
                file.flush().ok();
                received = end;
                progress(ProgressSample {
                    received: received as u64,
                    total: Some(total),
                    speed_bps: total,
                });
                if !self.delay.is_zero() {
                    thread::sleep(self.delay);
                }
            }
            Ok(())
        }
    }

    fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut condition: F) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        condition()
    }

    // ---- pipeline tests on local test archives ----
    #[test]
    fn local_download_saves_valid_archive_and_reports_progress() {
        let dir = temp_dir("pipeline-ok");
        let data = test_osz();
        let transport = LocalTransport::new(&[(42, data.clone())], 128, Duration::ZERO);
        let job = DownloadJob {
            id: 42,
            title: "Artist - Title".into(),
            directory: dir.clone(),
        };
        let cancel = AtomicBool::new(false);
        let mut states = Vec::new();
        let mut samples = Vec::new();
        let done = execute_download(
            &transport,
            &job,
            &cancel,
            &mut |state| states.push(state),
            &mut |sample| samples.push(sample),
        )
        .unwrap();

        assert_eq!(done.path, dir.join("42 Artist - Title.osz"));
        assert_eq!(fs::read(&done.path).unwrap(), data);
        assert_eq!(done.archive.entries, 3);
        assert_eq!(done.archive.difficulties, 1);
        assert!(!dir.join("42 Artist - Title.osz.part").exists());
        assert_eq!(
            states,
            vec![
                DownloadState::Resolving,
                DownloadState::Downloading,
                DownloadState::Verifying
            ]
        );
        assert!(samples.len() > 2);
        assert!(samples
            .windows(2)
            .all(|pair| pair[0].received <= pair[1].received));
        let last = samples.last().unwrap();
        assert_eq!(last.received, data.len() as u64);
        assert_eq!(last.total, Some(data.len() as u64));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancelled_download_removes_partial_files() {
        let dir = temp_dir("pipeline-cancel");
        let transport = LocalTransport::new(&[(9, test_osz())], 128, Duration::from_millis(15));
        let job = DownloadJob {
            id: 9,
            title: "Cancel Me".into(),
            directory: dir.clone(),
        };
        let cancel = AtomicBool::new(false);
        let outcome = execute_download(&transport, &job, &cancel, &mut |_| {}, &mut |sample| {
            if sample.received >= 256 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        let error = outcome.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Cancelled);
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(
            leftovers.is_empty(),
            "partial files left behind: {leftovers:?}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_payload_is_rejected_without_replacing_existing_archive() {
        let dir = temp_dir("pipeline-invalid");
        let existing = test_osz();
        let destination = dir.join(archive_file_name(7, "Existing Song"));
        fs::write(&destination, &existing).unwrap();
        let transport = LocalTransport::new(
            &[(
                7,
                b"<html><body>temporary mirror error</body></html>".to_vec(),
            )],
            32,
            Duration::ZERO,
        );
        let job = DownloadJob {
            id: 7,
            title: "Existing Song".into(),
            directory: dir.clone(),
        };
        let cancel = AtomicBool::new(false);
        let error =
            execute_download(&transport, &job, &cancel, &mut |_| {}, &mut |_| {}).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidArchive);
        assert!(error.message.contains(".osz"));
        assert_eq!(fs::read(&destination).unwrap(), existing);
        assert!(!dir
            .join(format!("{}.part", archive_file_name(7, "Existing Song")))
            .exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unavailable_map_reports_clear_status() {
        let dir = temp_dir("pipeline-unavailable");
        let transport = LocalTransport::new(&[], 64, Duration::ZERO);
        let job = DownloadJob {
            id: 404404,
            title: "Missing".into(),
            directory: dir.clone(),
        };
        let error = execute_download(
            &transport,
            &job,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert!(error.message.contains("недоступна для прямого скачивания"));
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manager_failure_can_be_retried_and_succeeds() {
        let dir = temp_dir("manager-retry");
        let data = test_osz();
        let transport = Arc::new(LocalTransport::new(
            &[(55, data.clone())],
            256,
            Duration::ZERO,
        ));
        transport.fail_first(55, 1);
        let manager = DownloadManager::with_transport(transport);
        let job = DownloadJob {
            id: 55,
            title: "Retry Song".into(),
            directory: dir.clone(),
        };
        manager.enqueue(job.clone());
        assert!(wait_until(Duration::from_secs(5), || {
            matches!(
                manager.info(55).map(|info| info.state),
                Some(DownloadState::Failed { .. })
            )
        }));
        let failed = manager.info(55).unwrap();
        match &failed.state {
            DownloadState::Failed { message } => {
                assert!(message.contains("Временная сетевая ошибка"))
            }
            other => panic!("unexpected state: {other:?}"),
        }
        assert_eq!(failed.attempts, 1);
        assert!(!dir.join("55 Retry Song.osz").exists());
        assert!(!dir.join("55 Retry Song.osz.part").exists());

        manager.enqueue(job);
        assert!(wait_until(Duration::from_secs(5), || {
            manager
                .info(55)
                .is_some_and(|info| info.state == DownloadState::Completed)
        }));
        let completed = manager.info(55).unwrap();
        assert_eq!(completed.attempts, 2);
        assert_eq!(
            completed.saved_path.as_deref(),
            Some(dir.join("55 Retry Song.osz").as_path())
        );
        assert_eq!(
            validate_osz(&dir.join("55 Retry Song.osz"))
                .unwrap()
                .entries,
            3
        );
        let mut events = Vec::new();
        while let Ok(event) = manager.try_recv() {
            events.push(event);
        }
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0], DownloadEvent::Finished { id: 55, path } if path == &dir.join("55 Retry Song.osz"))
        );
        drop(manager);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manager_queue_limits_parallel_downloads_and_tracks_progress() {
        let dir = temp_dir("manager-queue");
        let archives: Vec<(u64, Vec<u8>)> = (1..=3).map(|id| (id, test_osz())).collect();
        let transport = Arc::new(LocalTransport::new(&archives, 96, Duration::from_millis(8)));
        let manager =
            DownloadManager::with_transport(Arc::clone(&transport) as Arc<dyn ArchiveTransport>);
        for id in 1..=3 {
            manager.enqueue(DownloadJob {
                id,
                title: format!("Queue Song {id}"),
                directory: dir.clone(),
            });
        }
        let mut saw_queued = false;
        let mut max_running_seen = 0usize;
        let mut saw_progress = false;
        assert!(wait_until(Duration::from_secs(15), || {
            let snapshot = manager.snapshot();
            saw_queued |= snapshot
                .iter()
                .any(|info| info.state == DownloadState::Queued);
            max_running_seen =
                max_running_seen.max(snapshot.iter().filter(|info| info.running()).count());
            saw_progress |= snapshot.iter().any(|info| {
                info.state == DownloadState::Downloading
                    && info.received > 0
                    && info.total.is_some()
            });
            snapshot.len() == 3
                && snapshot
                    .iter()
                    .all(|info| info.state == DownloadState::Completed)
        }));
        let snapshot = manager.snapshot();
        assert_eq!(snapshot.len(), 3);
        assert!(
            saw_queued,
            "third map should wait in the queue while two are active"
        );
        assert!(
            max_running_seen <= 2,
            "no more than two parallel downloads allowed"
        );
        assert!(
            saw_progress,
            "per-map progress should be visible while downloading"
        );
        assert!(transport.max_active.load(Ordering::SeqCst) <= 2);
        assert_eq!(
            snapshot.iter().map(|info| info.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        for info in &snapshot {
            let path = info.saved_path.clone().unwrap();
            assert!(path.is_file());
            assert_eq!(info.received, fs::metadata(&path).unwrap().len());
            assert_eq!(validate_osz(&path).unwrap().difficulties, 1);
        }
        drop(manager);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manager_cancel_stops_active_download_and_cleans_files() {
        let dir = temp_dir("manager-cancel");
        let transport = Arc::new(LocalTransport::new(
            &[(88, test_osz())],
            64,
            Duration::from_millis(20),
        ));
        let manager =
            DownloadManager::with_transport(Arc::clone(&transport) as Arc<dyn ArchiveTransport>);
        manager.enqueue(DownloadJob {
            id: 88,
            title: "Slow Song".into(),
            directory: dir.clone(),
        });
        assert!(wait_until(Duration::from_secs(5), || {
            manager
                .info(88)
                .is_some_and(|info| info.state == DownloadState::Downloading && info.received > 0)
        }));
        manager.cancel(88);
        assert!(wait_until(Duration::from_secs(5), || {
            manager
                .info(88)
                .is_some_and(|info| info.state == DownloadState::Cancelled)
        }));
        let info = manager.info(88).unwrap();
        assert!(info.saved_path.is_none());
        assert!(!dir.join("88 Slow Song.osz").exists());
        assert!(!dir.join("88 Slow Song.osz.part").exists());
        drop(manager);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires network access to mirror.hinamizawa.ai"]
    fn live_hinai_download_produces_valid_archive() {
        let dir = temp_dir("live");
        let job = DownloadJob {
            id: 1000007,
            title: "yuikonnu - Uchouten Vivace".into(),
            directory: dir.clone(),
        };
        let cancel = AtomicBool::new(false);
        let mut samples = 0usize;
        let done = execute_download(&HinaiTransport, &job, &cancel, &mut |_| {}, &mut |_| {
            samples += 1
        })
        .expect("live download from the documented hinai mirror should succeed");
        assert!(done.archive.difficulties >= 1);
        assert!(done.archive.bytes > 22);
        assert!(done.path.is_file());
        assert_eq!(validate_osz(&done.path).unwrap(), done.archive);
        assert!(
            samples > 1,
            "progress should be reported during a real download"
        );
        assert!(!dir
            .join("1000007 yuikonnu - Uchouten Vivace.osz.part")
            .exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
