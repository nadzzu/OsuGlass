use crate::i18n::tr;
use crate::{
    audio_meter::AudioMeter,
    platform::{self, Game},
    pp_meter::PpMeter,
    tap_meter::{KeyReadout, TapMeter},
};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const HISTORY: usize = 40;
const SAMPLE_TIME: Duration = Duration::from_millis(25);
const TITLE_TIME: f32 = 1.0;
const PP_NAME: &str = "OsuGlass gameplay pp";
const TITLE_NAME: &str = "OsuGlass gameplay title";
const VISUALIZER_NAME: &str = "OsuGlass gameplay visualizer";
const KEYS_NAME: &str = "OsuGlass gameplay keys";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VisualStyle {
    Bars,
    Wave,
    Dots,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrailDirection {
    #[default]
    Auto,
    Up,
    Down,
    Left,
    Right,
}

impl TrailDirection {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => tr("Авто"),
            Self::Up => tr("Вверх"),
            Self::Down => tr("Вниз"),
            Self::Left => tr("Влево"),
            Self::Right => tr("Вправо"),
        }
    }
}

impl VisualStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bars => tr("Столбики"),
            Self::Wave => tr("Волна"),
            Self::Dots => tr("Точки"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlowSettings {
    pub intensity: f32,
    pub radius: f32,
    pub color: [u8; 3],
}

impl Default for GlowSettings {
    fn default() -> Self {
        Self {
            intensity: 30.,
            radius: 5.,
            color: [190, 143, 255],
        }
    }
}

impl GlowSettings {
    fn tint(&self, opacity: f32) -> Color32 {
        let [r, g, b] = self.color;
        let alpha =
            (self.intensity.clamp(0., 100.) / 100. * opacity.clamp(0., 1.) * 255.).round() as u8;
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    }

    fn extent(&self) -> f32 {
        self.radius.clamp(1., 12.)
    }

    pub fn draw(&self, painter: &egui::Painter, rect: Rect, corner: f32, opacity: f32) {
        if self.intensity <= 0. || opacity <= 0. {
            return;
        }
        let width = self.extent().min(rect.width().min(rect.height()) / 3.);
        for (fraction, strength) in [(1.0, 0.13), (0.6, 0.23), (0.25, 0.46)] {
            painter.rect_stroke(
                rect,
                corner,
                Stroke::new(width * fraction, self.tint(opacity * strength)),
                egui::StrokeKind::Inside,
            );
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.add(
            egui::Slider::new(&mut self.intensity, 0.0..=100.)
                .text(tr("Интенсивность"))
                .suffix("%"),
        );
        ui.add_enabled_ui(self.intensity > 0., |ui| {
            ui.add(
                egui::Slider::new(&mut self.radius, 1.0..=12.)
                    .text(tr("Радиус"))
                    .suffix(" px"),
            );
            ui.horizontal(|ui| {
                ui.label(tr("Цвет свечения"));
                ui.color_edit_button_srgb(&mut self.color);
            });
        });
        ui.small(tr("0% полностью отключает свечение."));
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameplaySettings {
    pub glow: GlowSettings,
    pub show_title: bool,
    pub show_pp: bool,
    pub visualizer: bool,
    pub visualizer_vertical: bool,
    pub style: VisualStyle,
    pub color: [u8; 3],
    pub opacity: f32,
    pub width: f32,
    pub height: f32,
    pub sensitivity: f32,
    pub x: f32,
    pub y: f32,
    pub show_keys: bool,
    pub keys_vertical: bool,
    pub show_key_duration: bool,
    pub key_trail_length: f32,
    pub key_trail_color: Option<[u8; 3]>,
    pub key_trail_opacity: Option<f32>,
    pub key_trail_speed: f32,
    pub key_trail_direction: TrailDirection,
    pub show_key_count: bool,
    pub key_opacity: f32,
    pub key_scale: f32,
    pub keys_x: f32,
    pub keys_y: f32,
}

impl Default for GameplaySettings {
    fn default() -> Self {
        Self {
            glow: GlowSettings::default(),
            show_title: true,
            show_pp: true,
            visualizer: true,
            visualizer_vertical: false,
            style: VisualStyle::Bars,
            color: [190, 143, 255],
            opacity: 45.,
            width: 34.,
            height: 72.,
            sensitivity: 1.0,
            x: 50.,
            y: 96.,
            show_keys: true,
            keys_vertical: false,
            show_key_duration: true,
            key_trail_length: 240.,
            key_trail_color: None,
            key_trail_opacity: None,
            key_trail_speed: 1.,
            key_trail_direction: TrailDirection::Auto,
            show_key_count: true,
            key_opacity: 92.,
            key_scale: 1.0,
            keys_x: 50.,
            keys_y: 88.,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MapTitle {
    song: String,
    difficulty: String,
}

fn map_title(window: &str) -> Option<MapTitle> {
    let body = window
        .trim()
        .strip_prefix("osu!")?
        .trim()
        .trim_start_matches(['-', '–', '—', ':'])
        .trim();
    let (song, difficulty) = body.strip_suffix(']')?.rsplit_once('[')?;
    let song = song.trim();
    let difficulty = difficulty.trim();
    if song.is_empty() || difficulty.is_empty() || !body.contains(" - ") {
        return None;
    }
    Some(MapTitle {
        song: song.into(),
        difficulty: difficulty.into(),
    })
}

/// Whether the osu! window title looks like an actively played beatmap
/// (`osu! - Artist - Song [Difficulty]`). The side panels are hidden while a
/// map is running.
pub fn map_playing(window: &str) -> bool {
    map_title(window).is_some()
}

fn smooth(value: f32) -> f32 {
    let t = value.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn title_alpha(seconds: f32) -> f32 {
    smooth((seconds / 0.16).min((TITLE_TIME - seconds) / 0.24))
}

/// Places a `size` box inside `area`; `x` and `y` are percentages of the free
/// travel (0 = top/left edge, 100 = bottom/right edge).
fn place_rect(area: Rect, size: Vec2, x: f32, y: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(
            area.left() + (area.width() - size.x) * x.clamp(0., 100.) / 100.,
            area.top() + (area.height() - size.y) * y.clamp(0., 100.) / 100.,
        ),
        size,
    )
}

/// Converts a drag position back into the `x`/`y` percentages used by
/// [`place_rect`].
fn percent_for(area: Rect, size: Vec2, min: Pos2) -> [f32; 2] {
    let axis = |value: f32, start: f32, span: f32| {
        if span > 0.5 {
            ((value - start) / span * 100.).clamp(0., 100.)
        } else {
            0.
        }
    };
    [
        axis(min.x, area.left(), area.width() - size.x),
        axis(min.y, area.top(), area.height() - size.y),
    ]
}

fn visualizer_rect(area: Rect, settings: &GameplaySettings) -> Rect {
    let percent = settings.width.clamp(10., 100.) / 100.;
    let thickness = settings.height.clamp(20., 180.);
    let size = if settings.visualizer_vertical {
        Vec2::new(
            thickness.min(area.width()),
            (area.height() * percent).max(1.).min(area.height()),
        )
    } else {
        Vec2::new(
            (area.width() * percent).max(1.).min(area.width()),
            thickness.min(area.height()),
        )
    };
    place_rect(area, size, settings.x, settings.y)
}

/// Size of the two-key tap widget at the given scale.
fn key_widget_size(settings: &GameplaySettings) -> Vec2 {
    let scale = settings.key_scale.clamp(0.6, 1.6);
    let rows = settings.show_key_count as u8;
    let key_w = if rows > 0 { 64. } else { 44. } * scale;
    let key_h = (44. + rows as f32 * 16.) * scale;
    let pad = 8. * scale;
    let gap = 8. * scale;
    if settings.keys_vertical {
        Vec2::new(pad * 2. + key_w, pad * 2. + key_h * 2. + gap)
    } else {
        Vec2::new(pad * 2. + key_w * 2. + gap, pad * 2. + key_h)
    }
}

fn keys_rect(area: Rect, settings: &GameplaySettings) -> Rect {
    let size = key_widget_size(settings);
    let size = Vec2::new(size.x.min(area.width()), size.y.min(area.height()));
    place_rect(area, size, settings.keys_x, settings.keys_y)
}

fn trail_layout(area: Rect, widget: Rect, settings: &GameplaySettings) -> (Rect, Vec2, f32) {
    if !settings.show_key_duration {
        return (widget, Vec2::ZERO, 0.);
    }
    let (direction, room) = match settings.key_trail_direction {
        TrailDirection::Up => (Vec2::new(0., -1.), widget.top() - area.top()),
        TrailDirection::Down => (Vec2::new(0., 1.), area.bottom() - widget.bottom()),
        TrailDirection::Left => (Vec2::new(-1., 0.), widget.left() - area.left()),
        TrailDirection::Right => (Vec2::new(1., 0.), area.right() - widget.right()),
        TrailDirection::Auto if settings.keys_vertical => {
            let left = widget.left() - area.left();
            let right = area.right() - widget.right();
            if left >= right {
                (Vec2::new(-1., 0.), left)
            } else {
                (Vec2::new(1., 0.), right)
            }
        }
        TrailDirection::Auto => {
            let above = widget.top() - area.top();
            let below = area.bottom() - widget.bottom();
            if above >= below {
                (Vec2::new(0., -1.), above)
            } else {
                (Vec2::new(0., 1.), below)
            }
        }
    };
    let length = (settings.key_trail_length.clamp(60., 420.) * settings.key_scale.clamp(0.6, 1.6))
        .min(room.max(0.));
    (
        widget.union(widget.translate(direction * length)),
        direction,
        length,
    )
}

#[derive(Clone, Copy, Debug, Default)]
struct TrailSegment {
    length: f32,
    offset: f32,
    opacity: f32,
}

#[derive(Clone, Debug, Default)]
struct HoldTrail {
    active: TrailSegment,
    released: Vec<TrailSegment>,
    count: Option<u32>,
    held: bool,
}

impl HoldTrail {
    fn advance(&mut self, readout: KeyReadout, dt: f32, maximum: f32, scale: f32, speed: f32) {
        let speed = speed.clamp(0.25, 3.);
        let target = (readout.hold_ms as f32 * 0.46 * scale * speed).min(maximum);
        let changed = self.count.is_some_and(|count| count != readout.count);
        if self.held && (!readout.held || changed) {
            let length = if changed {
                self.active.length
            } else {
                self.active.length.max(target)
            };
            if length > 0.5 {
                self.released.push(TrailSegment {
                    length,
                    offset: 0.,
                    opacity: self.active.opacity,
                });
            }
            self.active = TrailSegment::default();
        } else if changed && !readout.held && target > 0.5 {
            self.released.push(TrailSegment {
                length: target,
                offset: 0.,
                opacity: 1.,
            });
        }
        if readout.held {
            self.active.length += (target - self.active.length) * (1. - (-36. * dt).exp());
            self.active.opacity += (1. - self.active.opacity) * (1. - (-48. * dt).exp());
        }
        for segment in &mut self.released {
            segment.offset += dt * 180. * scale * speed;
            segment.opacity *= (-12. * dt).exp();
        }
        self.released
            .retain(|segment| segment.opacity > 0.02 && segment.offset < maximum);
        self.count = Some(readout.count);
        self.held = readout.held;
    }
}

struct TrailView<'a> {
    direction: Vec2,
    maximum: f32,
    trails: &'a [HoldTrail; 2],
}

fn passive_viewport(name: &str, rect: Rect) -> egui::ViewportBuilder {
    super::viewport(name, rect.min, rect.size()).with_mouse_passthrough(true)
}

/// A silent, animated preview using the same geometry and painters as gameplay.
pub fn settings_preview(
    ctx: &egui::Context,
    area: Rect,
    settings: &GameplaySettings,
    keys: [u32; 2],
    visualizer: bool,
    key_widget: bool,
) {
    if area.width() < 100. || area.height() < 100. {
        return;
    }
    let time = ctx.input(|input| input.time) as f32;
    if visualizer && settings.show_pp {
        show_pp(ctx, area, Some(207.), &settings.glow);
    }
    if visualizer && settings.visualizer {
        let history = std::array::from_fn(|i| {
            let phase = time * 5. - i as f32 * 0.43;
            let peak = 0.20 + 0.65 * phase.sin().abs() * (0.65 + 0.35 * (phase * 0.37).cos());
            (peak.powf(0.7) * settings.sensitivity.clamp(0.2, 3.)).clamp(0., 1.)
        });
        show_visualizer(ctx, area, settings, &history);
    }
    if key_widget && settings.show_keys {
        let (window, direction, maximum) = trail_layout(area, keys_rect(area, settings), settings);
        let speed = settings.key_trail_speed.clamp(0.25, 3.);
        let scale = settings.key_scale.clamp(0.6, 1.6);
        let phase = [time.rem_euclid(1.6), (time + 0.8).rem_euclid(1.6)];
        let duration = 0.8;
        let readouts = phase.map(|t| KeyReadout {
            count: (time / 1.6) as u32 + 1,
            hold_ms: (t.min(duration) * 1000.) as u64,
            held: t < duration,
        });
        let press = phase.map(|t| {
            if t < duration {
                smooth(t / 0.08)
            } else {
                1. - smooth((t - duration) / 0.14)
            }
        });
        let trails = std::array::from_fn(|i| {
            let length = (readouts[i].hold_ms as f32 * 0.46 * scale * speed).min(maximum);
            let released = (phase[i] - duration).max(0.);
            HoldTrail {
                active: TrailSegment {
                    length,
                    offset: released * 180. * scale * speed,
                    opacity: if readouts[i].held {
                        smooth(phase[i] / 0.08)
                    } else {
                        (-12. * released).exp()
                    },
                },
                ..Default::default()
            }
        });
        show_keys(
            ctx,
            keys_rect(area, settings),
            window,
            settings,
            keys,
            press,
            readouts,
            TrailView {
                direction,
                maximum,
                trails: &trails,
            },
        );
    }
}

fn pp_rect(area: Rect) -> Rect {
    let width = 250f32.min(area.width());
    Rect::from_min_size(
        Pos2::new(area.center().x - width / 2., area.top()),
        Vec2::new(width, 46.),
    )
}

fn pp_outline(rect: Rect) -> Vec<Pos2> {
    let width = rect.width();
    let height = rect.height();
    // A mirrored pair of cubic curves joins the sides to the flat bottom tangentially.
    let curve: [Vec2; 25] = std::array::from_fn(|i| {
        let t = i as f32 / 24.;
        let u = 1. - t;
        let x = 2. * u * u * u + 3. * 10. * u * u * t + 3. * 14. * u * t * t + 38. * t * t * t;
        let y = 1. * u * u * u
            + 3. * height * 0.62 * u * u * t
            + 3. * (height - 4.) * u * t * t
            + (height - 4.) * t * t * t;
        Vec2::new(x * (width / 250.), y)
    });
    let mut outline = Vec::with_capacity(curve.len() * 2);
    outline.extend(curve.iter().map(|p| rect.min + Vec2::new(width - p.x, p.y)));
    outline.extend(curve.iter().rev().map(|p| rect.min + *p));
    outline
}

fn draw_pp(painter: &egui::Painter, rect: Rect, value: Option<f32>, glow: &GlowSettings) {
    let points = pp_outline(rect);
    painter.add(Shape::convex_polygon(
        points.clone(),
        Color32::from_rgba_unmultiplied(35, 22, 57, 178),
        Stroke::NONE,
    ));
    if glow.intensity > 0. {
        for (fraction, strength) in [(1.0, 0.20), (0.5, 0.45)] {
            painter.add(Shape::closed_line(
                points.clone(),
                Stroke::new(glow.extent() * fraction, glow.tint(strength)),
            ));
        }
    }
    painter.add(Shape::closed_line(
        points,
        Stroke::new(1.3_f32, Color32::from_rgba_unmultiplied(225, 194, 255, 220)),
    ));
    let label = value.map_or_else(|| "— pp".to_owned(), |pp| format!("{pp:.0} pp"));
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(26.),
        Color32::from_rgb(248, 239, 255),
    );
}

fn show_pp(ctx: &egui::Context, area: Rect, value: Option<f32>, glow: &GlowSettings) {
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(PP_NAME),
        passive_viewport(PP_NAME, pp_rect(area)),
        |ctx, _| {
            draw_pp(
                &ctx.layer_painter(egui::LayerId::background()),
                ctx.screen_rect(),
                value,
                glow,
            )
        },
    );
    platform::nonactivating(PP_NAME);
}

fn show_visualizer(
    ctx: &egui::Context,
    area: Rect,
    settings: &GameplaySettings,
    history: &[f32; HISTORY],
) {
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(VISUALIZER_NAME),
        passive_viewport(VISUALIZER_NAME, visualizer_rect(area, settings)),
        |ctx, _| {
            draw_visualizer(
                &ctx.layer_painter(egui::LayerId::background()),
                ctx.screen_rect().shrink(2.),
                settings,
                history,
            );
        },
    );
    platform::nonactivating(VISUALIZER_NAME);
}

fn show_keys(
    ctx: &egui::Context,
    rect: Rect,
    window: Rect,
    settings: &GameplaySettings,
    keys: [u32; 2],
    press: [f32; 2],
    readouts: [KeyReadout; 2],
    trails: TrailView<'_>,
) {
    if rect.width() < 24. || rect.height() < 14. {
        return;
    }
    let labels = keys.map(platform::key_name);
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(KEYS_NAME),
        passive_viewport(KEYS_NAME, window),
        |ctx, _| {
            draw_keys(
                &ctx.layer_painter(egui::LayerId::background()),
                rect.translate(-window.min.to_vec2()).shrink(1.),
                settings,
                &labels,
                press,
                readouts,
                Some(TrailView {
                    direction: trails.direction,
                    maximum: trails.maximum,
                    trails: trails.trails,
                }),
            );
        },
    );
    platform::nonactivating(KEYS_NAME);
}

pub struct GameplayHud {
    map: Option<MapTitle>,
    started: Instant,
    next_sample: Instant,
    level: f32,
    history: [f32; HISTORY],
    press: [f32; 2],
    meter: Option<AudioMeter>,
    pp_meter: Option<PpMeter>,
    tap_meter: Option<TapMeter>,
    trails: [HoldTrail; 2],
}

impl Default for GameplayHud {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            map: None,
            started: now,
            next_sample: now,
            level: 0.,
            history: [0.; HISTORY],
            press: [0.; 2],
            meter: None,
            pp_meter: None,
            tap_meter: None,
            trails: std::array::from_fn(|_| HoldTrail::default()),
        }
    }
}

