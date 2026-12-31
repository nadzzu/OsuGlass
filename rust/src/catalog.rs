use crate::i18n::tr;
use serde::Deserialize;
use std::{
    collections::{hash_map::RandomState, HashSet},
    hash::BuildHasher,
    os::windows::process::CommandExt,
    process::Command,
};

#[derive(Deserialize)]
pub struct BeatmapSet {
    pub id: u64,
    pub artist: String,
    pub title: String,
    pub creator: String,
    pub status: String,
    #[serde(default)]
    pub beatmaps: Vec<Difficulty>,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub covers: Covers,
    #[serde(skip)]
    pub sampled_difficulty: bool,
}

#[derive(Deserialize, Default)]
pub struct Covers {
    #[serde(default)]
    pub list: Option<String>,
    #[serde(default, rename = "list@2x")]
    pub list_2x: Option<String>,
}

#[derive(Deserialize)]
pub struct Difficulty {
    pub difficulty_rating: f32,
    #[serde(default)]
    pub mode_int: Option<u8>,
    #[serde(default)]
    pub total_length: Option<u32>,
    #[serde(default)]
    pub hit_length: Option<u32>,
}

#[derive(Deserialize)]
struct RandomDifficulty {
    difficulty_rating: f32,
    #[serde(default)]
    total_length: Option<u32>,
    #[serde(default)]
    hit_length: Option<u32>,
    beatmapset: BeatmapSet,
}

#[derive(Deserialize)]
struct FilteredSearch {
    beatmapsets: Vec<BeatmapSet>,
    #[serde(default)]
    total_count: Option<usize>,
    #[serde(default)]
    total_pages: Option<usize>,
}

pub const GENRES: &[(Option<u8>, &str)] = &[
    (None, "Все жанры"),
    (Some(3), "Аниме"),
    (Some(10), "Электронная"),
    (Some(4), "Рок"),
    (Some(5), "Поп"),
    (Some(2), "Видеоигры"),
    (Some(11), "Метал"),
    (Some(9), "Хип-хоп"),
    (Some(12), "Классическая"),
    (Some(13), "Фолк"),
    (Some(14), "Джаз"),
    (Some(7), "Мемы и юмор"),
    (Some(6), "Другое"),
];

pub fn genre_label(genre: Option<u8>) -> &'static str {
    tr(GENRES
        .iter()
        .find(|(id, _)| *id == genre)
        .map_or("Все жанры", |(_, label)| *label))
}

pub const STATUSES: &[(Option<&str>, &str)] = &[
    (None, "Все статусы"),
    (Some("ranked"), "Ranked"),
    (Some("loved"), "Loved"),
    (Some("qualified"), "Qualified"),
    (Some("approved"), "Approved"),
    (Some("pending"), "Pending"),
    (Some("wip"), "WIP"),
    (Some("graveyard"), "Graveyard"),
];

pub fn status_label(status: Option<&str>) -> &'static str {
    tr(STATUSES
        .iter()
        .find(|(value, _)| *value == status)
        .map_or("Все статусы", |(_, label)| *label))
}

impl Difficulty {
    fn seconds(&self) -> Option<u32> {
        self.total_length
            .filter(|s| *s > 0)
            .or(self.hit_length)
            .filter(|s| *s > 0)
    }

    fn matches(&self, stars: Option<[f32; 2]>, duration: Option<[u32; 2]>) -> bool {
        self.mode_int.is_none_or(|mode| mode == 0)
            && stars.is_none_or(|[low, high]| (low..=high).contains(&self.difficulty_rating))
            && duration
                .is_none_or(|[low, high]| self.seconds().is_some_and(|s| (low..=high).contains(&s)))
    }
}

impl BeatmapSet {
    pub fn duration_label(&self) -> String {
        let duration = self.beatmaps.iter().filter_map(Difficulty::seconds);
        let Some(min) = duration.clone().min() else {
            return "—".into();
        };
        let max = duration.max().unwrap_or(min);
        let format = |seconds: u32| format!("{}:{:02}", seconds / 60, seconds % 60);
        if min == max {
            format(min)
        } else {
            format!("{}–{}", format(min), format(max))
        }
    }
}

