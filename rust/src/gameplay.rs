use crate::effects::{self, Effect};
use crate::i18n::tr;
use crate::{
    audio_meter::AudioMeter,
    platform::{self, Game},
    pp_meter::{pulse_envelope, PpMeter, PpSample, VisualBeat},
    tap_meter::{KeyReadout, TapMeter},
};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};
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
    Liquid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrailDirection {
    #[default]
    Auto,
    Up,
    Down,
    Left,
    Right,
    Outward,
}

impl TrailDirection {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => tr("Авто"),
            Self::Up => tr("Вверх"),
            Self::Down => tr("Вниз"),
            Self::Left => tr("Влево"),
            Self::Right => tr("Вправо"),
            Self::Outward => tr("Наружу"),
        }
    }
}

impl VisualStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bars => tr("Столбики"),
            Self::Wave => tr("Волна"),
            Self::Dots => tr("Точки"),
            Self::Liquid => "Liquid Wave",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlowSettings {
    pub intensity: f32,
    pub radius: f32,
    pub color: [u8; 3],
    pub outer_intensity: f32,
    pub outer_radius: f32,
    pub outer_color: [u8; 3],
}

impl Default for GlowSettings {
    fn default() -> Self {
        Self {
            intensity: 30.,
            radius: 5.,
            color: [190, 143, 255],
            outer_intensity: 28.,
            outer_radius: 10.,
            outer_color: [190, 143, 255],
        }
    }
}

impl GlowSettings {
    pub const MAX_OUTER_RADIUS: f32 = 20.;
    pub const MAX_PADDING: f32 = Self::MAX_OUTER_RADIUS + 2.;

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

    pub fn outer_padding(&self) -> f32 {
        // Keep the viewport and slider position stable when intensity reaches zero.
        self.outer_radius.clamp(1., Self::MAX_OUTER_RADIUS).ceil() + 2.
    }

    fn outer_tint(&self, opacity: f32) -> Color32 {
        let [r, g, b] = self.outer_color;
        let alpha = (self.outer_intensity.clamp(0., 100.) / 100. * opacity.clamp(0., 1.) * 255.)
            .round() as u8;
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    }

    pub fn draw_outer(&self, painter: &egui::Painter, rect: Rect, corner: f32, opacity: f32) {
        if let Some(mesh) = self.outer_mesh(rect, corner, opacity) {
            painter.add(mesh);
        }
    }