impl GameplayHud {
    fn silence_visualizer(&mut self) {
        if let Some(meter) = &self.meter {
            meter.target(0);
        }
        self.history.fill(0.);
        self.level = 0.;
    }
    fn set_idle(&mut self) {
        self.pp_meter = None;
        self.silence_visualizer();
        self.press = [0.; 2];
        self.trails = std::array::from_fn(|_| HoldTrail::default());
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        game: Option<&Game>,
        shown: bool,
        tap_keys: [u32; 2],
        keys: [bool; 2],
        settings: &GameplaySettings,
    ) {
        let Some(game) = game else {
            self.set_idle();
            if let Some(meter) = &self.tap_meter {
                meter.update(None, false);
            }
            return;
        };
        let Some(title) = map_title(&game.title) else {
            self.set_idle();
            self.map = None;
            if let Some(meter) = &self.tap_meter {
                meter.update(None, true);
            }
            return;
        };
        let now = Instant::now();
        let new_map = self.map.as_ref() != Some(&title);
        if new_map {
            self.set_idle();
            self.map = Some(title.clone());
            self.started = now;
            self.next_sample = now;
        }
        let readouts =
            if settings.show_keys && (settings.show_key_duration || settings.show_key_count) {
                self.tap_meter
                    .get_or_insert_with(TapMeter::new)
                    .update(Some((game.hwnd, tap_keys)), new_map)
            } else {
                if let Some(meter) = &self.tap_meter {
                    meter.update(None, new_map);
                }
                [KeyReadout::default(); 2]
            };
        if !shown {
            self.set_idle();
            return;
        }
        let keys = if platform::is_foreground(game.hwnd) {
            keys
        } else {
            [false; 2]
        };
        let scale = ctx.pixels_per_point().max(0.5);
        let [x, y, right, bottom] = game.rect;
        let area = Rect::from_min_max(
            Pos2::new(x as f32 / scale, y as f32 / scale),
            Pos2::new(right as f32 / scale, bottom as f32 / scale),
        );
        if area.width() < 100. || area.height() < 100. {
            return;
        }
        if settings.show_pp {
            let value = self.pp_meter.get_or_insert_with(PpMeter::new).value();
            show_pp(ctx, area, value, &settings.glow);
        } else {
            self.pp_meter = None;
        }
        let dt = ctx.input(|input| input.stable_dt).clamp(0., 0.1);
        let visual = visualizer_rect(area, settings);
        if settings.visualizer {
            let meter = self.meter.get_or_insert_with(AudioMeter::new);
            meter.target(game.pid);
            let peak =
                (meter.level().powf(0.7) * settings.sensitivity.clamp(0.2, 3.)).clamp(0., 1.);
            let speed = if peak > self.level { 36.0 } else { 14.0 };
            self.level += (peak - self.level) * (1. - (-speed * dt).exp());
            if now >= self.next_sample {
                self.history.rotate_left(1);
                self.history[HISTORY - 1] = self.level;
                self.next_sample = now + SAMPLE_TIME;
            }
            let phase = 1.
                - self
                    .next_sample
                    .saturating_duration_since(now)
                    .as_secs_f32()
                    / SAMPLE_TIME.as_secs_f32();
            let displayed = std::array::from_fn(|i| {
                let previous = self.history[i.saturating_sub(1)];
                previous + (self.history[i] - previous) * phase.clamp(0., 1.)
            });
            show_visualizer(ctx, area, settings, &displayed);
        } else {
            self.silence_visualizer();
        }

        if settings.show_keys {
            let target = [keys[0] as u8 as f32, keys[1] as u8 as f32];
            for i in 0..2 {
                let speed = if target[i] > self.press[i] { 34. } else { 16. };
                self.press[i] += (target[i] - self.press[i]) * (1. - (-speed * dt).exp());
                if (self.press[i] - target[i]).abs() < 0.004 {
                    self.press[i] = target[i];
                }
            }
            let rect = keys_rect(area, settings);
            let (window, direction, maximum) = trail_layout(area, rect, settings);
            if settings.show_key_duration {
                for i in 0..2 {
                    self.trails[i].advance(
                        readouts[i],
                        dt,
                        maximum,
                        settings.key_scale.clamp(0.6, 1.6),
                        settings.key_trail_speed,
                    );
                }
            } else {
                self.trails = std::array::from_fn(|_| HoldTrail::default());
            }
            show_keys(
                ctx,
                rect,
                window,
                settings,
                tap_keys,
                self.press,
                readouts,
                TrailView {
                    direction,
                    maximum,
                    trails: &self.trails,
                },
            );
        } else {
            self.press = [0.; 2];
        }

        let elapsed = self.started.elapsed().as_secs_f32();
        if settings.show_title && elapsed < TITLE_TIME {
            let size = Vec2::new((area.width() * 0.68).min(520.), 78.);
            let mut panel = Rect::from_min_size(
                Pos2::new(area.center().x - size.x / 2., area.bottom() - size.y - 24.),
                size,
            );
            if settings.visualizer && panel.intersects(visual) {
                panel = panel.translate(Vec2::new(
                    0.,
                    (visual.top() - 10. - panel.bottom()).max(area.top() - panel.top() + 8.),
                ));
            }
            if settings.show_keys {
                let keys_box = keys_rect(area, settings);
                if panel.intersects(keys_box) {
                    panel = panel.translate(Vec2::new(
                        0.,
                        (keys_box.top() - 10. - panel.bottom()).max(area.top() - panel.top() + 8.),
                    ));
                }
            }
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of(TITLE_NAME),
                passive_viewport(TITLE_NAME, panel),
                |ctx, _| {
                    draw_title(ctx, &title, title_alpha(elapsed), &settings.glow);
                },
            );
            platform::nonactivating(TITLE_NAME);
        }
    }
}

