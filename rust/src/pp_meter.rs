use crate::{
    analysis,
    model::{DifficultyProfile, Object, ReplayInfo},
};
use osu_memory_reader::{OsuReader, Ruleset};
use rosu_pp::{
    model::mode::GameMode,
    osu::{OsuGradualDifficulty, OsuPerformance, OsuScoreOrigin, OsuScoreState},
    Beatmap, Difficulty,
};
use std::{
    path::Path,
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const HR: u32 = 16;
const DT: u32 = 64;
const HT: u32 = 256;

fn load(path: &Path) -> Option<(Beatmap, Option<[f64; 2]>, String)> {
    load_checked(path, None)
}

fn load_checked(
    path: &Path,
    checksum: Option<&str>,
) -> Option<(Beatmap, Option<[f64; 2]>, String)> {
    if std::fs::metadata(path).ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let digest = format!("{:x}", md5::compute(&bytes));
    if checksum.is_some_and(|expected| !digest.eq_ignore_ascii_case(expected)) {
        return None;
    }
    let map = Beatmap::from_bytes(&bytes).ok()?;
    if map.mode != GameMode::Osu || map.hit_objects.is_empty() {
        return None;
    }
    map.check_suspicion().ok()?;
    let preview = preview_section(&bytes, &map);
    Some((map, preview, digest))
}

fn preview_section(bytes: &[u8], map: &Beatmap) -> Option<[f64; 2]> {
    let general: rosu_map::section::general::General = rosu_map::from_bytes(bytes).ok()?;
    let start = f64::from(general.preview_time);
    if start < 0. || start > map.hit_objects.last()?.start_time {
        return None;
    }
    let effects = &map.effect_points;
    let i = effects.partition_point(|p| p.time <= start);
    if i > 0 && effects[i - 1].kiai {
        if let Some(end) = effects[i..].iter().find(|p| !p.kiai) {
            return Some([start, end.time]);
        }
    }
    // PreviewTime has no end marker. Count 32 beats across any tempo changes.
    let points = &map.timing_points;
    let j = points
        .partition_point(|p| p.time <= start)
        .saturating_sub(1);
    let mut beat = points.get(j)?.beat_len;
    let mut remaining = 32.;
    let mut at = start;
    for next in &points[j + 1..] {
        let beats = (next.time - at) / beat;
        if beats >= remaining {
            break;
        }
        remaining -= beats;
        at = next.time;
        beat = next.beat_len;
    }
    Some([start, at + remaining * beat])
}

pub const STRAIN_MS: f64 = rosu_pp::osu::OsuStrains::SECTION_LEN;

fn difficulty_profile(map: &Beatmap, preview: Option<[f64; 2]>) -> DifficultyProfile {
    let Some(second) = map.hit_objects.get(1) else {
        return DifficultyProfile::default();
    };
    // Strain bins end on multiples of 400 ms, starting at the second object.
    let start_ms = ((second.start_time / STRAIN_MS).ceil() - 1.) * STRAIN_MS;
    let Ok(s) = Difficulty::new()
        .lazer(false)
        .strains_for_mode::<rosu_pp::osu::Osu>(map)
    else {
        return DifficultyProfile::default();
    };
    let max = |values: &[f64]| values.iter().copied().fold(0., f64::max).max(f64::EPSILON);
    let aim = max(&s.aim);
    let speed = max(&s.speed);
    let raw: Vec<_> = s
        .aim
        .iter()
        .zip(&s.speed)
        .map(|(a, b)| (a / aim).hypot(b / speed))
        .collect();
    // Two seconds of smoothing keep a single jump from triggering a drop.
    let smooth: Vec<_> = (0..raw.len())
        .map(|i| {
            let window = &raw[i.saturating_sub(2)..(i + 3).min(raw.len())];
            window.iter().sum::<f64>() / window.len() as f64
        })
        .collect();
    let top = max(&smooth);
    let levels: Vec<_> = smooth
        .iter()
        .map(|v| (100. * v / top).round() as u8)
        .collect();
    let mut peaks = peak_ranges(&levels, start_ms);
    for [start, end] in &mut peaks {
        let i = map.timing_points.partition_point(|p| p.time <= *start);
        if let Some(point) = map.timing_points.get(i.saturating_sub(1)) {
            let beat =
                point.time + ((*start - point.time) / point.beat_len).round() * point.beat_len;
            if (beat - *start).abs() <= 350. {
                *start = beat;
            }
        }
        if let Some([at, _]) =
            preview.filter(|[at, _]| (*at - *start).abs() <= 1500. && *at < *end - 1000.)
        {
            *start = at;
        }
    }
    DifficultyProfile {
        start_ms,
        levels,
        peaks,
    }
}

fn peak_ranges(levels: &[u8], start_ms: f64) -> Vec<[f64; 2]> {
    if levels.len() < 12 {
        return vec![];
    }
    let mut sorted = levels.to_vec();
    let middle = sorted.len() / 2;
    let base = *sorted.select_nth_unstable(middle).1;
    if base >= 88 {
        return vec![];
    }
    let high = base + (100 - base) / 2;
    let low = base + (100 - base) / 4;
    let mut peaks: Vec<[f64; 2]> = Vec::new();
    let mut i = 0;
    while i < levels.len() {
        if levels[i] < low {
            i += 1;
            continue;
        }
        let first = i;
        let mut strong = 0;
        while i < levels.len() && levels[i] >= low {
            strong += usize::from(levels[i] >= high);
            i += 1;
        }
        if strong < 4 || i - first < 6 {
            continue;
        }
        let start = start_ms + first as f64 * STRAIN_MS;
        let end = start_ms + i as f64 * STRAIN_MS;
        if let Some(last) = peaks.last_mut().filter(|last| start - last[1] <= 2000.) {
            last[1] = end;
        } else {
            peaks.push([start, end]);
        }
    }
    peaks
}

#[derive(Clone, Copy)]
struct DropSection {
    range: [f64; 2],
    peak: u8,
}

fn drop_sections(map: &Beatmap, preview: Option<[f64; 2]>) -> Arc<[DropSection]> {
    let profile = difficulty_profile(map, preview);
    if profile.peaks.is_empty() {
        return preview
            .into_iter()
            .map(|range| DropSection { range, peak: 0 })
            .collect();
    }
    profile
        .peaks
        .iter()
        .map(|&range| {
            let start = ((range[0] - profile.start_ms) / STRAIN_MS).floor() as usize;
            let end = ((range[1] - profile.start_ms) / STRAIN_MS).ceil() as usize;
            let peak = profile
                .levels
                .get(start..end.min(profile.levels.len()))
                .and_then(|v| v.iter().max())
                .copied()
                .unwrap_or(0);
            DropSection { range, peak }
        })
        .collect()
}

pub fn map_summary(path: &Path, info: Option<&ReplayInfo>) -> (Option<f64>, DifficultyProfile) {
    let Some((map, preview, _)) = load(path) else {
        return Default::default();
    };
    (
        info.and_then(|r| replay_pp(&map, r)),
        difficulty_profile(&map, preview),
    )
}

fn replay_pp(map: &Beatmap, info: &ReplayInfo) -> Option<f64> {
    let [great, ok, meh] = info.hit_counts?.map(u32::from);
    let total = great + ok + meh + u32::from(info.misses);
    if total == 0 || total as usize > map.hit_objects.len() {
        return None;
    }
    let mods = info.mods as u32;
    let state = score_state(
        [great, ok, meh, info.misses.into()],
        info.combo.into(),
        info.score,
        mods,
    );
    let perf = OsuPerformance::new(map)
        .lazer(false)
        .mods(mods)
        .passed_objects(total)
        .state(state);
    let pp = perf.calculate().ok()?.pp;
    pp.is_finite().then_some(pp)
}

#[derive(Clone, Copy)]
struct Tap {
    time: f64,
    pos: [f64; 2],
}

#[derive(Clone)]
pub struct Feed {
    start: Instant,
    rect: [i32; 4],
    sender: SyncSender<Tap>,
}

impl Feed {
    pub fn set_rect(&mut self, rect: [i32; 4]) {
        self.rect = rect;
    }
    pub fn press(&self, now: Instant, cursor: [f32; 2]) {
        let [x, y, right, bottom] = self.rect;
        let height = (bottom - y).max(1) as f64;
        let pos = [
            256. + (cursor[0] as f64 - (x + right) as f64 / 2.) * 480. / height,
            184. + (cursor[1] as f64 - (y + bottom) as f64 / 2.) * 480. / height,
        ];
        let _ = self.sender.try_send(Tap {
            time: now.saturating_duration_since(self.start).as_secs_f64(),
            pos,
        });
    }
}

fn position(o: &rosu_pp::model::hit_object::HitObject, mods: u32) -> [f64; 2] {
    let y = o.pos.y as f64;
    [o.pos.x as f64, if mods & HR != 0 { 384. - y } else { y }]
}

fn align(map: &Beatmap, taps: &[Tap], mods: u32) -> Option<(f64, u32)> {
    let times: Vec<_> = taps.iter().map(|t| t.time).collect();
    let positions: Vec<_> = taps.iter().map(|t| t.pos).collect();
    let targets: Vec<_> = map
        .hit_objects
        .iter()
        .filter(|o| !o.is_spinner())
        .take(128)
        .map(|o| {
            let [x, y] = position(o, mods);
            Object {
                time: o.start_time / 1000.,
                x,
                y,
                ..Default::default()
            }
        })
        .collect();
    let refs: Vec<_> = targets.iter().collect();
    let (shift, rate) = analysis::offset(&times, &refs, Some(&positions), true).ok()?;
    Some((
        shift,
        mods | if rate > 1. {
            DT
        } else if rate < 1. {
            HT
        } else {
            0
        },
    ))
}

struct Play<'a> {
    map: &'a Beatmap,
    mods: u32,
    shift: f64,
    rate: f64,
    offsets: Vec<f64>,
    radius: f64,
    windows: [f64; 3],
    difficulty: OsuGradualDifficulty,
    state: OsuScoreState,
    combo: u32,
    possible: u32,
    near_slider: Option<usize>,
    index: usize,
    pp: f32,
}