pub fn set_id(value: &str) -> Option<u64> {
    let value = value.trim();
    let id = value
        .strip_prefix("https://osu.ppy.sh/beatmapsets/")
        .or_else(|| value.strip_prefix("https://osu.ppy.sh/s/"))
        .or_else(|| value.strip_prefix("osu://dl/"))
        .map(|rest| rest.split(['/', '#', '?']).next().unwrap_or_default())
        .unwrap_or(value);
    id.parse::<u64>().ok().filter(|id| *id > 0)
}

pub fn search(
    query: &str,
    stars: Option<[f32; 2]>,
    genre: Option<u8>,
    status: Option<&str>,
    duration: Option<[u32; 2]>,
) -> Result<Vec<BeatmapSet>, String> {
    let query = query.trim();
    if query.is_empty() && genre.is_none() {
        let status_parameter = format!("status={}", status.unwrap_or("ranked,loved"));
        let mut parameters = vec![
            "--data-urlencode",
            "amount=100",
            "--data-urlencode",
            &status_parameter,
        ];
        let (min, max);
        if let Some([low, high]) = stars {
            min = format!("min_stars={low}");
            max = format!("max_stars={high}");
            parameters.extend(["--data-urlencode", &min, "--data-urlencode", &max]);
        }
        let length;
        if let Some(range) = duration {
            length = format!("filter={}", length_clause(range));
            parameters.extend(["--data-urlencode", &length]);
        }
        let bytes = request("https://mirror.hinamizawa.ai/api/v2/recommend", &parameters)?;
        let mut results = parse_random(&bytes, stars, duration)?;
        results.retain(|set| status.is_none_or(|value| set.status == value));
        return Ok(results);
    }
    if status.is_some() || duration.is_some() {
        let status = status.or_else(|| query.is_empty().then_some("ranked"));
        let parameters = search_parameters(query, stars, genre, status, duration);
        let args: Vec<_> = parameters
            .iter()
            .flat_map(|value| ["--data-urlencode", value.as_str()])
            .collect();
        let bytes = request("https://mirror.hinamizawa.ai/api/v2/search", &args)?;
        let mut results = parse_results(&bytes)?;
        results.retain(|set| status.is_none_or(|s| set.status == s));
        filter_sets(&mut results, stars, duration);
        if query.is_empty() {
            let random = RandomState::new();
            results.sort_by_key(|set| random.hash_one(set.id));
        }
        results.truncate(50);
        return Ok(results);
    }
    if stars.is_some() || genre.is_some() {
        let first = advanced_search(query, stars, genre, 0)?;
        if !query.is_empty() {
            return Ok(first.beatmapsets);
        }
        // The discovery endpoint has no genre facet; sample a page of the genre-filtered search.
        let random = RandomState::new();
        let pages = first
            .total_count
            .map(|count| (count / 50).max(1))
            .or(first.total_pages)
            .unwrap_or(1)
            .max(1);
        let page = (random.hash_one(genre) % pages as u64) as usize;
        let mut results = first.beatmapsets;
        if page > 0 {
            if let Ok(next) = advanced_search(query, stars, genre, page) {
                if next.beatmapsets.len() >= results.len() {
                    results = next.beatmapsets;
                }
            }
        }
        results.sort_by_key(|set| random.hash_one(set.id));
        results.truncate(50);
        return Ok(results);
    }
    let bytes = request(
        "https://mirror.hinamizawa.ai/api/v2/search",
        &[
            "--data-urlencode",
            &format!("q={query}"),
            "--data-urlencode",
            "amount=50",
        ],
    )?;
    parse_results(&bytes)
}

fn length_clause([low, high]: [u32; 2]) -> String {
    format!("length >= {low} AND length <= {high}")
}

fn search_parameters(
    query: &str,
    stars: Option<[f32; 2]>,
    genre: Option<u8>,
    status: Option<&str>,
    duration: Option<[u32; 2]>,
) -> Vec<String> {
    let mut clauses = Vec::new();
    if let Some([low, high]) = stars {
        clauses.push(format!("stars >= {low} AND stars <= {high}"));
    }
    if let Some(range) = duration {
        clauses.push(length_clause(range));
    }
    let mut q = format!("q={query}");
    if !clauses.is_empty() {
        q.push_str(&format!(" [{}]", clauses.join(" AND ")));
    }
    let mut parameters = vec![
        q,
        if duration.is_some() {
            "amount=100"
        } else {
            "amount=50"
        }
        .to_owned(),
    ];
    if let Some(status) = status {
        parameters.push(format!("status={status}"));
    }
    if let Some(genre) = genre {
        parameters.push(format!("genre={genre}"));
    }
    parameters
}