fn draw_title(ctx: &egui::Context, title: &MapTitle, alpha: f32, glow: &GlowSettings) {
    let bounds = ctx.screen_rect().shrink(2.);
    let rect = Rect::from_center_size(
        bounds.center() + Vec2::new(0., 8. * (1. - alpha)),
        bounds.size() * (0.82 + 0.18 * alpha),
    );
    let painter = ctx.layer_painter(egui::LayerId::background());
    painter.rect_filled(
        rect,
        22,
        Color32::from_rgba_unmultiplied(54, 31, 90, (210. * alpha) as u8),
    );
    glow.draw(&painter, rect, 22., alpha);
    painter.rect_stroke(
        rect,
        22,
        Stroke::new(
            1_f32,
            Color32::from_rgba_unmultiplied(224, 198, 255, (160. * alpha) as u8),
        ),
        egui::StrokeKind::Inside,
    );
    for (text, size, y, rgb) in [
        (&title.song, 18., -11., [255, 249, 255]),
        (&title.difficulty, 13., 13., [217, 179, 255]),
    ] {
        let color = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (255. * alpha) as u8);
        let mut layout = egui::text::LayoutJob::simple(
            text.clone(),
            FontId::proportional(size),
            color,
            (rect.width() - 34.).max(1.),
        );
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        let galley = painter.layout_job(layout);
        painter.galley(
            rect.center() + Vec2::new(-galley.size().x / 2., y - galley.size().y / 2.),
            galley,
            color,
        );
    }
}