impl<'a> Play<'a> {
    fn new(map: &'a Beatmap, shift: f64, mods: u32) -> Option<Self> {
        let settings = Difficulty::new().mods(mods).lazer(false);
        let attrs = map.attributes().difficulty(&settings).build();
        let windows = attrs.hit_windows();
        Some(Self {
            map,
            mods,
            shift,
            rate: attrs.clock_rate(),
            offsets: Vec::with_capacity(96),
            radius: 54.4 - 4.48 * attrs.cs() as f64,
            windows: [windows.od_great?, windows.od_ok?, windows.od_meh?],
            difficulty: OsuGradualDifficulty::new(settings, map).ok()?,
            state: OsuScoreState::new(),
            combo: 0,
            possible: 0,
            near_slider: None,
            index: 0,
            pp: 0.,
        })
    }

    fn advance(&mut self, grade: u16) -> Option<()> {
        let attrs = self.difficulty.next()?;
        self.index += 1;
        let h = &mut self.state.hitresults;
        match grade {
            300 => h.n300 += 1,
            100 => h.n100 += 1,
            50 => h.n50 += 1,
            _ => h.misses += 1,
        }
        // A slider head stands in for its ticks and tail until the replay becomes available.
        if grade == 0 {
            self.combo = 0;
        } else {
            self.combo += attrs.max_combo.saturating_sub(self.possible);
        }
        self.possible = attrs.max_combo;
        self.state.max_combo = self.state.max_combo.max(self.combo);
        let pp = attrs
            .performance()
            .mods(self.mods)
            .lazer(false)
            .state(self.state.clone())
            .passed_objects(self.index as u32)
            .calculate()
            .ok()?
            .pp;
        if !pp.is_finite() {
            return None;
        }
        self.pp = pp as f32;
        Some(())
    }