    fn outer_mesh(&self, rect: Rect, corner: f32, opacity: f32) -> Option<egui::Mesh> {
        if self.outer_intensity <= 0. || opacity <= 0. || !rect.is_positive() {
            return None;
        }
        let radius = self.outer_radius.clamp(1., Self::MAX_OUTER_RADIUS);
        let corner = corner.clamp(0., rect.width().min(rect.height()) / 2.);
        let centers = [
            Pos2::new(rect.right() - corner, rect.top() + corner),
            Pos2::new(rect.right() - corner, rect.bottom() - corner),
            Pos2::new(rect.left() + corner, rect.bottom() - corner),
            Pos2::new(rect.left() + corner, rect.top() + corner),
        ];
        let mut mesh = egui::Mesh::default();
        const SEGMENTS: usize = 32;
        static NORMALS: std::sync::LazyLock<[[Vec2; SEGMENTS + 1]; 4]> =
            std::sync::LazyLock::new(|| {
                std::array::from_fn(|i| {
                    std::array::from_fn(|j| {
                        Vec2::angled(
                            (i as f32 - 1. + j as f32 / SEGMENTS as f32)
                                * std::f32::consts::FRAC_PI_2,
                        )
                    })
                })
            });
        let count = (4 * (SEGMENTS + 1)) as u32;
        mesh.vertices.reserve(4 * count as usize);
        mesh.indices.reserve(18 * count as usize);
        // A single feathered mesh avoids the overlapping antialiased stroke seams.
        for (fraction, strength) in [(0., 0.65), (0.3, 0.30), (0.65, 0.10), (1., 0.)] {
            let color = self.outer_tint(opacity * strength);
            for (center, arc) in centers.iter().zip(NORMALS.iter()) {
                for &normal in arc {
                    mesh.colored_vertex(*center + normal * (corner + radius * fraction), color);
                }
            }
        }
        for ring in 0..3 {
            for i in 0..count {
                let a = ring * count + i;
                let b = ring * count + (i + 1) % count;
                mesh.add_triangle(a, a + count, b);
                mesh.add_triangle(b, a + count, b + count);
            }
        }
        Some(mesh)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        super::paired_settings(ui, |ui, index| {
            let (label, intensity, radius, color, limit) = if index == 0 {
                (
                    tr("Внутреннее свечение"),
                    &mut self.intensity,
                    &mut self.radius,
                    &mut self.color,
                    12.,
                )
            } else {
                (
                    tr("Внешнее свечение"),
                    &mut self.outer_intensity,
                    &mut self.outer_radius,
                    &mut self.outer_color,
                    Self::MAX_OUTER_RADIUS,
                )
            };
            ui.strong(label);
            ui.add(
                egui::Slider::new(intensity, 0.0..=100.)
                    .text(tr("Интенсивность"))
                    .suffix("%"),
            );
            ui.add_enabled_ui(*intensity > 0., |ui| {
                ui.add(
                    egui::Slider::new(radius, 1.0..=limit)
                        .text(tr("Радиус"))
                        .suffix(" px"),
                );
                ui.horizontal(|ui| {
                    ui.label(tr("Цвет свечения"));
                    ui.color_edit_button_srgb(color);
                });
            });
        });
        ui.separator();
        ui.small(tr("0% отключает выбранное свечение."));
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameplaySettings {
    pub glow: GlowSettings,
    pub show_title: bool,
    pub show_pp: bool,
    pub pp_from_game: bool,
    pub pp_mods: u32,
    pub visualizer: bool,
    pub pulse_on_drop: bool,
    pub drop_glow: f32,
    pub shockwave: Effect,
    pub floating: Effect,
    pub rgb_split: Effect,
    pub reflection: Effect,
    pub gradient: Effect,
    pub palette: [[u8; 3]; 3],
    pub adaptive: Effect,
    pub aurora: Effect,
    pub edge_glow: Effect,
    pub combo_aura: Effect,
    pub show_result: bool,
    pub menu_blur: Effect,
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
    pub key_wave: Effect,
    pub key_sparks: Effect,
    pub key_speed_glow: Effect,
    pub key_gradient: Effect,
    pub key_heat: Effect,
    pub key_trail_length: f32,
    pub key_trail_thickness: f32,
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
            pp_from_game: false,
            pp_mods: 0,
            visualizer: true,
            pulse_on_drop: true,
            drop_glow: 65.,
            shockwave: Effect {
                enabled: true,
                intensity: 50.,
            },
            floating: Effect {
                enabled: true,
                intensity: 42.,
            },
            rgb_split: Effect {
                enabled: true,
                intensity: 35.,
            },
            reflection: Effect {
                enabled: false,
                intensity: 55.,
            },
            gradient: Effect {
                enabled: false,
                intensity: 100.,
            },
            palette: [[102, 227, 255], [173, 108, 255], [255, 119, 189]],
            adaptive: Effect {
                enabled: true,
                intensity: 70.,
            },
            aurora: Effect {
                enabled: true,
                intensity: 55.,
            },
            edge_glow: Effect {
                enabled: true,
                intensity: 30.,
            },
            combo_aura: Effect {
                enabled: true,
                intensity: 55.,
            },
            show_result: true,
            menu_blur: Effect {
                enabled: true,
                intensity: 70.,
            },
            visualizer_vertical: false,
            style: VisualStyle::Bars,
            color: [190, 143, 255],
            opacity: 65.,
            width: 48.,
            height: 72.,
            sensitivity: 1.0,
            x: 50.,
            y: 96.,
            show_keys: true,
            keys_vertical: false,
            show_key_duration: true,
            key_wave: Effect {
                enabled: true,
                intensity: 60.,
            },
            key_sparks: Effect {
                enabled: true,
                intensity: 55.,
            },
            key_speed_glow: Effect {
                enabled: true,
                intensity: 65.,
            },
            key_gradient: Effect {
                enabled: true,
                intensity: 85.,
            },
            key_heat: Effect {
                enabled: true,
                intensity: 70.,
            },
            key_trail_length: 240.,
            key_trail_thickness: 14.,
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
    let key_w = 60. * scale;
    let key_h = (54. + rows as f32 * 8.) * scale;
    let pad = 8. * scale;
    let gap = if settings.keys_vertical { 12. } else { 48. } * scale;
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

fn trail_layout(area: Rect, widget: Rect, settings: &GameplaySettings) -> (Rect, Vec2, f32, bool) {
    if !settings.show_key_duration {
        return (widget, Vec2::ZERO, 0., false);
    }
    let desired = settings.key_trail_length.clamp(60., 420.) * settings.key_scale.clamp(0.6, 1.6);
    let horizontal_room = (widget.left() - area.left())
        .min(area.right() - widget.right())
        .max(0.);
    let vertical_room = (widget.top() - area.top())
        .min(area.bottom() - widget.bottom())
        .max(0.);
    let outward = settings.key_trail_direction == TrailDirection::Outward
        || settings.key_trail_direction == TrailDirection::Auto
            && !settings.keys_vertical
            && horizontal_room >= desired;
    if outward {
        let (direction, room) = if settings.keys_vertical {
            (Vec2::Y, vertical_room)
        } else {
            (Vec2::X, horizontal_room)
        };
        let length = desired.min(room);
        return (
            widget
                .union(widget.translate(direction * length))
                .union(widget.translate(-direction * length)),
            direction,
            length,
            true,
        );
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
        TrailDirection::Auto | TrailDirection::Outward => {
            let above = widget.top() - area.top();
            let below = area.bottom() - widget.bottom();
            if above >= below {
                (Vec2::new(0., -1.), above)
            } else {
                (Vec2::new(0., 1.), below)
            }
        }
    };
    let length = desired.min(room.max(0.));
    (
        widget.union(widget.translate(direction * length)),
        direction,
        length,
        false,
    )
}

#[derive(Clone, Copy, Debug, Default)]
struct TrailSegment {
    length: f32,
    offset: f32,
    opacity: f32,
}

#[derive(Clone, Debug, Default)]
struct KeyAnimation {
    active: TrailSegment,
    released: Vec<TrailSegment>,
    count: Option<u32>,
    held: bool,
    press_age: Option<f32>,
    release_age: Option<f32>,
    rate: f32,
    heat: f32,
}

impl KeyAnimation {
    fn paint_burst(
        &self,
        painter: &egui::Painter,
        key: Rect,
        settings: &GameplaySettings,
        opacity: f32,
        accent: [f32; 3],
    ) {
        let scale = key.width().min(key.height()) / 54.;
        let wave = settings.key_wave.amount() * opacity;
        if let Some(age) = self.press_age.filter(|age| *age < 0.21 && wave > 0.) {
            let t = age / 0.21;
            let size = (key.size() * (0.15 + 0.80 * (1. - (1. - t).powi(2)))).max(Vec2::splat(1.));
            let ring = Rect::from_center_size(key.center(), size);
            let alpha = wave * (1. - t) * 0.78;
            let radius = size.x.min(size.y) * (0.5 - 0.28 * t);
            painter.rect_filled(ring, radius, rgba(accent, alpha * 0.32));
            painter.rect_stroke(
                ring,
                radius,
                Stroke::new(scale * 2.2, rgba(mix(accent, [255.; 3], 0.8), alpha)),
                egui::StrokeKind::Inside,
            );
        }
        let sparks = settings.key_sparks.amount() * opacity;
        if let Some(age) = self.release_age.filter(|age| *age < 0.23 && sparks > 0.) {
            let t = age / 0.23;
            let turn = self.count.unwrap_or(0) as f32 * 0.71;
            for n in 0..8 {
                let dir = Vec2::angled(n as f32 * std::f32::consts::FRAC_PI_4 + turn);
                let travel = (12. + (n * 7 % 11) as f32) * scale * t * (2. - t);
                let start =
                    key.center() + dir * key.size() * (0.5 / dir.abs().max_elem().max(0.82));
                let tip = start + dir * (travel + 2. * scale);
                let tint = rgba(
                    mix(accent, [255.; 3], 0.32 + 0.42 * t),
                    sparks * (1. - t * t),
                );
                painter.line_segment(
                    [tip - dir * (1. + 4. * (1. - t)) * scale, tip],
                    Stroke::new(1.5 * scale, tint),
                );
            }
        }
    }

    fn advance(&mut self, readout: KeyReadout, dt: f32, maximum: f32, scale: f32, speed: f32) {
        let speed = speed.clamp(0.25, 3.);
        let target = (readout.hold_ms as f32 * 0.46 * scale * speed).min(maximum);
        let taps = self.count.map_or(readout.held as u32, |last| {
            readout.count.saturating_sub(last)
        });
        let changed = taps > 0;
        // A tap may start and finish between two rendered frames.
        self.press_age = if changed {
            Some(0.)
        } else {
            self.press_age.map(|t| t + dt)
        };
        self.release_age = if (self.held && !readout.held)
            || (changed && (!readout.held || self.held || taps > 1))
        {
            Some(0.)
        } else {
            self.release_age.map(|t| t + dt)
        };
        self.rate = self.rate * (-dt / 0.55).exp() + taps as f32 / 0.55;
        let streaming = self.rate > 3.4 && self.press_age.is_some_and(|age| age < 0.32);
        self.heat = (self.heat + dt * if streaming { 0.32 } else { -0.75 }).clamp(0., 1.);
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
    outward: bool,
    maximum: f32,
    trails: &'a [KeyAnimation; 2],
}

fn passive_viewport(name: &str, rect: Rect, glow: &GlowSettings) -> egui::ViewportBuilder {
    super::glow_viewport(name, rect, glow).with_mouse_passthrough(true)
}

#[derive(Clone, Default)]
struct KeyPreview {
    readouts: [KeyReadout; 2],
    trails: [KeyAnimation; 2],
    press: [f32; 2],
    manual_until: f64,
    last: f64,
}

fn preview_keys(
    ctx: &egui::Context,
    settings: &GameplaySettings,
    keys: [u32; 2],
    maximum: f32,
    inline: bool,
) -> KeyPreview {
    let id = egui::Id::new(("key-demo", inline));
    let now = ctx.input(|i| i.time);
    let mut demo = ctx
        .data_mut(|d| d.get_temp::<KeyPreview>(id))
        .unwrap_or_default();
    if now - demo.last > 0.4 {
        demo = KeyPreview::default();
    }
    let dt = (now - demo.last).clamp(0., 0.1) as f32;
    demo.last = now;
    let down = keys.map(platform::held);
    if down.iter().any(|&v| v) {
        if now >= demo.manual_until {
            demo = KeyPreview {
                last: now,
                ..Default::default()
            };
        }
        demo.manual_until = now + 1.6;
    }
    for i in 0..2 {
        // Alternate sustained holds, a stream and a short cooldown.
        let phase = now.rem_euclid(8.);
        let held = if now < demo.manual_until {
            down[i]
        } else if phase < 2. {
            (phase - i as f64).rem_euclid(2.) < 0.72
        } else {
            phase < 6. && (phase - 2. + i as f64 * 0.09).rem_euclid(0.18) < 0.085
        };
        let readout = &mut demo.readouts[i];
        if held && !readout.held {
            readout.count += 1;
            readout.hold_ms = 0;
        }
        if held {
            readout.hold_ms += (dt * 1000.).round() as u64;
        }
        readout.held = held;
        demo.trails[i].advance(
            *readout,
            dt,
            maximum,
            settings.key_scale.clamp(0.6, 1.6),
            settings.key_trail_speed,
        );
        demo.press[i] += (held as u8 as f32 - demo.press[i]) * (1. - (-dt * 30.).exp());
    }
    ctx.data_mut(|d| d.insert_temp(id, demo.clone()));
    demo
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
    let design = crate::DESIGN_COLOR.get();
    crate::DESIGN_COLOR.set(settings.adapt_color(design, effects::DEMO_COLOR));
    let mut preview = settings.adapted(Some(effects::DEMO_COLOR));
    preview.amplify_glow(combo_level(demo_pp(time).combo));
    let settings = &preview;
    if visualizer {
        effects::show_edges(ctx, area, settings, demo_pulse(time).pulse);
    }
    if visualizer && settings.show_pp {
        show_pp(
            ctx,
            area,
            Some(demo_pp(time)),
            settings.pp_from_game,
            &settings.glow,
        );
    }
    if visualizer && settings.visualizer {
        let history = std::array::from_fn(|i| {
            let phase = time * 5. - i as f32 * 0.43;
            let peak = 0.20 + 0.65 * phase.sin().abs() * (0.65 + 0.35 * (phase * 0.37).cos());
            (peak.powf(0.7) * settings.sensitivity.clamp(0.2, 3.)).clamp(0., 1.)
        });
        show_visualizer(ctx, area, settings, &history, demo_pulse(time));
    }
    if key_widget && settings.show_keys {
        let (window, direction, maximum, outward) =
            trail_layout(area, keys_rect(area, settings), settings);
        let KeyPreview {
            press,
            readouts,
            trails,
            ..
        } = preview_keys(ctx, settings, keys, maximum, false);
        show_keys(
            ctx,
            area,
            keys_rect(area, settings),
            window,
            settings,
            keys,
            press,
            readouts,
            TrailView {
                direction,
                outward,
                maximum,
                trails: &trails,
            },
        );
    }
    crate::DESIGN_COLOR.set(design);
}

fn pp_rect(area: Rect) -> Rect {
    let width = 250f32.min(area.width());
    Rect::from_min_size(
        Pos2::new(
            area.center().x - width / 2.,
            area.top() + (area.height() * 0.03).min(24.),
        ),
        Vec2::new(width, 56.),
    )
}

fn pp_outline(rect: Rect) -> Vec<Pos2> {
    let width = rect.width();
    let height = rect.height();
    // A mirrored pair of cubic curves joins the sides to the flat bottom tangentially.
    let curve: [Vec2; 25] = std::array::from_fn(|i| {
        let t = i as f32 / 24.;
        let u = 1. - t;
        let x = 30. * u * u * u + 3. * 13. * u * u * t + 3. * -3. * u * t * t + 19. * t * t * t;
        let y = 2. * u * u * u
            + 3. * 2. * u * u * t
            + 3. * (height - 4.) * u * t * t
            + (height - 4.) * t * t * t;
        Vec2::new(x * (width / 250.), y)
    });
    let mut outline = Vec::with_capacity(curve.len() * 2);
    outline.extend(curve.iter().map(|p| rect.min + Vec2::new(width - p.x, p.y)));
    outline.extend(curve.iter().rev().map(|p| rect.min + *p));
    outline
}

fn demo_pp(time: f32) -> PpSample {
    let step = (time.rem_euclid(8.) * 4.).floor();
    let pp = 165. + step * 3.17 - if step >= 11. { 21. } else { 0. };
    PpSample {
        pp,
        progress: (step + 1.) / 32.,
        accuracy: if step < 11. {
            0.995
        } else {
            0.915 + (step - 11.) * 0.004
        },
        record: pp > 214.,
        combo: step as u32 * 25,
        max_combo: step as u32 * 25,
        ..Default::default()
    }
}

#[derive(Clone, Copy, Default)]
struct PpMotion {
    from: f32,
    to: f32,
    start: f64,
    last: f64,
    progress: f32,
    accuracy: f32,
    gold: f32,
}

impl PpMotion {
    fn update(&mut self, now: f64, sample: PpSample) -> f32 {
        let dt = (now - self.last) as f32;
        if self.last == 0.
            || dt > 0.5
            || dt < 0.
            || sample.progress < self.progress
            || sample.progress == 0.
        {
            self.from = sample.pp;
            self.to = sample.pp;
            self.progress = sample.progress;
            self.accuracy = sample.accuracy;
            self.gold = 0.;
        }
        self.last = now;
        if self.progress == 0. {
            self.accuracy = sample.accuracy;
        }
        let blend = 1. - (-14. * dt.max(0.)).exp();
        self.progress += (sample.progress - self.progress) * blend;
        self.accuracy += (sample.accuracy - self.accuracy) * blend;
        self.gold += (u8::from(sample.record) as f32 - self.gold) * blend;
        // Finish the current roll, then jump straight to the newest reading.
        if now - self.start >= 0.12 && self.to != sample.pp {
            self.from = self.to;
            self.to = sample.pp;
            self.start = now;
        }
        smooth(((now - self.start) / 0.12) as f32)
    }
}

fn pp_color(accuracy: f32) -> Color32 {
    let (a, b, t) = if accuracy < 0.95 {
        ([255, 132, 167], [255, 213, 137], (accuracy - 0.90) / 0.05)
    } else if accuracy < 0.98 {
        ([255, 213, 137], [133, 222, 255], (accuracy - 0.95) / 0.03)
    } else {
        ([133, 222, 255], [132, 255, 204], (accuracy - 0.98) / 0.02)
    };
    Color32::from_rgb(a[0], a[1], a[2])
        .lerp_to_gamma(Color32::from_rgb(b[0], b[1], b[2]), smooth(t))
}

// Walk the actual curve length so the tip doesn't stall in the rounded corners.
fn pp_progress(points: &[Pos2], progress: f32) -> Vec<Pos2> {
    let start = points[0].lerp(*points.last().unwrap(), 0.5);
    let mut left = progress.clamp(0., 1.)
        * (points.windows(2).map(|p| p[0].distance(p[1])).sum::<f32>()
            + 2. * start.distance(points[0]));
    let mut path = vec![start];
    let mut prev = start;
    for next in points.iter().copied().chain([start]) {
        let len = prev.distance(next);
        if left <= len {
            path.push(prev.lerp(next, left / len.max(f32::EPSILON)));
            break;
        }
        left -= len;
        path.push(next);
        prev = next;
    }
    path
}

fn pp_digits(
    painter: &egui::Painter,
    rect: Rect,
    motion: PpMotion,
    t: f32,
    direct: bool,
    color: Color32,
) {
    let number = |pp: f32| {
        if direct {
            format!("{pp:.2}")
        } else {
            format!("{pp:.0}")
        }
    };
    let old = number(motion.from);
    let new = number(motion.to);
    let slot = 15.;
    let width = |s: &str| s.len() as f32 * slot - if direct { 8. } else { 0. };
    let w = egui::lerp(width(&old)..=width(&new), t);
    let center = rect.center();
    let mut x = center.x + (w - 36. + if direct { 0. } else { 21. }) * 0.5;
    let clip = painter.with_clip_rect(rect.shrink2(Vec2::new(0., 11.)));
    let text = |x, y, s: &str, alpha: f32| {
        clip.text(
            Pos2::new(x, center.y + y),
            egui::Align2::CENTER_CENTER,
            s,
            FontId::proportional(26.),
            color.gamma_multiply(alpha),
        );
    };
    text(x + 19., 0., "pp", 1.);
    let dy = (motion.to - motion.from).signum() * 23.;
    let mut before = old.chars().rev();
    let mut after = new.chars().rev();
    for _ in 0..old.len().max(new.len()) {
        let a = before.next();
        let b = after.next();
        let step = if b == Some('.') { 7. } else { slot };
        let draw = |ch: char, y, alpha| text(x - step * 0.5, y, ch.encode_utf8(&mut [0; 4]), alpha);
        if a == b {
            if let Some(ch) = b {
                draw(ch, 0., 1.);
            }
        } else {
            if let Some(ch) = a.filter(|_| t < 1.) {
                draw(ch, -dy * t, (1. - t).sqrt());
            }
            if let Some(ch) = b {
                draw(ch, dy * (1. - t), t.sqrt());
            }
        }
        x -= step;
    }
    if !direct {
        text(center.x - (w + 36.) * 0.5, 0., "≈", 1.);
    }
}

fn draw_pp(
    painter: &egui::Painter,
    rect: Rect,
    value: Option<PpSample>,
    direct: bool,
    glow: &GlowSettings,
) {
    let points = pp_outline(rect);
    let ctx = painter.ctx();
    let now = ctx.input(|i| i.time);
    let (motion, roll) = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<PpMotion>(egui::Id::new((PP_NAME, direct)));
        let roll = state.update(now, value.unwrap_or_default());
        (*state, roll)
    });
    let gold = motion.gold * (0.90 + 0.10 * (now as f32 * 4.).sin());
    let accent = if motion.progress > 0. {
        pp_color(motion.accuracy)
    } else {
        Color32::WHITE
    };
    let warm = Color32::from_rgb(255, 195, 57);
    let mut glow = glow.clone();
    if gold > 0.001 {
        glow.outer_color = std::array::from_fn(|i| {
            egui::lerp(glow.outer_color[i] as f32..=warm[i] as f32, gold) as u8
        });
        glow.outer_intensity += (100. - glow.outer_intensity) * gold;
        glow.color =
            std::array::from_fn(|i| egui::lerp(glow.color[i] as f32..=warm[i] as f32, gold) as u8);
        glow.intensity += (60. - glow.intensity) * gold;
    }
    if glow.outer_intensity > 0. {
        let radius = glow.outer_radius.clamp(1., GlowSettings::MAX_OUTER_RADIUS);
        for (fraction, strength) in [(1.0, 0.12), (0.65, 0.22), (0.30, 0.48)] {
            painter.add(Shape::closed_line(
                points.clone(),
                Stroke::new(radius * fraction * 2., glow.outer_tint(strength)),
            ));
        }
    }
    let mut mesh = egui::Mesh::default();
    let fill = |point: Pos2| {
        let t = ((point.y - rect.top()) / rect.height().max(1.)).clamp(0., 1.);
        crate::design_rgba(
            (84. - 54. * t) as u8,
            (52. - 34. * t) as u8,
            (147. - 88. * t) as u8,
            195,
        )
    };
    mesh.colored_vertex(rect.center(), fill(rect.center()));
    for &point in &points {
        mesh.colored_vertex(point, fill(point));
    }
    for i in 0..points.len() as u32 {
        mesh.add_triangle(0, i + 1, (i + 1) % points.len() as u32 + 1);
    }
    painter.add(Shape::mesh(mesh));
    if glow.intensity > 0. {
        for (fraction, strength) in [(1.0, 0.20), (0.5, 0.45)] {
            painter.add(Shape::closed_line(
                points.clone(),
                Stroke::new(glow.extent() * fraction, glow.tint(strength)),
            ));
        }
    }
    painter.add(Shape::closed_line(
        points.clone(),
        if motion.progress > 0. {
            Stroke::new(2.5_f32, Color32::from_black_alpha(150))
        } else {
            Stroke::new(1.3_f32, crate::design_rgba(225, 194, 255, 145))
        },
    ));
    if motion.progress > 0. {
        let path = pp_progress(&points, motion.progress);
        let tip = *path.last().unwrap();
        let color = accent.lerp_to_gamma(Color32::from_rgb(255, 244, 171), gold);
        painter.add(Shape::line(path, Stroke::new(2.4_f32, color)));
        painter.circle_filled(tip, 4.5, color.gamma_multiply(0.25));
        painter.circle_filled(tip, 2., Color32::WHITE);
    }
    crate::neon_line(
        painter,
        Pos2::new(rect.center().x, rect.bottom() - 7.),
        rect.width() * 0.49,
        0.72,
    );
    if value.is_some() {
        pp_digits(
            painter,
            rect,
            motion,
            roll,
            direct,
            accent.lerp_to_gamma(Color32::WHITE, 0.22),
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "— pp",
            FontId::proportional(26.),
            Color32::WHITE,
        );
    }
}

fn show_pp(
    ctx: &egui::Context,
    area: Rect,
    value: Option<PpSample>,
    direct: bool,
    glow: &GlowSettings,
) {
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(PP_NAME),
        passive_viewport(PP_NAME, pp_rect(area), glow),
        |ctx, _| {
            draw_pp(
                &ctx.layer_painter(egui::LayerId::background()),
                ctx.screen_rect().shrink(glow.outer_padding()),
                value,
                direct,
                glow,
            )
        },
    );
    platform::nonactivating(PP_NAME);
}

const DROP_MARGIN: f32 = 26.;

fn visualizer_window(area: Rect, widget: Rect, settings: &GameplaySettings) -> Rect {
    // Reserve room between drops too, so the native window doesn't jump on beats.
    let mut pad = Vec2::splat(settings.glow.outer_padding());
    let margin = if settings.aurora.amount() > 0.
        || settings.floating.amount() > 0.
        || settings.shockwave.amount() > 0.
    {
        effects::AURORA_MARGIN
    } else if settings.pulse_on_drop && settings.drop_glow > 0. {
        DROP_MARGIN
    } else {
        0.
    };
    if settings.visualizer_vertical {
        pad.x = pad.x.max(margin);
    } else {
        pad.y = pad.y.max(margin);
    }
    widget.expand2(pad).intersect(area)
}

fn show_visualizer(
    ctx: &egui::Context,
    area: Rect,
    settings: &GameplaySettings,
    history: &[f32; HISTORY],
    pulse: VisualBeat,
) {
    let widget = visualizer_rect(area, settings);
    let window = visualizer_window(area, widget, settings);
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(VISUALIZER_NAME),
        super::viewport(VISUALIZER_NAME, window.min, window.size()).with_mouse_passthrough(true),
        |ctx, _| {
            draw_visualizer(
                &ctx.layer_painter(egui::LayerId::background()),
                widget
                    .translate(ctx.screen_rect().min - window.min)
                    .shrink(2.),
                settings,
                history,
                pulse,
            );
        },
    );
    platform::nonactivating(VISUALIZER_NAME);
}

