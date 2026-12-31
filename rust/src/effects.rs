use crate::{gameplay::GameplaySettings, i18n::tr, platform};
use eframe::egui::{self, ecolor::Hsva, Color32, Rect, Vec2};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub enabled: bool,
    pub intensity: f32,
}

impl Effect {
    pub fn amount(self) -> f32 {
        if self.enabled {
            self.intensity.clamp(0., 100.) / 100.
        } else {
            0.
        }
    }

    pub fn control(&mut self, ui: &mut egui::Ui, name: &str, description: &str) {
        ui.horizontal(|ui| {
            crate::switch(ui, name, &mut self.enabled).on_hover_text(tr(description));
            ui.allocate_ui_with_layout(
                egui::vec2(125., 24.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(125.);
                    let label = ui.add(
                        egui::Label::new(egui::RichText::new(name).strong())
                            .sense(egui::Sense::click()),
                    );
                    if label
                        .on_hover_text(tr(description))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.enabled = !self.enabled;
                    }
                },
            );
            ui.spacing_mut().slider_width = (ui.available_width() - 62.).clamp(36., 280.);
            ui.add_enabled(
                self.enabled,
                egui::Slider::new(&mut self.intensity, 0.0..=100.)
                    .fixed_decimals(0)
                    .suffix("%"),
            )
            .on_hover_text(tr(description));
        });
    }
}

pub fn background_color(map: &Path) -> Option<[u8; 3]> {
    if map.metadata().ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let events: rosu_map::section::events::Events = rosu_map::from_path(map).ok()?;
    let name = Path::new(&events.background_file);
    if events.background_file.contains(':')
        || !name
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let dir = map.parent()?.canonicalize().ok()?;
    let path = dir.join(name).canonicalize().ok()?;
    if !path.starts_with(&dir) || !path.is_file() || path.metadata().ok()?.len() > 24 * 1024 * 1024
    {
        return None;
    }
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let mut hues = [0_f32; 24];
    // Sample a fixed grid and ignore grey letterboxing and near-black shadows.
    use image::GenericImageView;
    for y in 0..48 {
        for x in 0..64 {
            let [r, g, b, a] = image
                .get_pixel(
                    (2 * x + 1) * image.width() / 128,
                    (2 * y + 1) * image.height() / 96,
                )
                .0;
            let hsv = Hsva::from_srgb([r, g, b]);
            if a > 128 && hsv.s > 0.22 && hsv.v > 0.04 {
                let bin = (hsv.h * 24.).round() as usize % 24;
                hues[bin] += hsv.s * hsv.v.sqrt();
            }
        }
    }
    let (bin, weight) = hues.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    (*weight > 8.).then(|| Hsva::new(bin as f32 / 24., 0.85, 1., 1.).to_srgb())
}

pub const DEMO_COLOR: [u8; 3] = [62, 226, 218];

impl GameplaySettings {
    pub fn adapt_color(&self, base: [u8; 3], rgb: [u8; 3]) -> [u8; 3] {
        crate::gameplay::mix(
            base.map(f32::from),
            rgb.map(f32::from),
            self.adaptive.amount(),
        )
        .map(|v| v.round() as u8)
    }

    pub fn amplify_glow(&mut self, level: f32) {
        let amount = self.combo_aura.amount() * level;
        for intensity in [&mut self.glow.intensity, &mut self.glow.outer_intensity] {
            if *intensity > 0. {
                *intensity += (100. - *intensity) * amount;
            }
        }
    }

    pub fn adapted(&self, accent: Option<[u8; 3]>) -> Self {
        let mut result = self.clone();
        if let Some(rgb) = accent {
            let blend = |base| self.adapt_color(base, rgb);
            result.color = blend(self.color);
            result.palette = self.palette.map(|c| {
                crate::gameplay::mix(
                    c.map(f32::from),
                    rgb.map(f32::from),
                    self.adaptive.amount() * 0.45,
                )
                .map(|v| v as u8)
            });
            result.key_trail_color = self.key_trail_color.map(blend);
            result.glow.color = blend(self.glow.color);
            result.glow.outer_color = blend(self.glow.outer_color);
        }
        result
    }
}

pub const AURORA_MARGIN: f32 = 38.;