    fn tap(&mut self, tap: Tap) -> Option<f32> {
        let [great, ok, meh] = self.windows;
        let time = (tap.time - self.shift) * 1000.;
        let mut best = None;
        for i in self.index..self.map.hit_objects.len() {
            let o = &self.map.hit_objects[i];
            let delta = time - o.start_time / self.rate;
            if delta < -meh {
                break;
            }
            if o.is_spinner() || delta > meh {
                continue;
            }
            let [x, y] = position(o, self.mods);
            let distance = (tap.pos[0] - x).hypot(tap.pos[1] - y);
            if o.is_slider() && distance <= 2. * self.radius {
                self.near_slider = Some(i);
            }
            if distance <= self.radius {
                best = Some((i, delta.abs()));
                break;
            }
        }
        while let Some(o) = self.map.hit_objects.get(self.index) {
            let delta = time - o.start_time / self.rate;
            if o.is_spinner() && delta >= 0. {
                self.advance(300)?;
            } else if let Some((_, d)) = best.filter(|(i, _)| *i == self.index) {
                // Refine the initial six-tap alignment using a median, without chasing individual errors.
                if o.is_circle() && d < 70. && self.offsets.len() < 96 {
                    let offset = tap.time - o.start_time / (1000. * self.rate);
                    let idx = self.offsets.partition_point(|v| *v < offset);
                    self.offsets.insert(idx, offset);
                    if self.offsets.len() % 12 == 0 {
                        let mid = self.offsets.len() / 2;
                        self.shift = (self.offsets[mid - 1] + self.offsets[mid]) / 2.;
                    }
                }
                let grade = if o.is_slider() || d <= great {
                    300
                } else if d <= ok {
                    100
                } else {
                    50
                };
                self.advance(grade)?;
                break;
            } else if delta > meh || best.is_some() {
                if self.near_slider == Some(self.index) {
                    // shortcut: a missed head breaks combo but the tail can still score in stable.
                    self.combo = 0;
                    self.advance(100)?;
                } else {
                    self.advance(0)?;
                }
            } else {
                break;
            }
        }
        Some(self.pp)
    }
}

// The play can restart without changing the window title. Never advance on a poll
// alone: one poll may cover zero, one or several completed objects.
struct LivePlay {
    difficulty: OsuGradualDifficulty,
    attrs: Option<rosu_pp::osu::OsuDifficultyAttributes>,
    mods: u32,
    retries: i32,
    passed: usize,
    last: Option<(OsuScoreState, f32)>,
}

impl LivePlay {
    fn new(map: &Beatmap, mods: u32, retries: i32) -> Option<Self> {
        let difficulty =
            OsuGradualDifficulty::new(Difficulty::new().lazer(false).mods(mods), map).ok()?;
        Some(Self {
            difficulty,
            attrs: None,
            mods,
            retries,
            passed: 0,
            last: None,
        })
    }

    fn update(
        &mut self,
        map: &Beatmap,
        mods: u32,
        retries: i32,
        state: OsuScoreState,
    ) -> Option<f32> {
        let passed = state.hitresults.total_hits() as usize;
        if passed > map.hit_objects.len() {
            return None;
        }
        if self.mods != mods || self.retries != retries || passed < self.passed {
            *self = Self::new(map, mods, retries)?;
        }
        if passed == 0 {
            return Some(0.);
        }
        if let Some((last, pp)) = &self.last {
            if *last == state {
                return Some(*pp);
            }
        }
        if passed > self.passed {
            self.attrs = Some(self.difficulty.nth(passed - self.passed - 1)?);
            self.passed = passed;
        }
        let pp = self
            .attrs
            .as_ref()?
            .clone()
            .performance()
            .lazer(false)
            .mods(mods)
            .passed_objects(passed as u32)
            .state(state.clone())
            .calculate()
            .ok()?
            .pp as f32;
        if !pp.is_finite() {
            return None;
        }
        self.last = Some((state, pp));
        Some(pp)
    }
}

fn game_map(
    reader: &OsuReader,
    selected: &osu_memory_reader::Beatmap,
) -> Option<(Beatmap, Option<[f64; 2]>, String)> {
    let paths = reader.beatmap_paths(selected).ok()?;
    let path = paths.osu.canonicalize().ok()?;
    if !path.starts_with(paths.songs.canonicalize().ok()?)
        || !path.extension()?.eq_ignore_ascii_case("osu")
        || selected.checksum.len() != 32
    {
        return None;
    }
    load_checked(&path, Some(&selected.checksum))
}

struct BeatClock {
    sections: Arc<[DropSection]>,
    map: Arc<Beatmap>,
    sampled: Instant,
    position_ms: f64,
    rate: f64,
}

#[derive(Clone, Copy, Default)]
pub struct VisualBeat {
    pub pulse: f32,
    pub wave: Option<f32>,
    pub shock: Option<f32>,
    pub split: f32,
}

impl BeatClock {
    fn drop_at(&self, time: f64) -> Option<DropSection> {
        if self.sections.is_empty() {
            let effects = &self.map.effect_points;
            let i = effects.partition_point(|p| p.time <= time);
            return (i > 0 && effects[i - 1].kiai).then(|| DropSection {
                range: [effects[i - 1].time, f64::INFINITY],
                peak: 0,
            });
        }
        let i = self.sections.partition_point(|s| s.range[0] <= time);
        let section = self.sections.get(i.checked_sub(1)?)?;
        (time < section.range[1]).then_some(*section)
    }