fn show_keys(
    ctx: &egui::Context,
    area: Rect,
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
    let margin = if settings.key_sparks.amount() > 0. {
        20. * settings.key_scale.clamp(0.6, 1.6)
    } else {
        0.
    };
    let window = window
        .expand(margin.max(settings.glow.outer_padding()))
        .intersect(area);
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(KEYS_NAME),
        super::viewport(KEYS_NAME, window.min, window.size()).with_mouse_passthrough(true),
        |ctx, _| {
            draw_keys(
                &ctx.layer_painter(egui::LayerId::background()),
                rect.translate(ctx.screen_rect().min - window.min)
                    .shrink(1.),
                settings,
                &labels,
                press,
                readouts,
                Some(TrailView {
                    direction: trails.direction,
                    outward: trails.outward,
                    maximum: trails.maximum,
                    trails: trails.trails,
                }),
            );
        },
    );
    platform::nonactivating(KEYS_NAME);
}

impl GameplaySettings {
    fn needs_score(&self) -> bool {
        self.show_pp || self.show_result || self.combo_aura.amount() > 0.
    }
}

fn combo_level(combo: u32) -> f32 {
    let steps = (combo / 100) as f32;
    steps / (steps + 3.)
}

pub struct GameplayHud {
    aura: f32,
    result: Option<EndCard>,
    map: Option<MapTitle>,
    resolved: Arc<OnceLock<Option<std::path::PathBuf>>>,
    accent: Option<Arc<OnceLock<([u8; 3], Instant)>>>,
    started: Instant,
    next_sample: Instant,
    level: f32,
    history: [f32; HISTORY],
    audio_pulse: AudioPulse,
    press: [f32; 2],
    meter: Option<AudioMeter>,
    pp_meter: Option<PpMeter>,
    tap_meter: Option<TapMeter>,
    trails: [KeyAnimation; 2],
}

impl Default for GameplayHud {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            map: None,
            aura: 0.,
            result: None,
            resolved: Arc::default(),
            accent: None,
            started: now,
            next_sample: now,
            level: 0.,
            history: [0.; HISTORY],
            audio_pulse: AudioPulse::default(),
            press: [0.; 2],
            meter: None,
            pp_meter: None,
            tap_meter: None,
            trails: std::array::from_fn(|_| KeyAnimation::default()),
        }
    }
}

impl GameplayHud {
    pub fn panel_accent(&self, settings: &GameplaySettings) -> Option<[u8; 3]> {
        self.accent
            .as_ref()?
            .get()
            .map(|(rgb, _)| settings.adapt_color(crate::DESIGN_COLOR.get(), *rgb))
    }

    fn silence_visualizer(&mut self) {
        if let Some(meter) = &self.meter {
            meter.target(0);
        }
        self.history.fill(0.);
        self.audio_pulse = AudioPulse::default();
        self.level = 0.;
    }
    fn set_idle(&mut self) {
        self.pp_meter = None;
        self.aura = 0.;
        self.clear_visuals();
    }
    fn clear_visuals(&mut self) {
        self.silence_visualizer();
        self.press = [0.; 2];
        self.trails = std::array::from_fn(|_| KeyAnimation::default());
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        game: Option<&Game>,
        shown: bool,
        tap_keys: [u32; 2],
        keys: [bool; 2],
        settings: &GameplaySettings,
        installation: Option<&std::path::Path>,
        session: Option<&crate::model::Session>,
    ) {
        let Some(game) = game else {
            self.result = None;
            self.accent = None;
            self.set_idle();
            if let Some(meter) = &self.tap_meter {
                meter.update(None, false, None);
            }
            return;
        };
        let now = Instant::now();
        let scale = ctx.pixels_per_point().max(0.5);
        let [x, y, right, bottom] = game.rect;
        let area = Rect::from_min_max(
            Pos2::new(x as f32 / scale, y as f32 / scale),
            Pos2::new(right as f32 / scale, bottom as f32 / scale),
        );
        let Some(title) = map_title(&game.title) else {
            if let Some(title) = self.map.take() {
                let sample = self
                    .pp_meter
                    .as_mut()
                    .and_then(|meter| meter.value(now).0)
                    .filter(|s| s.complete);
                self.result = Some(EndCard {
                    title,
                    sample,
                    direct: settings.pp_from_game,
                    ended: now,
                    started: None,
                });
            }
            if shown && settings.show_result && platform::is_foreground(game.hwnd) {
                if let Some(card) = &mut self.result {
                    if !card.show(ctx, area, settings, session, now) {
                        self.result = None;
                    }
                }
            } else {
                self.result = None;
            }
            self.set_idle();
            if let Some(meter) = &self.tap_meter {
                meter.update(None, true, None);
            }
            return;
        };
        self.result = None;
        let new_map = self.map.as_ref() != Some(&title);
        if new_map {
            self.set_idle();
            self.map = Some(title.clone());
            self.resolved = Arc::default();
            self.accent = None;
            self.started = now;
            self.next_sample = now;
        }
        // PP and the palette worker share one background lookup per map.
        let resolver = || {
            let root = installation
                .or_else(|| game.executable.as_ref()?.parent())
                .map(std::path::Path::to_owned);
            let name = game.title.clone();
            let resolved = self.resolved.clone();
            move || {
                resolved
                    .get_or_init(|| crate::analysis::live_map_path(&root?, &name))
                    .clone()
            }
        };
        let edges = settings.edge_glow.amount() > 0.;
        let sync_beat = (settings.visualizer
            && (settings.pulse_on_drop
                || settings.shockwave.amount() > 0.
                || settings.rgb_split.amount() > 0.))
            || edges;
        let scores = settings.needs_score();
        let pid = (scores && settings.pp_from_game).then_some(game.pid);
        if (scores || sync_beat) && (shown || (pid.is_none() && self.pp_meter.is_some())) {
            if self.pp_meter.as_ref().is_some_and(|meter| {
                meter.game_pid != pid
                    || meter.calculate_pp != scores
                    || meter.sync_beat != sync_beat
            }) {
                self.pp_meter = None;
            }
            let meter = self.pp_meter.get_or_insert_with(|| {
                if let Some(pid) = pid {
                    return PpMeter::from_game(pid, sync_beat);
                }
                PpMeter::new(
                    resolver(),
                    game.rect,
                    settings.pp_mods & (1 | 2 | 8 | 16 | 1024),
                    scores,
                    sync_beat,
                )
            });
            if let Some(feed) = &mut meter.feed {
                feed.set_rect(game.rect);
            }
        } else {
            self.pp_meter = None;
        }
        let feed = self.pp_meter.as_ref().and_then(|m| m.feed.as_ref());
        let readouts = if feed.is_some()
            || settings.show_keys
                && (settings.show_key_duration
                    || settings.show_key_count
                    || (shown
                        && [
                            settings.key_wave,
                            settings.key_sparks,
                            settings.key_speed_glow,
                            settings.key_heat,
                        ]
                        .iter()
                        .any(|e| e.amount() > 0.)))
        {
            self.tap_meter.get_or_insert_with(TapMeter::new).update(
                Some((game.hwnd, tap_keys)),
                new_map,
                feed,
            )
        } else {
            if let Some(meter) = &self.tap_meter {
                meter.update(None, new_map, None);
            }
            [KeyReadout::default(); 2]
        };
        let (pp, beat) = self
            .pp_meter
            .as_mut()
            .map(|m| m.value(now))
            .unwrap_or_default();
        if !shown {
            self.clear_visuals();
            return;
        }
        if settings.adaptive.amount() > 0. && self.accent.is_none() {
            let resolve = resolver();
            let result = Arc::new(OnceLock::new());
            self.accent = Some(result.clone());
            std::thread::spawn(move || {
                if let Some(color) = resolve().and_then(|path| effects::background_color(&path)) {
                    let _ = result.set((color, Instant::now()));
                }
            });
        }
        let focused = platform::is_foreground(game.hwnd);
        let keys = if focused { keys } else { [false; 2] };
        if area.width() < 100. || area.height() < 100. {
            return;
        }
        let design = crate::DESIGN_COLOR.get();
        let mut active = settings.clone();
        if let Some(&(color, loaded)) = self.accent.as_ref().and_then(|c| c.get()) {
            active.adaptive.intensity *= smooth(loaded.elapsed().as_secs_f32() / 0.35);
            crate::DESIGN_COLOR.set(active.adapt_color(design, color));
            active = active.adapted(Some(color));
        }
        let dt = ctx.input(|input| input.stable_dt).clamp(0., 0.1);
        let target = combo_level(pp.map_or(0, |s| s.combo));
        self.aura += (target - self.aura) * (1. - (-9. * dt).exp());
        active.amplify_glow(self.aura);
        let settings = &active;
        if settings.show_pp {
            show_pp(ctx, area, pp, settings.pp_from_game, &settings.glow);
        }
        let visual = visualizer_rect(area, settings);
        let level = if settings.visualizer || (edges && beat.is_none()) {
            let meter = self.meter.get_or_insert_with(AudioMeter::new);
            meter.target(game.pid);
            meter.level()
        } else {
            self.silence_visualizer();
            0.
        };
        let pulse = if sync_beat {
            beat.unwrap_or_else(|| VisualBeat {
                pulse: self.audio_pulse.update(level, dt),
                ..Default::default()
            })
        } else {
            VisualBeat::default()
        };
        if edges {
            effects::show_edges(ctx, area, settings, pulse.pulse);
        }
        if settings.visualizer {
            let peak = (level.powf(0.7) * settings.sensitivity.clamp(0.2, 3.)).clamp(0., 1.);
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
            show_visualizer(ctx, area, settings, &displayed, pulse);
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
            let (window, direction, maximum, outward) = trail_layout(area, rect, settings);
            if focused {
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
                self.trails = std::array::from_fn(|_| KeyAnimation::default());
            }
            show_keys(
                ctx,
                area,
                rect,
                window,
                settings,
                tap_keys,
                self.press,
                readouts,
                TrailView {
                    direction,
                    outward,
                    maximum,
                    trails: &self.trails,
                },
            );
        } else {
            self.press = [0.; 2];
            self.trails = std::array::from_fn(|_| KeyAnimation::default());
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
                passive_viewport(TITLE_NAME, panel, &settings.glow),
                |ctx, _| {
                    draw_title(ctx, &title, title_alpha(elapsed), &settings.glow);
                },
            );
            platform::nonactivating(TITLE_NAME);
        }
        crate::DESIGN_COLOR.set(design);
    }
}

