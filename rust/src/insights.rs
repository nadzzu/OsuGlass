use crate::{
    i18n::tr,
    loc_format,
    model::{self, Analysis, Session},
};

pub struct Report {
    pub cards: [(String, String); 2],
    pub detail: String,
    pub tip: String,
    pub moments: Vec<(f64, String)>,
    pub scatter: Vec<[f64; 2]>,
}

impl Session {
    pub fn playback_clock(&self) -> f64 {
        if self.review.is_none() && self.replay.is_none() {
            return 1.;
        }
        let mods = self
            .replay
            .as_ref()
            .or(self.auto_replay.as_ref())
            .map_or(0, |r| r.mods);
        if mods & (64 | 512) != 0 {
            1.5
        } else if mods & 256 != 0 {
            0.75
        } else {
            1.
        }
    }
}

fn ms(v: f64) -> String {
    loc_format!("{v:+.1} мс", "{v:+.1} ms", "{v:+.1} ms")
}

impl Report {
    pub fn new(session: &Session, tab: usize) -> Self {
        let clock = session.playback_clock();
        let mut report = Self {
            cards: Default::default(),
            detail: String::new(),
            tip: String::new(),
            moments: Vec::new(),
            scatter: Vec::new(),
        };
        let Some(a) = session.map_analysis.as_ref() else {
            let mut peak = 0;
            let (points, presses, _) = session.source_parts();
            if matches!(tab, 0 | 2) && !points.is_empty() {
                let span = |axis: usize| {
                    let (lo, hi) = points
                        .iter()
                        .map(|p| p[axis])
                        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                            (lo.min(v), hi.max(v))
                        });
                    (hi - lo) * 100.
                };
                let (x, y) = (span(1), span(2));
                report.detail = loc_format!(
                    "Охват по осям · X {x:.0}% · Y {y:.0}%",
                    "Axis coverage · X {x:.0}% · Y {y:.0}%",
                    "Abdeckung · X {x:.0}% · Y {y:.0}%"
                );
            } else if !presses.is_empty() {
                let (mut start, mut fast, mut switches) = (0, 0, 0);
                let mut peak_time = 0.;
                for (i, p) in presses.iter().enumerate() {
                    while start < i
                        && (presses[start][2] != p[2] || p[0] - presses[start][0] >= clock)
                    {
                        start += 1;
                    }
                    if i + 1 - start > peak {
                        peak = i + 1 - start;
                        peak_time = presses[start][0];
                    }
                    if i > 0
                        && presses[i - 1][2] == p[2]
                        && (0.001..=0.1501).contains(&((p[0] - presses[i - 1][0]) / clock))
                    {
                        fast += 1;
                        switches += i32::from(p[1] != presses[i - 1][1]);
                    }
                }
                if fast > 0 {
                    let ratio = 100. * switches as f64 / fast as f64;
                    report.detail = loc_format!(
                        "Чередование при интервале до 150 мс · {ratio:.0}% ({switches}/{fast})",
                        "Alternation at gaps up to 150 ms · {ratio:.0}% ({switches}/{fast})",
                        "Tastenwechsel bis 150 ms · {ratio:.0}% ({switches}/{fast})"
                    );
                }
                if peak >= 2 {
                    report.moments.push((peak_time, format!("{peak} KPS")));
                }
            }
            let (l, v, r, w, note) = model::raw_metrics(session, tab, peak);
            report.cards = [(l, v), (r, w)];
            report.tip = note;
            return report;
        };
        let mut candidates = Vec::new();
        let (points, presses, duration) = session.source_parts();
        let radius = a.radius.max(1.);
        match tab {
            0 | 2 => {
                let mut jumps = 0;
                let mut outside = 0;
                let mut jump_error = 0.;
                for hit in &a.hits {
                    let t = hit.time + hit.error / 1000.;
                    let Some([x, y]) = hit.aim.or_else(|| {
                        if !a.relative {
                            return None;
                        }
                        let p = points.get(points.partition_point(|p| p[0] < t - 0.00001))?;
                        let idx = a
                            .objects
                            .partition_point(|o| o.0 / a.rate() + a.offset < hit.time - 0.00001);
                        let o = a.objects.get(idx)?;
                        if (p[0] - t).abs() > 0.05
                            || (o.0 / a.rate() + a.offset - hit.time).abs() > 0.001
                        {
                            return None;
                        }
                        Some([
                            (p[1] - 0.5) * session.screen_aspect.unwrap_or(16. / 9.) * 480. + 256.
                                - o.1,
                            (p[2] - 0.5) * 480. + 184. - o.2,
                        ])
                    }) else {
                        continue;
                    };
                    report.scatter.push([x / radius, y / radius]);
                    let d = x.hypot(y);
                    if hit.distance >= 120. {
                        jumps += 1;
                        jump_error += d;
                        outside += usize::from(d > radius);
                    }
                    if d > radius * 0.5 {
                        let jump = hit.distance >= 120. && tab == 2;
                        candidates.push((
                            d / radius + if jump { 1. } else { 0. },
                            t,
                            if jump {
                                format!("{} · {d:.1} px", tr("Джампы"))
                            } else {
                                format!("{d:.1} px")
                            },
                        ));
                    }
                }
                let n = report.scatter.len() as f64;
                if n == 0. {
                    let (l, v, r, w, note) = model::raw_metrics(session, tab, 0);
                    report.cards = [(l, v), (r, w)];
                    report.tip = note;
                } else if tab == 0 {
                    let bias =
                        |i: usize| report.scatter.iter().map(|p| p[i] * radius).sum::<f64>() / n;
                    let (x, y) = (bias(0), bias(1));
                    let spread = |i: usize, avg: f64| {
                        (report
                            .scatter
                            .iter()
                            .map(|p| (p[i] * radius - avg).powi(2))
                            .sum::<f64>()
                            / n)
                            .sqrt()
                    };
                    report.cards = [
                        ("Δ X".into(), format!("{x:+.1} px")),
                        ("Δ Y".into(), format!("{y:+.1} px")),
                    ];
                    report.detail = format!(
                        "{} X / Y  ·  {:.1} / {:.1} px",
                        tr("Разброс"),
                        spread(0, x),
                        spread(1, y)
                    );
                    report.tip=tr("Сравни положение пера в начале и конце движения. Проверь смещение на другой карте перед сменой области.").into();
                } else {
                    let mut center = 0;
                    let mut avg = 0.;
                    for [x, y] in &report.scatter {
                        let d = x.hypot(*y);
                        center += usize::from(d <= 0.5);
                        avg += d * radius / n;
                    }
                    report.cards = [
                        (tr("Средняя ошибка").into(), format!("{avg:.1} px")),
                        (
                            tr("В центре").into(),
                            format!("{:.0}%", 100. * center as f64 / n),
                        ),
                    ];
                    if jumps > 0 {
                        let avg = jump_error / jumps as f64;
                        report.detail=loc_format!("Джампы ≥120 px · {jumps} · за радиусом {outside} · ошибка {avg:.1} px. Центр — половина радиуса.",
                        "Jumps ≥120 px · {jumps} · outside {outside} · error {avg:.1} px. Centre means half radius.",
                        "Sprünge ≥120 px · {jumps} · außerhalb {outside} · Fehler {avg:.1} px. Mitte = halber Radius.");
                        report.tip=tr("Проверь, где заканчивается движение на джампах. Сначала добейся остановки в центре на меньшей скорости.").into();
                    } else {
                        report.tip =
                            tr("Для оценки джампов нужно больше длинных перемещений.").into();
                    }
                }
            }
            1 => {
                let mut keys = [(0usize, 0.); 2];
                let (mut n, mut mean, mut sum, mut early, mut late) = (0usize, 0., 0., 0, 0);
                for h in &a.hits {
                    if h.aim.is_some_and(|p| p[0].hypot(p[1]) > radius) {
                        continue;
                    }
                    let e = h.error / clock;
                    n += 1;
                    let delta = e - mean;
                    mean += delta / n as f64;
                    sum += delta * (e - mean);
                    early += i32::from(e < -10.);
                    late += i32::from(e > 10.);
                    let t = h.time + h.error / 1000.;
                    if let Some(p) = presses
                        .get(presses.partition_point(|p| p[0] < t - 0.00001))
                        .filter(|p| (p[0] - t).abs() < 0.001)
                    {
                        let key = &mut keys[usize::from(p[1] != 0.)];
                        key.0 += 1;
                        key.1 += e;
                    }
                    if e.abs() > 10. {
                        candidates.push((e.abs(), t, ms(e)));
                    }
                }
                let ur = if n > 1 {
                    format!("{:.1}", (sum / n as f64).sqrt() * 10.)
                } else {
                    "—".into()
                };
                report.cards = [
                    (
                        tr("Смещение").into(),
                        if n > 0 { ms(mean) } else { "—".into() },
                    ),
                    (tr("UR (оценка)").into(), ur),
                ];
                report.detail = loc_format!(
                    "Раньше {early} · ±10 мс {} · позже {late}",
                    "Early {early} · ±10 ms {} · late {late}",
                    "Früh {early} · ±10 ms {} · spät {late}",
                    n - early as usize - late as usize
                );
                for (i, (count, total)) in keys.into_iter().enumerate() {
                    if count == 0 {
                        continue;
                    }
                    let name = if a.relative {
                        session.key_names.get(i).cloned()
                    } else {
                        None
                    }
                    .unwrap_or_else(|| format!("K{}", i + 1));
                    report.detail.push_str(&format!(
                        "\n{name}  ·  {count}  ·  {}",
                        ms(total / count as f64)
                    ));
                }
                report.tip=tr(if n<8 {"Для оценки тайминга нужно больше попаданий."}
                    else if mean < -5. {"Целься чуть позже. Повтори отмеченный фрагмент на половинной скорости и следи за ритмом."}
                    else if mean > 5. {"Нажимай чуть раньше. Проверь, успевает ли курсор к моменту нажатия."}
                    else {"Среднее близко к нулю. Проверь отдельные выбросы и переходы между клавишами."}).into();
            }
            3 => {
                let mut bins = [(0usize, 0usize); 2];
                for (i, o) in a.objects.iter().enumerate() {
                    let Some(j) = a.judgements.get(&i.to_string()) else {
                        continue;
                    };
                    let start = a.objects[..i].partition_point(|p| p.0 <= o.0 - a.rate() * clock);
                    let count = i + 1 - start;
                    let bin = &mut bins[usize::from(count >= 5)];
                    bin.0 += 1;
                    if j.miss {
                        bin.1 += 1;
                        candidates.push((
                            count as f64,
                            j.time,
                            loc_format!("{count} целей/с", "{count} targets/s", "{count} Ziele/s"),
                        ));
                    }
                }
                let [(slow, m1), (dense, m2)] = bins;
                let preempt = if a.ar <= 5. {
                    1800. - 120. * a.ar
                } else {
                    1200. - 150. * (a.ar - 5.)
                } / (a.rate() * clock);
                report.cards = [
                    (tr("AR карты").into(), format!("{:.1}", a.ar)),
                    (
                        tr("Промахи").into(),
                        format!("{}/{}", m1 + m2, slow + dense),
                    ),
                ];
                report.detail=loc_format!("До цели {preempt:.0} мс. Промахи при ≥5 целях/с — {m2}/{dense}, реже — {m1}/{slow}.",
                "Approach {preempt:.0} ms. Misses at ≥5 targets/s — {m2}/{dense}, below — {m1}/{slow}.",
                "Vorlauf {preempt:.0} ms. Fehler bei ≥5 Zielen/s — {m2}/{dense}, darunter — {m1}/{slow}.");
                report.tip=tr(if dense>=10 && slow>=10 && m2*slow>m1*dense {
                    "На плотных участках больше промахов. Разбери их медленно, следя за следующей парой кругов."
                } else {"По одной карте нельзя определить комфортный AR. Сравни пропуски на картах близкой скорости."}).into();
            }
            _ => report.runs(a, clock, tab, &mut candidates),
        }
        candidates.sort_by(|x, y| y.0.total_cmp(&x.0));
        for (_, t, label) in candidates {
            let t = t.clamp(0., duration.max(0.));
            if report
                .moments
                .iter()
                .all(|(other, _)| (other - t).abs() >= 3. * clock)
            {
                report.moments.push((t, label));
                if report.moments.len() == 3 {
                    break;
                }
            }
        }
        report
    }

    fn runs(
        &mut self,
        a: &Analysis,
        clock: f64,
        tab: usize,
        candidates: &mut Vec<(f64, f64, String)>,
    ) {
        // Keep missed notes in the denominator and split on sliders, breaks and tempo changes.
        let mut runs = 0;
        let mut longest = 0;
        let (mut peak, mut stable) = (0_f64, 0_f64);
        let mut weakest = None;
        let mut halves = [(0usize, 0usize, 0.); 2];
        let time = |i: usize| a.objects[i].0 / a.rate() + a.offset;
        let step = |i: usize| (time(i) - time(i - 1)) / clock;
        let mut start = 0;
        while start + 1 < a.objects.len() {
            let gap = step(start + 1);
            if !a.objects[start].3
                || !(0.03999..=0.1501).contains(&gap)
                || !a.judgements.contains_key(&start.to_string())
            {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < a.objects.len()
                && a.objects[end].3
                && (step(end) / gap - 1.).abs() <= 0.12
                && a.judgements.contains_key(&end.to_string())
            {
                end += 1;
            }
            let len = end - start;
            if len >= 8 {
                runs += 1;
                longest = longest.max(len);
                let bpm = 15. * clock * (len - 1) as f64 / (time(end - 1) - time(start));
                peak = peak.max(bpm);
                let mut good = 0;
                let mut recent = 0u8;
                let mut worst = (0., time(start));
                for i in start..end {
                    let t = time(i);
                    let j = &a.judgements[&i.to_string()];
                    let half = &mut halves[usize::from(i - start >= len / 2)];
                    half.0 += 1;
                    let e = (j.time - t).abs() * 1000. / clock;
                    if !j.miss {
                        half.1 += 1;
                        half.2 += e;
                    }
                    let precise = !j.miss && e <= 30.0001;
                    good += usize::from(precise);
                    recent = (recent << 1) | u8::from(precise);
                    if i >= start + 7 && recent.count_ones() >= 7 {
                        stable = stable.max(bpm);
                    }
                    let severity = if j.miss { 250. } else { e };
                    if severity > worst.0 {
                        worst = (severity, j.time);
                    }
                }
                let score = (len - good) as f64 / len as f64;
                if score > 0. && weakest.is_none_or(|(bad, _)| score > bad) {
                    weakest = Some((score, bpm));
                }
                candidates.push((score, worst.1, format!("{bpm:.0} BPM · {good}/{len}")));
            }
            start = end;
        }
        if tab == 4 {
            self.cards = [
                (tr("Серии").into(), runs.to_string()),
                (tr("Самая длинная").into(), longest.to_string()),
            ];
            let [(n1, h1, t1), (n2, h2, t2)] = halves;
            let avg = |s: f64, n: usize| {
                if n > 0 {
                    format!("{:.1}", s / n as f64)
                } else {
                    "—".into()
                }
            };
            self.detail = loc_format!(
                "Ошибка в половинах серий · {} → {} мс. Промахи {} → {}.",
                "Mean error by half · {} → {} ms. Misses {} → {}.",
                "Fehler je Hälfte · {} → {} ms. Fehlversuche {} → {}.",
                avg(t1, h1),
                avg(t2, h2),
                n1 - h1,
                n2 - h2
            );
            let drop = h1 * h2 > 0 && t2 / h2 as f64 > t1 / h1 as f64 + 5. || h2 * n1 < h1 * n2;
            self.tip=tr(if drop {"К концу серий точность падает. Снизь темп на 5–10 BPM и проверь, сохраняется ли ритм в конце."}
            else {"Сравни первые и последние ноты самой длинной серии. Увеличивай длину до повышения темпа."}).into();
        } else {
            let tempo = |b: f64| {
                if b > 0. {
                    format!("{b:.0} BPM")
                } else {
                    "—".into()
                }
            };
            self.cards = [
                (tr("Темп карты (пик)").into(), tempo(peak)),
                (tr("Стабильный темп").into(), tempo(stable)),
            ];
            self.detail = loc_format!(
                "Серии от 8 кругов · {runs}. Темп в 1/4, точность ±30 мс.",
                "Runs of 8+ circles · {runs}. 1/4 BPM, precision ±30 ms.",
                "Serien ab 8 Kreisen · {runs}. 1/4-BPM, Präzision ±30 ms."
            );
            self.tip = tr("Стабильный темп требует 7 из 8 попаданий в пределах ±30 мс.").into();
            if let Some((bad, bpm)) = weakest {
                let pct = 100. * (1. - bad);
                self.detail.push_str(&loc_format!(
                    " Самая сложная серия · {bpm:.0} BPM, в окне {pct:.0}%.",
                    " Hardest run · {bpm:.0} BPM, {pct:.0}% in time.",
                    " Schwerste Serie · {bpm:.0} BPM, {pct:.0}% im Fenster."
                ));
            }
        }
        if runs == 0 {
            self.detail.clear();
            self.tip = tr("Нужны серии от 8 кругов с ровным интервалом до 150 мс.").into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Hit, Judgement, ReplayInfo};

    fn sample() -> Session {
        let mut a = Analysis {
            ar: 9.,
            radius: 32.,
            ..Default::default()
        };
        let mut s = Session {
            duration: 15.,
            replay: Some(ReplayInfo {
                mods: 64,
                ..Default::default()
            }),
            ..Default::default()
        };
        for i in 0..16 {
            let t = if i < 8 {
                1. + i as f64 * 0.15
            } else {
                10. + (i - 8) as f64 * 0.1
            };
            let error = if i >= 12 { 60. } else { 15. };
            let miss = i == 7;
            a.objects.push((t, 256., 184., true));
            a.judgements.insert(
                i.to_string(),
                Judgement {
                    time: t + error / 1000.,
                    miss,
                },
            );
            if !miss {
                s.presses.push([t + error / 1000., (i % 2) as f64, 0.]);
                a.hits.push(Hit {
                    time: t,
                    error,
                    aim: Some([10., -5.]),
                    distance: 150.,
                    ..Default::default()
                });
            }
        }
        s.map_analysis = Some(a);
        s
    }

    #[test]
    fn speed_requires_a_run_and_corrects_mod_clock() {
        let mut s = sample();
        let speed = Report::new(&s, 5);
        assert_eq!(speed.cards[0].1, "225 BPM");
        assert_eq!(speed.cards[1].1, "150 BPM");
        let stamina = Report::new(&s, 4);
        assert_eq!(stamina.cards[0].1, "2");
        assert_eq!(stamina.cards[1].1, "8");
        assert!(stamina.detail.contains("10.0 → 27.1"));
        let a = s.map_analysis.as_mut().unwrap();
        a.objects[4].3 = false;
        a.judgements.remove("15");
        assert_eq!(Report::new(&s, 5).cards[0].1, "—");
    }

    #[test]
    fn timing_keys_and_moments_use_real_ms_and_seek_in_source_time() {
        let mut s = sample();
        let taps = Report::new(&s, 1);
        assert_eq!(taps.cards[0].1, "+18.0 мс");
        assert!(taps.detail.contains("K1  ·  8"));
        assert!(taps.detail.contains("K2  ·  7"));
        assert_eq!(taps.moments.len(), 1);
        assert!((taps.moments[0].0 - 10.46).abs() < 0.00001);
        assert_eq!(taps.moments[0].1, "+40.0 мс");
        let mut v = crate::viewer::Viewer::new(&s);
        v.seek(taps.moments[0].0);
        assert_eq!(v.analysis.errors[0].time, v.position);
        s.replay.as_mut().unwrap().mods = 256;
        assert_eq!(Report::new(&s, 1).cards[0].1, "+36.0 мс");
    }

    #[test]
    fn spatial_and_density_reports_keep_misses_separate() {
        let s = sample();
        let area = Report::new(&s, 0);
        assert_eq!(area.cards[0].1, "+10.0 px");
        assert_eq!(area.cards[1].1, "-5.0 px");
        assert_eq!(Report::new(&s, 2).cards[1].1, "100%");
        let reading = Report::new(&s, 3);
        assert_eq!(reading.cards[1].1, "1/16");
        assert!(reading.detail.contains("400 мс"));
        assert_eq!(reading.moments.len(), 1);
    }

    #[test]
    fn raw_moments_use_rolling_seconds_without_crossing_recording_breaks() {
        let s = Session {
            duration: 2.,
            presses: vec![
                [0.95, 0., 0.],
                [1.05, 1., 0.],
                [1.12, 1., 0.],
                [1.14, 0., 1.],
            ],
            ..Default::default()
        };
        let report = Report::new(&s, 5);
        assert_eq!(report.moments, vec![(0.95, "3 KPS".into())]);
        assert!(report.detail.contains("50%"));
    }

    #[test]
    fn empty_recording_does_not_invent_targets_or_mistakes() {
        for tab in 0..6 {
            let report = Report::new(&Session::default(), tab);
            assert!(report.moments.is_empty() && report.scatter.is_empty());
        }
    }
}