    fn beat(&self, now: Instant) -> VisualBeat {
        let elapsed = now.saturating_duration_since(self.sampled).as_secs_f64();
        let time = self.position_ms + elapsed * self.rate * 1000.;
        let points = &self.map.timing_points;
        let j = points.partition_point(|p| p.time <= time);
        if j == 0 {
            return VisualBeat::default();
        }
        let point = points[j - 1];
        let mut period = point.beat_len / self.rate;
        if !period.is_finite() || period <= 0. {
            return VisualBeat::default();
        }
        // Use half-time on very fast patterns to avoid rapid flashes.
        while period < 340. {
            period *= 2.;
        }
        let since = (time - point.time) / self.rate;
        let mut beat = VisualBeat {
            pulse: pulse_envelope(since.rem_euclid(period) as f32),
            ..Default::default()
        };
        if let Some(DropSection {
            range: [start, end],
            peak,
        }) = self.drop_at(time)
        {
            let beats = (time - start.max(point.time)) / point.beat_len;
            beat.wave = Some((beats / 4.).fract() as f32);
            let age = (time - start) / self.rate;
            if peak >= 90 && age < 800. {
                beat.shock = Some((age / 800.) as f32);
            }
            beat.split = (age.min((end - time) / self.rate) / 150.).clamp(0., 1.) as f32
                * peak as f32
                / 100.;
        }
        beat
    }
}

pub fn pulse_envelope(ms: f32) -> f32 {
    (1. - ms / 240.).clamp(0., 1.).powi(2)
}

#[derive(Clone, Copy, Default)]
pub struct PpSample {
    pub pp: f32,
    pub progress: f32,
    pub accuracy: f32,
    pub record: bool,
    pub combo: u32,
    pub max_combo: u32,
    pub misses: u32,
    pub complete: bool,
}

// One local high per difficulty. Never mix tap estimates with stable scores.
struct PersonalBest {
    path: std::path::PathBuf,
    previous: f32,
    finished: Option<f32>,
}

impl PersonalBest {
    fn new(root: &Path, digest: &str, player: Option<&str>) -> Self {
        let source = player.map_or_else(
            || "taps".to_owned(),
            |name| format!("{:x}", md5::compute(name)),
        );
        let path = root
            .join("sessions/pp-best")
            .join(format!("{digest}-{source}.txt"));
        let previous = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.)
            .unwrap_or(0.);
        Self {
            path,
            previous,
            finished: None,
        }
    }

    fn sample(
        &mut self,
        pp: f32,
        state: &OsuScoreState,
        combo: u32,
        total: usize,
        failed: bool,
    ) -> PpSample {
        let hits = &state.hitresults;
        let passed = hits.total_hits() as usize;
        if passed < total {
            if let Some(last) = self.finished.take() {
                self.previous = self.previous.max(last);
            }
        }
        let better = !failed && pp > self.previous;
        if passed == total && better && self.finished.is_none() {
            self.finished = Some(pp);
            if let Some(dir) = self.path.parent() {
                let _ = std::fs::create_dir_all(dir)
                    .and_then(|_| std::fs::write(&self.path, pp.to_string()));
            }
        }
        PpSample {
            pp,
            progress: passed as f32 / total as f32,
            accuracy: hits.accuracy(OsuScoreOrigin::Stable) as f32,
            record: self.previous > 0. && better,
            combo: if failed { 0 } else { combo },
            max_combo: state.max_combo,
            misses: hits.misses,
            complete: !failed && passed == total,
        }
    }
}

#[derive(Default)]
struct Reading {
    pp: Option<PpSample>,
    clock: Option<BeatClock>,
}

fn playback_rate(mods: u32) -> f64 {
    if mods & DT != 0 {
        1.5
    } else if mods & HT != 0 {
        0.75
    } else {
        1.
    }
}

fn read_game(pid: u32, sync_beat: bool, send: mpsc::Sender<Reading>) {
    let Ok(reader) = OsuReader::attach_pid(pid) else {
        return;
    };
    let mut current = None;
    loop {
        let reading = (|| {
            let play = reader.gameplay().ok()??;
            if play.mode != Some(Ruleset::Osu) {
                return None;
            }
            let selected = reader.beatmap().ok()??;
            let mods = play.mods.bits();
            if current.as_ref().is_none_or(|(hash, name, _, _, _, _, _)| {
                *hash != selected.checksum || *name != play.player_name
            }) {
                let (map, preview, digest) = game_map(&reader, &selected)?;
                let best = PersonalBest::new(&crate::app_root(), &digest, Some(&play.player_name));
                let progress = LivePlay::new(&map, mods, play.retries)?;
                let sections = if sync_beat {
                    drop_sections(&map, preview)
                } else {
                    Arc::default()
                };
                let timed = sync_beat && !map.timing_points.is_empty();
                current = Some((
                    selected.checksum,
                    play.player_name,
                    Arc::new(map),
                    progress,
                    timed,
                    sections,
                    best,
                ));
            }
            let (_, _, map, progress, timed, sections, best) = current.as_mut()?;
            let h = play.hits;
            let state = score_state(
                [h.n300, h.n100, h.n50, h.n_miss],
                play.max_combo,
                play.score.try_into().ok(),
                mods,
            );
            let pp = progress
                .update(map, mods, play.retries, state.clone())
                .map(|pp| best.sample(pp, &state, play.combo, map.hit_objects.len(), play.failed));
            let clock = if *timed {
                reader.play_time().ok().map(|pos| BeatClock {
                    sections: Arc::clone(sections),
                    map: Arc::clone(map),
                    sampled: Instant::now(),
                    position_ms: pos as f64,
                    rate: playback_rate(mods),
                })
            } else {
                None
            };
            Some(Reading { pp, clock })
        })();
        let delay = if reading.is_some() { 40 } else { 250 };
        if send.send(reading.unwrap_or_default()).is_err() {
            break;
        }
        thread::sleep(Duration::from_millis(delay));
    }
}

