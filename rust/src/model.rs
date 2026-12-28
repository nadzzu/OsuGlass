use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub type Point = [f64; 4];
pub type Press = [f64; 3];
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayInfo {
    pub player: String,
    pub beatmap_hash: String,
    pub mods: i32,
    pub accuracy: f64,
    pub misses: u16,
    pub combo: u16,
    pub replay_hash: String,
    pub timestamp: f64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub duration: f64,
    pub points: Vec<Point>,
    pub presses: Vec<Press>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Object {
    pub time: f64,
    pub end: f64,
    pub x: f64,
    pub y: f64,
    pub kind: String,
    pub number: u32,
    pub color: usize,
    pub head_index: Option<usize>,
    pub path: Vec<[f64; 2]>,
    pub span: f64,
    pub slides: u32,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hit {
    pub time: f64,
    pub error: f64,
    pub aim: Option<[f64; 2]>,
    pub distance: f64,
    pub bpm: f64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub time: f64,
    pub kind: String,
    pub target: Option<[f64; 2]>,
    pub cursor: Option<[f64; 2]>,
    pub text: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Judgement {
    pub time: f64,
    pub miss: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Analysis {
    pub title: String,
    pub ar: f64,
    pub od: f64,
    pub cs: f64,
    pub radius: f64,
    pub relative: bool,
    pub hits: Vec<Hit>,
    pub misses: usize,
    pub circles: usize,
    pub offset: f64,
    pub clock_rate: f64,
    pub objects: Vec<(f64, f64, f64, bool)>,
    pub play_objects: Vec<Object>,
    pub judgements: HashMap<String, Judgement>,
    pub errors: Vec<Mark>,
}
impl Analysis {
    pub fn rate(&self) -> f64 {
        if self.clock_rate.is_finite() && self.clock_rate > 0.0 {
            self.clock_rate
        } else {
            1.0
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub version: u32,
    pub duration: f64,
    pub points: Vec<Point>,
    pub presses: Vec<Press>,
    pub key_names: Vec<String>,
    pub window_titles: Vec<String>,
    pub map_analysis: Option<Analysis>,
    pub replay: Option<ReplayInfo>,
    pub auto_replay: Option<ReplayInfo>,
    pub auto_source: Option<String>,
    pub review: Option<Review>,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub screen_aspect: Option<f64>,
}
impl Session {
    pub fn source_parts(&self) -> (&[Point], &[Press], f64) {
        if let Some(review) = &self.review {
            (&review.points, &review.presses, review.duration)
        } else {
            (&self.points, &self.presses, self.duration)
        }
    }
    pub fn source(&self) -> Review {
        self.review.clone().unwrap_or_else(|| Review {
            duration: self.duration,
            points: self.points.clone(),
            presses: self.presses.clone(),
        })
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: crate::i18n::Language,
    pub opacity: [f32; 2],
    pub vertical: [f32; 2],
    pub horizontal: [f32; 2],
    pub badge_horizontal: [bool; 2],
    pub keys: [u32; 2],
    pub automatic: bool,
    pub analytics_enabled: bool,
    pub installation: Option<PathBuf>,
    pub downloads_directory: Option<PathBuf>,
    pub catalog_stars: Option<[f32; 2]>,
    pub catalog_genre: Option<u8>,
    /// Preview playback volume in percent (0..=100).
    pub preview_volume: f32,
    pub gameplay: crate::gameplay::GameplaySettings,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            language: crate::i18n::Language::default(),
            opacity: [100.; 2],
            vertical: [50.; 2],
            horizontal: [0., 100.],
            badge_horizontal: [false; 2],
            keys: [90, 88],
            automatic: true,
            analytics_enabled: true,
            installation: None,
            downloads_directory: None,
            catalog_stars: None,
            catalog_genre: None,
            preview_volume: 100.,
            gameplay: crate::gameplay::GameplaySettings::default(),
        }
    }
}
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
pub fn load_session(root: &Path) -> Option<Session> {
    serde_json::from_slice(&fs::read(root.join("sessions/latest.json")).ok()?).ok()
}
fn save_named(root: &Path, name: &str, session: &Session) -> Result<(), String> {
    let dir = root.join("sessions");
    fs::create_dir_all(&dir).map_err(err)?;
    let path = dir.join(name);
    let tmp = path.with_extension("rust.tmp");
    fs::write(&tmp, serde_json::to_vec(session).map_err(err)?).map_err(err)?;
    fs::rename(tmp, path).map_err(err)
}
pub fn save_session(root: &Path, session: &Session) -> Result<(), String> {
    if session
        .map_analysis
        .as_ref()
        .is_some_and(|a| !a.play_objects.is_empty())
    {
        save_named(root, "last-good.json", session)?;
    }
    save_named(root, "latest.json", session)
}
pub fn load_pending(root: &Path) -> Option<Session> {
    serde_json::from_slice(&fs::read(root.join("sessions/pending.json")).ok()?).ok()
}
pub fn save_pending(root: &Path, session: &Session) -> Result<(), String> {
    save_named(root, "pending.json", session)
}
pub fn load_good(root: &Path) -> Option<Session> {
    serde_json::from_slice(&fs::read(root.join("sessions/last-good.json")).ok()?).ok()
}

pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
/// Converts the old `inset` values (0..100, moving inward from the screen
/// edges) into the new horizontal position percentages (0 = left, 100 = right).
fn legacy_horizontal(left_inset: f32, right_inset: f32) -> [f32; 2] {
    [
        (left_inset.clamp(0., 100.) * 0.35).clamp(0., 100.),
        (100. - right_inset.clamp(0., 100.) * 0.35).clamp(0., 100.),
    ]
}

/// Old settings files only stored the horizontal `inset` of the side buttons.
/// Derive the new `horizontal` positions from it once so existing layouts keep
/// their approximate placement.
fn migrate_legacy_layout(value: &mut serde_json::Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    if object.contains_key("horizontal") {
        return;
    }
    let inset = object
        .get("inset")
        .and_then(|value| value.as_array())
        .and_then(|values| match values.as_slice() {
            [left, right] => Some([left.as_f64()? as f32, right.as_f64()? as f32]),
            _ => None,
        })
        .unwrap_or([0., 0.]);
    let horizontal = legacy_horizontal(inset[0], inset[1]);
    if let Ok(serialized) = serde_json::to_value(horizontal) {
        object.insert("horizontal".into(), serialized);
    }
}

impl Settings {
    pub fn load(root: &Path) -> Self {
        if let Ok(data) = fs::read(root.join("settings-rust.json")) {
            if let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&data) {
                migrate_legacy_layout(&mut value);
                if let Ok(value) = serde_json::from_value(value) {
                    return value;
                }
            }
        }
        let mut result = Self::default();
        let mut section = String::new();
        if let Ok(ini) = fs::read_to_string(root.join("settings.ini")) {
            for line in ini.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    section = line.trim_matches(&['[', ']'][..]).to_string();
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let panel = if section.contains("%U0410") || section == "Аналитика" {
                    Some(0)
                } else if section.contains("%U0411") || section == "Библиотека" {
                    Some(1)
                } else {
                    None
                };
                if let Some(i) = panel {
                    if let Ok(v) = value.parse::<f32>() {
                        match key {
                            "opacity" => result.opacity[i] = v.clamp(25., 100.),
                            "vertical" => result.vertical[i] = v.clamp(0., 100.),
                            "inset" => {
                                result.horizontal[i] = legacy_horizontal(
                                    if i == 0 { v } else { 0. },
                                    if i == 1 { v } else { 0. },
                                )[i]
                            }
                            _ => {}
                        }
                    }
                } else if section == "tapping" {
                    if let Ok(v) = value.parse() {
                        if key == "left" {
                            result.keys[0] = v
                        }
                        if key == "right" {
                            result.keys[1] = v
                        }
                    }
                } else if section == "recording" {
                    if key == "automatic" {
                        result.automatic = value != "false"
                    }
                    if key == "installation" {
                        result.installation = Some(PathBuf::from(value))
                    }
                }
            }
        }
        result
    }
    pub fn save(&self, root: &Path) {
        if let Ok(data) = serde_json::to_vec_pretty(self) {
            let _ = fs::write(root.join("settings-rust.json"), data);
        }
    }
}

pub fn metrics(session: &Session, tab: usize) -> (String, String, String, String, String) {
    let (points, presses, duration) = session.source_parts();
    let result = |a: &str, b: String, c: &str, d: String, n: String| (a.into(), b, c.into(), d, n);
    if let Some(a) = &session.map_analysis {
        if !a.hits.is_empty() {
            let n = a.hits.len() as f64;
            let mean = a.hits.iter().map(|h| h.error).sum::<f64>() / n;
            let ur =
                (a.hits.iter().map(|h| (h.error - mean).powi(2)).sum::<f64>() / n).sqrt() * 10.;
            let early = a.hits.iter().filter(|h| h.error < -10.).count();
            let late = a.hits.iter().filter(|h| h.error > 10.).count();
            let aim: Vec<_> = a
                .hits
                .iter()
                .filter_map(|h| h.aim.map(|p| p[0].hypot(p[1])))
                .collect();
            let qualifier = if a.relative {
                tr(" Синхронизация оценочная.")
            } else {
                tr(" Оценка по кадрам повтора.")
            };
            match tab {
                0 | 2 if !aim.is_empty() => {
                    let average = aim.iter().sum::<f64>() / aim.len() as f64;
                    let inside = aim.iter().filter(|v| **v <= a.radius).count();
                    let jumps: Vec<_> = a
                        .hits
                        .iter()
                        .filter(|h| h.distance >= 120.)
                        .filter_map(|h| h.aim.map(|p| p[0].hypot(p[1])))
                        .collect();
                    let advice = if tab == 0 {
                        tr("Сравните рассеяние при разных областях планшета. Для рекомендации в мм нужны размеры драйвера.").into()
                    } else if jumps.is_empty() {
                        tr("Для оценки джампов нужно больше длинных перемещений.").into()
                    } else {
                        crate::loc_format!(
                            "Джампы ≥120 px: {}. Средняя ошибка: {:.1} px.", "Jumps ≥120 px: {}. Average error: {:.1} px.", "Jumps ≥120 px: {}. Durchschnittlicher Fehler: {:.1} px.",
                            jumps.len(),
                            jumps.iter().sum::<f64>() / jumps.len() as f64
                        )
                    };
                    return result(
                        tr("Средняя ошибка"),
                        format!("{average:.1} px"),
                        tr("В радиусе"),
                        format!("{:.0}%", 100. * inside as f64 / aim.len() as f64),
                        advice + qualifier,
                    );
                }
                1 => {
                    return result(
                        tr("UR (оценка)"),
                        format!("{ur:.1}"),
                        tr("Центральные"),
                        (a.hits.len() - early - late).to_string(),
                        crate::loc_format!(
                            "Ранние: {early}, поздние: {late}. Смещение {mean:+.1} мс.{qualifier}", "Early: {early}, late: {late}. Offset {mean:+.1} ms.{qualifier}", "Früh: {early}, spät: {late}. Abweichung {mean:+.1} ms.{qualifier}"
                        ),
                    )
                }
                3 => {
                    return result(
                        tr("AR карты"),
                        format!("{:.1}", a.ar),
                        tr("Без нажатия"),
                        format!("{}/{}", a.misses, a.circles),
                        crate::loc_format!("Сравните несколько карт разного AR и плотности.{qualifier}", "Compare beatmaps with different AR and density.{qualifier}", "Vergleiche Beatmaps mit unterschiedlichem AR und unterschiedlicher Dichte.{qualifier}"),
                    )
                }
                4 | 5 => {
                    let rapid: Vec<_> = a.hits.iter().filter(|h| h.bpm > 0.).collect();
                    if tab == 4 && rapid.len() >= 2 {
                        let mid = rapid.len() / 2;
                        let avg = |v: &[&Hit]| {
                            v.iter().map(|h| h.error.abs()).sum::<f64>() / v.len() as f64
                        };
                        return result(
                            tr("Начало серии"),
                            crate::loc_format!("{:.1} мс", "{:.1} ms", "{:.1} ms", avg(&rapid[..mid])),
                            tr("Конец серии"),
                            crate::loc_format!("{:.1} мс", "{:.1} ms", "{:.1} ms", avg(&rapid[mid..])),
                            crate::loc_format!(
                                "Сравнение быстрых объектов в первой и второй половине.{qualifier}", "Comparison of fast objects in the first and second halves.{qualifier}", "Vergleich schneller Objekte in der ersten und zweiten Hälfte.{qualifier}"
                            ),
                        );
                    }
                    if tab == 5 && !rapid.is_empty() {
                        let peak = rapid.iter().map(|h| h.bpm).fold(0., f64::max);
                        let accurate = rapid
                            .iter()
                            .filter(|h| h.error.abs() <= 30.)
                            .map(|h| h.bpm)
                            .fold(0., f64::max);
                        return result(
                            tr("Темп карты (пик)"),
                            format!("{peak:.0} BPM"),
                            tr("Точный темп (пик)"),
                            if accurate > 0. {
                                format!("{accurate:.0} BPM")
                            } else {
                                "—".into()
                            },
                            crate::loc_format!(
                                "Темп рассчитан для 1/4. Тренируйте устойчивый тайминг.{qualifier}", "BPM uses 1/4 timing. Practice consistent timing.{qualifier}", "BPM basiert auf 1/4-Timing. Übe gleichmäßiges Timing.{qualifier}"
                            ),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    match tab {
        0 => {
            let span = if points.is_empty() {
                0.
            } else {
                points
                    .iter()
                    .map(|p| p[1])
                    .fold(f64::NEG_INFINITY, f64::max)
                    - points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min)
            };
            result(
                tr("Размах X"),
                format!("{:.1}%", span * 100.),
                tr("Позиции"),
                points.len().to_string(),
                tr("Для рекомендации площади нужны размеры области и попадания по целям.").into(),
            )
        }
        1 => {
            let left = presses.iter().filter(|p| p[1] == 0.).count();
            let names: Vec<String> = if session.replay.is_some() || session.auto_replay.is_some() {
                vec![tr("Канал 1").into(), tr("Канал 2").into()]
            } else {
                (0..2)
                    .map(|i| {
                        crate::loc_format!(
                            "Клавиша {}",
                            "Key {}",
                            "Taste {}",
                            session
                                .key_names
                                .get(i)
                                .map(String::as_str)
                                .unwrap_or(if i == 0 { "Z" } else { "X" })
                        )
                    })
                    .collect()
            };
            result(
                &names[0],
                left.to_string(),
                &names[1],
                (presses.len() - left).to_string(),
                tr("Для оценки тайминга нужен битмап.").into(),
            )
        }
        2 => {
            let path = points
                .windows(2)
                .filter(|p| p[0][3] == p[1][3])
                .map(|p| (p[1][1] - p[0][1]).hypot(p[1][2] - p[0][2]))
                .sum::<f64>();
            result(
                tr("Путь курсора"),
                format!("{path:.2}"),
                tr("Позиции"),
                points.len().to_string(),
                tr("Путь измерен в нормированных координатах экрана.").into(),
            )
        }
        3 => result(
            tr("Время в игре"),
            crate::loc_format!("{duration:.1} с", "{duration:.1} s", "{duration:.1} s"),
            tr("Нажатия"),
            presses.len().to_string(),
            tr("Для оценки чтения нужны несколько карт разного AR.").into(),
        ),
        4 => {
            let half = (duration / 2.).max(0.01);
            let first = presses.iter().filter(|p| p[0] < duration / 2.).count();
            result(
                tr("Первая половина"),
                format!("{:.1} KPS", first as f64 / half),
                tr("Вторая половина"),
                format!("{:.1} KPS", (presses.len() - first) as f64 / half),
                tr("Сравнение половин показывает изменение темпа.").into(),
            )
        }
        _ => {
            let mut bins = HashMap::new();
            for p in presses {
                *bins.entry(p[0] as i64).or_insert(0usize) += 1;
            }
            let peak = bins.values().copied().max().unwrap_or(0);
            let mut intervals: Vec<_> = presses
                .windows(2)
                .filter_map(|p| {
                    let d = p[1][0] - p[0][0];
                    (p[0][2] == p[1][2] && d > 0. && d <= 0.5).then_some(d * 1000.)
                })
                .collect();
            intervals.sort_by(f64::total_cmp);
            let median = if intervals.is_empty() {
                "—".into()
            } else {
                let m = intervals.len() / 2;
                crate::loc_format!(
                    "{:.1} мс",
                    "{:.1} ms",
                    "{:.1} ms",
                    if intervals.len() % 2 == 0 {
                        (intervals[m - 1] + intervals[m]) / 2.
                    } else {
                        intervals[m]
                    }
                )
            };
            result(
                tr("Пиковый темп"),
                format!("{peak} KPS"),
                tr("Интервал"),
                median,
                tr("Пиковый KPS рассчитан по секундным интервалам.").into(),
            )
        }
    }
}

#[cfg(test)]
mod metric_tests {
    use super::*;
    #[test]
    fn parity_with_python_raw_metrics() {
        let s = Session {
            duration: 2.,
            points: vec![[0., 0., 0., 0.], [1., 0.5, 0.5, 0.]],
            presses: vec![[0.1, 0., 0.], [0.2, 1., 0.], [0.3, 0., 0.], [1.1, 1., 0.]],
            key_names: vec!["C".into(), "V".into()],
            ..Default::default()
        };
        assert_eq!(metrics(&s, 0).1, "50.0%");
        assert_eq!(metrics(&s, 1).0, "Клавиша C");
        assert_eq!(metrics(&s, 4).1, "3.0 KPS");
        assert_eq!(metrics(&s, 5).1, "3 KPS");
    }

    #[test]
    fn legacy_settings_inset_becomes_horizontal_position() {
        let mut old = serde_json::json!({
            "opacity": [80.0, 60.0],
            "vertical": [25.0, 75.0],
            "inset": [40.0, 20.0],
            "keys": [90, 88]
        });
        migrate_legacy_layout(&mut old);
        let parsed: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(parsed.vertical, [25., 75.]);
        assert!((parsed.horizontal[0] - 14.).abs() < 0.001);
        assert!((parsed.horizontal[1] - 93.).abs() < 0.001);
        // Files that already contain explicit horizontal positions keep them.
        let mut fresh = serde_json::json!({
            "horizontal": [15.0, 85.0],
            "inset": [100.0, 100.0]
        });
        migrate_legacy_layout(&mut fresh);
        let parsed: Settings = serde_json::from_value(fresh).unwrap();
        assert_eq!(parsed.horizontal, [15., 85.]);
        // Defaults keep the buttons at the screen edges.
        let parsed: Settings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(parsed.horizontal, [0., 100.]);
        assert_eq!(parsed.badge_horizontal, [false, false]);
        assert!(parsed.analytics_enabled);
        let disabled: Settings =
            serde_json::from_value(serde_json::json!({"analytics_enabled": false})).unwrap();
        assert!(!disabled.analytics_enabled);
        assert_eq!(parsed.vertical, [50., 50.]);
        assert_eq!(parsed.preview_volume, 100.);
        // Existing files without a preview volume keep the full volume.
        let parsed: Settings = serde_json::from_value(
            serde_json::json!({ "opacity": [90.0, 90.0], "reminders": true }),
        )
        .unwrap();
        assert_eq!(parsed.preview_volume, 100.);
        assert!(serde_json::to_value(&parsed)
            .unwrap()
            .get("reminders")
            .is_none());
    }
}
