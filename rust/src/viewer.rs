use crate::i18n::tr;
use crate::model::{Analysis, Review, Session};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use std::time::Instant;
const COLORS: [Color32; 4] = [
    Color32::from_rgb(185, 137, 233),
    Color32::from_rgb(119, 201, 234),
    Color32::from_rgb(229, 143, 181),
    Color32::from_rgb(234, 192, 135),
];
pub fn color(kind: &str) -> Color32 {
    match kind {
        "early" => Color32::LIGHT_BLUE,
        "late" => Color32::from_rgb(242, 167, 255),
        "aim" => Color32::from_rgb(255, 186, 135),
        _ => Color32::from_rgb(255, 113, 141),
    }
}
fn accepts(filter: usize, kind: &str) -> bool {
    match filter {
        1 => matches!(kind, "early" | "late"),
        2 => kind == "aim",
        3 => kind == "miss",
        _ => true,
    }
}
fn label(kind: &str) -> &str {
    match kind {
        "early" => tr("Раннее нажатие"),
        "late" => tr("Позднее нажатие"),
        "aim" => tr("Ошибка аима"),
        _ => tr("Промах (оценка)"),
    }
}
pub fn stamp(t: f64) -> String {
    format!(
        "{:02}:{:02}.{}",
        t as u32 / 60,
        t as u32 % 60,
        (t * 10.) as u32 % 10
    )
}
fn path_point(path: &[[f64; 2]], fraction: f64) -> [f64; 2] {
    if path.is_empty() {
        return [0., 0.];
    }
    let total: f64 = path
        .windows(2)
        .map(|p| (p[0][0] - p[1][0]).hypot(p[0][1] - p[1][1]))
        .sum();
    let mut left = total * fraction.clamp(0., 1.);
    for p in path.windows(2) {
        let d = (p[0][0] - p[1][0]).hypot(p[0][1] - p[1][1]);
        if left <= d && d > 0. {
            return [
                p[0][0] + (p[1][0] - p[0][0]) * left / d,
                p[0][1] + (p[1][1] - p[0][1]) * left / d,
            ];
        }
        left -= d;
    }
    *path.last().unwrap()
}
pub struct Viewer {
    aspect: f32,
    exact: bool,
    filter: usize,
    reveal_marker: bool,
    source: Review,
    pub analysis: Analysis,
    pub position: f64,
    pub playing: bool,
    pub rate: f64,
    playback_clock: f64,
    last: Instant,
}
impl Viewer {
    pub fn new(session: &Session) -> Self {
        let source = session.source();
        let mut analysis = session.map_analysis.clone().unwrap_or_default();
        let playback_clock = session.playback_clock();
        if playback_clock != 1. {
            // Older sessions stored marker offsets in map time. Use real milliseconds throughout.
            analysis
                .errors
                .retain(|e| !matches!(e.kind.as_str(), "early" | "late"));
            for h in &analysis.hits {
                let error = h.error / playback_clock;
                if error.abs() <= 10. {
                    continue;
                }
                let idx = analysis.objects.partition_point(|o| {
                    o.0 / analysis.rate() + analysis.offset < h.time - 0.00001
                });
                analysis.errors.push(crate::model::Mark {
                    time: h.time + h.error / 1000.,
                    kind: if error < 0. { "early" } else { "late" }.into(),
                    target: analysis.objects.get(idx).map(|o| [o.1, o.2]),
                    text: format!("Отклонение {error:+.1} мс"),
                    ..Default::default()
                });
            }
            analysis.errors.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        Self {
            aspect: session.screen_aspect.unwrap_or(16. / 9.).clamp(0.5, 5.) as f32,
            exact: session.review.is_some() || session.replay.is_some(),
            filter: 0,
            reveal_marker: true,
            source,
            analysis,
            position: 0.,
            playing: false,
            rate: 1.,
            playback_clock,
            last: Instant::now(),
        }
    }
    pub fn seek(&mut self, t: f64) {
        self.position = t.clamp(0., self.source.duration.max(0.));
        self.playing = false;
        self.reveal_marker = true;
    }
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut back = false;
        let elapsed = self.last.elapsed().as_secs_f64();
        self.last = Instant::now();
        if self.playing {
            self.position = (self.position + elapsed * self.rate * self.playback_clock)
                .min(self.source.duration);
            if self.position >= self.source.duration {
                self.playing = false
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        let background = Color32::TRANSPARENT;
        egui::TopBottomPanel::top("review-header")
            .frame(
                egui::Frame::new()
                    .fill(background)
                    .inner_margin(egui::Margin::symmetric(2, 4)),
            )
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    back = ui.button(format!("← {}", tr("Аналитика"))).clicked();
                    let title = if self.analysis.title.is_empty() {
                        tr("Просмотр последней сессии")
                    } else {
                        &self.analysis.title
                    };
                    ui.add(egui::Label::new(egui::RichText::new(title).heading()).truncate())
                        .on_hover_text(title);
                });
                ui.small(if self.analysis.play_objects.is_empty() {
                    tr("Карта ещё не синхронизирована")
                } else if self.analysis.relative {
                    tr("Синхронизированная запись · тайминг оценочный")
                } else {
                    tr("Игровой повтор · отметки ошибок по кадрам")
                });
            });
        let filters = [tr("Все"), tr("Тайминг"), tr("Аим"), tr("Промахи")];
        egui::TopBottomPanel::bottom("review-transport")
            .exact_height(120.0)
            .frame(
                egui::Frame::new()
                    .fill(background)
                    .inner_margin(egui::Margin::symmetric(2, 4)),
            )
            .show_inside(ui, |ui| {
                let dur = self.source.duration.max(0.001);
                ui.horizontal(|ui| {
                    ui.small(tr("Шкала времени"));
                    for (i, name) in filters.iter().enumerate() {
                        self.reveal_marker |=
                            ui.selectable_value(&mut self.filter, i, *name).changed();
                    }
                });
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 24.0),
                    egui::Sense::click_and_drag(),
                );
                let width = rect.width().max(1.0);
                let painter = ui.painter();
                painter.rect_filled(rect, 7.0, Color32::from_rgb(46, 31, 65));
                painter.line_segment(
                    [
                        Pos2::new(rect.left(), rect.center().y),
                        Pos2::new(rect.right(), rect.center().y),
                    ],
                    Stroke::new(1.5_f32, Color32::from_rgb(105, 80, 135)),
                );
                for event in self
                    .analysis
                    .errors
                    .iter()
                    .filter(|e| accepts(self.filter, &e.kind))
                {
                    let x = rect.left() + (event.time / dur).clamp(0.0, 1.0) as f32 * width;
                    painter.line_segment(
                        [
                            Pos2::new(x, rect.top() + 4.0),
                            Pos2::new(x, rect.bottom() - 4.0),
                        ],
                        Stroke::new(1.5_f32, color(&event.kind)),
                    );
                }
                let x = rect.left() + (self.position / dur).clamp(0.0, 1.0) as f32 * width;
                painter.line_segment(
                    [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                    Stroke::new(2.0_f32, Color32::WHITE),
                );
                if response.clicked() || response.dragged() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        let mut t = (pos.x - rect.left()) as f64 / width as f64 * dur;
                        if response.clicked() {
                            if let Some(mark) = self
                                .analysis
                                .errors
                                .iter()
                                .filter(|e| accepts(self.filter, &e.kind))
                                .min_by(|a, b| (a.time - t).abs().total_cmp(&(b.time - t).abs()))
                            {
                                if (mark.time - t).abs() < dur * 6.0 / width as f64 {
                                    t = mark.time;
                                }
                            }
                        }
                        self.seek(t);
                    }
                }
                ui.spacing_mut().slider_width = ui.available_width();
                if ui
                    .add(egui::Slider::new(&mut self.position, 0.0..=dur).show_value(false))
                    .changed()
                {
                    self.seek(self.position);
                }
                ui.horizontal(|ui| {
                    if ui
                        .button(if self.playing {
                            tr("Ⅱ Пауза")
                        } else {
                            tr("▶ Воспроизвести")
                        })
                        .clicked()
                    {
                        if self.position >= dur {
                            self.position = 0.0
                        }
                        self.playing = !self.playing;
                        self.last = Instant::now();
                    }
                    ui.label(format!(
                        "{} / {}",
                        stamp(self.position / self.playback_clock),
                        stamp(dur / self.playback_clock)
                    ));

                    egui::ComboBox::from_id_salt("speed")
                        .selected_text(format!("{}×", self.rate))
                        .show_ui(ui, |ui| {
                            for rate in [0.25, 0.5, 0.75, 1.0, 1.5, 2.0] {
                                ui.selectable_value(&mut self.rate, rate, format!("{rate}×"));
                            }
                        });
                    if ui
                        .button(crate::loc_format!("−2 с", "−2 s", "−2 s"))
                        .on_hover_text(tr("За 2 с до момента"))
                        .clicked()
                    {
                        self.seek(self.position - 2. * self.playback_clock);
                        self.last = Instant::now();
                        self.playing = true;
                    }
                });
            });
        egui::SidePanel::right("review-errors")
            .exact_width((ui.available_width() * 0.32).clamp(190., 340.))
            .resizable(false)
            .frame(egui::Frame::new().fill(background).inner_margin(6))
            .show_inside(ui, |ui| {
                let events: Vec<_> = self
                    .analysis
                    .errors
                    .iter()
                    .filter(|e| accepts(self.filter, &e.kind))
                    .collect();
                ui.heading(crate::loc_format!(
                    "Отметки · {}",
                    "Markers · {}",
                    "Markierungen · {}",
                    events.len()
                ));

                let mut seek = None;
                let row_height = if ui.available_width() < 245. {
                    74.
                } else {
                    55.
                };
                if events.is_empty() {
                    ui.small(tr("Нет отметок для этого фильтра"));
                }
                let mut list = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(("markers", self.filter));
                if self.reveal_marker {
                    let index = events.partition_point(|e| e.time < self.position - 0.001);
                    let step = row_height + ui.spacing().item_spacing.y;
                    list = list.vertical_scroll_offset(
                        ((index as f32 + 0.5) * step - ui.available_height() / 2.).max(0.),
                    );
                    self.reveal_marker = false;
                }
                list.show_rows(ui, row_height, events.len(), |ui, range| {
                    for i in range {
                        let event = events[i];
                        if ui
                            .add_sized(
                                [ui.available_width(), row_height],
                                egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{}  {}\n{}",
                                        stamp(event.time.max(0.0) / self.playback_clock),
                                        label(&event.kind),
                                        crate::i18n::replay_detail(&event.text)
                                    ))
                                    .color(color(&event.kind)),
                                )
                                .wrap()
                                .selected((event.time - self.position).abs() < 0.05)
                                .frame(true),
                            )
                            .clicked()
                        {
                            seek = Some(event.time);
                        }
                    }
                });
                if let Some(t) = seek {
                    self.seek(t);
                    self.reveal_marker = false;
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(background).inner_margin(4))
            .show_inside(ui, |ui| {
                let size = ui.available_size().max(Vec2::splat(1.0));
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                self.draw(ui.painter(), rect);
            });
        back
    }
    fn draw(&self, p: &egui::Painter, rect: Rect) {
        let aspect = self.aspect;
        let w = rect.width().min(rect.height() * aspect);
        let h = w / aspect;
        let game = Rect::from_center_size(rect.center(), Vec2::new(w, h));
        p.rect_filled(game, 12., Color32::from_rgb(54, 37, 75));
        p.rect_stroke(
            game,
            12.,
            Stroke::new(1.0_f32, Color32::from_rgb(114, 87, 143)),
            StrokeKind::Inside,
        );
        let scale = h / 480.;
        let field = Pos2::new(
            game.center().x - 256. * scale,
            game.center().y - 184. * scale,
        );
        let xy = |x: f64, y: f64| Pos2::new(field.x + x as f32 * scale, field.y + y as f32 * scale);
        let exact = self.exact;
        let pointer = |p: &[f64; 4]| {
            if exact {
                xy(p[1] * 512., p[2] * 384.)
            } else {
                Pos2::new(game.left() + p[1] as f32 * w, game.top() + p[2] as f32 * h)
            }
        };
        let radius = self.analysis.radius.max(1.) as f32 * scale;
        let ar = self.analysis.ar;
        let clock_rate = self.analysis.rate();
        let preempt = (if ar <= 5. {
            1800. - 120. * ar
        } else {
            1200. - 150. * (ar - 5.)
        }) / (1000. * clock_rate);
        let window = (199.5 - 10. * self.analysis.od) / (1000. * clock_rate);
        let p = p.with_clip_rect(game);
        for o in self.analysis.play_objects.iter().rev() {
            let target = o.time / clock_rate + self.analysis.offset;
            let end = o.end / clock_rate + self.analysis.offset;
            let delta = target - self.position;
            if delta > preempt || self.position > end.max(target + window) {
                continue;
            }
            let center = xy(o.x, o.y);
            let c = COLORS[o.color % COLORS.len()];
            let judgement = o
                .head_index
                .and_then(|i| self.analysis.judgements.get(&i.to_string()));
            let hit = judgement.map(|j| j.time).unwrap_or(target + window);
            if !self.playing
                && (self.position - hit).abs() < 0.001
                && judgement.is_some_and(|j| !j.miss)
            {
                let i = self.source.points.partition_point(|p| p[0] < hit - 0.00001);
                if let Some(point) = self
                    .source
                    .points
                    .get(i)
                    .filter(|p| (p[0] - hit).abs() < 0.05)
                {
                    let cursor = pointer(point);
                    let error = cursor.distance(center) / scale.max(0.001);
                    let ink = Color32::from_rgb(255, 214, 153);
                    p.circle_stroke(center, radius, Stroke::new(1.5_f32, ink));
                    p.circle_filled(center, 2., ink);
                    p.line_segment([center, cursor], Stroke::new(2_f32, ink));
                    p.text(
                        center - Vec2::new(0., radius + 3.),
                        Align2::CENTER_BOTTOM,
                        format!("{error:.1} px"),
                        FontId::proportional(14.),
                        ink,
                    );
                }
            }
            let head = self.position < hit;
            if o.kind == "spinner" {
                let r = 110. * scale;
                let progress = ((self.position - target) / (end - target).max(0.001)).clamp(0., 1.);
                p.circle_filled(center, r, Color32::from_rgba_unmultiplied(90, 60, 130, 85));
                p.circle_stroke(center, r, Stroke::new(2.0_f32, c));
                let points = (0..=(progress * 70.) as usize)
                    .map(|i| {
                        let angle =
                            i as f32 / 70. * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                        center + Vec2::new(angle.cos(), angle.sin()) * r
                    })
                    .collect();
                p.add(Shape::line(points, Stroke::new(4.0_f32, c)));
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    "SPIN",
                    FontId::proportional(17. * scale),
                    Color32::WHITE,
                );
                continue;
            }
            if o.kind == "slider" && !o.path.is_empty() && self.position <= end {
                let line: Vec<_> = o.path.iter().map(|v| xy(v[0], v[1])).collect();
                p.add(Shape::line(
                    line.clone(),
                    Stroke::new(radius * 2., Color32::from_rgb(241, 230, 252)),
                ));
                for end in [line[0], *line.last().unwrap()] {
                    p.circle_filled(end, radius, Color32::from_rgb(241, 230, 252));
                }
                for end in [line[0], *line.last().unwrap()] {
                    p.circle_filled(end, radius * 0.875, c.gamma_multiply(0.65));
                }
                p.add(Shape::line(
                    line,
                    Stroke::new(radius * 1.75, c.gamma_multiply(0.65)),
                ));
                let tail = o.path.last().unwrap();
                p.circle_stroke(xy(tail[0], tail[1]), radius * 0.85, Stroke::new(1.5_f32, c));
                if self.position >= target && o.span > 0. {
                    let progress =
                        ((self.position - target) * clock_rate / o.span).clamp(0., o.slides as f64);
                    let i = (progress.floor() as u32).min(o.slides.saturating_sub(1));
                    let fraction = if i % 2 == 0 {
                        progress - i as f64
                    } else {
                        1. - (progress - i as f64)
                    };
                    let ball = path_point(&o.path, fraction);
                    let at = xy(ball[0], ball[1]);
                    p.circle(at, radius * 0.72, c, Stroke::new(2.0_f32, Color32::WHITE));
                    p.circle_stroke(at, radius * 1.45, Stroke::new(1.5_f32, c));
                }
            }
            if head {
                p.circle(
                    center,
                    radius,
                    c.gamma_multiply(0.65),
                    Stroke::new(1.8_f32, Color32::WHITE),
                );
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    o.number,
                    FontId::proportional((radius * 0.85).max(10.)),
                    Color32::WHITE,
                );
                if delta > 0. {
                    p.circle_stroke(
                        center,
                        radius * (1. + 2. * (delta / preempt) as f32),
                        Stroke::new(1.4_f32, c),
                    );
                }
            }
        }
        let end = self
            .source
            .points
            .partition_point(|p| p[0] <= self.position + 0.00001);
        let start = self
            .source
            .points
            .partition_point(|p| p[0] < self.position - 0.25);
        if end > start {
            let path = self.source.points[start..end].iter().map(pointer).collect();
            p.add(Shape::line(
                path,
                Stroke::new(2.5_f32, Color32::from_rgb(214, 163, 255)),
            ));
        }
        if end > 0 {
            p.circle(
                pointer(&self.source.points[end - 1]),
                5.,
                Color32::from_rgb(197, 138, 255),
                Stroke::new(1.5_f32, Color32::WHITE),
            );
        }
        for e in self.analysis.errors.iter().filter(|e| {
            accepts(self.filter, &e.kind)
                && e.time <= self.position + 0.04
                && e.time >= self.position - 0.55
        }) {
            if let Some(t) = e.target {
                let target = xy(t[0], t[1]);
                let stroke = Stroke::new(3.0_f32, color(&e.kind));
                if e.kind == "miss" {
                    let size = radius * 0.65;
                    p.line_segment(
                        [target - Vec2::splat(size), target + Vec2::splat(size)],
                        stroke,
                    );
                    p.line_segment(
                        [
                            target + Vec2::new(-size, size),
                            target + Vec2::new(size, -size),
                        ],
                        stroke,
                    );
                } else if (e.time - self.position).abs() < 0.18 {
                    p.circle_stroke(target, radius + 3., stroke);
                    if let Some(c) = e.cursor {
                        p.line_segment([target, xy(c[0], c[1])], stroke);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draws_session_without_native_window() {
        let session = Session {
            version: 1,
            duration: 2.,
            points: vec![[0., 0.5, 0.5, 0.], [1., 0.6, 0.4, 0.]],
            ..Default::default()
        };
        let mut viewer = Viewer::new(&session);
        let context = egui::Context::default();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900., 600.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| viewer.ui(ui));
            },
        );
        assert!(!output.shapes.is_empty());
        assert_eq!(output.viewport_output.len(), 1);
        assert!(output.viewport_output.contains_key(&egui::ViewportId::ROOT));
    }
    #[test]
    fn transport_remains_visible_with_many_errors() {
        let mut session = Session {
            version: 1,
            duration: 50.0,
            ..Default::default()
        };
        session.map_analysis = Some(Analysis {
            title: "Test map".into(),
            errors: (0..500)
                .map(|i| crate::model::Mark {
                    time: i as f64 / 10.0,
                    kind: "late".into(),
                    text: "Timing error".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        let mut viewer = Viewer::new(&session);
        let context = egui::Context::default();
        viewer.seek(43.);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 560.));
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| viewer.ui(ui));
            },
        );
        for needle in [
            "Шкала времени",
            "Воспроизвести",
            "← Аналитика",
            "00:43.0  Позднее",
        ] {
            assert!(
                output.shapes.iter().any(|shape| match &shape.shape {
                    Shape::Text(text) =>
                        text.galley.job.text.contains(needle)
                            && screen.contains_rect(text.visual_bounding_rect())
                            && shape.clip_rect.intersects(text.visual_bounding_rect()),
                    _ => false,
                }),
                "missing {needle}"
            );
        }
    }
}