fn score_state(
    [n300, n100, n50, misses]: [u32; 4],
    max_combo: u32,
    score: Option<u32>,
    mods: u32,
) -> OsuScoreState {
    OsuScoreState {
        max_combo,
        hitresults: rosu_pp::osu::OsuHitResults {
            n300,
            n100,
            n50,
            misses,
            ..Default::default()
        },
        legacy_total_score: score.filter(|_| mods & osu_memory_reader::Mods::SCORE_V2.bits() == 0),
    }
}

pub struct PpMeter {
    pub feed: Option<Feed>,
    pub game_pid: Option<u32>,
    pub sync_beat: bool,
    pub calculate_pp: bool,
    values: Receiver<Reading>,
    latest: Reading,
}

impl PpMeter {
    pub fn from_game(pid: u32, sync_beat: bool) -> Self {
        let (send, values) = mpsc::channel();
        thread::spawn(move || {
            if crate::platform::process_is_osu(pid) {
                read_game(pid, sync_beat, send);
            }
        });
        Self {
            feed: None,
            game_pid: Some(pid),
            sync_beat,
            calculate_pp: true,
            values,
            latest: Reading::default(),
        }
    }

    pub fn new(
        resolve: impl FnOnce() -> Option<std::path::PathBuf> + Send + 'static,
        rect: [i32; 4],
        mods: u32,
        calculate_pp: bool,
        sync_beat: bool,
    ) -> Self {
        let (sender, taps) = mpsc::sync_channel::<Tap>(256);
        let (send, values) = mpsc::channel();
        let feed = Feed {
            start: Instant::now(),
            rect,
            sender,
        };
        let start = feed.start;
        thread::spawn(move || {
            let Some((map, preview, digest)) = resolve().and_then(|path| load(&path)) else {
                return;
            };
            let mut best =
                calculate_pp.then(|| PersonalBest::new(&crate::app_root(), &digest, None));
            let map = Arc::new(map);
            let sections = if sync_beat {
                drop_sections(&map, preview)
            } else {
                Arc::default()
            };
            let timed = sync_beat && !map.timing_points.is_empty();
            if !timed && !calculate_pp {
                return;
            }
            let reading = |pp, shift: f64, rate: f64| Reading {
                pp,
                clock: timed.then(|| BeatClock {
                    sections: Arc::clone(&sections),
                    map: Arc::clone(&map),
                    sampled: start,
                    position_ms: -shift * rate * 1000.,
                    rate,
                }),
            };
            // Start with the map launch clock until we can align the first taps.
            if timed && send.send(reading(None, 0., 1.)).is_err() {
                return;
            }
            let mut snapshot = |play: &Play<'_>| {
                let sample = best.as_mut().map(|b| {
                    b.sample(
                        play.pp,
                        &play.state,
                        play.combo,
                        map.hit_objects.len(),
                        false,
                    )
                });
                reading(sample, play.shift, play.rate)
            };
            let mut pending = Vec::new();
            let mut play = None;
            for tap in taps {
                if let Some(play) = &mut play {
                    if Play::tap(play, tap).is_none() {
                        return;
                    };
                    if send.send(snapshot(play)).is_err() {
                        return;
                    }
                    continue;
                }
                pending.push(tap);
                if pending.len() < 6 {
                    continue;
                }
                let Some((shift, mods)) = align(&map, &pending, mods) else {
                    if pending.len() >= 16 {
                        pending.drain(..4);
                    }
                    continue;
                };
                if !calculate_pp {
                    let _ = send.send(reading(None, shift, playback_rate(mods)));
                    return;
                }
                let Some(mut found) = Play::new(&map, shift, mods) else {
                    return;
                };
                for tap in pending.drain(..) {
                    if found.tap(tap).is_none() {
                        return;
                    }
                }
                if send.send(snapshot(&found)).is_err() {
                    return;
                }
                play = Some(found);
            }
        });
        Self {
            feed: Some(feed),
            game_pid: None,
            sync_beat,
            calculate_pp,
            values,
            latest: Reading::default(),
        }
    }

    pub fn value(&mut self, now: Instant) -> (Option<PpSample>, Option<VisualBeat>) {
        loop {
            match self.values.try_recv() {
                // Keep the final judgement if stable already left the gameplay screen.
                Ok(update) if update.pp.is_none() && self.latest.pp.is_some_and(|s| s.complete) => {
                    self.latest.clock = None
                }
                Ok(update) => self.latest = update,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // A visualizer-only worker exits after alignment. Stop polling the keys.
                    self.feed = None;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        (
            self.latest.pp,
            self.latest.clock.as_ref().map(|c| c.beat(now)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fmt::Write, time::Duration};

    fn fixture() -> String {
        let mut text=String::from("osu file format v14\n[General]\nMode:0\n[Metadata]\nArtist:Practice\nTitle:Sample\nVersion:Test\n[Difficulty]\nCircleSize:4\nOverallDifficulty:7\nApproachRate:9\nSliderMultiplier:1.4\nSliderTickRate:1\n[TimingPoints]\n0,500,4,2,1,100,1,0\n[HitObjects]\n");
        for i in 0..48 {
            writeln!(
                text,
                "{},{},{},1,0,0:0:0:0:",
                64 + (i * 189) % 388,
                70 + (i * 127) % 251,
                1000 + i * 185
            )
            .unwrap();
        }
        text
    }
    fn taps(map: &Beatmap, rate: f64, mods: u32) -> Vec<Tap> {
        map.hit_objects
            .iter()
            .filter(|o| !o.is_spinner())
            .map(|o| Tap {
                time: 0.35 + o.start_time / 1000. / rate,
                pos: position(o, mods),
            })
            .collect()
    }
    #[test]
    fn difficulty_peaks_trigger_two_waves_and_keep_regular_beats_between_them() {
        let mut data = fixture().split("[HitObjects]").next().unwrap().to_string();
        data.push_str("[HitObjects]\n");
        let mut ms = 1000;
        let mut i = 0;
        while ms < 61000 {
            let hard = (11000..19000).contains(&ms) || (36000..44000).contains(&ms);
            let x = if hard {
                70 + (i * 157) % 370
            } else {
                200 + (i % 2) * 30
            };
            let y = if hard { 60 + (i * 109) % 260 } else { 190 };
            writeln!(data, "{x},{y},{ms},1,0,0:0:0:0:").unwrap();
            ms += if hard { 125 } else { 500 };
            i += 1;
        }
        let map = Beatmap::from_bytes(data.as_bytes()).unwrap();
        let profile = difficulty_profile(&map, Some([11000., 17000.]));
        assert_eq!(profile.start_ms, 1200.);
        assert_eq!(profile.levels.iter().max(), Some(&100));
        assert_eq!(profile.peaks.len(), 2, "{:?}", profile.peaks);
        let sampled = Instant::now();
        let clock = BeatClock {
            sections: drop_sections(&map, Some([11000., 17000.])),
            map: Arc::new(map),
            sampled,
            position_ms: 0.,
            rate: 1.,
        };
        for ms in [5000, 13500, 26000, 39000, 52000] {
            let beat = clock.beat(sampled + Duration::from_millis(ms));
            assert_eq!(beat.pulse, 1.);
            assert_eq!(beat.wave.is_some(), ms == 13500 || ms == 39000);
        }
        let start = clock.sections.iter().find(|s| s.peak == 100).unwrap().range[0];
        let at = |ms| clock.beat(sampled + Duration::from_secs_f64((start + ms) / 1000.));
        assert!(at(300.).shock.is_some() && at(300.).split > 0.95);
        assert!(at(2100.).shock.is_none() && at(2100.).split > 0.);
        assert_eq!(at(-400.).split, 0.);
        assert!(peak_ranges(&[100; 100], 0.).is_empty());
        let mut spike = [20; 50];
        spike[21] = 100;
        assert!(peak_ranges(&spike, 0.).is_empty());
    }
    #[test]
    fn preview_takes_priority_over_kiai_and_starts_even_off_grid() {
        let data = fixture()
            .replace("Mode:0", "Mode:0\nPreviewTime: 2250")
            .replace(
                "0,500,4,2,1,100,1,0",
                "0,500,4,2,1,100,1,1\n4000,-100,4,2,1,100,0,0\n5000,-100,4,2,1,100,0,1",
            );
        let map = Beatmap::from_bytes(data.as_bytes()).unwrap();
        let preview = preview_section(data.as_bytes(), &map);
        assert_eq!(preview, Some([2250., 4000.]));
        let sampled = Instant::now();
        let mut clock = BeatClock {
            sections: Arc::from([DropSection {
                range: preview.unwrap(),
                peak: 0,
            }]),
            map: Arc::new(map),
            sampled,
            position_ms: 0.,
            rate: 1.,
        };
        let at = |ms| sampled + Duration::from_millis(ms);
        for ms in [1000, 2249, 4000, 5000] {
            assert!(clock.beat(at(ms)).wave.is_none());
        }
        assert_eq!(clock.beat(at(2250)).wave, Some(0.));
        assert_eq!(clock.beat(at(3000)).pulse, 1.);
        clock.rate = playback_rate(DT);
        assert_eq!(clock.beat(at(1500)).wave, Some(0.));
        clock.rate = playback_rate(HT);
        assert_eq!(clock.beat(at(3000)).wave, Some(0.));
    }

    #[test]
    fn preview_without_kiai_counts_beats_through_bpm_changes() {
        let data = fixture()
            .replace("Mode:0", "Mode:0\nPreviewTime: 1000")
            .replace(
                "0,500,4,2,1,100,1,0",
                "0,500,4,2,1,100,1,0\n3000,400,4,2,1,100,1,0",
            );
        let map = Beatmap::from_bytes(data.as_bytes()).unwrap();
        assert_eq!(
            preview_section(data.as_bytes(), &map),
            Some([1000., 14200.])
        );
        for invalid in ["-1", "bad", "999999"] {
            let bytes = data.replace("PreviewTime: 1000", &format!("PreviewTime: {invalid}"));
            assert_eq!(preview_section(bytes.as_bytes(), &map), None);
        }
        assert_eq!(preview_section(fixture().as_bytes(), &map), None);
    }

    #[test]
    fn kiai_pulses_follow_tempo_changes_speed_mods_and_section_edges() {
        let data=fixture().replace("0,500,4,2,1,100,1,0","0,500,4,2,1,100,1,0\n1000,-100,4,2,1,100,0,1\n2000,400,4,2,1,100,1,1\n3200,-100,4,2,1,100,0,0");
        let start = Instant::now();
        let mut clock = BeatClock {
            sections: Arc::default(),
            map: Arc::new(Beatmap::from_bytes(data.as_bytes()).unwrap()),
            sampled: start,
            position_ms: 0.,
            rate: 1.,
        };
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(clock.beat(at(500)).pulse, 1.);
        assert!(clock.beat(at(500)).wave.is_none());
        assert_eq!(clock.beat(at(1000)).wave, Some(0.));
        assert_eq!(clock.beat(at(1000)).pulse, 1.);
        assert!((clock.beat(at(1120)).pulse - 0.25).abs() < 0.001);
        assert_eq!(clock.beat(at(1250)).pulse, 0.);
        assert_eq!(clock.beat(at(1500)).pulse, 1.);
        assert_eq!(clock.beat(at(2400)).pulse, 1.);
        assert_eq!(clock.beat(at(3200)).pulse, 1.);
        assert!(clock.beat(at(3200)).wave.is_none());
        clock.position_ms = 1000.;
        clock.rate = playback_rate(DT);
        assert_eq!(clock.beat(at(334)).pulse, 0.);
        assert!(clock.beat(at(667)).pulse > 0.99);
        clock.rate = playback_rate(HT);
        assert!(clock.beat(at(667)).pulse > 0.99);
    }

    #[test]
    fn perfect_play_matches_direct_stable_calculation() {
        let map = Beatmap::from_bytes(fixture().as_bytes()).unwrap();
        for (rate, mods) in [(1., 0), (1.5, 8 | HR | DT), (0.75, 2 | HT)] {
            let taps = taps(&map, rate, mods);
            let (shift, found) = align(&map, &taps[..6], mods & !(DT | HT)).unwrap();
            assert!((shift - 0.35).abs() < 0.001 && found == mods);
            let mut play = Play::new(&map, shift, mods).unwrap();
            for tap in taps {
                play.tap(tap).unwrap();
            }
            let expected = OsuPerformance::new(&map)
                .lazer(false)
                .mods(mods)
                .calculate()
                .unwrap()
                .pp;
            assert_eq!(play.state.hitresults.n300, 48);
            assert!(
                expected > 0. && (play.pp as f64 - expected).abs() < 0.01,
                "{} vs {expected}",
                play.pp
            );
        }
    }
    #[test]
    fn misses_and_late_taps_lower_pp_and_break_combo() {
        let map = Beatmap::from_bytes(fixture().as_bytes()).unwrap();
        let mut play = Play::new(&map, 0.35, 0).unwrap();
        let mut taps = taps(&map, 1., 0);
        taps[12].pos = [0., 0.];
        taps[20].time += 0.060;
        taps[21].time += 0.115;
        for tap in taps {
            play.tap(tap).unwrap();
        }
        let hits = &play.state.hitresults;
        assert_eq!(
            (hits.misses, hits.n100, hits.n50, play.state.max_combo),
            (1, 1, 1, 35)
        );
        let perfect = OsuPerformance::new(&map)
            .lazer(false)
            .calculate()
            .unwrap()
            .pp;
        assert!((play.pp as f64) < perfect);
    }
    #[test]
    fn local_counter_uses_correct_map_and_monitor_without_http() {
        let root = std::env::temp_dir().join(format!(
            "osuglass-pp-{}-{}",
            std::process::id(),
            crate::model::now()
        ));
        let folder = root.join("Songs/12 Practice - Sample");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Practice - Sample (Example) [Test].osu");
        std::fs::write(&path, fixture()).unwrap();
        let checksum = format!("{:x}", md5::compute(fixture().as_bytes()));
        assert!(load_checked(&path, Some("00000000000000000000000000000000")).is_none());
        let (map, _, _) = load_checked(&path, Some(&checksum)).unwrap();
        let meter = PpMeter::new(
            {
                let root = root.clone();
                move || analysis::live_map_path(&root, "osu! - Practice - Sample [Test]")
            },
            [-1920, 20, 0, 1100],
            0,
            true,
            false,
        );
        let feed = meter.feed.as_ref().unwrap();
        for t in taps(&map, 1., 0) {
            let x = (t.pos[0] - 256.) * 2.25 - 960.;
            let y = (t.pos[1] - 184.) * 2.25 + 560.;
            feed.press(
                feed.start + Duration::from_secs_f64(t.time),
                [x as f32, y as f32],
            );
        }
        let mut last = 0.;
        for _ in 6..=48 {
            last = meter
                .values
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .pp
                .unwrap()
                .pp;
        }
        let r = ReplayInfo {
            hit_counts: Some([48, 0, 0]),
            combo: 48,
            ..Default::default()
        };
        let expected = map_summary(&path, Some(&r)).0.unwrap();
        assert!(last > 0. && (last as f64 - expected).abs() < 0.01);
        assert!(replay_pp(&map, &ReplayInfo::default()).is_none());

        let kiai = fixture().replace("0,500,4,2,1,100,1,0", "0,500,4,2,1,100,1,1");
        std::fs::write(&path, kiai).unwrap();
        let mut visual = PpMeter::new(
            {
                let root = root.clone();
                move || analysis::live_map_path(&root, "osu! - Practice - Sample [Test]")
            },
            [-1920, 20, 0, 1100],
            0,
            false,
            true,
        );
        let start = visual.feed.as_ref().unwrap().start;
        for t in taps(&map, 1., 0).into_iter().take(6) {
            visual.feed.as_ref().unwrap().press(
                start + Duration::from_secs_f64(t.time),
                [
                    ((t.pos[0] - 256.) * 2.25 - 960.) as f32,
                    ((t.pos[1] - 184.) * 2.25 + 560.) as f32,
                ],
            );
        }
        for _ in 0..2 {
            visual.latest = visual.values.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        let (pp, beat) = visual.value(start + Duration::from_millis(3351));
        assert!(pp.is_none() && beat.unwrap().pulse > 0.98);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        std::fs::remove_dir(root.join("Songs")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn warmup_cannot_anchor_the_play_late_in_the_map() {
        let map = Beatmap::from_bytes(fixture().as_bytes()).unwrap();
        let correct = taps(&map, 1., 0);
        let mut warm = correct[25..31].to_vec();
        for (i, t) in warm.iter_mut().enumerate() {
            t.time = i as f64 * 0.185;
        }
        assert!(align(&map, &warm, 0).is_none());
        warm.extend_from_slice(&correct[..8]);
        let (shift, mods) = align(&map, &warm, 0).unwrap();
        assert_eq!(mods, 0);
        assert!((shift - 0.35).abs() < 0.001);
    }
    #[test]
    fn overlapping_windows_use_the_first_hittable_circle() {
        let mut map = Beatmap::from_bytes(fixture().as_bytes()).unwrap();
        map.hit_objects[1].pos = map.hit_objects[0].pos;
        let mut play = Play::new(&map, 0.35, 0).unwrap();
        let mut hits = taps(&map, 1., 0);
        hits[0].time += 0.1;
        play.tap(hits[0]).unwrap();
        play.tap(hits[1]).unwrap();
        assert_eq!(
            (play.index, play.combo, play.state.hitresults.misses),
            (2, 2, 0)
        );
    }
    #[test]
    fn slider_head_and_spinner_contribute_to_combo() {
        let text=fixture()+"128,160,10300,2,0,L|268:160,1,140\n256,192,11000,8,0,12000\n64,80,12400,1,0,0:0:0:0:\n";
        let map = Beatmap::from_bytes(text.as_bytes()).unwrap();
        let mut play = Play::new(&map, 0.35, 0).unwrap();
        for t in taps(&map, 1., 0) {
            play.tap(t).unwrap();
        }
        assert_eq!(
            (play.index, play.combo, play.state.hitresults.n300),
            (51, 52, 51)
        );
        let mut play = Play::new(&map, 0.35, 0).unwrap();
        let mut hits = taps(&map, 1., 0);
        hits[48].pos[0] += 45.;
        for t in hits {
            play.tap(t).unwrap();
        }
        assert_eq!((play.state.max_combo, play.state.hitresults.n100), (48, 1));
    }
    #[test]
    fn local_record_requires_a_previous_finish_and_tracks_accuracy_and_retries() {
        let root = std::env::temp_dir().join(format!(
            "osuglass-best-{}-{}",
            std::process::id(),
            crate::model::now()
        ));
        let mut best = PersonalBest::new(&root, "map", Some("player"));
        let partial = score_state([1, 1, 0, 0], 2, None, 0);
        let full = score_state([3, 1, 0, 0], 4, None, 0);
        let first = best.sample(100., &partial, 2, 4, false);
        assert_eq!(first.progress, 0.5);
        assert_eq!(
            (first.combo, first.max_combo, first.complete),
            (2, 2, false)
        );
        assert!(!best.sample(120., &full, 0, 4, true).complete);
        assert!((first.accuracy - 2. / 3.).abs() < 0.0001);
        assert!(!first.record && !best.path.exists());
        assert!(!best.sample(120., &full, 4, 4, true).record && !best.path.exists());
        assert!(!best.sample(110., &full, 4, 4, false).record);
        assert!(!best.sample(110., &full, 4, 4, false).record);
        assert!(best.sample(112., &partial, 2, 4, false).record);
        assert!(!best.sample(109., &full, 4, 4, false).record);
        let mut saved = PersonalBest::new(&root, "map", Some("player"));
        assert_eq!(saved.previous, 110.);
        assert_eq!(PersonalBest::new(&root, "map", None).previous, 0.);
        assert_eq!(PersonalBest::new(&root, "map", Some("other")).previous, 0.);
        assert_eq!(
            PersonalBest::new(&root, "other", Some("player")).previous,
            0.
        );
        let end = saved.sample(115., &full, 1, 4, false);
        assert!(end.record && end.complete && end.combo == 1 && end.max_combo == 4);
        assert_eq!(
            PersonalBest::new(&root, "map", Some("player")).previous,
            115.
        );
        std::fs::remove_file(saved.path).unwrap();
        std::fs::remove_dir(root.join("sessions/pp-best")).unwrap();
        std::fs::remove_dir(root.join("sessions")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn score_snapshots_match_stable_for_partial_plays_retries_and_mod_changes() {
        let map = Beatmap::from_bytes(fixture().as_bytes()).unwrap();
        let mut play = LivePlay::new(&map, 0, 0).unwrap();
        for (mods, retry, counts, combo, score) in [
            (0, 0, [1, 0, 0, 0], 1, 300),
            (0, 0, [9, 1, 1, 1], 6, 4100),
            (0, 0, [9, 1, 1, 1], 6, 4100),
            (0, 0, [10, 1, 0, 1], 7, 4400),
            (0, 0, [42, 4, 1, 1], 29, 28000),
            (0, 1, [2, 0, 0, 0], 2, 660),
            (8 | HR | DT, 1, [2, 0, 0, 0], 2, 720),
            (8 | HR | DT, 1, [36, 5, 3, 4], 15, 22000),
            (8 | HR | DT, 1, [3, 0, 0, 0], 3, 1300),
            (HT | 2, 2, [44, 1, 2, 1], 36, 12000),
        ] {
            let state = score_state(counts, combo, Some(score), mods);
            let pp = play.update(&map, mods, retry, state).unwrap();
            let [great, ok, meh, miss] = counts;
            let direct = OsuPerformance::new(&map)
                .lazer(false)
                .mods(mods)
                .n300(great)
                .n100(ok)
                .n50(meh)
                .misses(miss)
                .passed_objects(counts.iter().sum())
                .combo(combo)
                .legacy_total_score(score)
                .calculate()
                .unwrap();
            assert!(
                (pp as f64 - direct.pp).abs() < 0.01,
                "{pp} vs {}",
                direct.pp
            );
        }
        assert_eq!(play.update(&map, 0, 3, OsuScoreState::new()), Some(0.));
        assert!(play
            .update(&map, 0, 3, score_state([49, 0, 0, 0], 49, None, 0))
            .is_none());
        assert_eq!(
            score_state([2, 0, 0, 0], 2, Some(30000), 1 << 29).legacy_total_score,
            None
        );
    }
}