fn draw_visualizer(
    painter: &egui::Painter,
    rect: Rect,
    settings: &GameplaySettings,
    history: &[f32; HISTORY],
) {
    let [r, g, b] = settings.color;
    let opacity = settings.opacity.clamp(0., 100.) / 100.;
    let color = Color32::from_rgba_unmultiplied(r, g, b, (opacity * 255.) as u8);
    let soft = settings.glow.tint(opacity * 0.85);
    let glow_radius = settings.glow.extent() * 0.6;
    let vertical = settings.visualizer_vertical;
    let step = if vertical {
        rect.height()
    } else {
        rect.width()
    } / HISTORY as f32;
    let half = ((if vertical {
        rect.width()
    } else {
        rect.height()
    }) / 2.
        - 3.)
        .max(0.);
    let point = |index: usize, value: f32| {
        let along = (index as f32 + 0.5) * step;
        if vertical {
            Pos2::new(rect.center().x + value * half, rect.top() + along)
        } else {
            Pos2::new(rect.left() + along, rect.center().y - value * half)
        }
    };
    match settings.style {
        VisualStyle::Bars => {
            for (index, value) in history.iter().enumerate() {
                let height = 2.0 + value * half * 2.;
                let width = (step * 0.64).max(1.);
                let bar = Rect::from_center_size(
                    point(index, 0.),
                    if vertical {
                        Vec2::new(height, width)
                    } else {
                        Vec2::new(width, height)
                    },
                );
                if settings.glow.intensity > 0. {
                    painter.rect_filled(bar.expand(glow_radius), 4, soft);
                }
                painter.rect_filled(bar, 4, color);
            }
        }
        VisualStyle::Wave => {
            for sign in [-1., 1.] {
                let points: Vec<_> = history
                    .iter()
                    .enumerate()
                    .map(|(i, v)| point(i, sign * v))
                    .collect();
                if settings.glow.intensity > 0. {
                    painter.add(Shape::line(
                        points.clone(),
                        Stroke::new(2. + glow_radius * 2., soft),
                    ));
                }
                painter.add(Shape::line(points, Stroke::new(2_f32, color)));
            }
        }
        VisualStyle::Dots => {
            for (index, value) in history.iter().enumerate() {
                let radius = 1.5 + value * (step * 0.4).min(5.);
                if settings.glow.intensity > 0. {
                    painter.circle_filled(point(index, *value), radius + glow_radius, soft);
                }
                painter.circle_filled(point(index, *value), radius, color);
            }
        }
    }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn rgba(rgb: [f32; 3], alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        rgb[0].round().clamp(0., 255.) as u8,
        rgb[1].round().clamp(0., 255.) as u8,
        rgb[2].round().clamp(0., 255.) as u8,
        (alpha.clamp(0., 1.) * 255.).round() as u8,
    )
}

/// Draws the two-key tap widget. `press` is the smoothed pressed amount per
/// key (`0.0` released, `1.0` fully held).
fn draw_keys(
    painter: &egui::Painter,
    rect: Rect,
    settings: &GameplaySettings,
    labels: &[String; 2],
    press: [f32; 2],
    readouts: [KeyReadout; 2],
    trails: Option<TrailView<'_>>,
) {
    if rect.width() < 12. || rect.height() < 8. {
        return;
    }
    let opacity = settings.key_opacity.clamp(0., 100.) / 100.;
    if opacity <= 0.001 {
        return;
    }
    let [r, g, b] = settings.color;
    let accent = [r as f32, g as f32, b as f32];
    let base = [92., 60., 136.];
    let panel_rgb = [36., 20., 62.];
    let edge = [232., 214., 255.];
    let text_idle = [246., 238., 255.];
    let luminance = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
    let text_pressed = if luminance > 130. {
        [32., 16., 52.]
    } else {
        [255., 255., 255.]
    };
    let cross = if settings.keys_vertical {
        rect.width()
    } else {
        rect.height()
    };
    let radius = cross * 0.26;
    painter.rect_filled(rect, radius, rgba(panel_rgb, 0.50 * opacity));
    settings.glow.draw(painter, rect, radius, opacity);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new((cross * 0.025).max(1.0_f32), rgba(edge, 0.40 * opacity)),
        egui::StrokeKind::Inside,
    );
    let pad = cross * 0.13;
    let gap = cross * 0.13;
    let (key_w, key_h) = if settings.keys_vertical {
        (
            rect.width() - 2. * pad,
            (rect.height() - 2. * pad - gap) / 2.,
        )
    } else {
        (
            (rect.width() - 2. * pad - gap) / 2.,
            rect.height() - 2. * pad,
        )
    };
    if key_w <= 2. || key_h <= 2. {
        return;
    }
    let key_radius = key_h * 0.22;
    let key_rects: [Rect; 2] = std::array::from_fn(|i| {
        let t = press[i].clamp(0., 1.);
        let left = rect.left()
            + pad
            + if settings.keys_vertical {
                0.
            } else {
                i as f32 * (key_w + gap)
            };
        let top = rect.top()
            + pad
            + key_h * 0.035 * t
            + if settings.keys_vertical {
                i as f32 * (key_h + gap)
            } else {
                0.
            };
        Rect::from_min_size(
            Pos2::new(left, top),
            Vec2::new(key_w, key_h - key_h * 0.035 * t),
        )
    });
    if settings.show_key_duration {
        if let Some(view) = &trails {
            let trail_color = settings
                .key_trail_color
                .unwrap_or(settings.color)
                .map(|v| v as f32);
            let trail_opacity = settings
                .key_trail_opacity
                .unwrap_or(settings.key_opacity * 0.75)
                .clamp(0., 100.)
                / 100.;
            for i in 0..2 {
                draw_hold_trails(
                    painter,
                    key_rects[i],
                    &view.trails[i],
                    view.direction,
                    view.maximum,
                    trail_color,
                    trail_opacity,
                    &settings.glow,
                );
            }
        }
    }
    for i in 0..2 {
        let t = press[i].clamp(0., 1.);
        let key_rect = key_rects[i];
        if t > 0.01 && settings.glow.intensity > 0. {
            painter.rect_filled(
                key_rect.expand(settings.glow.extent() * t),
                key_radius * 1.15,
                settings.glow.tint(t * opacity),
            );
        }
        painter.rect_filled(
            key_rect,
            key_radius,
            rgba(mix(base, accent, t), (0.50 + 0.40 * t) * opacity),
        );
        settings
            .glow
            .draw(painter, key_rect, key_radius, opacity * (0.50 + 0.50 * t));
        painter.rect_stroke(
            key_rect,
            key_radius,
            Stroke::new(
                (key_h * 0.035).max(1.0_f32),
                rgba(
                    mix([224., 204., 250.], [255., 255., 255.], t),
                    (0.46 + 0.44 * t) * opacity,
                ),
            ),
            egui::StrokeKind::Inside,
        );
        let rows = settings.show_key_count as u8;
        let line = if rows == 0 {
            key_rect.height()
        } else {
            key_rect.height() / (rows as f32 + 1.4)
        };
        let mut y = key_rect.center().y - rows as f32 * line / 2.;
        let color = rgba(mix(text_idle, text_pressed, t), (0.85 + 0.08 * t) * opacity);
        let mut draw_line = |text: &str, factor: f32| {
            let len = text.chars().count().max(1) as f32;
            let size = (line * factor).min(key_w * 0.86 / (len * 0.62)).max(4.);
            painter.text(
                Pos2::new(key_rect.center().x, y),
                egui::Align2::CENTER_CENTER,
                text,
                FontId::proportional(size),
                color,
            );
            y += line;
        };
        draw_line(&labels[i], if rows == 0 { 0.46 } else { 0.78 });
        if settings.show_key_count {
            draw_line(&format!("×{}", readouts[i].count), 0.60);
        }
    }
}

fn draw_hold_trails(
    painter: &egui::Painter,
    key: Rect,
    trail: &HoldTrail,
    direction: Vec2,
    maximum: f32,
    accent: [f32; 3],
    opacity: f32,
    glow: &GlowSettings,
) {
    let vertical = direction.y != 0.;
    let thickness = if vertical { key.width() } else { key.height() } * 0.68;
    let origin = if vertical {
        Pos2::new(
            key.center().x,
            if direction.y < 0. {
                key.top()
            } else {
                key.bottom()
            },
        )
    } else {
        Pos2::new(
            if direction.x < 0. {
                key.left()
            } else {
                key.right()
            },
            key.center().y,
        )
    };
    for segment in trail.released.iter().chain(std::iter::once(&trail.active)) {
        let length = segment.length.min((maximum - segment.offset).max(0.));
        let alpha = segment.opacity * opacity;
        if length <= 0.5 || alpha <= 0.01 {
            continue;
        }
        let center = origin + direction * (segment.offset + length / 2.);
        let size = if vertical {
            Vec2::new(thickness, length)
        } else {
            Vec2::new(length, thickness)
        };
        let rect = Rect::from_center_size(center, size);
        let radius = thickness.min(length) * 0.45;
        if glow.intensity > 0. {
            painter.rect_filled(
                rect.expand(glow.extent() * 0.4),
                radius,
                glow.tint(alpha * 0.72),
            );
        }
        painter.rect_filled(rect, radius, rgba(accent, alpha));
    }
}