struct EndCard {
    title: MapTitle,
    sample: Option<PpSample>,
    direct: bool,
    ended: Instant,
    started: Option<Instant>,
}

impl EndCard {
    fn replay(&self, session: &crate::model::Session) -> Option<PpSample> {
        let info = session.auto_replay.as_ref()?;
        let analysis = session.map_analysis.as_ref()?;
        let count =
            info.hit_counts?.into_iter().map(usize::from).sum::<usize>() + info.misses as usize;
        if count == 0
            || count != analysis.play_objects.len()
            || !session
                .window_titles
                .iter()
                .any(|name| map_title(name).as_ref() == Some(&self.title))
            || (crate::model::now() - info.timestamp - self.ended.elapsed().as_secs_f64()).abs()
                > 5.
        {
            return None;
        }
        Some(PpSample {
            pp: analysis.replay_pp? as f32,
            accuracy: (info.accuracy / 100.) as f32,
            max_combo: info.combo.into(),
            misses: info.misses.into(),
            complete: true,
            progress: 1.,
            ..Default::default()
        })
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        area: Rect,
        settings: &GameplaySettings,
        session: Option<&crate::model::Session>,
        now: Instant,
    ) -> bool {
        let since_end = now.duration_since(self.ended).as_secs_f32();
        if self.started.is_none() && (!self.direct || self.sample.is_none()) {
            if let Some(replay) = session.and_then(|s| self.replay(s)) {
                self.sample = Some(replay);
                self.direct = true;
            }
        }
        let Some(score) = self.sample else {
            return since_end < 6.;
        };
        if !self.direct && since_end < 0.45 {
            return true;
        }
        let age = now
            .duration_since(*self.started.get_or_insert(now))
            .as_secs_f32();
        if age >= 4. || area.width() < 370. || area.height() < 230. {
            return false;
        }
        let size = Vec2::new(480f32.min(area.width() - 50.), 164.);
        let panel = Rect::from_center_size(
            Pos2::new(
                area.center().x,
                area.bottom() - size.y / 2. - (area.height() * 0.10).clamp(25., 100.),
            ),
            size,
        );
        let name = "OsuGlass gameplay results";
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(name),
            passive_viewport(name, panel, &settings.glow),
            |ctx, _| {
                draw_result(ctx, &self.title, score, self.direct, age, &settings.glow);
            },
        );
        platform::nonactivating(name);
        true
    }
}

fn draw_result(
    ctx: &egui::Context,
    title: &MapTitle,
    score: PpSample,
    direct: bool,
    age: f32,
    glow: &GlowSettings,
) {
    let enter = smooth(age / 0.32);
    let exit = smooth((age - 3.55) / 0.45);
    let alpha = enter * (1. - exit);
    let mut p = ctx.layer_painter(egui::LayerId::background());
    p.set_opacity(alpha);
    let bounds = ctx.screen_rect().shrink(glow.outer_padding() + 1.);
    let rect = bounds
        .shrink2(Vec2::new((1. - alpha) * 22., 12.))
        .translate(Vec2::Y * (1. - alpha) * 11.);
    let c = rect.center();
    let accent = if score.record {
        Color32::from_rgb(255, 218, 122)
    } else {
        crate::design_rgb(211, 174, 255)
    };
    glow.draw_outer(&p, rect, 21., 1.);
    p.add(crate::rounded_gradient(
        rect,
        21.,
        1.,
        [51., 34., 87.],
        [15., 10., 32.],
        246,
        24,
    ));
    glow.draw(&p, rect, 21., 1.);
    let label = if score.record && direct {
        tr("Личный рекорд")
    } else if direct {
        tr("Карта завершена")
    } else {
        tr("Результат по нажатиям")
    };
    p.text(
        c - Vec2::Y * 51.,
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.),
        accent,
    );
    let mut title_job = egui::text::LayoutJob::simple(
        format!("{}  [{}]", title.song, title.difficulty),
        FontId::proportional(17.),
        Color32::WHITE,
        rect.width() - 34.,
    );
    title_job.wrap.max_rows = 1;
    title_job.wrap.break_anywhere = true;
    let galley = p.layout_job(title_job);
    p.galley(
        c - Vec2::new(galley.size().x / 2., 41.),
        galley,
        Color32::WHITE,
    );
    crate::neon_line(&p, c - Vec2::Y * 11., rect.width() * smooth(age / 0.6), 0.9);
    for (i, (label, value, tint)) in [
        (
            "PP",
            format!("{}{:.1}", if direct { "" } else { "≈" }, score.pp),
            accent,
        ),
        (
            tr("Точность"),
            format!("{:.2}%", score.accuracy * 100.),
            pp_color(score.accuracy),
        ),
        (
            tr("Макс. комбо"),
            format!("{}×", score.max_combo),
            Color32::WHITE,
        ),
        (
            tr("Промахи"),
            score.misses.to_string(),
            if score.misses == 0 {
                pp_color(1.)
            } else {
                pp_color(0.9)
            },
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let t = smooth((age - 0.12 - i as f32 * 0.055) / 0.27);
        let at = c + Vec2::new(
            (i as f32 - 1.5) * (rect.width() - 16.) / 4.,
            18. + 9. * (1. - t),
        );
        p.text(
            at,
            egui::Align2::CENTER_CENTER,
            value,
            FontId::proportional((rect.width() / 22.).min(21.)),
            tint.gamma_multiply(t),
        );
        p.text(
            at + Vec2::Y * 25.,
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.),
            Color32::WHITE.gamma_multiply(0.78 * t),
        );
    }
}