pub fn aurora(painter: &egui::Painter, rect: Rect, settings: &GameplaySettings) {
    let strength = settings.aurora.amount() * settings.opacity.clamp(0., 100.) / 100.;
    if strength <= 0. {
        return;
    }
    let time = painter.ctx().input(|i| i.time) as f32;
    let (axis, out, length, half) = if settings.visualizer_vertical {
        (Vec2::Y, Vec2::X, rect.height(), rect.width() * 0.5)
    } else {
        (Vec2::X, -Vec2::Y, rect.width(), rect.height() * 0.5)
    };
    let mut mesh = egui::Mesh::default();
    let mut hue = Hsva::from_srgb(settings.color);
    for side in [1., -1.] {
        let [r, g, b] = hue.to_srgb();
        for i in 0..=64 {
            let x = i as f32 / 64.;
            let wave =
                (x * 8. + time * side * 1.25).sin() * 0.32 + (x * 17. - time * 0.9).sin() * 0.18;
            let base = rect.center() + axis * (length * (x - 0.5));
            let amount = strength * (std::f32::consts::PI * x).sin() * (0.8 + wave * 0.4);
            let tint = Color32::from_rgba_unmultiplied(r, g, b, (amount * 172.) as u8);
            let k = mesh.vertices.len() as u32;
            for (height, color) in [
                (-half * 0.45, Color32::TRANSPARENT),
                (half * (0.62 + wave * 0.55) + wave * 10., tint),
                (
                    half + AURORA_MARGIN * (0.65 + wave * 0.7),
                    Color32::TRANSPARENT,
                ),
            ] {
                mesh.colored_vertex(base + out * side * height, color);
            }
            if i > 0 {
                for j in [k, k + 1] {
                    mesh.add_triangle(j - 3, j, j + 1);
                    mesh.add_triangle(j - 3, j + 1, j - 2);
                }
            }
        }
        hue.h = (hue.h + 0.115).fract();
    }
    painter.add(mesh);
}

const EDGE_NAMES: [&str; 4] = [
    "OsuGlass gameplay edge top",
    "OsuGlass gameplay edge bottom",
    "OsuGlass gameplay edge left",
    "OsuGlass gameplay edge right",
];

fn edge_rects(area: Rect) -> [Rect; 4] {
    let width = (area.width().min(area.height()) * 0.043).min(60.);
    let h = Vec2::new(area.width(), width);
    let v = Vec2::new(width, area.height());
    [
        Rect::from_min_size(area.min, h),
        Rect::from_min_size(area.max - h, h),
        Rect::from_min_size(area.min, v),
        Rect::from_min_size(area.max - v, v),
    ]
}

fn edge_mesh(rect: Rect, index: usize, color: [u8; 3], alpha: f32) -> egui::Mesh {
    let [r, g, b] = color;
    let mut mesh = egui::Mesh::default();
    for i in 0..=6 {
        let d = i as f32 / 6.;
        let t = if index % 2 == 0 { d } else { 1. - d };
        let tint = Color32::from_rgba_unmultiplied(r, g, b, (alpha * (1. - d).powi(3)) as u8);
        for u in [0., 1.] {
            let p = if index < 2 {
                Vec2::new(u, t)
            } else {
                Vec2::new(t, u)
            };
            mesh.colored_vertex(rect.lerp_inside(p), tint);
        }
        if i > 0 {
            let j = i * 2;
            mesh.add_triangle(j - 2, j - 1, j);
            mesh.add_triangle(j, j - 1, j + 1);
        }
    }
    mesh
}

fn edge_alpha(settings: &GameplaySettings, pulse: f32) -> f32 {
    settings.edge_glow.amount() * (22. + 60. * pulse.clamp(0., 1.))
}

pub fn preview_edges(painter: &egui::Painter, area: Rect, settings: &GameplaySettings, pulse: f32) {
    let alpha = edge_alpha(settings, pulse);
    if alpha > 0. {
        for (i, rect) in edge_rects(area).into_iter().enumerate() {
            painter.add(edge_mesh(rect, i, settings.color, alpha));
        }
    }
}