fn visualizer_marker(area: Rect, settings: &GameplaySettings, screen: [f32; 2]) -> Vec2 {
    let percent = settings.width.clamp(10., 100.) / 100.;
    let thickness = settings.height.clamp(20., 180.);
    if settings.visualizer_vertical {
        Vec2::new(
            (thickness / screen[0].max(1.) * area.width()).clamp(16., 44.),
            (area.height() * percent).clamp(36., area.height()),
        )
    } else {
        Vec2::new(
            (area.width() * percent).clamp(36., area.width()),
            (thickness / screen[1].max(1.) * area.height()).clamp(16., 44.),
        )
    }
}

fn keys_marker(settings: &GameplaySettings) -> Vec2 {
    let size = key_widget_size(settings);
    size * (78. / size.x.max(size.y)).min(0.65)
}

/// Mini-map size of one of the vertical side buttons (54×214 on screen).
fn side_marker(area: Rect, horizontal: bool) -> Vec2 {
    let height = (area.height() * 0.34).clamp(34., 66.);
    let width = (height * 54. / 214.).max(16.);
    if horizontal {
        Vec2::new(height, width)
    } else {
        Vec2::new(width, height)
    }
}

fn draw_side_marker(painter: &egui::Painter, rect: Rect, label: &str, active: bool) {
    let radius = rect.width().min(rect.height()) * 0.5;
    let body = if active {
        [146., 104., 210.]
    } else {
        [108., 74., 164.]
    };
    painter.rect_filled(rect, radius, rgba(body, 0.94));
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, rgba([236., 222., 255.], 0.72)),
        egui::StrokeKind::Inside,
    );
    let size = (rect.width().min(rect.height()) * 0.58).clamp(8., 15.);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(size),
        Color32::from_rgb(250, 244, 255),
    );
}

/// Interactive mini-map of the screen for placing the overlay widgets: the
/// two side buttons (`buttons[i] = [x%, y%]`), the audio visualizer and the
/// key tap overlay. Dragging a marker updates the corresponding percentages.
fn placement_ui(
    ui: &mut egui::Ui,
    settings: &mut GameplaySettings,
    buttons: &mut [[f32; 2]; 2],
    horizontal: [bool; 2],
    keys: [u32; 2],
    screen: [f32; 2],
) {
    let width = ui.available_width().max(120.);
    let aspect = (screen[1] / screen[0].max(1.)).clamp(0.45, 0.85);
    let height = (width * aspect).clamp(120., 230.);
    let (area, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 14, Color32::from_rgba_unmultiplied(20, 11, 36, 185));
    painter.rect_stroke(
        area,
        14,
        Stroke::new(1.0_f32, Color32::from_white_alpha(45)),
        egui::StrokeKind::Inside,
    );
    let outline = Stroke::new(1.5_f32, Color32::from_white_alpha(150));

    // Side buttons: Analytics (with the settings gear below it) and Maps.
    let side_labels = [tr("А"), tr("К")];
    let side_tips = [
        tr("Кнопка «Аналитика» (вместе с кнопкой настроек) — перетащите мышью"),
        tr("Кнопка «Карты» — перетащите мышью"),
    ];
    for i in 0..2 {
        let side_size = side_marker(area, horizontal[i]);
        let rect = place_rect(area, side_size, buttons[i][0], buttons[i][1]);
        let response = ui
            .interact(rect, ui.id().with(("place-side", i)), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(side_tips[i]);
        if response.dragged() {
            buttons[i] = percent_for(area, side_size, rect.min + response.drag_delta());
        }
        let shown = place_rect(area, side_size, buttons[i][0], buttons[i][1]);
        let active = response.hovered() || response.dragged();
        draw_side_marker(&painter, shown, side_labels[i], active);
        if i == 0 && shown.bottom() + 11. <= area.bottom() {
            // The settings gear follows the Analytics button on the real screen.
            let gear = Pos2::new(shown.center().x, shown.bottom() + 5.5);
            painter.circle_filled(gear, 3.6, rgba([156., 118., 214.], 0.95));
            painter.circle_stroke(
                gear,
                3.6,
                Stroke::new(0.8_f32, rgba([236., 222., 255.], 0.7)),
            );
        }
        if active {
            painter.rect_stroke(
                shown.expand(2.),
                shown.width().min(shown.height()) * 0.5 + 2.,
                outline,
                egui::StrokeKind::Inside,
            );
        }
    }

    if settings.visualizer {
        let marker = visualizer_marker(area, settings, screen);
        let rect = place_rect(area, marker, settings.x, settings.y);
        let response = ui
            .interact(rect, ui.id().with("place-visualizer"), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(tr("Звуковой визуализатор — перетащите мышью"));
        if response.dragged() {
            let [x, y] = percent_for(area, marker, rect.min + response.drag_delta());
            settings.x = x;
            settings.y = y;
        }
        let shown = place_rect(area, marker, settings.x, settings.y);
        painter.rect_stroke(
            shown,
            6,
            Stroke::new(1.0_f32, Color32::from_white_alpha(55)),
            egui::StrokeKind::Inside,
        );
        let demo = std::array::from_fn(|i| 0.25 + ((i as f32 * 0.65).sin().abs() * 0.62));
        draw_visualizer(&painter, shown.shrink(2.), settings, &demo);
        if response.hovered() || response.dragged() {
            painter.rect_stroke(shown.expand(2.), 7, outline, egui::StrokeKind::Inside);
        }
    }
    if settings.show_keys {
        let marker = keys_marker(settings);
        let rect = place_rect(area, marker, settings.keys_x, settings.keys_y);
        let response = ui
            .interact(rect, ui.id().with("place-keys"), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(tr("Визуализация нажатий — перетащите мышью"));
        if response.dragged() {
            let [x, y] = percent_for(area, marker, rect.min + response.drag_delta());
            settings.keys_x = x;
            settings.keys_y = y;
        }
        let shown = place_rect(area, marker, settings.keys_x, settings.keys_y);
        let labels = keys.map(platform::key_name);
        draw_keys(
            &painter,
            shown,
            settings,
            &labels,
            [0., 0.],
            [KeyReadout::default(); 2],
            None,
        );
        if response.hovered() || response.dragged() {
            painter.rect_stroke(shown.expand(2.), 10, outline, egui::StrokeKind::Inside);
        }
    }
}

pub fn visualizer_settings_ui(ui: &mut egui::Ui, settings: &mut GameplaySettings) {
    ui.strong(tr("Во время игры"));
    ui.checkbox(&mut settings.show_title, tr("Название карты внизу экрана"));
    ui.checkbox(&mut settings.show_pp, tr("Показывать счётчик PP"));
    if settings.show_pp {
        ui.small(tr("Для живого PP запустите tosu (локальный порт 24050)."));
        ui.hyperlink_to(
            tr("Скачать tosu"),
            "https://github.com/tosuapp/tosu/releases",
        );
    }
    ui.checkbox(&mut settings.visualizer, tr("Звуковой визуализатор"));
    ui.add_enabled_ui(settings.visualizer, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut settings.visualizer_vertical,
                false,
                tr("Горизонтально"),
            );
            ui.selectable_value(&mut settings.visualizer_vertical, true, tr("Вертикально"));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Стиль"));
            egui::ComboBox::from_id_salt("visualizer-style")
                .selected_text(settings.style.label())
                .show_ui(ui, |ui| {
                    for style in [VisualStyle::Bars, VisualStyle::Wave, VisualStyle::Dots] {
                        ui.selectable_value(&mut settings.style, style, style.label());
                    }
                });
            ui.color_edit_button_srgb(&mut settings.color);
        });
        ui.add(egui::Slider::new(&mut settings.opacity, 5.0..=100.).text(tr("Прозрачность")));
        ui.add(egui::Slider::new(&mut settings.width, 10.0..=80.).text(
            if settings.visualizer_vertical {
                tr("Высота (%)")
            } else {
                tr("Ширина (%)")
            },
        ));
        ui.add(egui::Slider::new(&mut settings.height, 20.0..=180.).text(
            if settings.visualizer_vertical {
                tr("Ширина")
            } else {
                tr("Высота")
            },
        ));
        ui.add(egui::Slider::new(&mut settings.sensitivity, 0.2..=3.).text(tr("Чувствительность")));
        ui.add(egui::Slider::new(&mut settings.x, 0.0..=100.).text(tr("Положение X")));
        ui.add(egui::Slider::new(&mut settings.y, 0.0..=100.).text(tr("Положение Y")));
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width(),
                if settings.visualizer_vertical {
                    150.
                } else {
                    64.
                },
            ),
            egui::Sense::hover(),
        );
        let rect = if settings.visualizer_vertical {
            Rect::from_center_size(rect.center(), Vec2::new(64., rect.height()))
        } else {
            rect
        };
        let demo = std::array::from_fn(|i| 0.25 + ((i as f32 * 0.65).sin().abs() * 0.62));
        draw_visualizer(ui.painter(), rect.shrink(4.), settings, &demo);
    });
}