fn draw_title(ctx: &egui::Context, title: &MapTitle, alpha: f32, glow: &GlowSettings) {
    let bounds = ctx.screen_rect().shrink(2. + glow.outer_padding());
    let rect = Rect::from_center_size(
        bounds.center() + Vec2::new(0., 8. * (1. - alpha)),
        bounds.size() * (0.82 + 0.18 * alpha),
    );
    let painter = ctx.layer_painter(egui::LayerId::background());
    glow.draw_outer(&painter, rect, 22., alpha);
    painter.rect_filled(
        rect,
        22,
        crate::design_rgba(54, 31, 90, (210. * alpha) as u8),
    );
    glow.draw(&painter, rect, 22., alpha);
    painter.rect_stroke(
        rect,
        22,
        Stroke::new(
            1_f32,
            crate::design_rgba(224, 198, 255, (160. * alpha) as u8),
        ),
        egui::StrokeKind::Inside,
    );
    crate::neon_line(
        &painter,
        Pos2::new(rect.center().x, rect.top() + 4.),
        rect.width() * 0.45,
        0.68 * alpha,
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

// Fall back to repeated audio onsets if the beat grid is unavailable.
#[derive(Default)]
struct AudioPulse {
    mean: f32,
    previous: f32,
    warmup: f32,
    onset_age: f32,
    flash_age: Option<f32>,
}
impl AudioPulse {
    fn update(&mut self, peak: f32, dt: f32) -> f32 {
        self.warmup += dt;
        self.onset_age += dt;
        if let Some(age) = &mut self.flash_age {
            *age += dt;
        }
        self.mean += (peak - self.mean) * (1. - (-dt * 1.6).exp());
        if peak > 0.015
            && peak > self.mean * 1.3
            && peak > self.previous * 1.18
            && self.onset_age >= 0.18
        {
            if self.warmup > 1.0 && self.onset_age < 1. && self.flash_age.is_none_or(|t| t >= 0.34)
            {
                self.flash_age = Some(0.);
            }
            self.onset_age = 0.;
        }
        self.previous = peak;
        self.flash_age.map_or(0., |age| pulse_envelope(age * 1000.))
    }
}

fn demo_pulse(time: f32) -> VisualBeat {
    VisualBeat {
        pulse: pulse_envelope((time % 0.5) * 1000.),
        wave: (time % 4. >= 2.).then_some((time % 2.) / 2.),
        shock: (2.0..2.8)
            .contains(&(time % 4.))
            .then_some((time % 4. - 2.) / 0.8),
        split: smooth((time % 4. - 2.) / 0.15) * smooth((4. - time % 4.) / 0.15),
    }
}

fn wave_strength(i: usize, phase: f32) -> f32 {
    let distance = ((2 * i + 1) as f32 / HISTORY as f32 - 1.).abs();
    let t = (1. - (distance - (1.6 * phase - 0.3)).abs() / 0.3).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn draw_drop_lights(
    painter: &egui::Painter,
    rect: Rect,
    settings: &GameplaySettings,
    phase: f32,
    crest: &[f32; HISTORY],
    opacity: f32,
) {
    let strength = opacity * (settings.drop_glow / 100.).clamp(0., 1.);
    if strength <= 0. {
        return;
    }
    let clip = painter.clip_rect();
    let (axis, normal, span, half, room) = if settings.visualizer_vertical {
        (
            Vec2::Y,
            Vec2::X,
            rect.height(),
            rect.width() * 0.5,
            [clip.right() - rect.right(), rect.left() - clip.left()],
        )
    } else {
        (
            Vec2::X,
            -Vec2::Y,
            rect.width(),
            rect.height() * 0.5,
            [rect.top() - clip.top(), clip.bottom() - rect.bottom()],
        )
    };
    let [r, g, b] = settings.color;
    let [sr, sg, sb] = settings.color.map(|c| c + (255 - c) / 2);
    let mut halo = egui::Mesh::default();
    for (out, margin) in [(normal, room[0]), (-normal, room[1])] {
        let reach = half + margin.clamp(0., DROP_MARGIN);
        for (i, &light) in crest.iter().enumerate() {
            let at = (i as f32 + 0.5) / HISTORY as f32 - 0.5;
            let origin = rect.center() + axis * (span * at);
            let edge = (i.min(HISTORY - 1 - i) as f32 * 0.5).min(1.);
            let tint =
                Color32::from_rgba_unmultiplied(r, g, b, (strength * edge * light * 175.) as u8);
            let k = halo.vertices.len() as u32;
            halo.colored_vertex(origin, Color32::TRANSPARENT);
            halo.colored_vertex(origin + out * (half * 0.8), tint);
            halo.colored_vertex(origin + out * reach, Color32::TRANSPARENT);
            if i > 0 {
                for j in [k, k + 1] {
                    halo.add_triangle(j - 3, j, j + 1);
                    halo.add_triangle(j - 3, j + 1, j - 2);
                }
            }

            // Derive each spark's flight from the wave so it stays smooth at any frame rate.
            let seed = ((i * 17 + if out == normal { 0 } else { 13 }) % 31) as f32 / 31.;
            let life = (phase - (at.abs() * 2. + 0.12) / 1.6 - seed * 0.08) / 0.23;
            if !(0.0..1.0).contains(&life) {
                continue;
            }
            let fade = 4. * life * (1. - life);
            let distance =
                half * 0.6 + (reach - half * 0.6 - 4.) * (0.65 + 0.35 * seed) * life * (2. - life);
            let head = origin
                + out * distance
                + axis * (seed - 0.5) * life * (span / HISTORY as f32).min(16.);
            let light = Color32::from_rgba_unmultiplied(sr, sg, sb, (strength * fade * 250.) as u8);
            painter.line_segment(
                [head - out * (2. + seed * 5.), head],
                Stroke::new(1.3_f32, light),
            );
            if i % 4 == 2 {
                let ray = axis * (3. * fade);
                painter.line_segment([head - ray, head + ray], Stroke::new(1_f32, light));
            }
        }
    }
    painter.add(halo);
}

fn palette_color(palette: [[u8; 3]; 3], phase: f32) -> [f32; 3] {
    let p = phase.rem_euclid(1.) * 3.;
    let i = p as usize % 3;
    mix(
        palette[i].map(f32::from),
        palette[(i + 1) % 3].map(f32::from),
        smooth(p.fract()),
    )
}

fn floating_lights(
    painter: &egui::Painter,
    rect: Rect,
    vertical: bool,
    time: f32,
    colors: &[Color32; HISTORY],
    amount: f32,
) {
    if amount <= 0. {
        return;
    }
    let area = rect
        .expand2(if vertical {
            Vec2::new(25., 0.)
        } else {
            Vec2::new(0., 32.)
        })
        .intersect(painter.clip_rect());
    if !area.is_positive() {
        return;
    }
    for i in 0..24 {
        let seed = (i * 17 % 29) as f32 / 29.;
        let age = (time * (0.14 + seed * 0.14) + i as f32 * 0.618).fract();
        let x = (i as f32 + 0.5) / 24. + 0.018 * (time * 1.7 + i as f32).sin();
        let p = area.lerp_inside(Vec2::new(x, 1. - age));
        let color = colors[((if vertical { 1. - age } else { x }) * (HISTORY - 1) as f32) as usize];
        let fade = amount * 4. * age * (1. - age);
        let radius = 0.9 + seed * 1.1;
        painter.circle_filled(p, radius * 2.7, color.gamma_multiply(fade * 0.23));
        painter.circle_filled(p, radius, color.gamma_multiply(fade));
    }
}

fn draw_visualizer(
    painter: &egui::Painter,
    rect: Rect,
    settings: &GameplaySettings,
    history: &[f32; HISTORY],
    pulse: VisualBeat,
) {
    let time = painter.ctx().input(|i| i.time) as f32;
    let shock = pulse.shock;
    let split = settings.rgb_split.amount() * pulse.split * (0.68 + 0.32 * pulse.pulse);
    let effect = if settings.pulse_on_drop {
        pulse
    } else {
        VisualBeat::default()
    };
    let pulse = effect.pulse.clamp(0., 1.) * 0.42;
    let crest: [f32; HISTORY] =
        std::array::from_fn(|i| effect.wave.map_or(0., |phase| wave_strength(i, phase)));
    let history: [f32; HISTORY] = std::array::from_fn(|i| {
        let v = history[i];
        v + (1. - v) * (0.06 * pulse + 0.12 * crest[i])
    });
    let base = settings.opacity.clamp(0., 100.) / 100.;
    let opacity = base + base * (1. - base) * pulse;
    let gradient = settings.gradient.amount();
    let colors: [Color32; HISTORY] = std::array::from_fn(|i| {
        let mut rgb = settings.color.map(f32::from);
        if gradient > 0. {
            rgb = mix(
                rgb,
                palette_color(settings.palette, i as f32 / HISTORY as f32 - time / 9.),
                gradient,
            );
        }
        rgba(mix(rgb, [255.; 3], 0.52 * pulse), opacity)
    });
    let highlight = |i: usize| {
        colors[i]
            .lerp_to_gamma(Color32::from_white_alpha((opacity * 255.) as u8), 0.78)
            .gamma_multiply(crest[i] * 0.72)
    };
    let soft = settings.glow.tint(opacity * (0.85 + 0.15 * pulse));
    let glow_radius = settings.glow.extent() * 0.6;
    let outer_radius = settings
        .glow
        .outer_radius
        .clamp(1., GlowSettings::MAX_OUTER_RADIUS)
        * 0.6;
    let outer_color = settings.glow.outer_tint(opacity * (0.45 + 0.5 * pulse));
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
    let axis = if vertical { Vec2::Y } else { Vec2::X };
    let normal = if vertical { Vec2::X } else { -Vec2::Y };
    let channels = [
        (
            -axis * (3.6 * split),
            rgba([255., 48., 100.], opacity * split * 0.85),
        ),
        (
            axis * (3.6 * split),
            rgba([30., 233., 255.], opacity * split * 0.85),
        ),
    ];
    let line_color = move || {
        egui::epaint::PathStroke::new_uv(2_f32, move |_, p| {
            let i = (((p - rect.min).dot(axis) / step) - 0.5).clamp(0., (HISTORY - 1) as f32);
            colors[i as usize].lerp_to_gamma(colors[i.ceil() as usize], i.fract())
        })
    };
    effects::aurora(painter, rect, settings);
    floating_lights(
        painter,
        rect,
        vertical,
        time,
        &colors,
        settings.floating.amount(),
    );
    if let Some(phase) = effect.wave {
        draw_drop_lights(painter, rect, settings, phase, &crest, opacity);
    }
    match settings.style {
        VisualStyle::Bars => {
            let mirror = settings.reflection.amount();
            let reserve = smooth(mirror * 4.);
            let mut reflection = egui::Mesh::default();
            for (index, value) in history.iter().enumerate() {
                let height = 2.0 + value * half * (2. - 0.62 * reserve);
                let width = (step * 0.64).max(1.);
                let offset = if vertical {
                    0.
                } else {
                    height / 2. - half - 1.
                };
                let center = point(index, 0.)
                    + normal * (offset + reserve * (height * 0.5 - half * 0.38 - offset));
                let bar = Rect::from_center_size(
                    center,
                    if vertical {
                        Vec2::new(height, width)
                    } else {
                        Vec2::new(width, height)
                    },
                );
                if mirror > 0. {
                    let foot = center - normal * (height / 2. + 2.);
                    let j = reflection.vertices.len() as u32;
                    for t in [0., 1.] {
                        let tint = colors[index].gamma_multiply((1. - t) * mirror * 0.7);
                        for side in [-0.5, 0.5] {
                            reflection.colored_vertex(
                                foot - normal * (t * height * 0.40 * reserve)
                                    + axis * (width * side),
                                tint,
                            );
                        }
                    }
                    reflection.add_triangle(j, j + 1, j + 2);
                    reflection.add_triangle(j + 2, j + 1, j + 3);
                }
                if split > 0. {
                    for (shift, tint) in channels {
                        painter.rect_filled(bar.translate(shift), 4, tint);
                    }
                }
                if settings.glow.outer_intensity > 0. {
                    painter.rect_filled(
                        bar.expand(outer_radius),
                        4 + outer_radius.round() as u8,
                        outer_color,
                    );
                }
                painter.rect_filled(bar, 4, colors[index]);
                if crest[index] > 0. {
                    painter.rect_filled(bar, 4, highlight(index));
                }
                if settings.glow.intensity > 0. {
                    painter.rect_stroke(
                        bar,
                        4,
                        Stroke::new(glow_radius.min(width / 2.), soft),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            if !reflection.is_empty() {
                painter.add(reflection);
            }
        }
        VisualStyle::Wave => {
            for sign in [-1., 1.] {
                let points: Vec<_> = history
                    .iter()
                    .enumerate()
                    .map(|(i, v)| point(i, sign * v))
                    .collect();
                if settings.glow.outer_intensity > 0. {
                    painter.add(Shape::line(
                        points.clone(),
                        Stroke::new(2. + outer_radius * 2., outer_color),
                    ));
                }
                if split > 0. {
                    for (shift, tint) in channels {
                        painter.add(Shape::line(
                            points.iter().map(|p| *p + shift).collect(),
                            Stroke::new(2_f32, tint),
                        ));
                    }
                }
                painter.add(Shape::line(points.clone(), line_color()));
                for (i, pair) in points.windows(2).enumerate() {
                    if crest[i] > 0. {
                        painter.line_segment(
                            [pair[0], pair[1]],
                            Stroke::new(2. + crest[i], highlight(i)),
                        );
                    }
                }
                if settings.glow.intensity > 0. {
                    painter.add(Shape::line(points, Stroke::new(glow_radius.min(1.4), soft)));
                }
            }
        }
        VisualStyle::Liquid => {
            // Smooth the sampled spectrum before drawing two flowing layers.
            for layer in [0., 1.] {
                let mut mesh = egui::Mesh::default();
                let levels: [f32; HISTORY] = std::array::from_fn(|i| {
                    let band = &history[i.saturating_sub(2)..(i + 3).min(HISTORY)];
                    let v = band.iter().sum::<f32>() / band.len() as f32;
                    let ripple = (time * (2.2 + layer * 0.6) + i as f32 * 0.32 + layer * 2.).sin();
                    v * (1.55 - layer * 0.48 + 0.32 * ripple) + 0.1 * crest[i]
                });
                let mut surface = Vec::with_capacity(HISTORY * 3);
                // Quadratic B-spline keeps the waterline smooth between audio samples.
                for i in 0..HISTORY * 3 {
                    let k = i / 3;
                    let t = (i % 3) as f32 / 3.;
                    let next = (k + 1).min(HISTORY - 1);
                    let a = 0.5 * (1. - t).powi(2);
                    let c = 0.5 * t * t;
                    let level = a * levels[k.saturating_sub(1)]
                        + (1. - a - c) * levels[k]
                        + c * levels[next];
                    let floor = point(k, -1.) + axis * step * (t - 0.5);
                    let edge = floor + normal * (level.clamp(0., 2.) * half);
                    surface.push(edge);
                    let tint = colors[k]
                        .lerp_to_gamma(colors[next], t)
                        .gamma_multiply(0.55 + layer * 0.4);
                    mesh.colored_vertex(floor, tint.gamma_multiply(0.13));
                    mesh.colored_vertex(edge, tint);
                    if i > 0 {
                        let j = i as u32 * 2;
                        mesh.add_triangle(j - 2, j - 1, j);
                        mesh.add_triangle(j, j - 1, j + 1);
                    }
                }
                painter.add(mesh);
                if split > 0. {
                    for (shift, tint) in channels {
                        painter.add(Shape::line(
                            surface
                                .iter()
                                .map(|p| *p + shift + normal * shift.dot(axis))
                                .collect(),
                            Stroke::new(2_f32, tint),
                        ));
                    }
                }
                if settings.glow.outer_intensity > 0. {
                    painter.add(Shape::line(
                        surface.clone(),
                        Stroke::new(outer_radius + 2., outer_color),
                    ));
                }
                painter.add(Shape::line(surface, line_color()));
            }
        }
        VisualStyle::Dots => {
            for (index, value) in history.iter().enumerate() {
                let radius = 1.5 + value * (step * 0.4).min(5.);
                if settings.glow.outer_intensity > 0. {
                    painter.circle_filled(point(index, *value), radius + outer_radius, outer_color);
                }
                if split > 0. {
                    for (shift, tint) in channels {
                        painter.circle_filled(point(index, *value) + shift, radius, tint);
                    }
                }
                painter.circle_filled(point(index, *value), radius, colors[index]);
                if crest[index] > 0. {
                    painter.circle_filled(
                        point(index, *value),
                        radius + crest[index],
                        highlight(index),
                    );
                }
                if settings.glow.intensity > 0. {
                    painter.circle_stroke(
                        point(index, *value),
                        radius * 0.65,
                        Stroke::new(glow_radius.min(radius * 0.3), soft),
                    );
                }
            }
        }
    }
    if let Some(t) = shock.filter(|_| settings.shockwave.amount() > 0.) {
        let power = settings.shockwave.amount() * (1. - smooth(t));
        let extent = axis * (step * HISTORY as f32 * 0.49) + normal.abs() * (half + 22.);
        let radius = extent * (0.06 + 0.94 * t * (2. - t));
        let tint = colors[HISTORY / 2]
            .lerp_to_gamma(Color32::from_white_alpha((opacity * 255.) as u8), 0.52);
        for (width, strength) in [(7_f32, 0.25), (1.8, 1.)] {
            painter.add(Shape::ellipse_stroke(
                rect.center(),
                radius,
                Stroke::new(width, tint.gamma_multiply(power * strength)),
            ));
        }
    }
}

pub(super) fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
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
    let base = crate::design_rgb(80, 46, 128).to_array();
    let base = [base[0] as f32, base[1] as f32, base[2] as f32];
    let cross = if settings.keys_vertical {
        rect.width()
    } else {
        rect.height()
    };
    let scale = settings.key_scale.clamp(0.6, 1.6);
    let pad = (8. * scale).min(cross * 0.13);
    let gap = if settings.keys_vertical {
        (12. * scale).min(rect.height() * 0.2)
    } else {
        (48. * scale).min((rect.width() - 2. * pad).max(0.) * 0.42)
    };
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
                    if view.outward && i == 0 {
                        -view.direction
                    } else {
                        view.direction
                    },
                    view.maximum,
                    trail_color,
                    trail_opacity,
                    settings.key_trail_thickness,
                    &settings.glow,
                    settings.key_gradient.amount(),
                );
            }
        }
    }
    for i in 0..2 {
        let t = press[i].clamp(0., 1.);
        let key_rect = key_rects[i];
        let animation = trails.as_ref().map(|view| &view.trails[i]);
        let heat = animation.map_or(0., |a| smooth(a.heat)) * settings.key_heat.amount();
        let speed = animation.map_or(0., |a| smooth((a.rate - 1.6) / 6.))
            * settings.key_speed_glow.amount();
        let hot = [255., 106., 45.];
        let mut glow = settings.glow.clone();
        glow.intensity *= 1. + speed * 2.;
        glow.outer_intensity *= 1. + speed * 3.;
        glow.outer_color = mix(glow.outer_color.map(f32::from), hot, heat).map(|c| c as u8);
        glow.color = mix(glow.color.map(f32::from), hot, heat).map(|c| c as u8);
        glow.draw_outer(painter, key_rect, key_radius, opacity * (0.75 + 0.25 * t));
        let fill = mix(mix(base, accent, t), hot, heat * 0.52);
        painter.rect_filled(
            key_rect,
            key_radius,
            rgba(fill, (0.50 + 0.40 * t) * opacity),
        );
        glow.draw(painter, key_rect, key_radius, opacity * (0.50 + 0.50 * t));
        if let Some(anim) = animation {
            anim.paint_burst(painter, key_rect, settings, opacity, mix(accent, hot, heat));
        }
        painter.rect_stroke(
            key_rect,
            key_radius,
            Stroke::new(
                (key_h * 0.035).max(1.0_f32),
                rgba(
                    mix(
                        mix([224., 204., 250.], [255., 255., 255.], t),
                        [255., 157., 70.],
                        heat,
                    ),
                    (0.46 + 0.44 * t) * opacity,
                ),
            ),
            egui::StrokeKind::Inside,
        );
        crate::neon_line(
            painter,
            Pos2::new(key_rect.center().x, key_rect.top() + 3.6),
            key_w * 0.68,
            opacity * (0.40 + 0.52 * t),
        );
        let rows = settings.show_key_count as u8;
        let line = if rows == 0 {
            key_rect.height()
        } else {
            key_rect.height() / (rows as f32 + 1.4)
        };
        let mut y = key_rect.center().y - rows as f32 * line / 2.;
        // Interpolating black and white would leave grey labels halfway through a press.
        let bright =
            (0.2126 * fill[0] + 0.7152 * fill[1] + 0.0722 * fill[2]) * (0.5 + 0.4 * t) > 118.;
        let color = rgba(
            if bright { [18., 10., 34.] } else { [255.; 3] },
            (0.90 + 0.09 * t) * opacity,
        );
        let mut draw_line = |text: &str, factor: f32| {
            let len = text.chars().count().max(1) as f32;
            let size = (line * factor).min(key_w * 0.86 / (len * 0.62)).max(4.);
            let label = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
            let pos = Pos2::new(key_rect.center().x, y) - label.size() * 0.5;
            if !bright {
                painter.galley_with_override_text_color(
                    pos + Vec2::Y,
                    label.clone(),
                    Color32::from_black_alpha((opacity * 185.) as u8),
                );
            }
            painter.galley(pos, label, color);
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
    trail: &KeyAnimation,
    direction: Vec2,
    maximum: f32,
    accent: [f32; 3],
    opacity: f32,
    thickness_percent: f32,
    glow: &GlowSettings,
    gradient: f32,
) {
    let vertical = direction.y != 0.;
    let cross = if vertical { key.width() } else { key.height() };
    let thickness = (cross * thickness_percent.clamp(2., 100.) / 100.).max(1.);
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
        if gradient > 0. {
            // Fade the halo and the fill together, including the detached portion of a hold.
            let mut mesh = glow.outer_mesh(rect, radius, alpha).unwrap_or_default();
            let start = mesh.vertices.len();
            let mut points = Vec::new();
            egui::epaint::tessellator::path::rounded_rectangle(&mut points, rect, radius.into());
            let mut path = egui::epaint::tessellator::Path::default();
            path.add_line_loop(&points);
            path.fill(
                1. / painter.ctx().pixels_per_point(),
                Color32::WHITE,
                &mut mesh,
            );
            let fill_end = mesh.vertices.len();
            if glow.intensity > 0. {
                let stroke = Stroke::new(
                    (glow.extent() * 0.4).min(thickness / 2.),
                    glow.tint(alpha * 0.72),
                );
                path.stroke_closed(
                    1. / painter.ctx().pixels_per_point(),
                    &stroke.into(),
                    &mut mesh,
                );
            }
            for (i, v) in mesh.vertices.iter_mut().enumerate() {
                let t = (0.5 + (v.pos - center).dot(direction) / length).clamp(0., 1.);
                let fade = 1. - gradient * smooth(t);
                if i < start || i >= fill_end {
                    v.color = v.color.gamma_multiply(fade);
                } else {
                    let highlight = gradient * (1. - t) * 0.33;
                    v.color = rgba(
                        mix(accent, [255.; 3], highlight),
                        v.color.a() as f32 / 255. * alpha * fade,
                    );
                }
            }
            painter.add(mesh);
            continue;
        }
        glow.draw_outer(painter, rect, radius, alpha);
        painter.rect_filled(rect, radius, rgba(accent, alpha));
        if glow.intensity > 0. {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(
                    (glow.extent() * 0.4).min(thickness / 2.),
                    glow.tint(alpha * 0.72),
                ),
                egui::StrokeKind::Inside,
            );
        }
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
    painter.rect_filled(
        rect,
        radius,
        crate::design_rgba(
            body[0] as u8,
            body[1] as u8,
            body[2] as u8,
            (0.94 * 255.) as u8,
        ),
    );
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
        draw_visualizer(
            &painter.with_clip_rect(shown),
            shown.shrink(2.),
            settings,
            &demo,
            VisualBeat::default(),
        );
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
    super::paired_settings(ui, |ui, column| {
        ui.spacing_mut().item_spacing.y = 5.;
        if column == 0 {
            ui.label(
                egui::RichText::new(tr("Эффекты"))
                    .strong()
                    .color(crate::design_rgb(216, 189, 255)),
            );
            settings.adaptive.control(
        ui,
        "Adaptive Colors",
        "Подбирает цвета виджетов и панелей по фону карты. В предпросмотре используется бирюзовый пример.",
    );
            ui.add_enabled_ui(settings.visualizer, |ui| {
                settings
                    .aurora
                    .control(ui, "Aurora", "Плавные переливы света за визуализатором.");
            });
            settings.edge_glow.control(
                ui,
                "Edge Glow",
                "Подсвечивает края игрового окна в такт даже при скрытом визуализаторе.",
            );
            ui.add_enabled_ui(settings.visualizer, |ui| {
                settings.shockwave.control(
                    ui,
                    "Shockwave",
                    "Световое кольцо в начале самых сильных пиков сложности.",
                );
                settings.floating.control(
                    ui,
                    tr("Частицы"),
                    "Светящиеся частицы медленно поднимаются над графиком.",
                );
                settings
                    .rgb_split
                    .control(ui, "RGB Split", "Цветные контуры на пиках сложности.");
                ui.add_enabled_ui(settings.style == VisualStyle::Bars, |ui| {
                    settings.reflection.control(
                        ui,
                        tr("Отражение"),
                        "Затухающее отражение доступно в стиле «Столбики».",
                    );
                });
            });
            visualizer_sample(ui, settings);
            ui.separator();
            ui.label(
                egui::RichText::new(tr("Во время игры"))
                    .strong()
                    .color(crate::design_rgb(216, 189, 255)),
            );
            super::labelled_switch(
                ui,
                tr("Название карты внизу экрана"),
                &mut settings.show_title,
            );
            super::labelled_switch(ui, tr("Показывать счётчик PP"), &mut settings.show_pp);
            let scores = settings.needs_score();
            if scores {
                super::labelled_switch(
                    ui,
                    tr("PP по данным osu! stable"),
                    &mut settings.pp_from_game,
                );
                if settings.pp_from_game {
                    ui.small(tr("Читает память игры для PP и синхронизации пульсации. Моды определяются автоматически. Прочерк означает, что данные недоступны."));
                }
            }
            if scores && !settings.pp_from_game {
                ui.small(tr(
                    "Встроенная оценка PP по карте и нажатиям. DT и HT определяются по темпу.",
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Моды для PP"));
                    for (name, bit) in [("HD", 8), ("HR", 16), ("EZ", 2), ("FL", 1024), ("NF", 1)] {
                        if ui
                            .selectable_label(settings.pp_mods & bit != 0, name)
                            .clicked()
                        {
                            settings.pp_mods ^= bit;
                            if bit == 16 {
                                settings.pp_mods &= !2;
                            }
                            if bit == 2 {
                                settings.pp_mods &= !16;
                            }
                        }
                    }
                });
            }
        } else {
            ui.label(
                egui::RichText::new(tr("Стиль"))
                    .strong()
                    .color(crate::design_rgb(216, 189, 255)),
            );
            super::labelled_switch(ui, tr("Звуковой визуализатор"), &mut settings.visualizer);
            ui.add_enabled_ui(settings.visualizer, |ui| {
                super::labelled_switch(
                    ui,
                    tr("Пульсация в такт и волна на дропе"),
                    &mut settings.pulse_on_drop,
                );
                ui.add_enabled_ui(settings.pulse_on_drop, |ui| {
                    ui.label(tr("Сияние и искры на дропе"));
                    ui.spacing_mut().slider_width = (ui.available_width() - 68.).clamp(60., 360.);
                    ui.add(
                        egui::Slider::new(&mut settings.drop_glow, 0.0..=100.)
                            .fixed_decimals(0)
                            .suffix("%"),
                    );
                });
                ui.separator();
                ui.spacing_mut().slider_width = (ui.available_width() - 208.).clamp(58., 260.);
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
                            for style in [
                                VisualStyle::Bars,
                                VisualStyle::Wave,
                                VisualStyle::Dots,
                                VisualStyle::Liquid,
                            ] {
                                ui.selectable_value(&mut settings.style, style, style.label());
                            }
                        });
                    ui.color_edit_button_srgb(&mut settings.color);
                });
                settings.gradient.control(
                    ui,
                    tr("Градиент"),
                    "Плавный переход между тремя выбранными цветами.",
                );
                if settings.gradient.enabled {
                    ui.horizontal(|ui| {
                        ui.label(tr("Палитра"));
                        for color in &mut settings.palette {
                            ui.color_edit_button_srgb(color);
                        }
                    });
                }
                ui.add(
                    egui::Slider::new(&mut settings.opacity, 5.0..=100.)
                        .text(tr("Непрозрачность"))
                        .suffix("%"),
                );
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
                ui.add(
                    egui::Slider::new(&mut settings.sensitivity, 0.2..=3.)
                        .text(tr("Чувствительность")),
                );
                ui.add(egui::Slider::new(&mut settings.x, 0.0..=100.).text(tr("Положение X")));
                ui.add(egui::Slider::new(&mut settings.y, 0.0..=100.).text(tr("Положение Y")));
            });
        }
    });
}