pub fn show_edges(ctx: &egui::Context, area: Rect, settings: &GameplaySettings, pulse: f32) {
    let alpha = edge_alpha(settings, pulse);
    if alpha <= 0. {
        return;
    }
    // Four narrow strips avoid compositing a transparent window over the entire playfield.
    for (i, rect) in edge_rects(area).into_iter().enumerate() {
        let name = EDGE_NAMES[i];
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(name),
            crate::viewport(name, rect.min, rect.size()).with_mouse_passthrough(true),
            |ctx, _| {
                ctx.layer_painter(egui::LayerId::background())
                    .add(edge_mesh(ctx.screen_rect(), i, settings.color, alpha));
            },
        );
        platform::nonactivating(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn local_background_ignores_greys_and_rejects_outside_images() {
        let root = std::env::temp_dir().join(format!(
            "osuglass-colors-{}-{}",
            std::process::id(),
            crate::model::now()
        ));
        let folder = root.join("set");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("map.osu");
        let write_map = |name| {
            fs::write(
                &path,
                format!("osu file format v14\n[Events]\n0,0,\"{name}\",0,0\n"),
            )
            .unwrap()
        };
        let img = image::RgbImage::from_fn(64, 48, |x, _| {
            if x < 12 {
                image::Rgb([30, 205, 70])
            } else {
                image::Rgb([99, 99, 99])
            }
        });
        img.save(folder.join("cover.png")).unwrap();
        write_map("cover.png");
        let [r, g, b] = background_color(&path).unwrap();
        assert!(g > r && g > b);
        fs::rename(folder.join("cover.png"), root.join("cover.png")).unwrap();
        assert_eq!(background_color(&path), None);
        write_map("../cover.png");
        assert_eq!(background_color(&path), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn adaptive_color_is_temporary_and_controls_round_trip() {
        let mut s: GameplaySettings = serde_json::from_str("{}").unwrap();
        let original = s.color;
        assert_eq!(s.adapted(None), s);
        s.adaptive = Effect {
            enabled: true,
            intensity: 100.,
        };
        assert_eq!(s.adapted(Some(DEMO_COLOR)).color, DEMO_COLOR);
        s.adaptive.intensity = 50.;
        assert_ne!(s.adapted(Some(DEMO_COLOR)).color, original);
        assert_eq!(s.color, original);
        s.adaptive.enabled = false;
        assert_eq!(s.adapted(Some(DEMO_COLOR)), s);
        s.aurora.intensity = 0.;
        s.edge_glow.enabled = true;
        s.edge_glow.intensity = 63.;
        let saved = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<GameplaySettings>(&saved).unwrap(), s);
    }

    #[test]
    fn edges_stay_inside_game_and_pulse_independently() {
        let mut s = GameplaySettings::default();
        s.visualizer = false;
        s.pulse_on_drop = false;
        s.edge_glow.enabled = true;
        let area = Rect::from_min_size(egui::pos2(-1920., -200.), Vec2::new(1920., 1080.));
        assert!(edge_alpha(&s, 1.) > edge_alpha(&s, 0.));
        for (i, strip) in edge_rects(area).into_iter().enumerate() {
            assert!(area.contains_rect(strip) && !strip.contains(area.center()));
            let mesh = edge_mesh(strip, i, s.color, edge_alpha(&s, 1.));
            assert!(mesh.is_valid());
            assert!(mesh.vertices.first().unwrap().color.a() > 0);
            assert_eq!(mesh.vertices.last().unwrap().color.a(), 0);
        }
        s.edge_glow.intensity = 0.;
        assert_eq!(edge_alpha(&s, 1.), 0.);
    }

    #[test]
    fn aurora_animates_both_ways_and_turns_off() {
        let ctx = egui::Context::default();
        let render = |vertical, enabled, intensity, time| {
            let settings = GameplaySettings {
                visualizer_vertical: vertical,
                aurora: Effect { enabled, intensity },
                ..Default::default()
            };
            let rect = Rect::from_min_size(
                egui::pos2(80., 80.),
                if vertical {
                    Vec2::new(80., 400.)
                } else {
                    Vec2::new(400., 80.)
                },
            );
            ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    aurora(
                        &ctx.layer_painter(egui::LayerId::background()),
                        rect,
                        &settings,
                    );
                },
            )
            .shapes
        };
        for vertical in [true, false] {
            assert!(render(vertical, false, 100., 0.).is_empty());
            assert!(render(vertical, true, 0., 0.).is_empty());
            let frame = render(vertical, true, 55., 1.);
            assert!(!frame.is_empty());
            assert_ne!(frame, render(vertical, true, 55., 2.));
        }
    }
}