pub fn keys_settings_ui(
    ui: &mut egui::Ui,
    settings: &mut GameplaySettings,
    keys: [u32; 2],
    screen: [f32; 2],
) {
    ui.checkbox(&mut settings.show_keys, tr("Визуализация нажатий клавиш"));
    ui.add_enabled_ui(settings.show_keys, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut settings.keys_vertical, false, tr("Горизонтально"));
            ui.selectable_value(&mut settings.keys_vertical, true, tr("Вертикально"));
        });
        ui.checkbox(
            &mut settings.show_key_duration,
            tr("Полоски удержания клавиш"),
        );
        ui.add_enabled_ui(settings.show_key_duration, |ui| {
            ui.add(
                egui::Slider::new(&mut settings.key_trail_length, 60.0..=420.)
                    .text(tr("Длина линий"))
                    .suffix(" px"),
            );
            let mut transparency = 100.
                - settings
                    .key_trail_opacity
                    .unwrap_or(settings.key_opacity * 0.75);
            if ui
                .add(
                    egui::Slider::new(&mut transparency, 0.0..=100.)
                        .text(tr("Прозрачность линий"))
                        .suffix("%"),
                )
                .on_hover_text(tr("0% — полностью видимые линии, 100% — невидимые"))
                .changed()
            {
                settings.key_trail_opacity = Some(100. - transparency);
            }

            ui.horizontal(|ui| {
                ui.label(tr("Цвет полосок"));
                let mut color = settings.key_trail_color.unwrap_or(settings.color);
                if ui.color_edit_button_srgb(&mut color).changed() {
                    settings.key_trail_color = Some(color);
                }
            });
            ui.add(
                egui::Slider::new(&mut settings.key_trail_speed, 0.25..=3.)
                    .text(tr("Скорость полосок"))
                    .suffix("×"),
            );
            ui.horizontal(|ui| {
                ui.label(tr("Направление"));
                egui::ComboBox::from_id_salt("trail-direction")
                    .selected_text(settings.key_trail_direction.label())
                    .show_ui(ui, |ui| {
                        for direction in [
                            TrailDirection::Auto,
                            TrailDirection::Up,
                            TrailDirection::Down,
                            TrailDirection::Left,
                            TrailDirection::Right,
                        ] {
                            ui.selectable_value(
                                &mut settings.key_trail_direction,
                                direction,
                                direction.label(),
                            );
                        }
                    });
            });
        });
        ui.checkbox(
            &mut settings.show_key_count,
            tr("Количество нажатий каждой клавиши"),
        );
        let labels = keys.map(platform::key_name);
        let size = key_widget_size(settings);
        let screen_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(screen[0], screen[1]));
        let (_, direction, _) =
            trail_layout(screen_rect, keys_rect(screen_rect, settings), settings);
        let preview_length = if settings.show_key_duration {
            let length = (settings.key_trail_length * 0.25).min(100.);
            if direction.x != 0. {
                length.min((ui.available_width() - size.x - 8.).max(0.))
            } else {
                length
            }
        } else {
            0.
        };
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width(),
                size.y
                    + 8.
                    + if direction.x != 0. {
                        0.
                    } else {
                        preview_length
                    },
            ),
            egui::Sense::hover(),
        );
        let widget = Rect::from_center_size(
            rect.center() - direction * (preview_length / 2.),
            size.min(rect.size()),
        );
        let press = std::array::from_fn(|i| {
            ui.ctx().animate_bool_with_time(
                ui.id().with(("key-preview", i)),
                platform::held(keys[i]),
                0.08,
            )
        });
        let preview_trails = std::array::from_fn(|i| HoldTrail {
            active: TrailSegment {
                length: preview_length * (0.45 + i as f32 * 0.35),
                opacity: 1.,
                offset: 0.,
            },
            ..Default::default()
        });
        draw_keys(
            ui.painter(),
            widget,
            settings,
            &labels,
            press,
            [
                KeyReadout {
                    count: 25,
                    hold_ms: 76,
                    held: true,
                },
                KeyReadout {
                    count: 31,
                    hold_ms: 94,
                    held: true,
                },
            ],
            Some(TrailView {
                direction,
                maximum: preview_length,
                trails: &preview_trails,
            }),
        );
        ui.add(egui::Slider::new(&mut settings.key_opacity, 10.0..=100.).text(tr("Прозрачность")));
        ui.add(egui::Slider::new(&mut settings.key_scale, 0.6..=1.6).text(tr("Размер")));
        ui.add(egui::Slider::new(&mut settings.keys_x, 0.0..=100.).text(tr("Положение X")));
        ui.add(egui::Slider::new(&mut settings.keys_y, 0.0..=100.).text(tr("Положение Y")));
    });
}