fn advanced_parameters(
    query: &str,
    stars: Option<[f32; 2]>,
    genre: Option<u8>,
    page: usize,
) -> Vec<String> {
    let mut parameters = vec![
        format!("query={query}"),
        "limit=50".to_owned(),
        format!("page={page}"),
    ];
    if query.is_empty() {
        parameters.push("status=ranked".to_owned());
    }
    if let Some([low, high]) = stars {
        parameters.extend([format!("min_stars={low}"), format!("max_stars={high}")]);
    }
    if let Some(genre) = genre {
        parameters.push(format!("genre={genre}"));
    }
    parameters
}

fn advanced_search(
    query: &str,
    stars: Option<[f32; 2]>,
    genre: Option<u8>,
    page: usize,
) -> Result<FilteredSearch, String> {
    let parameters = advanced_parameters(query, stars, genre, page);
    let args: Vec<_> = parameters
        .iter()
        .flat_map(|value| ["--data-urlencode", value.as_str()])
        .collect();
    let bytes = request(
        "https://mirror.hinamizawa.ai/v3/osu/beatmaps/search/v2",
        &args,
    )?;
    parse_filtered(&bytes, stars)
}

fn request(endpoint: &str, parameters: &[&str]) -> Result<Vec<u8>, String> {
    let result = Command::new("curl.exe")
        .creation_flags(0x08000000)
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "25",
            "--max-filesize",
            "10000000",
            "--user-agent",
            crate::downloads::USER_AGENT,
            "--get",
            endpoint,
            "--data-urlencode",
            "mode=0",
        ])
        .args(parameters)
        .output()
        .map_err(|_| tr("Не удалось запустить сетевой запрос").to_owned())?;
    if !result.status.success() {
        return Err(tr("Каталог карт недоступен. Проверьте интернет и повторите поиск. Можно вставить ссылку на карту.").into());
    }
    Ok(result.stdout)
}

fn parse_results(response: &[u8]) -> Result<Vec<BeatmapSet>, String> {
    serde_json::from_slice(response).map_err(|_| tr("Некорректный ответ каталога карт").to_owned())
}

// The catalogue can return siblings that do not match the requested difficulty.
fn filter_sets(sets: &mut Vec<BeatmapSet>, stars: Option<[f32; 2]>, duration: Option<[u32; 2]>) {
    if stars.is_some() || duration.is_some() {
        sets.retain_mut(|set| {
            set.beatmaps.retain(|d| d.matches(stars, duration));
            !set.beatmaps.is_empty()
        });
    }
}

fn parse_filtered(response: &[u8], stars: Option<[f32; 2]>) -> Result<FilteredSearch, String> {
    let mut result: FilteredSearch = serde_json::from_slice(response)
        .map_err(|_| tr("Некорректный ответ поиска карт").to_owned())?;
    filter_sets(&mut result.beatmapsets, stars, None);
    Ok(result)
}