fn visualizer_sample(ui: &mut egui::Ui, settings: &GameplaySettings) {
    if settings.visualizer || settings.edge_glow.amount() > 0. {
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width(),
                if settings.visualizer_vertical {
                    124.
                } else {
                    48. + 2. * effects::AURORA_MARGIN
                },
            ),
            egui::Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12, crate::design_rgb(13, 10, 26));
        let rect = rect.shrink(5.);
        let settings = &settings.adapted(Some(effects::DEMO_COLOR));
        let pulse = demo_pulse(ui.input(|i| i.time) as f32);
        effects::preview_edges(&painter, rect, settings, pulse.pulse);
        if !settings.visualizer {
            return;
        }
        let rect = if settings.visualizer_vertical {
            Rect::from_center_size(rect.center(), Vec2::new(64., rect.height()))
        } else {
            rect.shrink2(Vec2::new(0., effects::AURORA_MARGIN))
        };
        let time = ui.input(|i| i.time) as f32;
        let demo = std::array::from_fn(|i| 0.2 + 0.65 * (i as f32 * 0.33 - time * 3.).sin().abs());
        draw_visualizer(&painter, rect.shrink(4.), settings, &demo, pulse);
    }
}

pub fn keys_settings_ui(
    ui: &mut egui::Ui,
    settings: &mut GameplaySettings,
    keys: [u32; 2],
    screen: [f32; 2],
) {
    super::labelled_switch(
        ui,
        tr("Визуализация нажатий клавиш"),
        &mut settings.show_keys,
    );
    ui.add_enabled_ui(settings.show_keys, |ui| {
        super::paired_settings(ui, |ui, column| {
            ui.spacing_mut().item_spacing.y = 5.;
            if column == 0 {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut settings.keys_vertical, false, tr("Горизонтально"));
                    ui.selectable_value(&mut settings.keys_vertical, true, tr("Вертикально"));
                });
                ui.strong(tr("Эффекты"));
                settings.key_wave.control(
                    ui,
                    tr("Волна"),
                    "При нажатии волна расходится внутри клавиши.",
                );
                settings
                    .key_sparks
                    .control(ui, tr("Искры"), "Искры при отпускании клавиши.");
                settings.key_speed_glow.control(
                    ui,
                    tr("Свет по темпу"),
                    "Чем быстрее нажатия, тем ярче свечение клавиши.",
                );
                settings.key_heat.control(
                    ui,
                    tr("Перегрев"),
                    "На длинных стримах клавиша нагревается и остывает в паузах.",
                );
                ui.add_enabled_ui(settings.show_key_duration, |ui| {
                    settings.key_gradient.control(
                        ui,
                        tr("Градиент"),
                        "Полоски плавно растворяются к концу.",
                    );
                });
                if settings.show_keys {
                    key_sample(ui, settings, keys, screen);
                }
            } else {
                ui.spacing_mut().slider_width = (ui.available_width() - 222.).clamp(54., 260.);
                super::labelled_switch(
                    ui,
                    tr("Полоски удержания клавиш"),
                    &mut settings.show_key_duration,
                );
                ui.add_enabled_ui(settings.show_key_duration, |ui| {
                    ui.add(
                        egui::Slider::new(&mut settings.key_trail_length, 60.0..=420.)
                            .text(tr("Длина линий"))
                            .suffix(" px"),
                    );
                    ui.add(
                        egui::Slider::new(&mut settings.key_trail_thickness, 2.0..=100.)
                            .text(tr("Толщина линий"))
                            .suffix("%")
                            .fixed_decimals(0),
                    )
                    .on_hover_text(tr("Толщина относительно размера клавиши"));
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
                                    TrailDirection::Outward,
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
                ui.separator();
                super::labelled_switch(
                    ui,
                    tr("Количество нажатий каждой клавиши"),
                    &mut settings.show_key_count,
                );
                ui.add(
                    egui::Slider::new(&mut settings.key_opacity, 10.0..=100.)
                        .text(tr("Непрозрачность"))
                        .suffix("%"),
                );
                ui.add(egui::Slider::new(&mut settings.key_scale, 0.6..=1.6).text(tr("Размер")));
                ui.add(egui::Slider::new(&mut settings.keys_x, 0.0..=100.).text(tr("Положение X")));
                ui.add(egui::Slider::new(&mut settings.keys_y, 0.0..=100.).text(tr("Положение Y")));
            }
        });
    });
}