pub fn placement_settings_ui(
    ui: &mut egui::Ui,
    settings: &mut GameplaySettings,
    buttons: &mut [[f32; 2]; 2],
    horizontal: [bool; 2],
    keys: [u32; 2],
    screen: [f32; 2],
) {
    ui.strong(tr("Перемещение по экрану"));
    ui.small(
        tr("Перетащите кнопки, клавиши и визуализатор мышью по мини-карте или задайте положение ползунками."),
    );
    placement_ui(ui, settings, buttons, horizontal, keys, screen);
    if ui.small_button(tr("Сбросить положение")).clicked() {
        let defaults = GameplaySettings::default();
        settings.x = defaults.x;
        settings.y = defaults.y;
        settings.keys_x = defaults.keys_x;
        settings.keys_y = defaults.keys_y;
        *buttons = [[0., 50.], [100., 50.]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn map_title_and_animation() {
        assert_eq!(
            map_title("osu! - Artist - Song [Insane]"),
            Some(MapTitle {
                song: "Artist - Song".into(),
                difficulty: "Insane".into()
            })
        );
        assert!(map_title("osu!").is_none());
        assert!(map_title("osu! - Artist - Song").is_none());
        assert_eq!(title_alpha(0.), 0.);
        assert_eq!(title_alpha(0.5), 1.);
        assert_eq!(title_alpha(1.), 0.);
        assert!(map_playing("osu! - Artist - Song [Insane]"));
        assert!(map_playing(
            "osu!  - MAX MAXIMIZER vs. DJ TOTTO - Rebellio [OUTRAGE]"
        ));
        assert!(!map_playing("osu!"));
        assert!(!map_playing("osu! - Artist - Song"));
        assert!(!map_playing("osu!lazer"));
    }
    #[test]
    fn visualizer_stays_inside_game() {
        let area = Rect::from_min_size(Pos2::new(140., 50.), Vec2::new(800., 500.));
        let mut settings = GameplaySettings::default();
        settings.x = 100.;
        settings.y = 100.;
        let rect = visualizer_rect(area, &settings);
        assert!(area.contains_rect(rect));
        assert_eq!(rect.right(), area.right());
        assert_eq!(rect.bottom(), area.bottom());
        settings.visualizer_vertical = true;
        let vertical = visualizer_rect(area, &settings);
        assert!(area.contains_rect(vertical));
        assert!(vertical.height() > vertical.width());
        assert_eq!(vertical.max, area.max);
    }
    #[test]
    fn keys_widget_stays_inside_game_and_uses_percent_position() {
        let area = Rect::from_min_size(Pos2::new(100., 40.), Vec2::new(1280., 720.));
        let mut settings = GameplaySettings::default();
        settings.keys_x = 0.;
        settings.keys_y = 0.;
        let top_left = keys_rect(area, &settings);
        assert!(area.contains_rect(top_left));
        assert_eq!(top_left.min, area.min);
        settings.keys_x = 100.;
        settings.keys_y = 100.;
        let bottom_right = keys_rect(area, &settings);
        assert_eq!(bottom_right.max, area.max);
        settings.keys_x = 150.;
        settings.keys_y = -20.;
        let clamped = keys_rect(area, &settings);
        assert_eq!(clamped.max.x, area.max.x);
        assert_eq!(clamped.min.y, area.min.y);
        // Dragging starts from a rect and converts the pointer offset back to
        // the same percentage.
        let size = key_widget_size(&settings);
        let start = Pos2::new(area.left() + 137., area.top() + 211.);
        let [x, y] = percent_for(area, size, start);
        let placed = place_rect(area, size, x, y);
        assert!((placed.min.x - start.x).abs() < 0.01);
        assert!((placed.min.y - start.y).abs() < 0.01);
        // The widget is clamped to the area and never overflows a tiny window.
        let tiny = Rect::from_min_size(Pos2::ZERO, Vec2::new(60., 30.));
        let small = keys_rect(tiny, &settings);
        assert!(tiny.contains_rect(small));
        settings.keys_vertical = true;
        let vertical = keys_rect(area, &settings);
        assert!(area.contains_rect(vertical));
        assert!(vertical.height() > vertical.width());
    }
    #[test]
    fn older_settings_get_key_overlay_defaults() {
        let old = r#"{"show_title":false,"visualizer":false,"style":"Wave","color":[10,20,30],"opacity":50.0,"width":40.0,"height":80.0,"sensitivity":1.5,"x":10.0,"y":20.0}"#;
        let parsed: GameplaySettings = serde_json::from_str(old).unwrap();
        assert!(!parsed.show_title);
        assert_eq!(parsed.style, VisualStyle::Wave);
        assert_eq!(parsed.x, 10.);
        assert!(parsed.show_keys);
        assert_eq!(parsed.key_opacity, 92.);
        assert_eq!(parsed.key_scale, 1.0);
        assert_eq!(parsed.keys_x, 50.);
        assert_eq!(parsed.keys_y, 88.);
        assert!(!parsed.visualizer_vertical);
        assert!(!parsed.keys_vertical);
        assert!(parsed.show_key_duration && parsed.show_key_count);
        assert_eq!(parsed.key_trail_length, 240.);
        assert_eq!(parsed.key_trail_direction, TrailDirection::Auto);
        assert_eq!(parsed.key_trail_color, None);
        assert_eq!(parsed.key_trail_opacity, None);
        assert_eq!(parsed.key_trail_speed, 1.);
    }

    #[test]
    fn holding_grows_the_trail_and_releasing_fades_it_without_jumps() {
        let mut trail = HoldTrail::default();
        for ms in [20, 50, 100, 200] {
            let previous = trail.active.length;
            trail.advance(
                KeyReadout {
                    count: 1,
                    hold_ms: ms,
                    held: true,
                },
                0.016,
                240.,
                1.,
                1.,
            );
            assert!(trail.active.length > previous);
            assert!(trail.active.length <= 240.);
        }
        trail.advance(
            KeyReadout {
                count: 1,
                hold_ms: 200,
                held: false,
            },
            0.016,
            240.,
            1.,
            1.,
        );
        assert_eq!(trail.active.length, 0.);
        assert_eq!(trail.released.len(), 1);
        let previous = trail.released[0];
        trail.advance(
            KeyReadout {
                count: 2,
                hold_ms: 20,
                held: true,
            },
            0.016,
            240.,
            1.,
            1.,
        );
        assert!(trail.active.length > 0. && trail.active.length < previous.length);
        assert!(trail.released[0].offset > previous.offset);
        assert!(trail.released[0].opacity < previous.opacity);
    }

    #[test]
    fn trail_speed_changes_growth_and_release_motion() {
        let readout = KeyReadout {
            count: 1,
            hold_ms: 100,
            held: true,
        };
        let mut slow = HoldTrail::default();
        let mut fast = HoldTrail::default();
        slow.advance(readout, 0.016, 240., 1., 0.5);
        fast.advance(readout, 0.016, 240., 1., 2.);
        assert!(fast.active.length > slow.active.length);
        let released = KeyReadout {
            held: false,
            ..readout
        };
        slow.advance(released, 0.016, 240., 1., 0.5);
        fast.advance(released, 0.016, 240., 1., 2.);
        assert!(fast.released[0].offset > slow.released[0].offset);
    }

    #[test]
    fn trail_window_expands_toward_available_room_and_stays_inside_game() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., 720.));
        let mut settings = GameplaySettings::default();
        for vertical in [false, true] {
            settings.keys_vertical = vertical;
            settings.keys_x = 100.;
            settings.keys_y = 100.;
            let widget = keys_rect(area, &settings);
            let (window, direction, length) = trail_layout(area, widget, &settings);
            assert!(area.contains_rect(window));
            assert!(window.contains_rect(widget));
            assert!(length > 0.);
            assert_eq!(
                direction,
                if vertical {
                    Vec2::new(-1., 0.)
                } else {
                    Vec2::new(0., -1.)
                }
            );
        }
        settings.keys_x = 50.;
        settings.keys_y = 50.;
        for (choice, expected) in [
            (TrailDirection::Up, Vec2::new(0., -1.)),
            (TrailDirection::Down, Vec2::new(0., 1.)),
            (TrailDirection::Left, Vec2::new(-1., 0.)),
            (TrailDirection::Right, Vec2::new(1., 0.)),
        ] {
            settings.key_trail_direction = choice;
            let widget = keys_rect(area, &settings);
            let (window, direction, length) = trail_layout(area, widget, &settings);
            assert_eq!(direction, expected);
            assert!(length > 0. && area.contains_rect(window));
        }
        settings.show_key_duration = false;
        let widget = keys_rect(area, &settings);
        assert_eq!(
            trail_layout(area, widget, &settings),
            (widget, Vec2::ZERO, 0.)
        );
    }

    #[test]
    fn key_readouts_can_be_shown_independently_in_both_orientations() {
        let context = egui::Context::default();
        let labels = ["Z".to_owned(), "X".to_owned()];
        let readouts = [
            KeyReadout {
                count: 3,
                hold_ms: 72,
                held: true,
            },
            KeyReadout {
                count: 8,
                hold_ms: 91,
                held: true,
            },
        ];
        let mut settings = GameplaySettings::default();
        for vertical in [false, true] {
            settings.keys_vertical = vertical;
            for (duration, count) in [(false, false), (true, false), (false, true), (true, true)] {
                settings.show_key_duration = duration;
                settings.show_key_count = count;
                let bounds = Rect::from_min_size(Pos2::ZERO, key_widget_size(&settings));
                let result = context.run(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        ..Default::default()
                    },
                    |ctx| {
                        draw_keys(
                            &ctx.layer_painter(egui::LayerId::background()),
                            bounds,
                            &settings,
                            &labels,
                            [0., 0.],
                            readouts,
                            None,
                        );
                    },
                );
                let texts: Vec<_> = result
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                assert!(!texts.contains(&"72 мс"));
                assert!(!texts.contains(&"91 мс"));
                assert_eq!(texts.contains(&"×3"), count);
                assert_eq!(texts.contains(&"×8"), count);
            }
        }
    }
    #[test]
    fn keys_overlay_renders_translucent_and_lights_pressed_key() {
        let context = egui::Context::default();
        let mut settings = GameplaySettings::default();
        let labels = ["Z".to_owned(), "X".to_owned()];
        for vertical in [false, true] {
            settings.keys_vertical = vertical;
            let bounds = Rect::from_min_size(Pos2::ZERO, key_widget_size(&settings));
            let max_alpha = |press: [f32; 2]| {
                let output = context.run(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        ..Default::default()
                    },
                    |ctx| {
                        draw_keys(
                            &ctx.layer_painter(egui::LayerId::background()),
                            bounds.shrink(1.),
                            &settings,
                            &labels,
                            press,
                            [KeyReadout::default(); 2],
                            None,
                        );
                    },
                );
                let meshes = context.tessellate(output.shapes, output.pixels_per_point);
                let mut peak = 0u8;
                let mut vertices = 0usize;
                for primitive in meshes {
                    if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                        vertices += mesh.vertices.len();
                        for vertex in &mesh.vertices {
                            peak = peak.max(vertex.color.a());
                        }
                    }
                }
                assert!(vertices > 0);
                assert!(peak < 255, "the key overlay must stay translucent");
                peak
            };
            let idle = max_alpha([0., 0.]);
            let pressed = max_alpha([1., 0.]);
            assert!(pressed > idle, "pressing a key should brighten the widget");
        }
    }
    #[test]
    fn glow_can_be_disabled_and_uses_configured_color() {
        let mut glow = GlowSettings::default();
        glow.color = [40, 100, 200];
        glow.intensity = 100.;
        assert_eq!(glow.tint(1.), Color32::from_rgb(40, 100, 200));
        glow.intensity = 0.;
        assert_eq!(glow.tint(1.), Color32::TRANSPARENT);
        let context = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(250., 50.));
        for intensity in [0., 100.] {
            glow.intensity = intensity;
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(rect),
                    ..Default::default()
                },
                |ctx| {
                    glow.draw(
                        &ctx.layer_painter(egui::LayerId::background()),
                        rect,
                        12.,
                        1.,
                    );
                },
            );
            assert_eq!(
                !context
                    .tessellate(output.shapes, output.pixels_per_point)
                    .is_empty(),
                intensity > 0.
            );
        }
    }
    #[test]
    fn pp_outline_is_smooth_and_symmetric() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(250., 46.));
        let points = pp_outline(rect);
        assert!(points.len() > 40);
        for (right, left) in points[..25].iter().zip(points[25..].iter().rev()) {
            assert!((right.x + left.x - rect.width()).abs() < 0.01);
            assert!((right.y - left.y).abs() < 0.01);
            assert!(rect.contains(*right) && rect.contains(*left));
        }
        // The contour meets its bottom segment with a nearly horizontal tangent.
        let tangent = points[24] - points[23];
        assert!(tangent.y.abs() < tangent.x.abs() * 0.2);
    }

    #[test]
    fn hidden_pp_does_not_render_in_preview() {
        let context = egui::Context::default();
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920., 1080.));
        let mut settings = GameplaySettings::default();
        settings.visualizer = false;
        settings.show_keys = false;
        for show in [false, true] {
            settings.show_pp = show;
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(area),
                    ..Default::default()
                },
                |ctx| {
                    settings_preview(ctx, area, &settings, [90, 88], true, false);
                },
            );
            assert_eq!(
                !context
                    .tessellate(output.shapes, output.pixels_per_point)
                    .is_empty(),
                show
            );
        }
        settings.show_pp = false;
        let restored: GameplaySettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(!restored.show_pp);
    }
    #[test]
    fn pp_counter_is_centered_at_top_and_draws() {
        let area = Rect::from_min_size(Pos2::new(150., 50.), Vec2::new(1920., 1080.));
        let rect = pp_rect(area);
        assert_eq!(rect.center().x, area.center().x);
        assert_eq!(rect.top(), area.top());
        let context = egui::Context::default();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ctx| {
                draw_pp(
                    &ctx.layer_painter(egui::LayerId::background()),
                    rect,
                    Some(207.),
                    &GlowSettings::default(),
                );
            },
        );
        assert!(!context
            .tessellate(output.shapes, output.pixels_per_point)
            .is_empty());
    }
    #[test]
    fn screen_preview_draws_only_enabled_widgets() {
        let context = egui::Context::default();
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920., 1080.));
        let settings = GameplaySettings::default();
        for (visualizer, keys) in [(true, false), (false, true), (true, true), (false, false)] {
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(area),
                    ..Default::default()
                },
                |ctx| settings_preview(ctx, area, &settings, [90, 88], visualizer, keys),
            );
            let shapes = context.tessellate(output.shapes, output.pixels_per_point);
            assert_eq!(!shapes.is_empty(), visualizer || keys);
        }
    }

    #[test]
    fn visualizer_styles_render_translucent_and_use_passive_windows() {
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 80.));
        for name in [TITLE_NAME, VISUALIZER_NAME, KEYS_NAME, PP_NAME] {
            let builder = passive_viewport(name, bounds);
            assert_eq!(builder.mouse_passthrough, Some(true));
            assert_eq!(builder.transparent, Some(true));
            assert_eq!(builder.active, Some(false));
        }
        let context = egui::Context::default();
        let mut settings = GameplaySettings::default();
        for vertical in [false, true] {
            settings.visualizer_vertical = vertical;
            let bounds = Rect::from_min_size(
                Pos2::ZERO,
                if vertical {
                    Vec2::new(80., 400.)
                } else {
                    Vec2::new(400., 80.)
                },
            );
            for style in [VisualStyle::Bars, VisualStyle::Wave, VisualStyle::Dots] {
                settings.style = style;
                let output = context.run(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        ..Default::default()
                    },
                    |ctx| {
                        draw_visualizer(
                            &ctx.layer_painter(egui::LayerId::background()),
                            bounds.shrink(3.),
                            &settings,
                            &[0.6; HISTORY],
                        );
                    },
                );
                let meshes = context.tessellate(output.shapes, output.pixels_per_point);
                assert!(!meshes.is_empty());
                for primitive in meshes {
                    if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                        assert!(mesh.vertices.iter().all(|v| v.color.a() < 255));
                    }
                }
            }
        }
    }

    fn run_ui(
        context: &egui::Context,
        viewport: Rect,
        events: Vec<egui::Event>,
        mut panel: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        context.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| panel(ui));
            },
        )
    }

    fn pointer_button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn drag_marker(
        context: &egui::Context,
        viewport: Rect,
        settings: &mut GameplaySettings,
        buttons: &mut [[f32; 2]; 2],
        screen: [f32; 2],
        start: Pos2,
        delta: Vec2,
    ) {
        let mut run = |events| {
            run_ui(context, viewport, events, |ui| {
                placement_ui(ui, settings, buttons, [false, false], [90, 91], screen);
            });
        };
        run(vec![egui::Event::PointerMoved(start)]);
        run(vec![pointer_button(start, true)]);
        run(vec![egui::Event::PointerMoved(start + delta * 0.5)]);
        run(vec![egui::Event::PointerMoved(start + delta)]);
        run(vec![pointer_button(start + delta, false)]);
    }

    #[test]
    fn placement_minimap_drag_moves_keys_and_visualizer() {
        let context = egui::Context::default();
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(360., 260.));
        let screen = [1920., 1080.];
        // The mini-map keeps the screen aspect ratio inside the panel width.
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(360., 360. * 0.5625));
        let mut settings = GameplaySettings::default();
        let mut buttons = [[0., 50.], [100., 50.]];
        let keys = place_rect(
            area,
            keys_marker(&settings),
            settings.keys_x,
            settings.keys_y,
        );
        drag_marker(
            &context,
            viewport,
            &mut settings,
            &mut buttons,
            screen,
            keys.center(),
            Vec2::new(48., -36.),
        );
        assert!(
            settings.keys_x > 50.,
            "dragging right must increase X: {}",
            settings.keys_x
        );
        assert!(
            settings.keys_y < 88.,
            "dragging up must decrease Y: {}",
            settings.keys_y
        );
        // The visualizer was not touched by the keys drag.
        assert_eq!(settings.x, 50.);
        assert_eq!(settings.y, 96.);

        let keys_before = (settings.keys_x, settings.keys_y);
        let marker = visualizer_marker(area, &settings, screen);
        let visual = place_rect(area, marker, settings.x, settings.y);
        let grab = Pos2::new(visual.left() + 18., visual.center().y);
        drag_marker(
            &context,
            viewport,
            &mut settings,
            &mut buttons,
            screen,
            grab,
            Vec2::new(-50., -20.),
        );
        assert!(
            settings.x < 50.,
            "dragging left must decrease X: {}",
            settings.x
        );
        assert!(
            settings.y < 96.,
            "dragging up must decrease Y: {}",
            settings.y
        );
        assert_eq!((settings.keys_x, settings.keys_y), keys_before);
        assert_eq!(buttons, [[0., 50.], [100., 50.]]);
    }

    #[test]
    fn placement_minimap_drag_moves_side_buttons() {
        let context = egui::Context::default();
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(360., 260.));
        let screen = [1920., 1080.];
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(360., 360. * 0.5625));
        let mut settings = GameplaySettings::default();
        let mut buttons = [[0., 50.], [100., 50.]];
        let marker = side_marker(area, false);
        let wide = side_marker(area, true);
        assert_eq!(wide, Vec2::new(marker.y, marker.x));
        // Drag the Analytics button from the left edge to the right and down.
        let left = place_rect(area, marker, buttons[0][0], buttons[0][1]);
        drag_marker(
            &context,
            viewport,
            &mut settings,
            &mut buttons,
            screen,
            left.center(),
            Vec2::new(60., 40.),
        );
        assert!(
            buttons[0][0] > 0.,
            "dragging right must increase X: {}",
            buttons[0][0]
        );
        assert!(
            buttons[0][1] > 50.,
            "dragging down must increase Y: {}",
            buttons[0][1]
        );
        assert_eq!(buttons[1], [100., 50.], "the Maps button must stay put");
        // Drag the Maps button from the right edge to the left and up.
        let right = place_rect(area, marker, buttons[1][0], buttons[1][1]);
        drag_marker(
            &context,
            viewport,
            &mut settings,
            &mut buttons,
            screen,
            right.center(),
            Vec2::new(-50., -30.),
        );
        assert!(
            buttons[1][0] < 100.,
            "dragging left must decrease X: {}",
            buttons[1][0]
        );
        assert!(
            buttons[1][1] < 50.,
            "dragging up must decrease Y: {}",
            buttons[1][1]
        );
        // The HUD widgets were not affected by the side button drags.
        assert_eq!((settings.x, settings.y), (50., 96.));
        assert_eq!((settings.keys_x, settings.keys_y), (50., 88.));
    }

    #[test]
    fn settings_panel_renders_with_keys_and_placement_map() {
        let context = egui::Context::default();
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(360., 660.));
        let mut settings = GameplaySettings::default();
        let mut buttons = [[0., 50.], [100., 50.]];
        for (show_keys, visualizer) in [(true, true), (false, false)] {
            settings.show_keys = show_keys;
            settings.visualizer = visualizer;
            let mut meshes = 0;
            for _ in 0..2 {
                let output = run_ui(&context, viewport, Vec::new(), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ui.available_height() - 46.).max(80.))
                        .show(ui, |ui| {
                            visualizer_settings_ui(ui, &mut settings);
                            keys_settings_ui(ui, &mut settings, [90, 91], [1920., 1080.]);
                            placement_settings_ui(
                                ui,
                                &mut settings,
                                &mut buttons,
                                [true, false],
                                [90, 91],
                                [1920., 1080.],
                            );
                        });
                });
                let primitives = context.tessellate(output.shapes, output.pixels_per_point);
                meshes += primitives.len();
            }
            assert!(meshes > 0, "settings panel must draw its controls");
        }
    }
}