fn parse_random(
    response: &[u8],
    stars: Option<[f32; 2]>,
    duration: Option<[u32; 2]>,
) -> Result<Vec<BeatmapSet>, String> {
    let rows: Vec<RandomDifficulty> = serde_json::from_slice(response)
        .map_err(|_| tr("Некорректный ответ случайной подборки").to_owned())?;
    let mut seen = HashSet::new();
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let sample = Difficulty {
                difficulty_rating: row.difficulty_rating,
                mode_int: Some(0),
                total_length: row.total_length,
                hit_length: row.hit_length,
            };
            let mut set = row.beatmapset;
            if stars.is_some() || duration.is_some() {
                set.beatmaps.retain(|d| d.matches(stars, duration));
            }
            if set.beatmaps.is_empty() {
                if !sample.matches(stars, duration) {
                    return None;
                }
                set.beatmaps.push(sample);
                set.sampled_difficulty = true;
            }
            seen.insert(set.id).then_some(set)
        })
        .take(50)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_public_metadata_results() {
        let json = br#"[{"id":123,"artist":"Artist","title":"Title","creator":"Mapper","status":"ranked","preview_url":"https://b.ppy.sh/preview/123.mp3","covers":{"card":"https://assets.ppy.sh/beatmaps/123/covers/card.jpg","list":"https://assets.ppy.sh/beatmaps/123/covers/list.jpg","list@2x":"https://assets.ppy.sh/beatmaps/123/covers/list@2x.jpg"},"beatmaps":[{"difficulty_rating":5.2}]}]"#;
        let results = parse_results(json).unwrap();
        assert_eq!(results[0].id, 123);
        assert_eq!(results[0].beatmaps[0].difficulty_rating, 5.2);
        assert_eq!(
            results[0].preview_url.as_deref(),
            Some("https://b.ppy.sh/preview/123.mp3")
        );
        assert_eq!(
            results[0].covers.list_2x.as_deref(),
            Some("https://assets.ppy.sh/beatmaps/123/covers/list@2x.jpg")
        );
        assert_eq!(
            results[0].covers.list.as_deref(),
            Some("https://assets.ppy.sh/beatmaps/123/covers/list.jpg")
        );
        let without_preview = parse_results(
            br#"[{"id":124,"artist":"A","title":"B","creator":"C","status":"ranked"}]"#,
        )
        .unwrap();
        assert!(without_preview[0].preview_url.is_none());
        assert!(without_preview[0].covers.list_2x.is_none());
        assert!(without_preview[0].covers.list.is_none());
        assert!(parse_results(br#"{"error":"unavailable"}"#).is_err());
    }
    #[test]
    fn durations_follow_search_and_sampled_difficulties() {
        let search = br#"[{"id":1,"artist":"A","title":"B","creator":"C","status":"ranked","beatmaps":[{"difficulty_rating":4.5,"total_length":125,"hit_length":100},{"difficulty_rating":5.5,"total_length":185},{"difficulty_rating":6.0}]}]"#;
        let sets = parse_results(search).unwrap();
        assert_eq!(sets[0].duration_label(), "2:05–3:05");
        let filtered = format!(
            r#"{{"beatmapsets":{}}}"#,
            std::str::from_utf8(search).unwrap()
        );
        let sets = parse_filtered(filtered.as_bytes(), Some([5., 5.9]))
            .unwrap()
            .beatmapsets;
        assert_eq!(sets[0].duration_label(), "3:05");
        let rows = br#"[{"difficulty_rating":5.5,"total_length":245,"beatmapset":{"id":1,"artist":"A","title":"B","creator":"C","status":"ranked"}},{"difficulty_rating":4.0,"hit_length":65,"beatmapset":{"id":2,"artist":"A","title":"B","creator":"C","status":"ranked"}},{"difficulty_rating":4.0,"beatmapset":{"id":3,"artist":"A","title":"B","creator":"C","status":"ranked"}}]"#;
        let sets = parse_random(rows, None, None).unwrap();
        assert_eq!(sets[0].duration_label(), "4:05");
        assert_eq!(sets[1].duration_label(), "1:05");
        assert_eq!(sets[2].duration_label(), "—");
    }
    #[test]
    fn duration_and_stars_must_match_the_same_standard_difficulty() {
        let mut sets=parse_results(br#"[
        {"id":1,"artist":"A","title":"B","creator":"C","status":"ranked","beatmaps":[
        {"difficulty_rating":4.0,"total_length":120,"hit_length":99},
        {"difficulty_rating":5.0,"total_length":0,"hit_length":180},
        {"difficulty_rating":5.0,"total_length":181,"hit_length":140},
        {"difficulty_rating":4.0,"mode_int":3,"total_length":140},
        {"difficulty_rating":4.0}]},
        {"id":2,"artist":"A","title":"B","creator":"C","status":"ranked","beatmaps":[
        {"difficulty_rating":4.5,"total_length":119},{"difficulty_rating":5.1,"total_length":160}]}]"#).unwrap();
        filter_sets(&mut sets, Some([4., 5.]), Some([120, 180]));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].beatmaps.len(), 2);
        assert_eq!(sets[0].duration_label(), "2:00–3:00");
        let params = search_parameters(
            "blue",
            Some([4., 5.]),
            Some(3),
            Some("loved"),
            Some([120, 180]),
        );
        assert!(params.contains(
            &"q=blue [stars >= 4 AND stars <= 5 AND length >= 120 AND length <= 180]".into()
        ));
        assert!(params.contains(&"genre=3".into()) && params.contains(&"status=loved".into()));
        let params = search_parameters("blue", None, None, None, Some([120, 180]));
        assert!(params.contains(&"q=blue [length >= 120 AND length <= 180]".into()));
    }
    #[test]
    fn duration_filters_random_rows_before_deduplication() {
        let rows=br#"[
        {"difficulty_rating":4.5,"total_length":151,"beatmapset":{"id":1,"artist":"A","title":"B","creator":"C","status":"ranked"}},
        {"difficulty_rating":4.5,"total_length":150,"beatmapset":{"id":1,"artist":"A","title":"B","creator":"C","status":"ranked"}},
        {"difficulty_rating":4.5,"beatmapset":{"id":2,"artist":"A","title":"B","creator":"C","status":"ranked"}}]"#;
        let sets = parse_random(rows, None, Some([150, 150])).unwrap();
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].duration_label(), "2:30");
        assert_eq!(parse_random(rows, None, None).unwrap().len(), 2);
    }
    #[test]
    fn recognizes_only_set_identifiers() {
        assert_eq!(set_id("123"), Some(123));
        assert_eq!(
            set_id("https://osu.ppy.sh/beatmapsets/123#osu/456"),
            Some(123)
        );
        assert_eq!(set_id("osu://dl/123"), Some(123));
        assert_eq!(set_id("https://osu.ppy.sh/b/456"), None);
        assert_eq!(set_id("0"), None);
        assert_eq!(set_id("artist title"), None);
    }
    #[test]
    fn random_results_deduplicate_sets_and_limit_to_fifty() {
        let rows: Vec<_> = (0..60).flat_map(|id| (0..2).map(move |_| serde_json::json!({"difficulty_rating":5.2,"beatmapset":{"id":id+1,"artist":"Artist","title":"Title","creator":"Mapper","status":"ranked"}}))).collect();
        let sets =
            parse_random(&serde_json::to_vec(&rows).unwrap(), Some([5.0, 6.0]), None).unwrap();
        assert_eq!(sets.len(), 50);
        assert_eq!(sets[49].id, 50);
        assert_eq!(sets[0].beatmaps[0].difficulty_rating, 5.2);
        assert!(
            parse_random(&serde_json::to_vec(&rows).unwrap(), Some([6.0, 7.0]), None)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn status_combines_with_genre_and_stars() {
        for (status, _) in STATUSES {
            if let Some(status) = status {
                let params =
                    search_parameters("artist", Some([4., 6.]), Some(3), Some(status), None);
                assert!(params.contains(&format!("status={status}")));
                assert!(params.contains(&"genre=3".to_owned()));
                assert!(params.contains(&"q=artist [stars >= 4 AND stars <= 6]".to_owned()));
            }
        }
    }
    #[test]
    fn genre_and_star_filters_are_combined_for_search_and_discovery() {
        let params = advanced_parameters("artist", Some([4.5, 6.]), Some(10), 0);
        for expected in [
            "query=artist",
            "genre=10",
            "min_stars=4.5",
            "max_stars=6",
            "page=0",
        ] {
            assert!(params.iter().any(|p| p == expected));
        }
        let params = advanced_parameters("", None, Some(3), 7);
        for expected in ["query=", "genre=3", "status=ranked", "page=7"] {
            assert!(params.iter().any(|p| p == expected));
        }
        assert!(!params.iter().any(|p| p.starts_with("min_stars")));
        assert!(!advanced_parameters("artist", None, None, 0)
            .iter()
            .any(|p| p.starts_with("genre=")));
        let response = br#"{"beatmapsets":[],"total_count":151,"total_pages":4}"#;
        let page = parse_filtered(response, None).unwrap();
        assert_eq!(page.total_count, Some(151));
        assert_eq!(page.total_pages, Some(4));
    }
    #[test]
    fn filtered_search_keeps_matching_standard_difficulties() {
        let json = br#"{"beatmapsets":[{"id":1,"artist":"A","title":"B","creator":"C","status":"ranked","beatmaps":[{"difficulty_rating":4.5,"mode_int":0},{"difficulty_rating":5.5,"mode_int":0},{"difficulty_rating":6.2,"mode_int":0},{"difficulty_rating":5.0,"mode_int":3}]},{"id":2,"artist":"A","title":"B","creator":"C","status":"ranked","beatmaps":[{"difficulty_rating":6.0,"mode_int":0}]}]}"#;
        let results = parse_filtered(json, Some([4.5, 5.5])).unwrap().beatmapsets;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, 1);
        assert_eq!(results[0].beatmaps.len(), 2);
        assert_eq!(results[0].beatmaps[0].difficulty_rating, 4.5);
        assert_eq!(results[0].beatmaps[1].difficulty_rating, 5.5);
    }
}