fn key_sample(ui: &mut egui::Ui, settings: &GameplaySettings, keys: [u32; 2], screen: [f32; 2]) {
    let labels = keys.map(platform::key_name);
    let size = key_widget_size(settings);
    let screen_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(screen[0], screen[1]));
    let (_, direction, _, outward) =
        trail_layout(screen_rect, keys_rect(screen_rect, settings), settings);
    let preview_length = if settings.show_key_duration {
        let length = (settings.key_trail_length * 0.25).min(100.);
        if direction.x != 0. {
            length.min((ui.available_width() - size.x - 8.).max(0.) / if outward { 2. } else { 1. })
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
                + 44.
                + if direction.x != 0. {
                    0.
                } else {
                    preview_length * if outward { 2. } else { 1. }
                },
        ),
        egui::Sense::hover(),
    );
    let widget = Rect::from_center_size(
        rect.center() - direction * (if outward { 0. } else { preview_length / 2. }),
        size.min(rect.size()),
    );
    let KeyPreview {
        press,
        readouts,
        trails: preview_trails,
        ..
    } = preview_keys(ui.ctx(), settings, keys, preview_length, true);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 12, crate::design_rgb(13, 10, 26));
    draw_keys(
        &painter,
        widget,
        settings,
        &labels,
        press,
        readouts,
        Some(TrailView {
            direction,
            outward,
            maximum: preview_length,
            trails: &preview_trails,
        }),
    );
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
    fn audio_pulse_ignores_isolated_peaks_and_fades_between_beats() {
        let mut detector = AudioPulse::default();
        for _ in 0..75 {
            assert_eq!(detector.update(0.05, 0.02), 0.);
        }
        assert_eq!(detector.update(0.7, 0.02), 0.);
        for _ in 0..24 {
            assert_eq!(detector.update(0.05, 0.02), 0.);
        }
        assert_eq!(detector.update(0.7, 0.02), 1.);
        for _ in 0..12 {
            detector.update(0.05, 0.02);
        }
        assert_eq!(detector.update(0.7, 0.02), 0.);
        for _ in 0..60 {
            assert_eq!(detector.update(0.7, 0.02), 0.);
        }
        assert_eq!(demo_pulse(1.).pulse, 1.);
        assert_eq!(demo_pulse(1.).wave, None);
        assert_eq!(demo_pulse(2.).wave, Some(0.));
        assert!(wave_strength(19, 0.2) > 0.9 && wave_strength(0, 0.2) == 0.);
        assert!(wave_strength(0, 0.8) > 0.9 && wave_strength(19, 0.8) == 0.);
        for i in 0..HISTORY {
            assert!((wave_strength(i, 0.44) - wave_strength(HISTORY - 1 - i, 0.44)).abs() < 0.001);
        }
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
    fn drop_window_respects_monitor_edges_and_widget_position() {
        let area = Rect::from_min_size(Pos2::new(-1920., -240.), Vec2::new(1920., 1080.));
        for vertical in [true, false] {
            for position in [0., 50., 100.] {
                let mut settings = GameplaySettings {
                    visualizer_vertical: vertical,
                    x: position,
                    y: position,
                    ..Default::default()
                };
                let widget = visualizer_rect(area, &settings);
                let window = visualizer_window(area, widget, &settings);
                assert!(area.contains_rect(window) && window.contains_rect(widget));
                settings.drop_glow = 0.;
                assert_eq!(widget, visualizer_rect(area, &settings));
                assert!(window.contains_rect(visualizer_window(area, widget, &settings)));
                if position == 50. {
                    let extra = window.size() - widget.size();
                    assert!((if vertical { extra.x } else { extra.y }) >= DROP_MARGIN * 2.);
                }
            }
        }
    }

    #[test]
    fn sparks_reach_beyond_widget_and_fade_before_next_wave() {
        let ctx = egui::Context::default();
        for vertical in [true, false] {
            let settings = GameplaySettings {
                visualizer_vertical: vertical,
                ..Default::default()
            };
            let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600., 900.));
            let widget = visualizer_rect(area, &settings);
            let window = visualizer_window(area, widget, &settings);
            for phase in [0., 0.5, 1.] {
                let frame = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(window),
                        ..Default::default()
                    },
                    |ctx| {
                        draw_drop_lights(
                            &ctx.layer_painter(egui::LayerId::background()),
                            widget,
                            &settings,
                            phase,
                            &[0.; HISTORY],
                            1.,
                        );
                    },
                );
                let sparks: Vec<_> = frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::LineSegment { points, .. } => Some(points[1]),
                        _ => None,
                    })
                    .collect();
                assert!(sparks.iter().all(|p| window.contains(*p)));
                assert_eq!(sparks.iter().any(|p| !widget.contains(*p)), phase == 0.5);
            }
        }
    }

    #[test]
    fn drop_lights_only_render_on_enabled_peaks() {
        let ctx = egui::Context::default();
        let count = |drop_glow, pulse_on_drop, time| {
            let settings = GameplaySettings {
                drop_glow,
                pulse_on_drop,
                ..Default::default()
            };
            ctx.run(Default::default(), |ctx| {
                draw_visualizer(
                    &ctx.layer_painter(egui::LayerId::background()),
                    Rect::from_min_size(Pos2::new(30., 30.), Vec2::new(440., 80.)),
                    &settings,
                    &[0.6; HISTORY],
                    demo_pulse(time),
                );
            })
            .shapes
            .len()
        };
        assert_eq!(count(65., true, 1.), count(0., true, 1.));
        assert_eq!(count(65., false, 3.), count(0., false, 3.));
        assert!(count(65., true, 3.) > count(0., true, 3.) + 1);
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
    fn trail_thickness_changes_cross_axis_in_both_orientations() {
        let ctx = egui::Context::default();
        let key = Rect::from_min_size(Pos2::new(100., 100.), Vec2::new(60., 50.));
        let trail = KeyAnimation {
            active: TrailSegment {
                length: 40.,
                opacity: 1.,
                offset: 0.,
            },
            ..Default::default()
        };
        let glow = GlowSettings {
            intensity: 0.,
            outer_intensity: 0.,
            ..Default::default()
        };
        for direction in [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y] {
            for amount in [10., 50., 100.] {
                let output = ctx.run(egui::RawInput::default(), |ctx| {
                    draw_hold_trails(
                        &ctx.layer_painter(egui::LayerId::background()),
                        key,
                        &trail,
                        direction,
                        100.,
                        [190., 143., 255.],
                        1.,
                        amount,
                        &glow,
                        0.,
                    );
                });
                let rect = output
                    .shapes
                    .iter()
                    .find_map(|s| {
                        if let Shape::Rect(shape) = &s.shape {
                            Some(shape.rect)
                        } else {
                            None
                        }
                    })
                    .expect("trail");
                let (thickness, length, cross) = if direction.y != 0. {
                    (rect.width(), rect.height(), key.width())
                } else {
                    (rect.height(), rect.width(), key.height())
                };
                assert!((thickness - cross * amount / 100.).abs() < 0.01);
                assert!((length - 40.).abs() < 0.01);
            }
        }
        let mut settings = GameplaySettings::default();
        settings.key_trail_thickness = 36.;
        let restored: GameplaySettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(restored.key_trail_thickness, 36.);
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
        assert!(parsed.pulse_on_drop);
        assert_eq!(parsed.drop_glow, 65.);
        assert!(!parsed.keys_vertical);
        assert!(parsed.show_key_duration && parsed.show_key_count);
        assert_eq!(parsed.key_trail_length, 240.);
        assert_eq!(parsed.key_trail_thickness, 14.);
        assert!(
            parsed.key_wave.enabled && parsed.key_sparks.enabled && parsed.key_speed_glow.enabled
        );
        assert!(parsed.key_gradient.enabled && parsed.key_heat.enabled);
        assert_eq!(parsed.key_trail_direction, TrailDirection::Auto);
        assert_eq!(parsed.key_trail_color, None);
        assert_eq!(parsed.key_trail_opacity, None);
        assert_eq!(parsed.key_trail_speed, 1.);
    }

    #[test]
    fn holding_grows_the_trail_and_releasing_fades_it_without_jumps() {
        let mut trail = KeyAnimation::default();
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
    fn fast_taps_heat_only_the_active_key_and_cool_during_breaks() {
        let mut stream = KeyAnimation::default();
        let mut hold = KeyAnimation::default();
        for frame in 0..240 {
            let press = KeyReadout {
                count: 1 + frame / 10,
                held: frame % 10 < 5,
                hold_ms: 75,
            };
            stream.advance(press, 1. / 60., 0., 1., 1.);
            hold.advance(
                KeyReadout {
                    count: 1,
                    held: true,
                    hold_ms: 4000,
                },
                1. / 60.,
                0.,
                1.,
                1.,
            );
        }
        assert!(stream.heat > 0.95 && stream.rate > 4.);
        assert_eq!(hold.heat, 0.);
        assert!(hold.rate < 0.1 && hold.release_age.is_none());
        for _ in 0..120 {
            stream.advance(
                KeyReadout {
                    count: 24,
                    ..Default::default()
                },
                1. / 60.,
                0.,
                1.,
                1.,
            );
        }
        assert_eq!(stream.heat, 0.);
        assert!(stream.rate < 0.3);
    }

    #[test]
    fn short_tap_triggers_both_effects_without_trails() {
        let mut key = KeyAnimation::default();
        key.advance(KeyReadout::default(), 0.016, 0., 1., 1.);
        let tap = KeyReadout {
            count: 1,
            held: false,
            hold_ms: 9,
        };
        key.advance(tap, 0.033, 0., 1., 1.);
        assert_eq!((key.press_age, key.release_age), (Some(0.), Some(0.)));
        assert!(key.released.is_empty());
        let ctx = egui::Context::default();
        let rect = Rect::from_center_size(Pos2::new(120., 120.), Vec2::splat(56.));
        let render = |key: &KeyAnimation, wave, sparks| {
            let mut s = GameplaySettings::default();
            s.key_wave.enabled = wave;
            s.key_sparks.intensity = sparks;
            ctx.run(Default::default(), |ctx| {
                key.paint_burst(
                    &ctx.layer_painter(egui::LayerId::background()),
                    rect,
                    &s,
                    1.,
                    [180., 120., 255.],
                );
            })
            .shapes
        };
        key.advance(tap, 0.09, 0., 1., 1.);
        let wave = render(&key, true, 0.);
        assert!(
            !wave.is_empty()
                && wave
                    .iter()
                    .all(|s| rect.contains_rect(s.shape.visual_bounding_rect()))
        );
        let sparks = render(&key, false, 65.);
        assert_eq!(sparks.len(), 8);
        assert!(sparks
            .iter()
            .any(|s| !rect.contains_rect(s.shape.visual_bounding_rect())));
        assert!(render(&key, false, 0.).is_empty());
        key.advance(tap, 0.3, 0., 1., 1.);
        assert!(render(&key, true, 65.).is_empty());
    }

    #[test]
    fn gradient_fades_away_from_key_in_every_direction() {
        let ctx = egui::Context::default();
        let rect = Rect::from_center_size(Pos2::new(180., 180.), Vec2::splat(60.));
        let key = KeyAnimation {
            active: TrailSegment {
                length: 90.,
                offset: 0.,
                opacity: 1.,
            },
            ..Default::default()
        };
        for dir in [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y] {
            let out = ctx.run(Default::default(), |ctx| {
                draw_hold_trails(
                    &ctx.layer_painter(egui::LayerId::background()),
                    rect,
                    &key,
                    dir,
                    100.,
                    [170., 110., 250.],
                    0.7,
                    14.,
                    &GlowSettings::default(),
                    1.,
                );
            });
            let Shape::Mesh(m) = &out.shapes[0].shape else {
                panic!("missing gradient")
            };
            assert!(m.is_valid());
            let mut near = 0;
            let mut far = 0;
            for v in &m.vertices {
                let d = (v.pos - rect.center()).dot(dir);
                if d < 46. {
                    near = near.max(v.color.a());
                }
                if d > 104. {
                    far = far.max(v.color.a());
                }
            }
            assert!(near > 140 && far < 30);
        }
    }

    #[test]
    fn trail_speed_changes_growth_and_release_motion() {
        let readout = KeyReadout {
            count: 1,
            hold_ms: 100,
            held: true,
        };
        let mut slow = KeyAnimation::default();
        let mut fast = KeyAnimation::default();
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
            let (window, direction, length, outward) = trail_layout(area, widget, &settings);
            assert!(area.contains_rect(window));
            assert!(window.contains_rect(widget));
            assert!(length > 0.);
            assert!(!outward);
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
            let (window, direction, length, outward) = trail_layout(area, widget, &settings);
            assert_eq!(direction, expected);
            assert!(!outward);
            assert!(length > 0. && area.contains_rect(window));
        }
        settings.keys_vertical = false;
        settings.key_trail_direction = TrailDirection::Outward;
        let widget = keys_rect(area, &settings);
        let (window, direction, length, outward) = trail_layout(area, widget, &settings);
        assert!(outward && direction == Vec2::X && length > 0.);
        assert!((window.left() + window.right() - widget.left() - widget.right()).abs() < 0.01);
        assert!(area.contains_rect(window));
        settings.show_key_duration = false;
        assert_eq!(
            trail_layout(area, widget, &settings),
            (widget, Vec2::ZERO, 0., false)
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
    fn outer_glow_has_independent_settings_and_expands_beyond_body() {
        let glow = GlowSettings {
            intensity: 0.,
            outer_intensity: 50.,
            outer_radius: 12.,
            outer_color: [90, 180, 255],
            ..Default::default()
        };
        let rect = Rect::from_min_size(Pos2::new(20., 20.), Vec2::new(100., 50.));
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            glow.draw_outer(
                &ctx.layer_painter(egui::LayerId::background()),
                rect,
                10.,
                1.,
            );
        });
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        let mut outside = false;
        for primitive in primitives {
            if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                outside |= mesh
                    .vertices
                    .iter()
                    .any(|vertex| !rect.contains(vertex.pos));
            }
        }
        assert!(outside);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            glow.draw_outer(
                &ctx.layer_painter(egui::LayerId::background()),
                Rect::from_center_size(rect.center(), Vec2::splat(44.)),
                22.,
                1.,
            );
        });
        let mesh = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .unwrap();
        let ring_size = mesh.vertices.len() / 4;
        assert!(mesh.vertices[..ring_size]
            .iter()
            .all(|v| v.color == glow.outer_tint(0.65)));
        assert!(mesh.vertices[3 * ring_size..]
            .iter()
            .all(|v| v.color == Color32::TRANSPARENT));
        assert!(mesh
            .indices
            .iter()
            .all(|index| (*index as usize) < mesh.vertices.len()));
        assert!(glow.outer_padding() >= glow.outer_radius);
        let legacy: GlowSettings =
            serde_json::from_str(r#"{"intensity":30,"radius":5,"color":[190,143,255]}"#).unwrap();
        assert_eq!(
            legacy.outer_intensity,
            GlowSettings::default().outer_intensity
        );
        let disabled = GlowSettings {
            outer_intensity: 0.,
            ..glow
        };
        assert_eq!(disabled.outer_padding(), glow.outer_padding());
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            disabled.draw_outer(
                &ctx.layer_painter(egui::LayerId::background()),
                rect,
                10.,
                1.,
            );
        });
        assert!(ctx
            .tessellate(output.shapes, output.pixels_per_point)
            .is_empty());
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
    fn combo_aura_steps_and_preserves_disabled_glow() {
        let mut s = GameplaySettings::default();
        assert_eq!(combo_level(99), 0.);
        assert_eq!(combo_level(100), combo_level(199));
        assert!(combo_level(200) > combo_level(199));
        let base = s.glow.clone();
        s.amplify_glow(combo_level(0));
        assert_eq!(s.glow, base);
        s.glow.outer_intensity = 0.;
        s.amplify_glow(combo_level(100));
        assert!(s.glow.intensity > base.intensity);
        assert_eq!(s.glow.outer_intensity, 0.);
        s.show_pp = false;
        s.show_result = false;
        assert!(s.needs_score());
        s.combo_aura.enabled = false;
        assert!(!s.needs_score());
        let before = s.glow.clone();
        s.amplify_glow(combo_level(500));
        assert_eq!(s.glow, before);
    }

    #[test]
    fn result_card_only_accepts_a_recent_complete_matching_replay() {
        use crate::model::{Analysis, ReplayInfo, Session};
        let name = "osu! - Test - Song [Hard]";
        let card = EndCard {
            title: map_title(name).unwrap(),
            sample: None,
            direct: false,
            ended: Instant::now(),
            started: None,
        };
        let mut s = Session {
            window_titles: vec![name.into()],
            auto_replay: Some(ReplayInfo {
                hit_counts: Some([2, 0, 0]),
                combo: 2,
                accuracy: 100.,
                timestamp: crate::model::now(),
                ..Default::default()
            }),
            map_analysis: Some(Analysis {
                play_objects: vec![Default::default(); 2],
                replay_pp: Some(140.),
                ..Default::default()
            }),
            ..Default::default()
        };
        let score = card.replay(&s).unwrap();
        assert!(score.complete && score.max_combo == 2 && score.accuracy == 1.);
        s.window_titles[0] = "osu! - Test - Song [Easy]".into();
        assert!(card.replay(&s).is_none());
        s.window_titles[0] = name.into();
        s.auto_replay.as_mut().unwrap().hit_counts = Some([1, 0, 0]);
        assert!(card.replay(&s).is_none());
        s.auto_replay.as_mut().unwrap().hit_counts = Some([2, 0, 0]);
        s.auto_replay.as_mut().unwrap().timestamp -= 60.;
        assert!(card.replay(&s).is_none());
    }

    #[test]
    fn pp_motion_rolls_both_ways_and_resets_on_retry() {
        let mut motion = PpMotion::default();
        let mut sample = PpSample {
            pp: 99.,
            progress: 0.45,
            accuracy: 1.,
            record: false,
            ..Default::default()
        };
        motion.update(1., sample);
        sample.pp = 100.;
        sample.progress = 0.5;
        sample.record = true;
        assert_eq!(motion.update(1.02, sample), 0.);
        assert!((motion.update(1.08, sample) - 0.5).abs() < 0.001);
        assert!(motion.progress > 0.45 && motion.progress < 0.5 && motion.gold > 0.);
        sample.pp = 96.;
        sample.record = false;
        motion.update(1.16, sample);
        assert_eq!((motion.from, motion.to), (100., 96.));
        motion.update(1.2, PpSample::default());
        assert_eq!((motion.to, motion.progress, motion.gold), (0., 0., 0.));
        motion.update(1.23, sample);
        assert_eq!(motion.accuracy, sample.accuracy);
        assert_ne!(pp_color(0.9), pp_color(0.98));
        assert_ne!(pp_color(0.98), pp_color(1.));
    }

    #[test]
    fn pp_progress_follows_the_perimeter_clockwise() {
        let rect = pp_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920., 1080.)));
        let points = pp_outline(rect);
        let half = pp_progress(&points, 0.5);
        assert!(half[1].x > rect.center().x);
        assert!(
            half.last()
                .unwrap()
                .distance(rect.center_bottom() - Vec2::new(0., 4.))
                < 0.01
        );
        let full = pp_progress(&points, 1.);
        assert!(full[0].distance(*full.last().unwrap()) < 0.01);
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
        settings.edge_glow.enabled = false;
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
        assert!(
            !serde_json::from_str::<GameplaySettings>("{}")
                .unwrap()
                .pp_from_game
        );
        settings.pp_from_game = true;
        settings.show_pp = false;
        let restored: GameplaySettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(!restored.show_pp && restored.pp_from_game);
    }
    #[test]
    fn pp_counter_is_centered_at_top_and_draws() {
        let area = Rect::from_min_size(Pos2::new(150., 50.), Vec2::new(1920., 1080.));
        let rect = pp_rect(area);
        assert_eq!(rect.center().x, area.center().x);
        assert_eq!(rect.top(), area.top() + 24.);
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
                    Some(demo_pp(6.)),
                    true,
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
    fn visualizer_palette_loops_and_settings_round_trip() {
        let mut s: GameplaySettings = serde_json::from_str("{}").unwrap();
        assert!(!s.gradient.enabled && !s.reflection.enabled);
        s.style = VisualStyle::Liquid;
        s.gradient.enabled = true;
        s.palette = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];
        for i in 0..3 {
            assert_eq!(
                palette_color(s.palette, i as f32 / 3.),
                s.palette[i].map(f32::from)
            );
        }
        assert_eq!(
            palette_color(s.palette, -0.25),
            palette_color(s.palette, 0.75)
        );
        assert_eq!(palette_color(s.palette, 0.), palette_color(s.palette, 1.));
        assert_eq!(
            serde_json::from_str::<GameplaySettings>(&serde_json::to_string(&s).unwrap()).unwrap(),
            s
        );
    }

    #[test]
    fn visualizer_styles_render_translucent_and_use_passive_windows() {
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 80.));
        for name in [TITLE_NAME, VISUALIZER_NAME, KEYS_NAME, PP_NAME] {
            let builder = passive_viewport(name, bounds, &GlowSettings::default());
            assert_eq!(builder.mouse_passthrough, Some(true));
            assert_eq!(builder.transparent, Some(true));
            assert_eq!(builder.active, Some(false));
        }
        let context = egui::Context::default();
        let mut settings = GameplaySettings::default();
        settings.reflection.enabled = true;
        settings.gradient.enabled = true;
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
            for style in [
                VisualStyle::Bars,
                VisualStyle::Wave,
                VisualStyle::Dots,
                VisualStyle::Liquid,
            ] {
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
                            demo_pulse(2.35),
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
    fn visualizer_columns_fit_narrow_and_wide_layouts() {
        let ctx = egui::Context::default();
        for width in [360., 620., 850.] {
            let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(width + 16., 950.));
            let mut settings = GameplaySettings::default();
            settings.gradient.enabled = true;
            settings.style = VisualStyle::Liquid;
            run_ui(&ctx, viewport, Vec::new(), |ui| {
                let right = ui.max_rect().right();
                visualizer_settings_ui(ui, &mut settings);
                assert!(ui.min_rect().right() <= right + 1., "overflow at {width}");
            });
        }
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
