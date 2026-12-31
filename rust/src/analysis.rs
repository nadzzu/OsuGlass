use crate::i18n::tr;
use crate::model::*;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N], String> {
    let mut b = [0; N];
    r.read_exact(&mut b).map_err(err)?;
    Ok(b)
}
fn string(r: &mut impl Read) -> Result<String, String> {
    match read::<1>(r)?[0] {
        0 => Ok(String::new()),
        11 => {
            let mut n = 0usize;
            for shift in (0..35).step_by(7) {
                let b = read::<1>(r)?[0];
                n |= ((b & 127) as usize) << shift;
                if b & 128 == 0 {
                    if n > 4_000_000 {
                        return Err(tr("Слишком большая строка повтора").into());
                    }
                    let mut b = vec![0; n];
                    r.read_exact(&mut b).map_err(err)?;
                    return String::from_utf8(b).map_err(err);
                }
            }
            Err(tr("Повреждённый повтор").into())
        }
        _ => Err(tr("Неизвестная строка повтора").into()),
    }
}
struct Limited(Vec<u8>);
impl Write for Limited {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + buf.len() > 128_000_000 {
            return Err(std::io::Error::other("replay too large"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub fn replay(path: &Path) -> Result<Session, String> {
    let mut r = fs::File::open(path).map_err(err)?;
    if read::<1>(&mut r)?[0] != 0 {
        return Err(tr("Поддерживается osu!standard").into());
    }
    let _version = read::<4>(&mut r)?;
    let beatmap_hash = string(&mut r)?;
    let player = string(&mut r)?;
    let replay_hash = string(&mut r)?;
    let mut counts = [0u16; 6];
    for c in &mut counts {
        *c = u16::from_le_bytes(read(&mut r)?)
    }
    let score = u32::from_le_bytes(read(&mut r)?);
    let combo = u16::from_le_bytes(read(&mut r)?);
    let _perfect = read::<1>(&mut r)?;
    let mods = i32::from_le_bytes(read(&mut r)?);
    let _life = string(&mut r)?;
    let ticks = i64::from_le_bytes(read(&mut r)?);
    let timestamp = if ticks >= 621355968000000000 {
        (ticks - 621355968000000000) as f64 / 10_000_000.
    } else {
        0.
    };
    let size = i32::from_le_bytes(read(&mut r)?);
    if !(1..64_000_000).contains(&size) {
        return Err(tr("Повтор не содержит кадров").into());
    }
    let mut compressed = vec![0; size as usize];
    r.read_exact(&mut compressed).map_err(err)?;
    let mut output = Limited(Vec::new());
    lzma_rs::lzma_decompress_with_options(
        &mut Cursor::new(compressed),
        &mut output,
        &lzma_rs::decompress::Options {
            memlimit: Some(128_000_000),
            ..Default::default()
        },
    )
    .map_err(err)?;
    let text = String::from_utf8(output.0).map_err(err)?;
    let mut s = Session {
        version: 1,
        ..Default::default()
    };
    let mut elapsed = 0i64;
    let mut previous = 0;
    for frame in text.split(',').filter(|s| !s.is_empty()) {
        let mut f = frame.split('|');
        let delta: f64 = f.next().unwrap_or("").parse().map_err(err)?;
        if delta == -12345. {
            break;
        }
        elapsed += delta as i64;
        let x: f64 = f.next().unwrap_or("").parse().map_err(err)?;
        let y: f64 = f.next().unwrap_or("").parse().map_err(err)?;
        let keys: u32 = f.next().unwrap_or("").parse().map_err(err)?;
        if elapsed < 0 || !x.is_finite() || !y.is_finite() {
            continue;
        }
        let t = elapsed as f64 / 1000.;
        s.points.push([t, x / 512., y / 384., 0.]);
        let buttons = (if keys & 5 != 0 { 1 } else { 0 }) | (if keys & 10 != 0 { 2 } else { 0 });
        for i in 0..2 {
            let bit = 1 << i;
            if buttons & bit != 0 && previous & bit == 0 {
                s.presses.push([t, i as f64, 0.])
            }
        }
        previous = buttons;
    }
    let total = (counts[0] as u32 + counts[1] as u32 + counts[2] as u32 + counts[5] as u32).max(1);
    let accuracy = (300. * counts[0] as f64 + 100. * counts[1] as f64 + 50. * counts[2] as f64)
        / (300. * total as f64)
        * 100.;
    s.duration = elapsed.max(0) as f64 / 1000.;
    s.replay = Some(ReplayInfo {
        player,
        beatmap_hash,
        mods,
        accuracy,
        misses: counts[5],
        hit_counts: Some([counts[0], counts[1], counts[2]]),
        score: Some(score),
        combo,
        replay_hash,
        timestamp,
    });
    Ok(s)
}
fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
fn mix(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
fn bezier(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let steps = (points.windows(2).map(|p| distance(p[0], p[1])).sum::<f64>() / 6.)
        .ceil()
        .clamp(8., 160.) as usize;
    (0..=steps)
        .map(|i| {
            let (mut layer, t) = (points.to_vec(), i as f64 / steps as f64);
            while layer.len() > 1 {
                layer = layer.windows(2).map(|p| mix(p[0], p[1], t)).collect()
            }
            layer[0]
        })
        .collect()
}
fn curve(kind: &str, points: &[[f64; 2]], length: f64) -> Vec<[f64; 2]> {
    if points.is_empty() {
        return vec![];
    }
    let mut path = Vec::new();
    if kind == "L" {
        path = points.to_vec()
    } else if kind == "P" && points.len() == 3 {
        let [a, b, c] = [points[0], points[1], points[2]];
        let d = 2. * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
        if d.abs() < 1e-7 {
            path = points.to_vec()
        } else {
            let aa = a[0] * a[0] + a[1] * a[1];
            let bb = b[0] * b[0] + b[1] * b[1];
            let cc = c[0] * c[0] + c[1] * c[1];
            let center = [
                (aa * (b[1] - c[1]) + bb * (c[1] - a[1]) + cc * (a[1] - b[1])) / d,
                (aa * (c[0] - b[0]) + bb * (a[0] - c[0]) + cc * (b[0] - a[0])) / d,
            ];
            let angle = |p: [f64; 2]| (p[1] - center[1]).atan2(p[0] - center[0]);
            let start = angle(a);
            let tau = std::f64::consts::TAU;
            let mid = (angle(b) - start).rem_euclid(tau);
            let mut sweep = (angle(c) - start).rem_euclid(tau);
            if mid > sweep {
                sweep -= tau
            }
            let radius = distance(a, center);
            let n = (sweep.abs() * radius / 5.).ceil().clamp(8., 200.) as usize;
            for i in 0..=n {
                let theta = start + sweep * i as f64 / n as f64;
                path.push([
                    center[0] + radius * theta.cos(),
                    center[1] + radius * theta.sin(),
                ]);
            }
        }
    } else if kind == "C" {
        for (i, p) in points.windows(2).enumerate() {
            let a = points[i.saturating_sub(1)];
            let b = p[0];
            let c = p[1];
            let d = points[(i + 2).min(points.len() - 1)];
            for j in 0..20 {
                let t = j as f64 / 20.;
                let mut q = [0.; 2];
                for k in 0..2 {
                    q[k] = 0.5
                        * (2. * b[k]
                            + (-a[k] + c[k]) * t
                            + (2. * a[k] - 5. * b[k] + 4. * c[k] - d[k]) * t * t
                            + (-a[k] + 3. * b[k] - 3. * c[k] + d[k]) * t * t * t)
                }
                path.push(q)
            }
        }
        path.push(*points.last().unwrap())
    } else {
        let mut segment = vec![points[0]];
        for &p in &points[1..] {
            if segment.len() > 1 && segment.last() == Some(&p) {
                path.extend(bezier(&segment));
                segment = vec![p]
            } else {
                segment.push(p)
            }
        }
        path.extend(bezier(&segment))
    }
    if path.is_empty() {
        return vec![points[0]];
    }
    let mut result = vec![path[0]];
    let mut remaining = length.max(0.);
    for p in path.windows(2) {
        let d = distance(p[0], p[1]);
        if d < 1e-8 {
            continue;
        }
        if d >= remaining {
            result.push(mix(p[0], p[1], remaining / d));
            return result;
        }
        result.push(p[1]);
        remaining -= d;
    }
    if remaining > 0. && result.len() > 1 {
        let a = result[result.len() - 2];
        let b = result[result.len() - 1];
        let d = distance(a, b);
        if d > 0. {
            result.push(mix(a, b, 1. + remaining / d))
        }
    }
    result
}

#[derive(Clone)]
pub struct Map {
    path: PathBuf,
    pub hash: String,
    pub title: String,
    pub ar: f64,
    pub od: f64,
    pub cs: f64,
    pub objects: Vec<Object>,
}
pub fn read_map(path: &Path) -> Result<Map, String> {
    let data = fs::read(path).map_err(err)?;
    let text = String::from_utf8_lossy(&data);
    let mut section = "";
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut timing = Vec::new();
    let mut raw = Vec::new();
    for line in text.lines() {
        let line = line.trim_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if section == "[HitObjects]" {
            raw.push(line.split(',').collect::<Vec<_>>())
        } else if section == "[TimingPoints]" {
            let f: Vec<_> = line.split(',').collect();
            if f.len() >= 2 {
                if let (Ok(t), Ok(b)) = (f[0].parse::<f64>(), f[1].parse::<f64>()) {
                    timing.push((t, b, f.get(6).unwrap_or(&"1") == &"1"));
                }
            }
        } else if let Some((k, v)) = line.split_once(':') {
            fields.insert(k.trim().into(), v.trim().into());
        }
    }
    if fields.get("Mode").is_some_and(|v| v != "0") {
        return Err(tr("Нужна карта osu!standard").into());
    }
    let num = |key: &str, default: f64| {
        fields
            .get(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    let od = num("OverallDifficulty", 5.);
    let ar = num("ApproachRate", od);
    let cs = num("CircleSize", 5.);
    let mult = num("SliderMultiplier", 1.4).max(0.1);
    timing.sort_by(|a, b| a.0.total_cmp(&b.0));
    raw.sort_by_key(|f| f.get(2).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0));
    let mut objects = Vec::new();
    let (mut idx, mut beat, mut sv, mut number, mut color, mut head, mut previous_spinner) =
        (0, 500., 1., 0u32, 3usize, 0usize, false);
    for f in raw {
        if f.len() < 5 {
            continue;
        }
        let x = f[0].parse::<f64>().map_err(err)?;
        let y = f[1].parse::<f64>().map_err(err)?;
        let t = f[2].parse::<f64>().map_err(err)?;
        let k = f[3].parse::<u32>().map_err(err)?;
        while idx < timing.len() && timing[idx].0 <= t {
            let (_, b, base) = timing[idx];
            if base && b > 0. {
                beat = b;
                sv = 1.
            } else if !base && b < 0. {
                sv = (-100. / b).clamp(0.1, 10.)
            }
            idx += 1;
        }
        if number == 0 || k & 4 != 0 || previous_spinner {
            number = 1;
            color = (color + 1 + ((k >> 4) & 7) as usize) % 4
        } else {
            number += 1
        }
        let kind = if k & 1 != 0 {
            "circle"
        } else if k & 2 != 0 {
            "slider"
        } else if k & 8 != 0 {
            "spinner"
        } else {
            continue;
        };
        let mut obj = Object {
            time: t / 1000.,
            end: t / 1000.,
            x,
            y,
            kind: kind.into(),
            number,
            color,
            ..Default::default()
        };
        if kind == "spinner" {
            obj.end = f.get(5).and_then(|v| v.parse::<f64>().ok()).unwrap_or(t) / 1000.;
        } else {
            obj.head_index = Some(head);
            head += 1;
            if kind == "slider" && f.len() > 7 {
                let mut parts = f[5].split('|');
                let shape = parts.next().unwrap_or("L");
                let mut control = vec![[x, y]];
                for part in parts {
                    if let Some((a, b)) = part.split_once(':') {
                        if let (Ok(x), Ok(y)) = (a.parse::<f64>(), b.parse::<f64>()) {
                            control.push([x, y])
                        }
                    }
                }
                let length = f[7].parse::<f64>().map_err(err)?.clamp(0., 100_000.);
                obj.slides = f[6].parse::<u32>().unwrap_or(1).max(1);
                obj.span = length * beat / (100. * mult * sv * 1000.);
                obj.end = obj.time + obj.span * obj.slides as f64;
                obj.path = curve(shape, &control, length);
            }
        }
        previous_spinner = kind == "spinner";
        objects.push(obj)
    }
    let field = |name: &str| fields.get(name).cloned().unwrap_or_default();
    Ok(Map {
        path: path.to_owned(),
        hash: format!("{:x}", md5::compute(&data)),
        title: format!(
            "{} — {} [{}]",
            field("Artist"),
            field("Title"),
            field("Version")
        ),
        ar,
        od,
        cs,
        objects,
    })
}

pub fn install(executable: Option<PathBuf>, configured: Option<&Path>) -> Option<PathBuf> {
    let mut paths = Vec::new();
    if let Some(p) = configured {
        paths.push(p.to_path_buf())
    }
    if let Some(p) = executable {
        if let Some(parent) = p.parent() {
            paths.push(parent.to_path_buf())
        }
    }
    if let Some(p) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(p).join("osu!"))
    }
    if let Some(p) = std::env::var_os("USERPROFILE") {
        paths.push(PathBuf::from(p).join("AppData/Local/osu!"))
    }
    paths.into_iter().find(|p| p.join("osu!.exe").is_file())
}
fn songs(root: &Path) -> PathBuf {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with("osu!.") && name.ends_with(".cfg") {
                if let Ok(text) = fs::read_to_string(p) {
                    for line in text.lines() {
                        if let Some((key, value)) = line.split_once('=') {
                            if key.trim().eq_ignore_ascii_case("BeatmapDirectory") {
                                let path = PathBuf::from(value.trim().trim_matches('"'));
                                let path = if path.is_absolute() {
                                    path
                                } else {
                                    root.join(path)
                                };
                                if path.is_dir() {
                                    return path;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    root.join("Songs")
}
pub fn normalize(title: &str) -> String {
    title
        .trim()
        .trim_start_matches("osu!")
        .trim()
        .trim_start_matches(&['-', '–', '—', ':'][..])
        .trim()
        .replace('—', "-")
        .replace('–', "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn map_paths(root: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut stack = vec![songs(root)];
    while let Some(dir) = stack.pop() {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if let Ok(kind) = e.file_type() {
                    if kind.is_dir() && !kind.is_symlink() {
                        stack.push(p)
                    } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("osu")) {
                        result.push(p)
                    }
                }
            }
        }
    }
    result
}
fn metadata_matches(path: &Path, names: &HashSet<String>) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let mut metadata = HashMap::new();
    let mut inside = false;
    for line in raw.lines() {
        let line = line.trim_matches('\u{feff}').trim();
        if line.starts_with('[') {
            if inside {
                break;
            }
            inside = line == "[Metadata]";
        } else if inside {
            if let Some((k, v)) = line.split_once(':') {
                metadata.insert(k.trim(), v.trim());
            }
        }
    }
    let Some(version) = metadata.get("Version") else {
        return false;
    };
    ["Artist", "ArtistUnicode"]
        .iter()
        .filter_map(|key| metadata.get(key))
        .any(|artist| {
            ["Title", "TitleUnicode"]
                .iter()
                .filter_map(|key| metadata.get(key))
                .any(|title| names.contains(&normalize(&format!("{artist} - {title} [{version}]"))))
        })
}
pub(crate) fn live_map_path(root: &Path, title: &str) -> Option<PathBuf> {
    let title = normalize(title);
    let (song, version) = title.rsplit_once(" [")?;
    let names = HashSet::from([title.clone()]);
    // Standard stable folders start with the set ID. Avoid scanning every difficulty mid-play.
    let mut matches = Vec::new();
    for folder in fs::read_dir(songs(root)).ok()?.flatten() {
        if !normalize(&folder.file_name().to_string_lossy()).ends_with(song) {
            continue;
        }
        if let Ok(files) = fs::read_dir(folder.path()) {
            for path in files.flatten().map(|file| file.path()) {
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("osu"))
                    && metadata_matches(&path, &names)
                {
                    matches.push(path);
                }
            }
        }
    }
    if matches.is_empty() {
        // Unicode titles and custom folder names may only match the metadata.
        for path in map_paths(root) {
            if path
                .file_stem()
                .is_some_and(|stem| normalize(&stem.to_string_lossy()).ends_with(version))
                && metadata_matches(&path, &names)
            {
                matches.push(path);
                if matches.len() > 1 {
                    return None;
                }
            }
        }
    }
    (matches.len() == 1).then(|| matches.remove(0))
}

fn locate(root: &Path, titles: &[String], hash: Option<&str>) -> Result<Map, String> {
    let names: HashSet<_> = titles.iter().map(|s| normalize(s)).collect();
    let mut matches = Vec::new();
    for path in map_paths(root) {
        if let Some(hash) = hash {
            if let Ok(raw) = fs::read(&path) {
                if format!("{:x}", md5::compute(raw)) == hash {
                    return read_map(&path);
                }
            }
        } else if !names.is_empty() && metadata_matches(&path, &names) {
            if let Ok(map) = read_map(&path) {
                matches.push(map)
            }
        }
    }
    if matches.len() == 1 {
        Ok(matches.remove(0))
    } else {
        Err(tr("Не удалось однозначно найти локальную карту").into())
    }
}
pub(crate) fn offset(
    times: &[f64],
    objects: &[&Object],
    positions: Option<&[[f64; 2]]>,
    from_start: bool,
) -> Result<(f64, f64), String> {
    if times.len() < 6 || objects.len() < 6 {
        return Err(tr("Недостаточно нажатий для синхронизации").into());
    }
    let mut best = (0usize, f64::INFINITY, 0.0, 1.0);
    let step = (times.len() / 240).max(1);
    for rate in [1.0, 1.5, 0.75] {
        let targets: Vec<_> = objects.iter().map(|o| o.time / rate).collect();
        let mut candidates = Vec::new();
        let taps = (0..times.len().min(24)).chain(times.len().saturating_sub(16)..times.len());
        for i in taps {
            for j in 0..objects.len() {
                if positions.is_some_and(|p| distance(p[i], [objects[j].x, objects[j].y]) > 100.0) {
                    continue;
                }
                candidates.push(times[i] - targets[j]);
            }
        }
        candidates.sort_by(f64::total_cmp);
        candidates.dedup_by(|a, b| (*a - *b).abs() < 0.003);
        for shift in candidates {
            // Warm-up taps must not synchronize a new play to a later pattern.
            if from_start && targets[0] + shift < -0.25 {
                continue;
            }
            let mut count = 0;
            let mut error = 0.0;
            let mut last = 0;
            for i in (0..times.len()).step_by(step) {
                let t = times[i] - shift;
                let start = targets.partition_point(|v| *v < t - 0.07).max(last);
                let end = targets.partition_point(|v| *v <= t + 0.07);
                let mut match_cost = f64::INFINITY;
                let mut next = 0;
                for j in start..end {
                    let spatial = positions
                        .map(|p| distance(p[i], [objects[j].x, objects[j].y]))
                        .unwrap_or(0.0);
                    if spatial > if from_start { 60. } else { 100. } {
                        continue;
                    }
                    let cost = (targets[j] - t).abs() + spatial * 0.0003;
                    if cost < match_cost {
                        match_cost = cost;
                        next = j + 1
                    }
                }
                if match_cost.is_finite() {
                    count += 1;
                    error += match_cost;
                    last = next
                }
            }
            if count > best.0 || (count == best.0 && error < best.1) {
                best = (count, error, shift, rate)
            }
        }
    }
    if best.0 < (times.len() / step * 4 / 10).max(6) {
        return Err(tr("Не удалось надёжно синхронизировать запись").into());
    }
    Ok((best.2, best.3))
}
pub fn analyze(session: &Session, map: &Map) -> Result<Analysis, String> {
    let replay = session.replay.as_ref();
    if let Some(r) = replay {
        if r.beatmap_hash != map.hash {
            return Err(tr("Карта не соответствует повтору").into());
        }
        if r.mods & (128 | 8192 | 2048 | 4096) != 0 {
            return Err(tr("Модификаторы автоматического ввода пока не поддерживаются").into());
        }
    }
    let mut map = map.clone();
    if let Some(info) = replay {
        if info.mods & 16 != 0 {
            map.cs = (map.cs * 1.3).min(10.0);
            map.ar = (map.ar * 1.4).min(10.0);
            map.od = (map.od * 1.4).min(10.0);
            for obj in &mut map.objects {
                obj.y = 384.0 - obj.y;
                for p in &mut obj.path {
                    p[1] = 384.0 - p[1];
                }
            }
        } else if info.mods & 2 != 0 {
            map.cs *= 0.5;
            map.ar *= 0.5;
            map.od *= 0.5;
        }
    }
    let times: Vec<_> = session.presses.iter().map(|p| p[0]).collect();
    if times.is_empty() && replay.is_none() {
        return Err(tr("Нет нажатий").into());
    }
    let objects: Vec<_> = map
        .objects
        .iter()
        .filter(|o| o.head_index.is_some())
        .collect();
    let projected = if replay.is_none() && !session.points.is_empty() {
        let aspect = session.screen_aspect.unwrap_or(16. / 9.);
        Some(
            times
                .iter()
                .map(|t| {
                    let i = session
                        .points
                        .partition_point(|p| p[0] < *t)
                        .min(session.points.len() - 1);
                    let p = session.points[i];
                    [
                        (p[1] - 0.5) * aspect * 480. + 256.,
                        (p[2] - 0.5) * 480. + 184.,
                    ]
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let (shift, rate) = if replay.is_some() {
        (0.0, 1.0)
    } else {
        offset(&times, &objects, projected.as_deref(), false)?
    };
    let radius = 54.4 - 4.48 * map.cs;
    let window = (199.5 - 10. * map.od) / (1000. * rate);
    let (replay_pp, difficulty) = crate::pp_meter::map_summary(&map.path, replay);
    let mut a = Analysis {
        title: map.title.clone(),
        replay_pp,
        difficulty,
        ar: map.ar,
        od: map.od,
        cs: map.cs,
        radius,
        relative: replay.is_none(),
        offset: shift,
        clock_rate: rate,
        play_objects: map.objects.clone(),
        objects: objects
            .iter()
            .map(|o| (o.time, o.x, o.y, o.kind == "circle"))
            .collect(),
        ..Default::default()
    };
    let point_times: Vec<_> = session.points.iter().map(|p| p[0]).collect();
    let position = |t: f64| -> Option<[f64; 2]> {
        if session.points.is_empty() {
            return None;
        }
        let i = point_times
            .partition_point(|v| *v < t)
            .min(point_times.len() - 1);
        let p = session.points[i];
        Some([p[1] * 512., p[2] * 384.])
    };
    let mut used = HashSet::new();
    for (index, o) in objects.iter().enumerate() {
        let target = o.time / rate + shift;
        if target < 0. || target > session.duration + window {
            continue;
        }
        let circle = o.kind == "circle";
        if circle {
            a.circles += 1
        }
        let start = times.partition_point(|t| *t < target - window);
        let end = times.partition_point(|t| *t <= target + window);
        let candidates = (start..end).filter(|i| !used.contains(i));
        let hit = candidates.min_by(|&i, &j| {
            let score = |k: usize| {
                let spatial = if replay.is_some() {
                    position(times[k])
                        .map(|p| distance(p, [o.x, o.y]) > radius)
                        .unwrap_or(false)
                } else {
                    false
                };
                (if spatial { 1000. } else { 0. }) + (times[k] - target).abs()
            };
            score(i).total_cmp(&score(j))
        });
        let Some(hit) = hit else {
            if circle {
                a.misses += 1
            }
            a.judgements.insert(
                index.to_string(),
                Judgement {
                    time: target + window,
                    miss: true,
                },
            );
            a.errors.push(Mark {
                time: target + window,
                kind: "miss".into(),
                target: Some([o.x, o.y]),
                text: "Нет нажатия в окне попадания".into(),
                ..Default::default()
            });
            continue;
        };
        used.insert(hit);
        let error = (times[hit] - target) * 1000.;
        let aim = if replay.is_some() {
            position(times[hit]).map(|p| [p[0] - o.x, p[1] - o.y])
        } else {
            None
        };
        let miss = aim.is_some_and(|p| p[0].hypot(p[1]) > radius);
        a.judgements.insert(
            index.to_string(),
            Judgement {
                time: if miss { target + window } else { times[hit] },
                miss,
            },
        );
        if circle {
            let previous = index.checked_sub(1).map(|i| objects[i]);
            let d = previous
                .map(|p| distance([o.x, o.y], [p.x, p.y]))
                .unwrap_or(0.);
            let bpm = previous
                .map(|p| (o.time - p.time) / rate)
                .filter(|v| *v > 0. && *v <= 0.25)
                .map(|v| 60. / (4. * v))
                .unwrap_or(0.);
            a.hits.push(Hit {
                time: target,
                error,
                aim,
                distance: d,
                bpm,
            });
            if error.abs() > 10. {
                a.errors.push(Mark {
                    time: times[hit],
                    kind: if error < 0. {
                        "early".into()
                    } else {
                        "late".into()
                    },
                    target: Some([o.x, o.y]),
                    text: format!("Отклонение {error:+.1} мс"),
                    ..Default::default()
                })
            }
            if miss {
                a.misses += 1;
            }
        }
        if miss {
            a.errors.push(Mark {
                time: target + window,
                kind: "miss".into(),
                target: Some([o.x, o.y]),
                text: "Курсор вне радиуса (оценка)".into(),
                ..Default::default()
            });
            if let Some(aim) = aim {
                a.errors.push(Mark {
                    time: times[hit],
                    kind: "aim".into(),
                    target: Some([o.x, o.y]),
                    cursor: Some([o.x + aim[0], o.y + aim[1]]),
                    text: format!("Ошибка {:.1} px", aim[0].hypot(aim[1])),
                })
            }
        }
    }
    a.errors.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(a)
}
fn replay_paths(root: &Path) -> Vec<PathBuf> {
    [root.join("Data/r"), root.join("Replays")]
        .iter()
        .flat_map(|dir| {
            fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
        })
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("osr")))
        .collect()
}
pub fn recent(root: &Path, start: f64, end: f64) -> Vec<Session> {
    let mut found = HashSet::new();
    replay_paths(root)
        .into_iter()
        .filter_map(|p| {
            let stamp = p
                .metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_secs_f64();
            if stamp < start || stamp > end + 10. {
                return None;
            }
            let s = replay(&p).ok()?;
            let info = s.replay.as_ref()?;
            if info.timestamp > 0. && (info.timestamp < start - 2. || info.timestamp > end + 10.) {
                return None;
            }
            if found.insert(info.replay_hash.clone()) {
                Some(s)
            } else {
                None
            }
        })
        .collect()
}
fn recording_matches(session: &Session, replay: &Session) -> bool {
    if session.presses.len() != replay.presses.len() || session.presses.len() < 6 {
        return false;
    }
    let mods = replay.replay.as_ref().map(|r| r.mods).unwrap_or(0);
    let speed = if mods & (64 | 512) != 0 {
        1.5
    } else if mods & 256 != 0 {
        0.75
    } else {
        1.0
    };
    let mut offsets: Vec<_> = session
        .presses
        .iter()
        .zip(&replay.presses)
        .map(|(a, b)| b[0] / speed - a[0])
        .collect();
    offsets.sort_by(f64::total_cmp);
    let median = offsets[offsets.len() / 2];
    let mut deviations: Vec<_> = offsets.iter().map(|x| (x - median).abs()).collect();
    deviations.sort_by(f64::total_cmp);
    let same = session
        .presses
        .iter()
        .zip(&replay.presses)
        .filter(|(a, b)| a[1] == b[1])
        .count();
    deviations[deviations.len() / 2] < 0.035 && same as f64 / session.presses.len() as f64 > 0.90
}
fn matching_replay(session: &Session, root: &Path, map: &Map) -> Option<Session> {
    let mut found = Vec::new();
    for p in replay_paths(root) {
        if !p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .starts_with(&map.hash)
            && p.parent().is_some_and(|d| d.ends_with("r"))
        {
            continue;
        }
        if let Ok(r) = replay(&p) {
            if let Some(info) = &r.replay {
                if info.beatmap_hash == map.hash
                    && session.ended_at.is_none_or(|end| {
                        info.timestamp == 0. || (info.timestamp - end).abs() < 30.
                    })
                    && recording_matches(session, &r)
                {
                    found.push(r)
                }
            }
        }
    }
    if found.len() == 1 {
        found.pop()
    } else {
        None
    }
}
pub fn resolve(
    mut session: Session,
    root: &Path,
    completed: Option<Session>,
) -> Result<Session, String> {
    if let Some(info) = session.replay.clone().or(session.auto_replay.clone()) {
        let map = locate(root, &session.window_titles, Some(&info.beatmap_hash))?;
        let source = if session.replay.is_some() {
            session.clone()
        } else if let Some(r) = session.review.clone() {
            Session {
                duration: r.duration,
                points: r.points,
                presses: r.presses,
                replay: Some(info.clone()),
                ..Default::default()
            }
        } else {
            replay_paths(root)
                .into_iter()
                .filter_map(|p| replay(&p).ok())
                .find(|s| {
                    s.replay
                        .as_ref()
                        .is_some_and(|r| r.replay_hash == info.replay_hash)
                })
                .ok_or(tr("Исходный повтор не найден"))?
        };
        session.map_analysis = Some(analyze(&source, &map)?);
        session.review = Some(source.source());
        session.auto_replay = source.replay;
        session.auto_source = Some("replay".into());
        return Ok(session);
    }
    let end = session.ended_at.unwrap_or_else(now);
    let start = session.started_at.unwrap_or(end - session.duration - 10.);
    let deadline = Instant::now() + Duration::from_secs(if now() - end < 10.0 { 8 } else { 0 });
    let mut candidates = completed.into_iter().collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates = recent(root, start, end);
    }
    while candidates.is_empty() && Instant::now() < deadline {
        candidates = recent(root, start, end);
        if candidates.is_empty() {
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    if candidates.len() > 1 {
        candidates.retain(|r| recording_matches(&session, r));
    }
    if candidates.len() == 1 {
        let source = candidates.remove(0);
        let info = source.replay.as_ref().ok_or(tr("Нет заголовка"))?;
        let map = locate(root, &session.window_titles, Some(&info.beatmap_hash))?;
        session.map_analysis = Some(analyze(&source, &map)?);
        session.review = Some(source.source());
        session.auto_replay = source.replay;
        session.auto_source = Some("replay".into());
    } else {
        let map = locate(root, &session.window_titles, None)?;
        if let Some(source) = matching_replay(&session, root, &map) {
            session.map_analysis = Some(analyze(&source, &map)?);
            session.review = Some(source.source());
            session.auto_replay = source.replay;
            session.auto_source = Some("replay".into());
        } else {
            session.map_analysis = Some(analyze(&session, &map)?);
            session.auto_source = Some("window".into());
        }
    }
    Ok(session)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line() {
        assert_eq!(
            curve("L", &[[0., 0.], [100., 0.]], 50.).last(),
            Some(&[50., 0.])
        );
    }
    #[test]
    fn imported_session_is_compatible() {
        let data = r#"{"version":1,"duration":2.5,"points":[[0.1,0.5,0.5,1]],"presses":[[0.1,0,1]],"key_names":["C","V"]}"#;
        let session: Session = serde_json::from_str(data).unwrap();
        assert_eq!(session.source_parts().1.len(), 1);
        assert_eq!(session.key_names, ["C", "V"]);
    }
    #[test]
    fn saved_local_replay_if_available() {
        let Ok(root) = std::env::var("GLASS_VERIFY_ROOT") else {
            return;
        };
        let session = load_session(Path::new(&root)).expect("saved session");
        let installation = install(None, None).expect("osu! installation");
        let expected_replay = session.replay.is_some() || session.auto_replay.is_some();
        let resolved = resolve(session, &installation, None).expect("map and replay");
        let analysis = resolved.map_analysis.expect("map analysis");
        assert!(!analysis.play_objects.is_empty());
        assert!(analysis
            .play_objects
            .iter()
            .any(|object| object.kind == "circle"));
        if expected_replay {
            assert!(resolved.review.is_some() || resolved.replay.is_some());
        } else {
            assert!(analysis.relative || resolved.review.is_some());
        }
    }
    #[test]
    fn actual_replay_if_available() {
        let Ok(file) = std::env::var("GLASS_VERIFY_REPLAY") else {
            return;
        };
        let source = replay(Path::new(&file)).expect("replay decoding");
        assert!(!source.points.is_empty());
        assert!(!source.presses.is_empty());
        let root = install(None, None).expect("osu! install");
        let resolved = resolve(source, &root, None).expect("exact beatmap and replay");
        let analysis = resolved.map_analysis.expect("analysis");
        assert!(!analysis.relative);
        assert!(!analysis.play_objects.is_empty());
        assert!(!analysis.judgements.is_empty());
    }
    #[test]
    fn determines_double_time_from_recording() {
        let objects: Vec<Object> = (0..12)
            .map(|i| Object {
                time: 10.0 + i as f64 * 0.23,
                x: (i * 27 % 512) as f64,
                y: 192.0,
                kind: "circle".into(),
                ..Default::default()
            })
            .collect();
        let refs: Vec<_> = objects.iter().collect();
        let times: Vec<_> = objects.iter().map(|o| o.time / 1.5 - 5.0).collect();
        let positions: Vec<_> = objects.iter().map(|o| [o.x, o.y]).collect();
        let (shift, rate) = offset(&times, &refs, Some(&positions), false).unwrap();
        assert!((shift + 5.0).abs() < 0.01);
        assert_eq!(rate, 1.5);
    }
    #[test]
    fn repair_existing_recording_if_requested() {
        let Ok(input) = std::env::var("GLASS_REPAIR_INPUT") else {
            return;
        };
        let output = std::env::var("GLASS_REPAIR_OUTPUT").expect("output path");
        let session: Session = serde_json::from_slice(&fs::read(input).unwrap()).unwrap();
        let root = install(None, None).unwrap();
        let resolved = resolve(session, &root, None).unwrap();
        let a = resolved.map_analysis.as_ref().unwrap();
        assert!(!a.play_objects.is_empty());
        println!(
            "Restored map: {} rate: {} objects: {} errors: {}",
            a.title,
            a.rate(),
            a.play_objects.len(),
            a.errors.len()
        );
        fs::write(output, serde_json::to_vec(&resolved).unwrap()).unwrap();
    }
}
