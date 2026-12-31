#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod account;
mod i18n;
mod insights;
use i18n::{tr, Language};
mod analysis;
mod audio_meter;
mod catalog;
mod covers;
mod downloads;
mod effects;
mod gameplay;
mod model;
mod platform;
mod pp_meter;
mod preview;
mod tap_meter;
mod viewer;
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2};
use model::{load_session, now, save_session, Session, Settings};
use platform::{Game, Screen};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
const ANALYTICS_PANEL: &str = "Glass Rust analytics";
const TABS: [&str; 6] = [
    "Область планшета",
    "Таппинг",
    "Аим",
    "Ридинг",
    "Стамина",
    "Спид",
];
const DEFAULT_DESIGN_COLOR: [u8; 3] = [197, 138, 255];
thread_local! {
    static THEME: std::cell::Cell<Option<model::Theme>> = const { std::cell::Cell::new(None) };
    static DESIGN_COLOR: std::cell::Cell<[u8; 3]> = const { std::cell::Cell::new(DEFAULT_DESIGN_COLOR) };
}

fn design_rgba(r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    let selected = DESIGN_COLOR.get();
    if let Some(theme) = THEME.get() {
        let peak = r.max(g).max(b) as f32;
        let tint = ((peak - 80.) / 175.).max(0.);
        let white = ((r.min(g).min(b) as f32 - 120.) / 135.).max(0.);
        let [r, g, b] = std::array::from_fn(|i| {
            let base = theme.surface[i] as f32 * (peak / 80.).min(1.);
            let channel = egui::lerp(base..=selected[i] as f32, tint * tint);
            egui::lerp(channel..=255., white).round() as u8
        });
        return Color32::from_rgba_unmultiplied(r, g, b, alpha);
    }
    if selected == DEFAULT_DESIGN_COLOR {
        return Color32::from_rgba_unmultiplied(r, g, b, alpha);
    }
    let source = [r, g, b];
    let high = *source.iter().max().unwrap() as f32;
    let low = *source.iter().min().unwrap() as f32;
    let peak = *selected.iter().max().unwrap() as f32;
    let floor = *selected.iter().min().unwrap() as f32;
    let chroma = (peak - floor) / peak.max(1.);
    let strength = (chroma / (117. / 255.)).min(1.);
    let rgb = selected.map(|channel| {
        let hue = (channel as f32 - floor) / (peak - floor).max(1.);
        (high - (high - low) * strength * (1. - hue)).round() as u8
    });
    Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha)
}

fn design_rgb(r: u8, g: u8, b: u8) -> Color32 {
    design_rgba(r, g, b, 255)
}
struct Tray {
    _icon: TrayIcon,
    open: MenuItem,
    hide: MenuItem,
    toggle: MenuItem,
    settings: MenuItem,
    exit: MenuItem,
    menu_events: Receiver<MenuEvent>,
    open_events: Receiver<()>,
}
impl Tray {
    fn relabel(&self) {
        self.open.set_text(tr("Открыть оверлей"));
        self.hide.set_text(tr("Скрыть"));
        self.toggle.set_text(tr("Автозапись: вкл / выкл"));
        self.settings.set_text(tr("Настройки"));
        self.exit.set_text(tr("Выход"));
    }

    fn new(ctx: &egui::Context) -> Option<Self> {
        let (menu_tx, menu_events) = mpsc::channel();
        let repaint = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event| {
            let _ = menu_tx.send(event);
            repaint.request_repaint_of(egui::ViewportId::ROOT);
        }));
        let (open_tx, open_events) = mpsc::channel();
        let repaint = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(event, TrayIconEvent::DoubleClick { .. }) {
                let _ = open_tx.send(());
                repaint.request_repaint_of(egui::ViewportId::ROOT);
            }
        }));
        let menu = Menu::new();
        let open = MenuItem::new(tr("Открыть оверлей"), true, None);
        let hide = MenuItem::new(tr("Скрыть"), true, None);
        let toggle = MenuItem::new(tr("Автозапись: вкл / выкл"), true, None);
        let settings = MenuItem::new(tr("Настройки"), true, None);
        let exit = MenuItem::new(tr("Выход"), true, None);
        menu.append_items(&[&open, &hide, &toggle, &settings, &exit])
            .ok()?;
        let mut rgba = Vec::new();
        for y in 0..32 {
            for x in 0..32 {
                let d = (x as f32 - 15.5).hypot(y as f32 - 15.5);
                rgba.extend_from_slice(if d < 14.5 {
                    &[197, 138, 255, 255]
                } else {
                    &[0, 0, 0, 0]
                });
            }
        }
        let icon = Icon::from_rgba(rgba, 32, 32).ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Glass / osu! Rust")
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .build()
            .ok()?;
        Some(Self {
            _icon: icon,
            open,
            hide,
            toggle,
            settings,
            exit,
            menu_events,
            open_events,
        })
    }
}
struct Recording {
    session: Session,
    automatic: bool,
    title: String,
    last_sample: Option<Instant>,
    last_activity: Instant,
    missing: Option<Instant>,
    previous: [bool; 2],
    segment: u32,
}
impl Recording {
    fn new(automatic: bool, title: String, keys: [u32; 2]) -> Self {
        let time = now();
        let titles = if title.is_empty() {
            vec![]
        } else {
            vec![title.clone()]
        };
        Self {
            session: Session {
                version: 1,
                key_names: keys.map(platform::key_name).to_vec(),
                window_titles: titles,
                started_at: Some(time),
                ..Default::default()
            },
            automatic,
            title,
            last_sample: None,
            last_activity: Instant::now(),
            missing: None,
            previous: [false; 2],
            segment: 0,
        }
    }
}
struct GlassApp {
    root: PathBuf,
    prefs: Settings,
    visible: bool,
    was_visible: bool,
    settings: bool,
    settings_tab: usize,
    settings_preview: bool,
    exit_requested: bool,
    search_edit: bool,
    search: String,
    account_dialog: bool,
    account_client_id: String,
    account_secret: String,
    account_pending: Option<Receiver<Result<account::SignedIn, String>>>,
    account_profile: Option<account::Profile>,
    account_avatar: Option<egui::TextureHandle>,
    account_status: String,
    catalog_results: Vec<catalog::BeatmapSet>,
    catalog_started: bool,
    catalog_query: String,
    catalog_star_draft: [f32; 2],
    catalog_duration_draft: [u32; 2],
    catalog_pending: Option<Receiver<Result<Vec<catalog::BeatmapSet>, String>>>,
    catalog_status: String,
    downloads: downloads::DownloadManager,
    preview: preview::PreviewManager,
    covers: covers::CoverManager,
    cover_textures: HashMap<u64, egui::TextureHandle>,
    cover_failed: HashSet<u64>,
    imported: HashSet<u64>,
    deferred_imports: Vec<(u64, PathBuf)>,
    screen: Screen,
    open: [bool; 2],
    fade: [f32; 2],
    badge_slide: f32,
    gear_bounds: Option<Rect>,
    hover: [Instant; 2],
    tab: usize,
    session: Option<Session>,
    pending_session: Option<Session>,
    recording: Option<Recording>,
    keys: [u32; 2],
    last_keys: [bool; 2],
    hotkey: bool,
    blur: Option<(Instant, usize, Rect, egui::TextureHandle)>,
    last_title: String,
    osu_minimized: bool,
    hidden_for_minimize: bool,
    map_playing: bool,
    gameplay_hud: gameplay::GameplayHud,
    cooldown: Instant,
    status: String,
    viewer: Option<viewer::Viewer>,
    tray: Option<Tray>,
    capture: Option<usize>,
    captured: Vec<u32>,
    worker_tx: Sender<(u64, Result<Session, String>)>,
    worker_rx: Receiver<(u64, Result<Session, String>)>,
    worker_id: u64,
    worker_pending: bool,
    report: Option<insights::Report>,
    replay_tx: Sender<(f64, Vec<Session>)>,
    replay_rx: Receiver<(f64, Vec<Session>)>,
    replay_pending: bool,
    next_replay: Instant,
}
/// Tracks the osu! minimized state: the overlay is hidden when the game window
/// is minimized and comes back when it is restored. Returns `true` on the
/// transition into the minimized state. While osu! is absent the previous
/// state is kept, so closing a minimized game does not pop the overlay up.
fn observe_osu_minimize(
    osu_present: bool,
    minimized: bool,
    last_minimized: &mut bool,
    hidden_for_minimize: &mut bool,
) -> bool {
    if !osu_present || minimized == *last_minimized {
        return false;
    }
    *last_minimized = minimized;
    *hidden_for_minimize = minimized;
    minimized
}
/// Tracks whether an osu! beatmap is currently being played. Entering the
/// playing state closes both side panels and returns `true` for that
/// transition; while `playing` stays true the panels must not reopen.
fn observe_map_playing(playing: bool, last: &mut bool, open: &mut [bool; 2]) -> bool {
    let entered = playing && !*last;
    *last = playing;
    if entered {
        *open = [false; 2];
    }
    entered
}
/// The settings gear button is hidden together with the side panels while a
/// beatmap is being played, so nothing overlays the gameplay area.
fn gear_visible(shown: bool, map_playing: bool) -> bool {
    shown && !map_playing
}

fn slide_offset(prefs: &Settings, i: usize, progress: f32) -> Vec2 {
    // Use the configured travel, independent of monitor aspect ratio and the space for the gear.
    let x = prefs.horizontal[i] - 50.;
    let y = prefs.vertical[i] - 50.;
    let from_side =
        x.abs() > y.abs() || (x.abs() == y.abs() && (!prefs.badge_horizontal[i] || y == 0.));
    let distance = 24. * (1. - panel_ease(progress));
    if from_side {
        Vec2::new(
            if x < 0. || (x == 0. && i == 0) {
                -distance
            } else {
                distance
            },
            0.,
        )
    } else {
        Vec2::new(0., distance * y.signum())
    }
}

fn panel_zoom(badge: Rect, panel: Rect, progress: f32) -> (egui::emath::TSTransform, Rect) {
    let direction = if panel.left() >= badge.right() {
        Vec2::new(-1., 0.)
    } else if panel.right() <= badge.left() {
        Vec2::new(1., 0.)
    } else if panel.top() >= badge.bottom() {
        Vec2::new(0., -1.)
    } else if panel.bottom() <= badge.top() {
        Vec2::new(0., 1.)
    } else if panel.center().x >= badge.center().x {
        Vec2::new(-1., 0.)
    } else {
        Vec2::new(1., 0.)
    };
    let bridge = if direction.x != 0. {
        Rect::from_min_max(
            Pos2::new(
                if direction.x < 0. {
                    badge.right()
                } else {
                    panel.right()
                },
                badge.top().max(panel.top()),
            ),
            Pos2::new(
                if direction.x < 0. {
                    panel.left()
                } else {
                    badge.left()
                },
                badge.bottom().min(panel.bottom()),
            ),
        )
    } else {
        Rect::from_min_max(
            Pos2::new(
                badge.left().max(panel.left()),
                if direction.y < 0. {
                    badge.bottom()
                } else {
                    panel.bottom()
                },
            ),
            Pos2::new(
                badge.right().min(panel.right()),
                if direction.y < 0. {
                    panel.top()
                } else {
                    badge.top()
                },
            ),
        )
    };
    let pivot = Pos2::new(
        badge.center().x.clamp(panel.left(), panel.right()),
        badge.center().y.clamp(panel.top(), panel.bottom()),
    ) - panel.min;
    let scale = 0.88 + 0.12 * panel_ease(progress);
    (
        egui::emath::TSTransform::new(pivot * (1. - scale), scale),
        bridge,
    )
}

fn panel_ease(progress: f32) -> f32 {
    let t = progress.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn blur_opacity(time: f32) -> f32 {
    panel_ease(time / 0.23) * panel_ease((0.75 - time) / 0.42)
}

fn advance_transition(progress: &mut f32, visible: bool, dt: f32) -> bool {
    let velocity = if visible { 1. / 0.23 } else { -1. / 0.17 };
    *progress = (*progress + dt * velocity).clamp(0., 1.);
    *progress > 0. && *progress < 1.
}

fn menu_transition(ui: &mut egui::Ui, opacity: f32) {
    // Limit input during zoom without dimming the menu like a disabled widget.
    if opacity < 1. {
        let blocker = egui::LayerId::new(egui::Order::Foreground, ui.id().with("zoom"));
        ui.memory_mut(|memory| memory.set_modal_layer(blocker));
        ui.new_child(egui::UiBuilder::new().layer_id(blocker))
            .interact(ui.clip_rect(), blocker.id, egui::Sense::click_and_drag());
    } else {
        ui.skip_ahead_auto_ids(1); // Keep widget IDs stable when the input shield disappears.
    }
    ui.set_opacity(opacity);
}

fn transform_menu(ctx: &egui::Context, transform: egui::emath::TSTransform) {
    if transform != egui::emath::TSTransform::IDENTITY {
        ctx.transform_layer_shapes(egui::LayerId::background(), transform);
    }
}
/// Positions a side button and its expandable panel on the screen. `x`/`y`
/// are percentages of the free travel (0 = left/top edge, 100 = right/bottom
/// edge). The panel opens on the side of the button that has more room.
fn side_layout(s: Rect, i: usize, x: f32, y: f32, horizontal: bool, padding: f32) -> (Rect, Rect) {
    let margin = (padding + 1.).max(8.);
    let badge_size = if horizontal {
        Vec2::new(214., 54.)
    } else {
        Vec2::new(54., 214.)
    };
    const GEAR_RESERVE: f32 = 58.;
    let reserve = if i == 0 { GEAR_RESERVE } else { 0. };
    let travel_x = (s.width() - badge_size.x - margin * 2.).max(0.);
    let travel_y = (s.height() - badge_size.y - reserve - margin * 2.).max(0.);
    let badge = Rect::from_min_size(
        Pos2::new(
            s.left() + margin + travel_x * x.clamp(0., 100.) / 100.,
            s.top() + margin + travel_y * y.clamp(0., 100.) / 100.,
        ),
        badge_size,
    );
    let full_w = (s.width() / 2. - 12.).clamp(1., 420.);
    let full_h = (s.height() - 2. * margin.max(12.)).clamp(1., 720.);
    let panel_w = (full_w - 57.).max(1.);
    let panel_min_x = s.left() + margin;
    let panel_max_x = (s.right() - margin - panel_w).max(panel_min_x);
    let above = badge.top() - s.top() - margin - 3.;
    let below = s.bottom() - margin - badge.bottom() - reserve - 3.;
    if horizontal && above.max(below) >= full_h {
        let panel_x = (badge.center().x - panel_w / 2.).clamp(panel_min_x, panel_max_x);
        let panel_y = if above >= below {
            badge.top() - 3. - full_h
        } else {
            badge.bottom() + reserve + 3.
        };
        return (
            badge,
            Rect::from_min_size(Pos2::new(panel_x, panel_y), Vec2::new(panel_w, full_h)),
        );
    }
    let panel_w = if horizontal {
        panel_w.min(
            (badge.left() - s.left() - margin - 3.)
                .max(s.right() - margin - badge.right() - 3.)
                .max(1.),
        )
    } else {
        panel_w
    };
    let panel_max_x = (s.right() - margin - panel_w).max(panel_min_x);
    let panel_x = if badge.center().x <= s.center().x {
        (badge.right() + 3.).clamp(panel_min_x, panel_max_x)
    } else {
        (badge.left() - 3. - panel_w).clamp(panel_min_x, panel_max_x)
    };
    let panel_min_y = s.top() + margin;
    let panel_max_y = (s.bottom() - margin - full_h).max(panel_min_y);
    let panel_y = (badge.center().y - full_h / 2.).clamp(panel_min_y, panel_max_y);
    (
        badge,
        Rect::from_min_size(Pos2::new(panel_x, panel_y), Vec2::new(panel_w, full_h)),
    )
}
fn viewport(name: &str, pos: Pos2, size: Vec2) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(name)
        .with_position(pos)
        .with_inner_size(size)
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false)
}
fn glow_viewport(name: &str, bounds: Rect, glow: &gameplay::GlowSettings) -> egui::ViewportBuilder {
    let outer = bounds.expand(glow.outer_padding());
    viewport(name, outer.min, outer.size())
}

fn on_game_screen(ctx: &egui::Context, screen: Rect, root_scale: f32, origin: Pos2) -> bool {
    // A new viewport may start on the primary display at its DPI. Move it before painting.
    let ratio = root_scale / ctx.pixels_per_point();
    if let Some(window) = ctx.input(|i| i.viewport().outer_rect) {
        if !screen.contains(window.center() / ratio) {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(origin * ratio));
            ctx.request_repaint();
            return false;
        }
    }
    true
}

fn rounded_gradient(
    rect: Rect,
    radius: f32,
    feather: f32,
    top: [f32; 3],
    bottom: [f32; 3],
    alpha: u8,
    segments: usize,
) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    let count = 4 * (segments + 1);
    mesh.vertices.reserve(1 + 3 * count);
    mesh.indices.reserve(15 * count);
    let radius = radius.min(rect.width().min(rect.height()) * 0.5).max(0.);
    let feather = feather.min(radius * 0.4);
    let color = |position: Pos2| {
        let t = ((position.y - rect.top()) / rect.height().max(1.) * 0.72
            + (position.x - rect.left()) / rect.width().max(1.) * 0.28)
            .clamp(0., 1.);
        design_rgba(
            (top[0] + (bottom[0] - top[0]) * t) as u8,
            (top[1] + (bottom[1] - top[1]) * t) as u8,
            (top[2] + (bottom[2] - top[2]) * t) as u8,
            alpha,
        )
    };
    mesh.colored_vertex(rect.center(), color(rect.center()));
    let centers = [
        Pos2::new(rect.right() - radius, rect.top() + radius),
        Pos2::new(rect.right() - radius, rect.bottom() - radius),
        Pos2::new(rect.left() + radius, rect.bottom() - radius),
        Pos2::new(rect.left() + radius, rect.top() + radius),
    ];
    let mut boundary = Vec::with_capacity(count);
    for (i, center) in centers.iter().enumerate() {
        for j in 0..=segments {
            let angle = (-std::f32::consts::FRAC_PI_2)
                + i as f32 * std::f32::consts::FRAC_PI_2
                + j as f32 * std::f32::consts::FRAC_PI_2 / segments as f32;
            let normal = Vec2::new(angle.cos(), angle.sin());
            let point = *center + normal * radius;
            boundary.push((point, normal));
        }
    }
    // Keep the bevel and antialiasing in one mesh so translucent corners have no seams.
    let inset = (feather + 2.8).min(radius * 0.85);
    let cool = design_rgba(89, 134, 255, alpha);
    let warm = THEME.get().map_or_else(
        || design_rgba(214, 87, 255, alpha),
        |t| {
            let [r, g, b] = t.secondary;
            Color32::from_rgba_unmultiplied(r, g, b, alpha)
        },
    );
    let strength = if rect.height().min(rect.width()) > 40. {
        0.25
    } else {
        0.095
    };
    let rim = design_rgba(227, 205, 255, alpha);
    for &(point, normal) in &boundary {
        let p = point - normal * inset;
        let x = (p.x - rect.left()) / rect.width().max(1.);
        let y = (p.y - rect.top()) / rect.height().max(1.);
        let tone = color(p)
            .lerp_to_gamma(cool, strength * (1. - x) * (1. - y))
            .lerp_to_gamma(warm, strength * x * y * 0.62);
        mesh.colored_vertex(p, tone);
    }
    for &(point, normal) in &boundary {
        let p = point - normal * feather;
        let light = (-normal.x * 0.55 - normal.y * 0.83).clamp(-1., 1.);
        let reflection = 0.09 + 0.46 * light.max(0.).powi(3) + 0.27 * (-light).max(0.).powi(5);
        mesh.colored_vertex(p, color(p).lerp_to_gamma(rim, reflection));
    }
    for &(point, _) in &boundary {
        mesh.colored_vertex(point, Color32::TRANSPARENT);
    }
    let count = boundary.len() as u32;
    for i in 0..count {
        let a = 1 + i;
        let b = 1 + (i + 1) % count;
        mesh.add_triangle(0, a, b);
        for offset in [0, count] {
            mesh.add_triangle(offset + a, offset + count + a, offset + count + b);
            mesh.add_triangle(offset + a, offset + count + b, offset + b);
        }
    }
    mesh
}

fn neon_line(painter: &egui::Painter, center: Pos2, width: f32, opacity: f32) {
    if opacity <= 0. || width < 3. {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for (x, brightness) in [(-0.5, 0.), (-0.2, 0.68), (0., 1.), (0.2, 0.68), (0.5, 0.)] {
        let start = mesh.vertices.len() as u32;
        for (dy, power) in [(-3., 0.), (-0.55, 0.7), (0., 1.), (0.55, 0.7), (3., 0.)] {
            let alpha = (255. * opacity * brightness * power) as u8;
            let color = if dy == 0. {
                design_rgba(245, 231, 255, alpha)
            } else {
                design_rgba(175, 99, 255, alpha)
            };
            mesh.colored_vertex(center + Vec2::new(width * x, dy), color);
        }
        if start > 0 {
            for j in start..start + 4 {
                mesh.add_triangle(j - 5, j, j + 1);
                mesh.add_triangle(j - 5, j + 1, j - 4);
            }
        }
    }
    painter.add(mesh);
}

fn paint_glass(ctx: &egui::Context, opacity: f32, glow: &gameplay::GlowSettings, opaque: bool) {
    let alpha = (if opaque { 255. } else { 227. } * opacity).clamp(0., 255.) as u8;
    let padding = if opaque {
        gameplay::GlowSettings::MAX_PADDING
    } else {
        glow.outer_padding()
    };
    let rect = ctx.screen_rect().shrink(0.7 + padding);
    if !rect.is_positive() {
        return;
    }
    let shortest = rect.width().min(rect.height());
    let radius = if opaque || shortest < 70. {
        shortest.min(44.) / 2.
    } else {
        (shortest * 0.10).clamp(15., 22.)
    };
    let feather = 1.5 / ctx.pixels_per_point().max(1.0);
    let (top, bottom) = if opaque {
        ([44., 33., 77.], [12., 10., 25.])
    } else if shortest < 70. {
        ([99., 62., 163.], [24., 16., 56.])
    } else {
        ([48., 34., 84.], [15., 11., 33.])
    };
    let mesh = rounded_gradient(rect, radius, feather, top, bottom, alpha, 48);
    // The CentralPanel uses this same layer; adding the gradient first keeps it behind every widget.
    let painter = ctx.layer_painter(egui::LayerId::background());
    glow.draw_outer(&painter, rect, radius, opacity);
    painter.add(Shape::mesh(mesh));
    let rim = rect.shrink(feather * 0.65);
    let rim_radius = (radius - feather * 0.65).max(0.);
    glow.draw(&painter, rim, rim_radius, opacity);
    if shortest >= 70. {
        neon_line(
            &painter,
            Pos2::new(rect.left() + rect.width() * 0.32, rect.top() + 3.4),
            (rect.width() * 0.53).min(310.),
            0.86 * opacity,
        );
    }
}

fn glass(
    ctx: &egui::Context,
    opacity: f32,
    glow: &gameplay::GlowSettings,
    inner: impl FnOnce(&mut egui::Ui),
) {
    paint_glass(ctx, opacity, glow, false);
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(14. + glow.outer_padding()),
        )
        .show(ctx, |ui| {
            side_panel_style(ui);
            inner(ui);
        });
}

fn side_panel_style(ui: &mut egui::Ui) {
    use egui::{FontId, TextStyle};
    let styles = &mut ui.style_mut().text_styles;
    styles.insert(TextStyle::Body, FontId::proportional(16.));
    styles
        .entry(TextStyle::Button)
        .and_modify(|font| font.size = 15.);
    styles.insert(TextStyle::Small, FontId::proportional(13.5));
    styles
        .entry(TextStyle::Heading)
        .and_modify(|font| font.size = 21.);
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(Color32::from_rgb(250, 241, 255));
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, design_rgba(189, 154, 242, 30));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(250, 241, 255));
    ui.spacing_mut().item_spacing = Vec2::new(7., 5.);
    ui.spacing_mut().interact_size.y = 26.;
}

fn panel_title(ui: &mut egui::Ui, index: usize, title: &str) {
    let (mark, _) = ui.allocate_exact_size(Vec2::splat(22.), egui::Sense::hover());
    panel_symbol(ui.painter(), mark.center(), index, 0.);
    ui.label(
        egui::RichText::new(title)
            .heading()
            .strong()
            .color(Color32::from_rgb(250, 241, 255)),
    );
}

fn side_panel_heading(ui: &mut egui::Ui, index: usize, title: &str) {
    ui.horizontal(|ui| panel_title(ui, index, title));
    ui.add_space(3.);
    ui.separator();
    ui.add_space(3.);
}

fn difficulty_chart(ui: &mut egui::Ui, session: &Session) -> Option<f64> {
    let a = session.map_analysis.as_ref()?;
    let profile = &a.difficulty;
    let duration = session.source_parts().2;
    if profile.levels.is_empty() || duration <= 0. {
        return None;
    }
    let time = |ms: f64| ms / (1000. * a.rate()) + a.offset;
    let peaks = &profile.peaks[profile.peaks.partition_point(|s| time(s[1]) <= 0.)..];
    let peaks = &peaks[..peaks.partition_point(|s| time(s[0]) < duration)];
    let peak_color = Color32::from_rgb(255, 176, 112);
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr("Сложность карты"));
        ui.colored_label(peak_color, format!("{} · {}", tr("Пики"), peaks.len()));
    });
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 80.), egui::Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10, design_rgba(20, 12, 40, 175));
    let frame = rect.shrink2(Vec2::new(9., 7.));
    let floor = frame.bottom() - 16.;
    let x = |t: f64| frame.left() + frame.width() * (t / duration).clamp(0., 1.) as f32;
    let bins = (frame.width() / 2.).clamp(1., 512.) as usize;
    let mut heights = vec![0u8; bins];
    let bin = |index: usize| {
        (time(profile.start_ms + index as f64 * pp_meter::STRAIN_MS) / duration * bins as f64)
            .clamp(0., bins as f64)
    };
    for (i, &v) in profile.levels.iter().enumerate() {
        let left = bin(i);
        let right = bin(i + 1);
        for height in &mut heights[left as usize..right.ceil() as usize] {
            *height = (*height).max(v);
        }
    }
    let accent = design_rgb(197, 148, 255);
    let step = frame.width() / bins as f32;
    let mut sections = peaks.iter().peekable();
    for (i, v) in heights.into_iter().enumerate() {
        let t = (i as f64 + 0.5) * duration / bins as f64;
        while sections.peek().is_some_and(|s| time(s[1]) <= t) {
            sections.next();
        }
        let peak = sections.peek().is_some_and(|s| time(s[0]) <= t);
        let color = if peak { peak_color } else { accent };
        let top = floor - (floor - frame.top()) * v.min(100) as f32 / 100.;
        p.vline(
            x(t),
            top..=floor,
            Stroke::new(step, color.gamma_multiply(0.52)),
        );
        p.vline(x(t), top..=top + 1.5, Stroke::new(step, color));
    }
    for f in [0., 0.5, 1.] {
        let t = f * duration;
        let pos = Pos2::new(
            x(t).clamp(
                frame.left() + 18.,
                (frame.right() - 18.).max(frame.left() + 18.),
            ),
            frame.bottom(),
        );
        p.text(
            pos,
            egui::Align2::CENTER_BOTTOM,
            format_clock(Duration::from_secs((t / session.playback_clock()) as u64)),
            egui::FontId::proportional(11.),
            Color32::from_gray(207),
        );
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let pos = response.hover_pos()?;
    let t = ((pos.x - frame.left()) / frame.width().max(1.)).clamp(0., 1.) as f64 * duration;
    p.vline(
        x(t),
        frame.top()..=floor,
        Stroke::new(1_f32, Color32::WHITE),
    );
    let target = peaks
        .iter()
        .find(|s| time(s[0]) <= t && t < time(s[1]))
        .map_or(t, |s| time(s[0]).max(0.));
    let clicked = response.clicked();
    response.on_hover_text(format!(
        "{} · {}",
        viewer::stamp(target / session.playback_clock()),
        tr("Нажми на график, чтобы открыть повтор")
    ));
    clicked.then_some(target)
}

fn report_chart(
    ui: &mut egui::Ui,
    s: &Session,
    report: &insights::Report,
    tab: usize,
) -> Option<f64> {
    let (points, presses, duration) = s.source_parts();
    if duration <= 0. {
        return None;
    }
    let spatial = matches!(tab, 0 | 2) && (!report.scatter.is_empty() || !points.is_empty());
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 88.),
        if spatial {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        },
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 12, design_rgba(20, 12, 40, 175));
    let frame = rect.shrink(8.);
    let accent = design_rgb(204, 157, 255);
    let muted = design_rgba(219, 192, 255, 110);
    if spatial {
        if report.scatter.is_empty() {
            let line = points
                .iter()
                .step_by((points.len() / 700).max(1))
                .map(|point| {
                    Pos2::new(
                        frame.left() + point[1] as f32 * frame.width(),
                        frame.top() + point[2] as f32 * frame.height(),
                    )
                })
                .collect();
            p.add(Shape::line(line, Stroke::new(1_f32, accent)));
            return None;
        }
        let radius = frame.height() * 0.43;
        for r in [radius * 0.5, radius] {
            p.circle_stroke(frame.center(), r, Stroke::new(1_f32, muted));
        }
        p.hline(frame.x_range(), frame.center().y, Stroke::new(1_f32, muted));
        p.vline(frame.center().x, frame.y_range(), Stroke::new(1_f32, muted));
        for &[x, y] in report
            .scatter
            .iter()
            .step_by((report.scatter.len() / 900).max(1))
        {
            let delta = Vec2::new(x as f32, y as f32);
            let at = frame.center() + delta * radius;
            p.circle_filled(
                frame.clamp(at),
                1.6,
                if delta.length() > 1. {
                    viewer::color("aim")
                } else {
                    accent
                },
            );
        }
        return None;
    }
    let x = |t: f64| frame.left() + frame.width() * (t / duration).clamp(0., 1.) as f32;
    if let Some(a) = &s.map_analysis {
        let clock = s.playback_clock();
        let mid = frame.center().y;
        p.hline(frame.x_range(), mid, Stroke::new(1_f32, muted));
        for h in a.hits.iter().step_by((a.hits.len() / 900).max(1)) {
            let e = h.error / clock;
            let y = mid - (e as f32 / 80.).clamp(-1., 1.) * frame.height() * 0.5;
            let c = if e < -10. {
                viewer::color("early")
            } else if e > 10. {
                viewer::color("late")
            } else {
                Color32::WHITE
            };
            p.circle_filled(Pos2::new(x(h.time), y), 1.6, c);
        }
        for mark in a.errors.iter().filter(|e| e.kind == "miss") {
            p.vline(
                x(mark.time),
                frame.bottom() - 6.0..=frame.bottom(),
                Stroke::new(2_f32, viewer::color("miss")),
            );
        }
        ui.horizontal_wrapped(|ui| {
            for (kind, text) in [("early", "Раньше"), ("late", "Позже"), ("miss", "Промахи")]
            {
                ui.colored_label(viewer::color(kind), tr(text));
            }
        });
    } else {
        let mut bins = [0usize; 80];
        for press in presses {
            bins[((press[0] / duration * 80.) as usize).min(79)] += 1;
        }
        let max = bins.iter().max().copied().unwrap_or(0).max(1) as f32;
        for (i, n) in bins.iter().enumerate() {
            let h = frame.height() * *n as f32 / max;
            p.vline(
                frame.left() + frame.width() * i as f32 / 80.,
                frame.bottom() - h..=frame.bottom(),
                Stroke::new(2_f32, accent),
            );
        }
        ui.small(tr("Нажатия по времени"));
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(pos) = response.hover_pos() {
        let t = ((pos.x - frame.left()) / frame.width().max(1.)).clamp(0., 1.) as f64 * duration;
        p.vline(x(t), frame.y_range(), Stroke::new(1_f32, Color32::WHITE));
        if response.clicked() {
            return Some(t);
        }
        response.on_hover_text(format!(
            "{} · {}",
            viewer::stamp(t / s.playback_clock()),
            tr("Нажми на график, чтобы открыть повтор")
        ));
    }
    None
}

fn analytics_row(ui: &mut egui::Ui, title: &str, selected: bool, interactive: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 33.),
        if interactive {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let painter = ui.painter_at(rect);
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        interactive && response.hovered(),
        0.13,
    );
    let active = ui
        .ctx()
        .animate_bool_with_time(response.id.with("active"), selected, 0.16);
    if active > 0. || hover > 0. {
        painter.rect_filled(
            rect.shrink(1.),
            8,
            design_rgba(131, 77, 201, (158. * active + 58. * hover) as u8),
        );
        let indicator = Rect::from_center_size(
            Pos2::new(rect.left() + 4., rect.center().y),
            Vec2::new(3., 17. * active),
        );
        painter.rect_filled(
            indicator,
            2,
            design_rgba(227, 197, 255, (255. * active) as u8),
        );
    }
    let pos = Pos2::new(rect.left() + 11., rect.center().y);
    let mut font = egui::TextStyle::Button.resolve(ui.style());
    font.size = 15.5;
    painter.text(
        pos + Vec2::new(0., 1.),
        egui::Align2::LEFT_CENTER,
        title,
        font.clone(),
        Color32::from_black_alpha(170),
    );
    painter.text(
        pos,
        egui::Align2::LEFT_CENTER,
        title,
        font,
        Color32::from_rgb(249, 239, 255),
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 3., rect.bottom() - 0.5),
            Pos2::new(rect.right() - 3., rect.bottom() - 0.5),
        ],
        Stroke::new(0.8_f32, design_rgba(184, 141, 239, 52)),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled() && interactive,
            selected,
            title,
        )
    });
    interactive
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

fn map_panel_card(margin: i8) -> egui::Frame {
    egui::Frame::new()
        .corner_radius(14)
        .fill(design_rgba(58, 42, 94, 162))
        .stroke(Stroke::new(1.0_f32, design_rgba(211, 183, 255, 74)))
        .inner_margin(margin)
}

fn draw_badge(
    ctx: &egui::Context,
    glow: &gameplay::GlowSettings,
    index: usize,
    horizontal: bool,
    opacity: f32,
    visibility: f32,
    activity: f32,
) {
    paint_glass(ctx, visibility * opacity, glow, false);
    let bounds = ctx.screen_rect().shrink(glow.outer_padding() + 2.);
    let mut painter = ctx.layer_painter(egui::LayerId::background());
    painter.set_opacity(visibility);
    let active = panel_ease(activity);
    painter.rect_filled(
        bounds,
        21,
        design_rgba(181, 120, 255, (44. * active * opacity) as u8),
    );
    // The highlight moves inside a fixed badge, independently of text and hit testing.
    if active > 0. {
        let width = if horizontal {
            bounds.width() * 0.44
        } else {
            bounds.width() * 0.68
        };
        let x = if horizontal {
            bounds.center().x + (active - 0.5) * bounds.width() * 0.44
        } else {
            bounds.center().x
        };
        neon_line(
            &painter,
            Pos2::new(x, bounds.bottom() - 4.),
            width,
            active * opacity,
        );
    }
    let label = if index == 0 {
        tr("Аналитика")
    } else {
        tr("Карты")
    };
    let center = bounds.center();
    let icon;
    let mut font = egui::TextStyle::Button.resolve(&ctx.style());
    font.size = if horizontal { 17. } else { 15. };
    if horizontal {
        let galley = painter.layout_no_wrap(label.to_owned(), font, Color32::WHITE);
        icon = center - Vec2::new(galley.size().x * 0.5 + 6., 0.);
        painter.galley(
            icon + Vec2::new(22., -galley.size().y * 0.5),
            galley,
            Color32::WHITE,
        );
    } else {
        let text = label.to_uppercase();
        let spacing = 18.;
        let height = (text.chars().count() - 1) as f32 * spacing + 29.;
        icon = center - Vec2::new(0., height * 0.5);
        for (i, letter) in text.chars().enumerate() {
            painter.text(
                icon + Vec2::new(0., 29. + i as f32 * spacing),
                egui::Align2::CENTER_CENTER,
                letter,
                font.clone(),
                Color32::WHITE,
            );
        }
    }
    panel_symbol(&painter, icon, index, active);
}

fn panel_symbol(painter: &egui::Painter, icon: Pos2, index: usize, active: f32) {
    let accent = design_rgb(221, 193, 255).lerp_to_gamma(Color32::WHITE, active);
    if index == 0 {
        for (i, height) in [7., 13., 10.].into_iter().enumerate() {
            let base = icon + Vec2::new(i as f32 * 5. - 5., 7.);
            let height = height + active * (3. - i as f32);
            painter.rect_filled(
                Rect::from_center_size(base - Vec2::new(0., height / 2.), Vec2::new(3., height)),
                2,
                accent,
            );
        }
    } else {
        for (x, y, radius) in [(-5., 1., 4.), (0., -1.5, 6.), (5., 1., 4.)] {
            painter.circle_filled(icon + Vec2::new(x, y), radius, accent);
        }
        painter.rect_filled(
            Rect::from_center_size(icon + Vec2::new(0., 2.), Vec2::new(10., 6.)),
            0,
            accent,
        );
    }
}

fn draw_settings_gear(painter: &egui::Painter, center: Pos2, opacity: f32, hovered: bool) {
    let color = Color32::from_white_alpha((255. * opacity.clamp(0., 1.)) as u8);
    let hover = painter
        .ctx()
        .animate_bool_with_time(egui::Id::new("gear-hover"), hovered, 0.18);
    if hover > 0. {
        painter.circle_filled(
            center,
            16.,
            design_rgba(171, 106, 231, (95. * opacity * hover) as u8),
        );
    }
    let mut points = Vec::with_capacity(32);
    for tooth in 0..8 {
        for (offset, radius) in [(0.04, 6.6), (0.16, 9.0), (0.34, 9.0), (0.45, 6.6)] {
            let angle = (tooth as f32 + offset) * std::f32::consts::TAU / 8. + 0.38 * hover;
            points.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
        }
    }
    painter.add(Shape::closed_line(points, Stroke::new(1.7_f32, color)));
    painter.circle_stroke(center, 3.1, Stroke::new(1.5_f32, color));
}

fn settings_viewport(body: Rect) -> egui::ViewportBuilder {
    // Moving the radius slider must not resize the native window under the pointer.
    let outer = body.expand(gameplay::GlowSettings::MAX_PADDING);
    viewport("Glass Rust settings", outer.min, outer.size())
}

fn settings_rect(screen: Rect) -> Rect {
    let width = (screen.width() * 0.61)
        .clamp(560., 1120.)
        .min(screen.width() - 24.);
    let height = (screen.height() * 0.59)
        .clamp(414., 680.)
        .min(screen.height() - 36.);
    Rect::from_min_size(
        Pos2::new(
            screen.center().x - width / 2.,
            screen.top() + (screen.height() * 0.144).min(screen.height() - height - 12.),
        ),
        Vec2::new(width, height),
    )
}

fn glass_card() -> egui::Frame {
    egui::Frame::new()
        .fill(design_rgba(16, 12, 35, 165))
        .stroke(Stroke::new(1.0_f32, design_rgba(199, 165, 255, 42)))
        .corner_radius(16)
        .inner_margin(12)
}

struct GlassButton<'a> {
    text: &'a str,
    selected: bool,
}

impl egui::Widget for GlassButton<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let painter = ui.painter().clone();
        let background = painter.add(Shape::Noop);
        let response = ui
            .add(
                egui::Button::new(
                    egui::RichText::new(self.text)
                        .size(15.)
                        .color(Color32::WHITE),
                )
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .corner_radius(10),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ui.ctx().animate_bool_with_time(
            response.id.with("hover"),
            response.hovered() || response.has_focus(),
            0.13,
        );
        let selected =
            ui.ctx()
                .animate_bool_with_time(response.id.with("selected"), self.selected, 0.16);
        let press = ui.ctx().animate_bool_with_time(
            response.id.with("press"),
            response.is_pointer_button_down_on(),
            0.07,
        );
        let top = gameplay::mix([51., 39., 80.], [123., 69., 195.], selected);
        let bottom = gameplay::mix([30., 23., 51.], [66., 33., 130.], selected);
        let top = gameplay::mix(top, [189., 137., 252.], hover * 0.24);
        let rect = response.rect.shrink(0.5 + press);
        let radius = rect.height().min(rect.width()).min(26.) / 2.;
        painter.set(
            background,
            Shape::mesh(rounded_gradient(rect, radius, 0.8, top, bottom, 255, 12)),
        );
        neon_line(
            &painter,
            Pos2::new(rect.center().x, rect.bottom() - 3.),
            (rect.width() * 0.62).min(115.),
            (selected * 0.92 + hover * 0.44).min(1.),
        );
        response
    }
}

fn glass_button(text: &str, selected: bool) -> GlassButton<'_> {
    GlassButton { text, selected }
}

fn theme_picker(ui: &mut egui::Ui, prefs: &mut Settings) {
    let current = prefs.theme().map(|t| t.name);
    settings_row(ui, tr("Тема"), |ui| {
        if ui
            .add_sized(
                [145., 27.],
                glass_button(tr("Своя палитра"), current.is_none()),
            )
            .clicked()
        {
            prefs.choose_theme(None);
        }
    });
    let columns = if ui.available_width() >= 640. { 4 } else { 2 };
    let width = (ui.available_width() - ui.spacing().item_spacing.x * (columns - 1) as f32)
        / columns as f32;
    for row in model::THEMES.chunks(columns) {
        ui.horizontal(|ui| {
            for &theme in row {
                let active = current == Some(theme.name);
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 37.), egui::Sense::click());
                let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::RadioButton,
                        true,
                        active,
                        theme.name,
                    )
                });
                if response.clicked() {
                    prefs.choose_theme(Some(theme));
                }
                let paint = ui.painter();
                let color = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
                let accent = color(theme.accent);
                let highlight = ui.ctx().animate_bool_with_time(
                    response.id,
                    active || response.hovered() || response.has_focus(),
                    0.14,
                );
                paint.rect_filled(
                    rect,
                    10,
                    color(theme.surface).lerp_to_gamma(accent, 0.12 * highlight),
                );
                paint.rect_stroke(
                    rect,
                    10,
                    Stroke::new(
                        if active { 1.6_f32 } else { 1. },
                        accent.gamma_multiply(0.28 + 0.72 * highlight),
                    ),
                    egui::StrokeKind::Inside,
                );
                let left = rect.left_center();
                paint.circle_filled(left + Vec2::new(27., 0.), 8., color(theme.secondary));
                paint.circle_filled(left + Vec2::new(17., 0.), 8., accent);
                paint.text(
                    left + Vec2::new(43., 0.),
                    egui::Align2::LEFT_CENTER,
                    theme.name,
                    egui::FontId::proportional(14.),
                    Color32::WHITE,
                );
                if active {
                    let p = rect.right_center() - Vec2::new(15., 0.);
                    paint.add(Shape::line(
                        vec![
                            p + Vec2::new(-5., 0.),
                            p + Vec2::new(-1., 4.),
                            p + Vec2::new(5., -4.),
                        ],
                        Stroke::new(2_f32, Color32::WHITE),
                    ));
                }
            }
        });
        ui.add_space(3.);
    }
}

fn settings_tabs(ui: &mut egui::Ui, tab: &mut usize) {
    let labels = [
        tr("Общие"),
        tr("Панели"),
        tr("Визуализатор"),
        tr("Клавиши"),
        tr("Расположение"),
        tr("Свечение"),
    ];
    let mut font = egui::TextStyle::Button.resolve(ui.style());
    font.size = 15.;
    let widths = labels.map(|label| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
            .ceil()
            + 15.
    });
    let gap = ui.spacing().item_spacing.x;
    let columns = if widths.iter().sum::<f32>() + 5. * gap <= ui.available_width() {
        6
    } else {
        3
    };
    for start in (0..labels.len()).step_by(columns) {
        ui.horizontal(|ui| {
            let row = &widths[start..start + columns];
            let space = ui.available_width() - gap * (columns - 1) as f32;
            let share = (space - row.iter().sum::<f32>()) / columns as f32;
            for (index, width) in row.iter().enumerate() {
                let i = start + index;
                if ui
                    .add_sized([width + share, 35.], glass_button(labels[i], *tab == i))
                    .clicked()
                {
                    *tab = i;
                }
            }
        });
    }
}

fn paired_settings(ui: &mut egui::Ui, mut section: impl FnMut(&mut egui::Ui, usize)) {
    if ui.available_width() >= 620. {
        ui.columns(2, |columns| {
            for (index, column) in columns.iter_mut().enumerate() {
                column.spacing_mut().slider_width =
                    (column.available_width() - 204.).clamp(100., 260.);
                section(column, index);
            }
        });
    } else {
        section(ui, 0);
        ui.separator();
        section(ui, 1);
    }
}

fn settings_row(ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    let height = if ui.ctx().screen_rect().height() < 500. {
        28.
    } else {
        36.
    };
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.label(egui::RichText::new(label).size(15.).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), content);
        },
    );
}

fn primary_button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add_sized([ui.available_width(), 34.], glass_button(text, true))
        .clicked()
}

fn settings_switch(ui: &mut egui::Ui, label: &str, value: &mut bool) {
    settings_row(ui, label, |ui| {
        switch(ui, label, value);
    });
}

fn labelled_switch(ui: &mut egui::Ui, label: &str, value: &mut bool) {
    ui.horizontal(|ui| {
        switch(ui, label, value);
        if ui
            .add(egui::Label::new(label).sense(egui::Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *value = !*value;
        }
    });
}

fn switch(ui: &mut egui::Ui, label: &str, value: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(40., 22.), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, label)
    });
    let active = ui.ctx().animate_bool_with_time(response.id, *value, 0.15);
    let top = gameplay::mix([59., 48., 82.], [176., 108., 251.], active);
    let bottom = gameplay::mix([37., 28., 57.], [93., 43., 180.], active);
    ui.painter()
        .add(rounded_gradient(rect, 11., 0.9, top, bottom, 255, 10));
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            rect,
            11,
            Stroke::new(1_f32, design_rgb(222, 189, 255)),
            egui::StrokeKind::Inside,
        );
    }
    let knob = Pos2::new(rect.left() + 11. + 18. * active, rect.center().y);
    ui.painter()
        .circle_filled(knob + Vec2::Y, 8.6, Color32::from_black_alpha(55));
    ui.painter().circle_filled(knob, 8., Color32::WHITE);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn open_external(target: &str) {
    platform::open(target);
}
fn catalog(query: &str) {
    let escaped: String = query
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    open_external(&format!("https://osu.ppy.sh/beatmapsets?q={escaped}"));
}
fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024. * 1024.;
    if bytes as f64 >= MIB {
        crate::loc_format!("{:.1} МБ", "{:.1} MB", "{:.1} MB", bytes as f64 / MIB)
    } else {
        crate::loc_format!("{:.0} КБ", "{:.0} KB", "{:.0} KB", bytes as f64 / 1024.)
    }
}
const COVER_SIZE: f32 = 70.;
const COVER_RADIUS: u8 = 12;

fn cover_placeholder(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(COVER_SIZE), egui::Sense::hover());
    let radius = egui::CornerRadius::same(COVER_RADIUS);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, design_rgba(58, 35, 92, 190));
    painter.circle_filled(
        rect.center() - Vec2::new(0., 1.),
        COVER_SIZE * 0.22,
        Color32::from_white_alpha(14),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "♪",
        egui::FontId::proportional(26.),
        Color32::from_white_alpha(150),
    );
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, Color32::from_white_alpha(28)),
        egui::StrokeKind::Inside,
    );
}

fn cover_image(ui: &mut egui::Ui, texture: &egui::TextureHandle) {
    let response = ui.add(
        egui::Image::new((texture.id(), Vec2::splat(COVER_SIZE)))
            .corner_radius(COVER_RADIUS)
            .fit_to_exact_size(Vec2::splat(COVER_SIZE)),
    );
    ui.painter().rect_stroke(
        response.rect,
        egui::CornerRadius::same(COVER_RADIUS),
        Stroke::new(1.0_f32, Color32::from_white_alpha(30)),
        egui::StrokeKind::Inside,
    );
}
fn format_clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
fn parse_map_time(text: &str) -> Option<f64> {
    let (minutes, seconds) = text.trim().split_once(':').unwrap_or((text.trim(), "0"));
    let seconds = seconds.parse::<u32>().ok()?;
    if seconds >= 60 {
        return None;
    }
    let total = minutes
        .parse::<u32>()
        .ok()?
        .checked_mul(60)?
        .checked_add(seconds)?;
    (total <= 1_000_000_000).then_some(total as f64)
}

fn map_time_field(
    ui: &mut egui::Ui,
    seconds: &mut u32,
    range: std::ops::RangeInclusive<u32>,
) -> egui::Response {
    ui.add(
        egui::DragValue::new(seconds)
            .range(range)
            .speed(1.)
            .custom_formatter(|s, _| format_clock(Duration::from_secs(s as u64)))
            .custom_parser(parse_map_time)
            .update_while_editing(false),
    )
    .on_hover_text(tr("Перетащите или введите минуты и секунды, например 2:30"))
}

fn download_summary(info: &downloads::DownloadInfo) -> String {
    use downloads::DownloadState;
    match &info.state {
        DownloadState::Queued => tr("в очереди").into(),
        DownloadState::Resolving => tr("поиск источника…").into(),
        DownloadState::Downloading => match info.fraction() {
            Some(fraction) => format!("{:.0}% · {}", fraction * 100., format_bytes(info.received)),
            None => crate::loc_format!(
                "{} · {}/с",
                "{} · {}/s",
                "{} · {}/s",
                format_bytes(info.received),
                format_bytes(info.speed_bps)
            ),
        },
        DownloadState::Verifying => tr("проверка .osz…").into(),
        DownloadState::Completed => tr("готово").into(),
        DownloadState::Failed { message } => {
            crate::loc_format!("ошибка: {message}", "error: {message}", "Fehler: {message}")
        }
        DownloadState::Cancelled => tr("отменено").into(),
    }
}
fn apply_design(ctx: &egui::Context, prefs: &Settings) {
    THEME.set(prefs.theme());
    DESIGN_COLOR.set(prefs.design_color);
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(Color32::from_rgb(250, 244, 255));
    visuals.window_fill = design_rgb(29, 21, 51);
    visuals.extreme_bg_color = design_rgb(16, 12, 31);
    visuals.slider_trailing_fill = true;
    visuals.window_stroke = Stroke::new(1_f32, design_rgb(104, 78, 142));
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, design_rgba(187, 157, 241, 26));
    for (widget, fill, border) in [
        (&mut visuals.widgets.inactive, design_rgb(45, 33, 72), 74),
        (&mut visuals.widgets.hovered, design_rgb(75, 49, 120), 155),
        (&mut visuals.widgets.active, design_rgb(106, 62, 165), 190),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1_f32, design_rgba(190, 147, 244, border));
        widget.fg_stroke = Stroke::new(1.3_f32, Color32::WHITE);
        widget.corner_radius = egui::CornerRadius::same(10);
        widget.expansion = 0.;
    }
    visuals.selection.bg_fill = design_rgb(126, 67, 205);
    visuals.selection.stroke = Stroke::new(1.2_f32, Color32::WHITE);
    ctx.set_visuals(visuals);
}
impl GlassApp {
    fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        cc.egui_ctx.tessellation_options_mut(|options| {
            options.feathering = true;
            options.feathering_size_in_pixels = 1.25;
        });
        cc.egui_ctx
            .style_mut(|style| style.interaction.selectable_labels = false);
        let font_dir =
            PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:/Windows".into()))
                .join("Fonts");
        let mut fonts = egui::FontDefinitions::default();
        for (file, name) in [
            ("segoeui.ttf", "Segoe UI"),
            ("seguisb.ttf", "Segoe UI Semibold"),
        ] {
            if let Ok(bytes) = std::fs::read(font_dir.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), egui::FontData::from_owned(bytes).into());
            }
        }
        let regular = fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default();
        if fonts.font_data.contains_key("Segoe UI") {
            regular.insert(0, "Segoe UI".into());
        }
        if fonts.font_data.contains_key("Segoe UI Semibold") {
            let family = egui::FontFamily::Name("Semibold".into());
            let mut faces = regular.clone();
            faces.insert(0, "Segoe UI Semibold".into());
            fonts.families.insert(family.clone(), faces);
            cc.egui_ctx.style_mut(|style| {
                for key in [egui::TextStyle::Heading, egui::TextStyle::Button] {
                    if let Some(font) = style.text_styles.get_mut(&key) {
                        font.family = family.clone();
                    }
                }
            });
        }
        cc.egui_ctx.set_fonts(fonts);
        let mut prefs = Settings::load(&root);
        apply_design(&cc.egui_ctx, &prefs);
        i18n::set_language(prefs.language);
        prefs.catalog_stars = prefs
            .catalog_stars
            .filter(|[low, high]| (0.0..=50.0).contains(low) && (*low..=50.0).contains(high));
        prefs.catalog_duration = prefs
            .catalog_duration
            .filter(|[low, high]| low <= high && (1..=1_000_000_000).contains(high));
        prefs.catalog_map_status = prefs.catalog_map_status.filter(|status| {
            catalog::STATUSES
                .iter()
                .any(|(value, _)| *value == Some(status.as_str()))
        });
        prefs.catalog_genre = prefs
            .catalog_genre
            .filter(|id| catalog::GENRES.iter().any(|(genre, _)| *genre == Some(*id)));
        if prefs.downloads_directory.is_none() {
            prefs.downloads_directory = downloads::default_directory();
        }
        let latest = load_session(&root);
        let mut pending_session = model::load_pending(&root);
        let session = if latest.as_ref().is_some_and(|s| {
            s.map_analysis
                .as_ref()
                .is_some_and(|a| !a.play_objects.is_empty())
        }) {
            latest
        } else if let Some(good) = model::load_good(&root) {
            if pending_session.is_none() {
                pending_session = latest;
            }
            Some(good)
        } else {
            latest
        };
        let (worker_tx, worker_rx) = mpsc::channel();
        let (replay_tx, replay_rx) = mpsc::channel();
        let instant = Instant::now();
        let tray = Tray::new(&cc.egui_ctx);
        let account_pending = if account::has_session(&root) {
            let (tx, rx) = mpsc::channel();
            let folder = root.clone();
            std::thread::spawn(move || {
                let _ = tx.send(account::restore(&folder));
            });
            Some(rx)
        } else {
            None
        };
        let mut app = Self {
            root,
            prefs: prefs.clone(),
            visible: true,
            was_visible: true,
            settings: false,
            settings_tab: 0,
            settings_preview: true,
            exit_requested: false,
            search_edit: false,
            search: String::new(),
            account_dialog: false,
            account_client_id: String::new(),
            account_secret: String::new(),
            account_pending,
            account_profile: None,
            account_avatar: None,
            account_status: String::new(),
            catalog_results: Vec::new(),
            catalog_started: false,
            catalog_query: String::new(),
            catalog_star_draft: prefs.catalog_stars.unwrap_or([4.0, 7.0]),
            catalog_duration_draft: prefs.catalog_duration.unwrap_or([0, 300]),
            catalog_pending: None,
            catalog_status: String::new(),
            downloads: downloads::DownloadManager::new(),
            preview: preview::PreviewManager::new(),
            covers: covers::CoverManager::new(),
            cover_textures: HashMap::new(),
            cover_failed: HashSet::new(),
            imported: HashSet::new(),
            deferred_imports: Vec::new(),
            screen: Screen::default(),
            open: [false; 2],
            fade: [0.; 2],
            badge_slide: 0.,
            gear_bounds: None,
            hover: [instant; 2],
            tab: 0,
            session,
            pending_session,
            recording: None,
            keys: prefs.keys,
            last_keys: [false; 2],
            hotkey: false,
            blur: None,
            last_title: String::new(),
            osu_minimized: false,
            hidden_for_minimize: false,
            map_playing: false,
            gameplay_hud: gameplay::GameplayHud::default(),
            cooldown: instant,
            status: tr("Готово к записи").into(),
            viewer: None,
            tray,
            capture: None,
            captured: vec![],
            worker_tx,
            worker_rx,
            worker_id: 0,
            worker_pending: false,
            report: None,
            replay_tx,
            replay_rx,
            replay_pending: false,
            next_replay: instant,
        };
        app.preview.set_volume(app.prefs.preview_volume);
        if let Some(s) = app.pending_session.clone().or_else(|| {
            app.session
                .as_ref()
                .filter(|s| s.map_analysis.is_none())
                .cloned()
        }) {
            app.analyze(s, None);
        }
        app
    }
    fn installation(&mut self, game: Option<&Game>) -> Option<PathBuf> {
        let root = analysis::install(
            game.and_then(|g| g.executable.clone()),
            self.prefs.installation.as_deref(),
        );
        if self.prefs.installation != root {
            self.prefs.installation = root.clone();
            self.prefs.save(&self.root)
        }
        root
    }
    fn rects(&self, i: usize) -> (Rect, Rect) {
        let s = self.screen;
        side_layout(
            Rect::from_min_size(Pos2::new(s.x, s.y), Vec2::new(s.width, s.height)),
            i,
            self.prefs.horizontal[i],
            self.prefs.vertical[i],
            self.prefs.badge_horizontal[i],
            self.prefs.gameplay.glow.outer_padding(),
        )
    }
    fn begin(&mut self, automatic: bool, title: String) {
        if self.prefs.analytics_enabled && self.recording.is_none() {
            self.keys = self.prefs.keys;
            self.recording = Some(Recording::new(automatic, title, self.keys));
            self.open = [false; 2];
            self.fade = [0.; 2];
            self.status = tr("Запись активна").into();
            self.replay_pending = false;
            self.next_replay = Instant::now();
        }
    }
    fn finish(&mut self, completed: Option<Session>) {
        let Some(mut recording) = self.recording.take() else {
            return;
        };
        self.cooldown = Instant::now() + Duration::from_secs(2);
        self.replay_pending = false;
        if recording.session.presses.is_empty() && completed.is_none() {
            self.status = tr("Нет нажатий").into();
            return;
        }
        recording.session.ended_at = Some(now());
        if let Some(ref replay) = completed {
            recording.session.review = Some(replay.source());
            recording.session.auto_replay = replay.replay.clone();
        }
        self.report = None;
        self.pending_session = Some(recording.session.clone());
        let _ = model::save_pending(&self.root, &recording.session);
        if self.session.is_none() {
            self.session = Some(recording.session.clone());
        }
        self.analyze(recording.session, completed);
    }
    fn analyze(&mut self, session: Session, completed: Option<Session>) {
        if !self.prefs.analytics_enabled {
            return;
        }
        let Some(root) = self.installation(None) else {
            self.status = tr("Запустите osu! stable для поиска карты").into();
            return;
        };
        self.worker_id += 1;
        let id = self.worker_id;
        self.worker_pending = true;
        self.status = tr("Синхронизация карты…").into();
        let tx = self.worker_tx.clone();
        std::thread::spawn(move || {
            let result = analysis::resolve(session, &root, completed);
            let _ = tx.send((id, result));
        });
    }
    fn import_replay(&mut self) {
        if self.recording.is_some() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("osu! replay", &["osr"])
            .pick_file()
        {
            match analysis::replay(&path) {
                Ok(session) => {
                    self.report = None;
                    self.pending_session = Some(session.clone());
                    let _ = model::save_pending(&self.root, &session);
                    if self.session.is_none() {
                        self.session = Some(session.clone());
                    }
                    self.analyze(session, None)
                }
                Err(e) => self.status = e,
            }
        }
    }
    fn import_map(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("osu! beatmap", &["osz"])
            .pick_file()
        {
            open_external(&path.to_string_lossy())
        }
    }
    fn manual_map(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("osu! difficulty", &["osu"])
            .pick_file()
        {
            if let Some(mut s) = self
                .pending_session
                .clone()
                .or_else(|| self.session.clone())
            {
                let result = analysis::read_map(&path).and_then(|m| {
                    let source = if let (Some(r), Some(info)) = (&s.review, &s.auto_replay) {
                        Session {
                            duration: r.duration,
                            points: r.points.clone(),
                            presses: r.presses.clone(),
                            replay: Some(info.clone()),
                            ..Default::default()
                        }
                    } else {
                        s.clone()
                    };
                    analysis::analyze(&source, &m)
                });
                match result {
                    Ok(a) => {
                        s.map_analysis = Some(a);
                        let _ = save_session(&self.root, &s);
                        self.session = Some(s);
                        self.pending_session = None;
                        self.report = None;
                        let _ = std::fs::remove_file(self.root.join("sessions/pending.json"));
                        self.status = tr("Анализ готов").into()
                    }
                    Err(e) => self.status = e,
                }
            }
        }
    }
    fn update_recording(&mut self, game: Option<&Game>, keys: [bool; 2]) {
        if !self.prefs.analytics_enabled {
            return;
        }
        let time = Instant::now();
        let title = game
            .map(|g| {
                if g.title.contains(" - ") && g.title.contains('[') && g.title.ends_with(']') {
                    g.title.clone()
                } else {
                    String::new()
                }
            })
            .unwrap_or_default();
        let edge = keys.iter().zip(self.last_keys).any(|(a, b)| *a && !b);
        let changed = game.is_some()
            && !title.is_empty()
            && title != self.last_title
            && analysis::normalize(&title) != analysis::normalize(&self.last_title);
        if game.is_some() {
            self.last_title = title.clone()
        }
        let mut should_finish = false;
        let mut discard = false;
        if let Some(r) = &mut self.recording {
            if r.automatic {
                if game.is_some() && keys.iter().any(|b| *b) {
                    r.last_activity = time
                }
                if !title.is_empty() {
                    if !r.title.is_empty()
                        && title != r.title
                        && analysis::normalize(&title) != analysis::normalize(&r.title)
                    {
                        should_finish = true
                    } else {
                        r.title = title.clone();
                        r.missing = None
                    }
                } else if game.is_some() && !r.title.is_empty() {
                    let start = r.missing.get_or_insert(time);
                    if start.elapsed() > Duration::from_millis(1500) {
                        should_finish = true
                    }
                } else if r.title.is_empty() && r.last_activity.elapsed() > Duration::from_secs(120)
                {
                    discard = true;
                }
            }
        }
        if discard {
            self.recording = None;
            self.replay_pending = false;
            self.status = tr("Ожидание карты").into();
        }
        if should_finish {
            self.finish(None)
        }
        if self.prefs.automatic
            && self.recording.is_none()
            && game.is_some()
            && !self.settings
            && self.viewer.is_none()
            && (changed || (edge && time >= self.cooldown))
        {
            self.begin(true, title.clone())
        }
        if let Some(r) = &mut self.recording {
            if let Some(g) = game {
                if !title.is_empty() && !r.session.window_titles.contains(&title) {
                    r.session.window_titles.push(title)
                }
                if let Some(last) = r.last_sample {
                    r.session.duration += (time - last).as_secs_f64()
                } else {
                    r.segment += 1;
                    if r.segment > 1 {
                        r.previous = keys
                    }
                }
                r.last_sample = Some(time);
                let [x, y, right, bottom] = g.rect;
                let w = (right - x).max(1) as f64;
                let h = (bottom - y).max(1) as f64;
                r.session.screen_aspect = Some(w / h);
                let p = platform::cursor();
                r.session.points.push([
                    r.session.duration,
                    (p[0] as f64 - x as f64) / w,
                    (p[1] as f64 - y as f64) / h,
                    r.segment as f64,
                ]);
                for i in 0..2 {
                    if keys[i] && !r.previous[i] {
                        r.session
                            .presses
                            .push([r.session.duration, i as f64, r.segment as f64])
                    }
                }
                r.previous = keys;
            } else {
                r.last_sample = None
            }
        }
        if self.recording.as_ref().is_some_and(|r| r.automatic)
            && !self.replay_pending
            && time >= self.next_replay
        {
            let start = self
                .recording
                .as_ref()
                .and_then(|r| r.session.started_at)
                .unwrap_or_else(now);
            self.next_replay = time + Duration::from_secs(2);
            if let Some(root) = self.installation(game) {
                self.replay_pending = true;
                let tx = self.replay_tx.clone();
                std::thread::spawn(move || {
                    let values = analysis::recent(&root, start, now());
                    let _ = tx.send((start, values));
                });
            }
        }
    }
    fn poll_workers(&mut self) {
        while let Ok((id, result)) = self.worker_rx.try_recv() {
            if id != self.worker_id {
                continue;
            }
            self.worker_pending = false;
            match result {
                Ok(s) => {
                    self.status = tr("Анализ готов").into();
                    let _ = save_session(&self.root, &s);
                    self.session = Some(s);
                    self.pending_session = None;
                    self.report = None;
                    let _ = std::fs::remove_file(self.root.join("sessions/pending.json"));
                }
                Err(e) => self.status = e,
            }
        }
        while let Ok((start, mut result)) = self.replay_rx.try_recv() {
            self.replay_pending = false;
            if self
                .recording
                .as_ref()
                .is_some_and(|r| r.automatic && r.session.started_at == Some(start))
                && result.len() == 1
            {
                self.finish(result.pop())
            }
        }
    }
    fn analytics_ui(&mut self, ctx: &egui::Context) {
        let opacity = panel_ease(self.fade[0]);
        let mut seek = None;
        glass(
            ctx,
            self.prefs.opacity[0] / 100. * opacity,
            &self.prefs.gameplay.glow.clone(),
            |ui| {
                menu_transition(ui, opacity);
                ui.horizontal(|ui| {
                    panel_title(ui, 0, tr("Аналитика"));
                    if self.worker_pending {
                        ui.spinner();
                        ui.small(tr("Синхронизация карты…"));
                    } else if (self.pending_session.is_some() || self.session.is_some())
                        && self.recording.is_none()
                        && ui
                            .add_sized(
                                [ui.available_width(), 30.],
                                glass_button(tr("Открыть повтор"), true),
                            )
                            .clicked()
                    {
                        seek = Some(0.);
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("analytics-content")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for row in 0..3 {
                            ui.columns(2, |columns| {
                                for (col, ui) in columns.iter_mut().enumerate() {
                                    let i = 2 * row + col;
                                    if ui
                                        .add_sized(
                                            [ui.available_width(), 32.],
                                            glass_button(tr(TABS[i]), self.tab == i),
                                        )
                                        .clicked()
                                    {
                                        self.tab = i;
                                        self.report = None;
                                    }
                                }
                            });
                        }
                        ui.add_space(4.);
                        if let Some(s) = self.pending_session.as_ref().or(self.session.as_ref()) {
                            let report = self
                                .report
                                .get_or_insert_with(|| insights::Report::new(s, self.tab));
                            if let Some(a) = &s.map_analysis {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&a.title).strong())
                                        .truncate(),
                                )
                                .on_hover_text(&a.title);
                                if let Some(pp) = a.replay_pp {
                                    ui.heading(format!("{pp:.1} pp"));
                                }
                                if let Some(r) = s.replay.as_ref().or(s.auto_replay.as_ref()) {
                                    ui.small(format!(
                                        "ACC {:.2}%   ·   {}×   ·   {} {}",
                                        r.accuracy,
                                        r.combo,
                                        tr("Промахи"),
                                        r.misses
                                    ));
                                }
                                ui.small(if a.relative {
                                    tr("Разметка по записи приблизительная")
                                } else {
                                    tr("Данные по кадрам повтора")
                                });
                            }
                            if let Some(t) = difficulty_chart(ui, s) {
                                seek = Some(t);
                            }
                            ui.columns(2, |columns| {
                                for (column, (label, value)) in
                                    columns.iter_mut().zip(&report.cards)
                                {
                                    map_panel_card(8).show(column, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(egui::RichText::new(label).small())
                                                .truncate(),
                                        )
                                        .on_hover_text(label);
                                        ui.label(egui::RichText::new(value).heading().size(20.));
                                    });
                                }
                            });
                            if !report.detail.is_empty() {
                                ui.label(&report.detail);
                            }
                            if let Some(t) = report_chart(ui, s, report, self.tab) {
                                seek = Some(t);
                            }
                            if !report.tip.is_empty() {
                                ui.label(
                                    egui::RichText::new(&report.tip)
                                        .size(14.5)
                                        .color(design_rgb(225, 206, 255)),
                                );
                            }
                            if !report.moments.is_empty() {
                                ui.separator();
                                ui.strong(tr("Моменты для разбора"));
                                for (t, reason) in &report.moments {
                                    let text = format!(
                                        "▶  {}     {}",
                                        viewer::stamp(*t / s.playback_clock()),
                                        reason
                                    );
                                    if ui
                                        .add_sized(
                                            [ui.available_width(), 28.],
                                            glass_button(&text, false),
                                        )
                                        .clicked()
                                    {
                                        seek = Some(*t);
                                    }
                                }
                            }
                        } else {
                            ui.label(tr("Запишите игровую сессию или выберите повтор."));
                        }
                        ui.separator();
                        ui.small(i18n::display(&self.status));
                        if primary_button(
                            ui,
                            if self.recording.is_some() {
                                tr("Завершить запись")
                            } else {
                                tr("Начать запись")
                            },
                        ) {
                            if self.recording.is_some() {
                                self.finish(None)
                            } else {
                                self.begin(false, String::new())
                            }
                        }
                        ui.add_enabled_ui(!self.worker_pending && self.recording.is_none(), |ui| {
                            ui.horizontal(|ui| {
                                if ui.button(tr("Повтор .osr")).clicked() {
                                    self.import_replay()
                                }
                                if ui.button(tr("Карта .osu")).clicked() {
                                    self.manual_map()
                                }
                            });
                        });
                    });
            },
        );
        if self.worker_pending || self.recording.is_some() {
            return;
        }
        if let Some(t) = seek {
            if let Some(s) = self.pending_session.as_ref().or(self.session.as_ref()) {
                let mut viewer = viewer::Viewer::new(s);
                viewer.seek(t);
                self.viewer = Some(viewer);
                self.open = [false; 2];
                self.fade = [0.; 2];
                ctx.request_repaint();
            }
        }
    }
    fn existing_archive(&self, id: u64) -> Option<PathBuf> {
        if let Some(info) = self.downloads.info(id) {
            if info.state == downloads::DownloadState::Completed {
                if let Some(path) = info.saved_path.filter(|path| path.is_file()) {
                    return Some(path);
                }
            }
        }
        let directory = self
            .prefs
            .downloads_directory
            .clone()
            .or_else(downloads::default_directory)?;
        downloads::available(&directory, id)
    }
    fn deliver_archive(&mut self, id: u64, path: &Path) -> bool {
        let Some(installation) = self.installation(platform::game().as_ref()) else {
            self.catalog_status = crate::loc_format!(
                "Карта #{id} скачана в {}. Запустите osu! stable и нажмите «В osu!» для импорта.", "Beatmap #{id} downloaded to {}. Launch osu! stable and select Open in osu! to import.", "Beatmap #{id} in {} gespeichert. Starte osu! stable und wähle In osu! öffnen, um sie zu importieren.",
                path.display()
            );
            return false;
        };
        match std::process::Command::new(installation.join("osu!.exe"))
            .arg(path)
            .spawn()
        {
            Ok(_) => {
                self.imported.insert(id);
                self.catalog_status = crate::loc_format!(
                    "Карта #{id} скачана и передана в osu! stable для импорта.",
                    "Beatmap #{id} downloaded and sent to osu! stable for import.",
                    "Beatmap #{id} heruntergeladen und zum Import an osu! stable übergeben."
                );
                true
            }
            Err(_) => {
                self.catalog_status = crate::loc_format!(
                    "Карта #{id} скачана в {}, но не удалось передать её в osu!. Нажмите «В osu!».", "Beatmap #{id} downloaded to {}, but could not be sent to osu!. Select Open in osu!.", "Beatmap #{id} in {} gespeichert, konnte aber nicht an osu! übergeben werden. Wähle In osu! öffnen.",
                    path.display()
                );
                false
            }
        }
    }
    fn import_downloaded_set(&mut self, id: u64) -> bool {
        let Some(path) = self.existing_archive(id) else {
            self.catalog_status = crate::loc_format!(
                "Карта #{id} ещё не скачана. Нажмите «Скачать».",
                "Beatmap #{id} is not downloaded yet. Select Download.",
                "Beatmap #{id} wurde noch nicht heruntergeladen. Wähle Herunterladen."
            );
            return false;
        };
        self.deliver_archive(id, &path)
    }
    fn queue_download(&mut self, id: u64, title: String) {
        if let Some(info) = self.downloads.info(id) {
            if info.active() {
                self.catalog_status = crate::loc_format!(
                    "Карта #{id} уже в очереди загрузки.",
                    "Beatmap #{id} is already in the download queue.",
                    "Beatmap #{id} ist bereits in der Download-Warteschlange."
                );
                return;
            }
        }
        let Some(directory) = self
            .prefs
            .downloads_directory
            .clone()
            .or_else(downloads::default_directory)
        else {
            self.catalog_status = tr("Выберите папку загрузок.").into();
            return;
        };
        self.imported.remove(&id);
        self.downloads.enqueue(downloads::DownloadJob {
            id,
            title,
            directory,
        });
        self.catalog_status = crate::loc_format!(
            "Карта #{id} добавлена в очередь загрузки.",
            "Beatmap #{id} added to the download queue.",
            "Beatmap #{id} zur Download-Warteschlange hinzugefügt."
        );
    }
    fn set_title(&self, id: u64) -> String {
        self.catalog_results
            .iter()
            .find(|set| set.id == id)
            .map(|set| format!("{} - {}", set.artist, set.title))
            .unwrap_or_default()
    }
    fn poll_downloads(&mut self) {
        while let Ok(event) = self.downloads.try_recv() {
            match event {
                downloads::DownloadEvent::Finished { id, path } => {
                    self.deferred_imports.push((id, path))
                }
            }
        }
        if self.recording.is_none() && !self.deferred_imports.is_empty() {
            let pending = std::mem::take(&mut self.deferred_imports);
            for (id, path) in pending {
                if path.is_file() {
                    self.deliver_archive(id, &path);
                }
            }
        }
    }
    fn set_catalog_input(&mut self, active: bool) {
        self.search_edit = active;
        platform::set_library_input(active);
    }

    fn search_catalog(&mut self) {
        if let Some(id) = catalog::set_id(&self.search) {
            if self.existing_archive(id).is_some() {
                self.import_downloaded_set(id);
            } else {
                let title = self.set_title(id);
                self.queue_download(id, title);
            }
            self.set_catalog_input(false);
            return;
        }
        self.start_catalog_search(self.search.trim().to_owned());
        self.set_catalog_input(false);
    }
    fn poll_covers(&mut self, ctx: &egui::Context) {
        for (id, image) in self.covers.poll() {
            if !self.catalog_results.iter().any(|set| set.id == id) {
                continue;
            }
            match image {
                Some(image) => {
                    let texture = ctx.load_texture(
                        format!("catalog-cover-{id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.cover_textures.insert(id, texture);
                    self.cover_failed.remove(&id);
                }
                None => {
                    self.cover_failed.insert(id);
                }
            }
        }
    }
    fn start_catalog_search(&mut self, query: String) {
        self.preview.stop_if_active();
        self.catalog_started = true;
        self.catalog_query = query.clone();
        let stars = self.prefs.catalog_stars;
        let duration = self.prefs.catalog_duration;
        let genre = self.prefs.catalog_genre;
        let status = self.prefs.catalog_map_status.clone();
        let (tx, rx) = mpsc::channel();
        self.catalog_results.clear();
        self.cover_textures.clear();
        self.cover_failed.clear();
        self.covers.retain(&HashSet::new());
        self.catalog_status = if query.is_empty() {
            tr("Загрузка случайных карт…").into()
        } else {
            tr("Поиск карт…").into()
        };
        self.catalog_pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(catalog::search(
                &query,
                stars,
                genre,
                status.as_deref(),
                duration,
            ));
        });
    }
    fn library_ui(&mut self, ctx: &egui::Context) {
        if !self.catalog_started {
            self.start_catalog_search(String::new());
        }
        let queue = self.downloads.snapshot();
        let states: HashMap<u64, downloads::DownloadInfo> =
            queue.iter().map(|info| (info.id, info.clone())).collect();
        let running_count = queue.iter().filter(|info| info.running()).count();
        let queued_count = queue
            .iter()
            .filter(|info| info.state == downloads::DownloadState::Queued)
            .count();
        let finished_count = queue.iter().filter(|info| info.finished()).count();
        let preview_state = self.preview.state();
        let result_ids: Vec<u64> = self.catalog_results.iter().map(|set| set.id).collect();
        let queue_rows: Vec<downloads::DownloadInfo> = queue
            .iter()
            .filter(|info| {
                !result_ids.contains(&info.id)
                    && !matches!(info.state, downloads::DownloadState::Completed)
            })
            .cloned()
            .collect();
        let opacity = panel_ease(self.fade[1]);
        glass(
            ctx,
            self.prefs.opacity[1] / 100. * opacity,
            &self.prefs.gameplay.glow.clone(),
            |ui| {
                menu_transition(ui, opacity);
                side_panel_heading(ui, 1, tr("Карты"));
                let query = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .id_salt("maps-search")
                        .margin(egui::Margin::symmetric(10, 7))
                        .desired_width(ui.available_width())
                        .hint_text(tr("Название, артист, ссылка или ID набора")),
                );
                if query.clicked() || query.gained_focus() {
                    self.set_catalog_input(true);
                    query.request_focus();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                let enter = (query.has_focus() || query.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let escape =
                    self.search_edit && ui.input(|input| input.key_pressed(egui::Key::Escape));
                let direct = catalog::set_id(&self.search);
                let mut submit = enter;
                let mut clear = false;
                let mut import = false;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding = Vec2::new(11., 5.);
                    if ui
                        .add(glass_button(
                            if direct.is_some() {
                                tr("Скачать карту")
                            } else {
                                tr("Найти карты")
                            },
                            true,
                        ))
                        .clicked()
                    {
                        submit = true;
                    }
                    if ui.small_button(tr("Сбросить")).clicked() {
                        clear = true;
                    }
                    if direct.is_some() && ui.small_button(tr("В osu!")).clicked() {
                        import = true;
                    }
                });
                if clear {
                    self.search.clear();
                    self.start_catalog_search(String::new());
                    query.surrender_focus();
                    self.set_catalog_input(false);
                } else if import {
                    if let Some(id) = direct {
                        self.import_downloaded_set(id);
                    }
                    query.surrender_focus();
                    self.set_catalog_input(false);
                } else if submit {
                    query.surrender_focus();
                    self.search_catalog();
                } else if escape || query.lost_focus() {
                    query.surrender_focus();
                    self.set_catalog_input(false);
                }
                ui.add_space(3.);
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("maps-content")
                    .auto_shrink([false, false]);
                if clear || (submit && direct.is_none()) {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show(ui, |ui| {
                    self.catalog_controls(ui);
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if self.catalog_pending.is_some() {
                            ui.spinner();
                        }
                        ui.strong(i18n::display(&self.catalog_status));
                        if ui
                            .add_enabled(
                                self.catalog_pending.is_none(),
                                egui::Button::new(tr("↻ Обновить")),
                            )
                            .clicked()
                        {
                            self.start_catalog_search(self.catalog_query.clone());
                        }
                    });

                    let mut download: Option<(u64, String)> = None;
                    let mut import: Option<u64> = None;
                    let mut preview: Option<u64> = None;
                    let mut cover_requests: Vec<(u64, String)> = Vec::new();
                    let mut cancel: Option<u64> = None;
                    let mut cancel_all = false;
                    let mut clear_finished = false;

                    if !queue.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.small(crate::loc_format!(
                                "Загрузки: {running_count} активно · {queued_count} в очереди",
                                "Downloads: {running_count} active · {queued_count} queued",
                                "Downloads: {running_count} aktiv · {queued_count} in Warteschlange"
                            ));
                            if running_count + queued_count > 0
                                && ui.small_button(tr("Отменить все")).clicked()
                            {
                                cancel_all = true;
                            }
                            if finished_count > 0 && ui.small_button(tr("Очистить")).clicked()
                            {
                                clear_finished = true;
                            }
                        });
                        for info in &queue_rows {
                            ui.horizontal_wrapped(|ui| {
                                ui.small(format!("#{} {}", info.id, info.title));
                                ui.small(download_summary(info));
                                if info.active() {
                                    if ui.small_button(tr("Отменить")).clicked() {
                                        cancel = Some(info.id);
                                    }
                                } else if ui.small_button(tr("↻ Повторить")).clicked() {
                                    download = Some((info.id, info.title.clone()));
                                }
                            });
                        }
                    }

                    ui.spacing_mut().slider_width = (ui.available_width() - 205.).clamp(48., 115.);
                    let volume = ui.add(
                        egui::Slider::new(&mut self.prefs.preview_volume, 0.0..=100.0)
                            .text(tr("Громкость превью"))
                            .fixed_decimals(0),
                    );
                    if volume.changed() {
                        self.prefs.preview_volume = self.prefs.preview_volume.clamp(0.0, 100.0);
                        self.preview.set_volume(self.prefs.preview_volume);
                    }
                    if volume.drag_stopped() || (volume.changed() && !volume.dragged()) {
                        self.prefs.save(&self.root);
                    }
                    for set in &self.catalog_results {
                        map_panel_card(9).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let gap = ui.spacing().item_spacing.x;
                            let right_width = (ui.available_width() - COVER_SIZE - gap).max(1.);
                            ui.horizontal_top(|ui| {
                                if let Some(texture) = self.cover_textures.get(&set.id) {
                                    cover_image(ui, texture);
                                } else {
                                    cover_placeholder(ui);
                                    if !self.cover_failed.contains(&set.id) {
                                        cover_requests.push((
                                            set.id,
                                            covers::resolve_url(
                                                set.id,
                                                [
                                                    set.covers.list_2x.as_deref(),
                                                    set.covers.list.as_deref(),
                                                ],
                                            ),
                                        ));
                                    }
                                }
                                ui.allocate_ui_with_layout(
                                    Vec2::new(right_width, 0.),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(right_width);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} — {}",
                                                set.artist, set.title
                                            ))
                                            .size(16.)
                                            .strong(),
                                        );
                                        ui.small(format!("{} · {}", set.creator, set.status));
                                        if let (Some(min), Some(max)) = (
                                            set.beatmaps
                                                .iter()
                                                .map(|d| d.difficulty_rating)
                                                .reduce(f32::min),
                                            set.beatmaps
                                                .iter()
                                                .map(|d| d.difficulty_rating)
                                                .reduce(f32::max),
                                        ) {
                                            if set.sampled_difficulty {
                                                ui.small(format!(
                                                    "★ {min:.2}  ·  ⏱ {}",
                                                    set.duration_label()
                                                ));
                                            } else {
                                                let label = if self.prefs.catalog_stars.is_some()
                                                    || self.prefs.catalog_duration.is_some()
                                                {
                                                    tr("подходящих")
                                                } else {
                                                    tr("сложностей")
                                                };
                                                let rating = if min == max {
                                                    format!("{min:.2}")
                                                } else {
                                                    format!("{min:.2}–{max:.2}")
                                                };
                                                ui.small(format!(
                                                    "★ {rating}  ·  ⏱ {}  ·  {} {label}",
                                                    set.duration_label(),
                                                    set.beatmaps.len()
                                                ));
                                            }
                                        }
                                    },
                                );
                            });
                            let info = states.get(&set.id);
                            let title = format!("{} - {}", set.artist, set.title);
                            ui.horizontal_wrapped(|ui| {
                                match info.map(|info| &info.state) {
                                    Some(downloads::DownloadState::Queued)
                                    | Some(downloads::DownloadState::Resolving)
                                    | Some(downloads::DownloadState::Downloading)
                                    | Some(downloads::DownloadState::Verifying) => {
                                        if ui.button(tr("Отменить")).clicked() {
                                            cancel = Some(set.id);
                                        }
                                    }
                                    Some(downloads::DownloadState::Failed { .. })
                                    | Some(downloads::DownloadState::Cancelled) => {
                                        if ui.button(tr("↻ Повторить")).clicked() {
                                            download = Some((set.id, title));
                                        }
                                    }
                                    Some(downloads::DownloadState::Completed) => {
                                        if ui.button(tr("↻ Скачать снова")).clicked()
                                        {
                                            download = Some((set.id, title));
                                        }
                                    }
                                    None => {
                                        if ui.button(tr("↓ Скачать")).clicked() {
                                            download = Some((set.id, title));
                                        }
                                    }
                                }
                                let preview_loading = matches!(
                                    &preview_state,
                                    preview::PreviewState::Loading { id } if *id == set.id
                                );
                                let preview_playing = matches!(
                                    &preview_state,
                                    preview::PreviewState::Playing { id, .. } if *id == set.id
                                );
                                let preview_failed = matches!(
                                    &preview_state,
                                    preview::PreviewState::Failed { id, .. } if *id == set.id
                                );
                                let preview_label = if preview_loading {
                                    tr("… Загрузка превью")
                                } else if preview_playing {
                                    tr("■ Остановить")
                                } else if preview_failed {
                                    tr("▶ Повторить")
                                } else {
                                    tr("▶ Прослушать")
                                };
                                if ui.button(preview_label).clicked() {
                                    preview = Some(set.id);
                                }
                                if ui.button(tr("В osu!")).clicked() {
                                    import = Some(set.id);
                                }
                            });
                            match &preview_state {
                                preview::PreviewState::Loading { id } if *id == set.id => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.small(tr("Загрузка превью трека…"));
                                    });
                                }
                                preview::PreviewState::Playing {
                                    id,
                                    elapsed,
                                    duration,
                                } if *id == set.id => {
                                    let fraction = if duration.is_zero() {
                                        0.
                                    } else {
                                        (elapsed.as_secs_f32() / duration.as_secs_f32())
                                            .clamp(0., 1.)
                                    };
                                    ui.add(
                                        egui::ProgressBar::new(fraction)
                                            .desired_width(ui.available_width())
                                            .text(crate::loc_format!(
                                                "Превью: {} / {}",
                                                "Preview: {} / {}",
                                                "Vorschau: {} / {}",
                                                format_clock(*elapsed),
                                                format_clock(*duration)
                                            )),
                                    );
                                }
                                preview::PreviewState::Failed { id, message } if *id == set.id => {
                                    ui.colored_label(Color32::from_rgb(255, 175, 190), message);
                                }
                                _ => {}
                            }
                            if let Some(info) = info {
                                match &info.state {
                                    downloads::DownloadState::Queued => {
                                        ui.small(tr("В очереди на загрузку…"));
                                    }
                                    downloads::DownloadState::Resolving => {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.small(tr("Поиск источника…"));
                                        });
                                    }
                                    downloads::DownloadState::Downloading => {
                                        let fraction = info.fraction().unwrap_or(0.);
                                        let text = match info.total {
                                            Some(total) => crate::loc_format!(
                                                "{} / {} · {}/с",
                                                "{} / {} · {}/s",
                                                "{} / {} · {}/s",
                                                format_bytes(info.received),
                                                format_bytes(total),
                                                format_bytes(info.speed_bps)
                                            ),
                                            None => crate::loc_format!(
                                                "{} · {}/с",
                                                "{} · {}/s",
                                                "{} · {}/s",
                                                format_bytes(info.received),
                                                format_bytes(info.speed_bps)
                                            ),
                                        };
                                        ui.add(
                                            egui::ProgressBar::new(fraction)
                                                .desired_width(ui.available_width())
                                                .text(text)
                                                .animate(info.total.is_none()),
                                        );
                                    }
                                    downloads::DownloadState::Verifying => {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.small(tr("Проверка целостности архива .osz…"));
                                        });
                                    }
                                    downloads::DownloadState::Completed => {
                                        let name = info
                                            .saved_path
                                            .as_ref()
                                            .and_then(|path| path.file_name())
                                            .map(|name| name.to_string_lossy().into_owned())
                                            .unwrap_or_default();
                                        let suffix = if self.imported.contains(&set.id) {
                                            tr("передана в osu!")
                                        } else {
                                            tr("нажмите «В osu!» для импорта")
                                        };
                                        ui.small(crate::loc_format!(
                                            "Готово: {name} · {suffix}",
                                            "Done: {name} · {suffix}",
                                            "Fertig: {name} · {suffix}"
                                        ));
                                    }
                                    downloads::DownloadState::Failed { message } => {
                                        ui.colored_label(
                                            Color32::from_rgb(255, 175, 190),
                                            crate::loc_format!(
                                                "Ошибка: {message}",
                                                "Error: {message}",
                                                "Fehler: {message}"
                                            ),
                                        );
                                    }
                                    downloads::DownloadState::Cancelled => {
                                        ui.small(tr("Загрузка отменена. Можно повторить."));
                                    }
                                }
                            }
                        });
                        ui.add_space(5.);
                    }
                    if let Some(id) = cancel {
                        self.downloads.cancel(id);
                        self.catalog_status = crate::loc_format!(
                            "Отмена загрузки карты #{id}…",
                            "Cancelling download of beatmap #{id}…",
                            "Download von Beatmap #{id} wird abgebrochen…"
                        );
                    }
                    if cancel_all {
                        self.downloads.cancel_all();
                        self.catalog_status = tr("Отмена всех загрузок…").into();
                    }
                    if clear_finished {
                        self.downloads.clear_finished();
                    }
                    if let Some(id) = import {
                        self.import_downloaded_set(id);
                    }
                    if let Some((id, title)) = download {
                        self.queue_download(id, title);
                    }
                    for (id, url) in cover_requests {
                        self.covers.request(id, url);
                    }
                    if let Some(id) = preview {
                        let state = self.preview.state();
                        let current = matches!(
                            &state,
                            preview::PreviewState::Loading { id: active }
                                | preview::PreviewState::Playing { id: active, .. }
                                if *active == id
                        );
                        if current {
                            self.preview.stop();
                        } else if let Some(set) =
                            self.catalog_results.iter().find(|set| set.id == id)
                        {
                            let url = preview::resolve_url(set.id, set.preview_url.as_deref());
                            self.preview.play(set.id, url);
                        }
                    }
                });
            },
        );
    }
    fn catalog_controls(&mut self, ui: &mut egui::Ui) {
        let previous_genre = self.prefs.catalog_genre;
        let previous_status = self.prefs.catalog_map_status.clone();
        ui.columns(2, |columns| {
            let ui = &mut columns[0];
            ui.small(tr("Жанр"));
            egui::ComboBox::from_id_salt("catalog-genre")
                .width(ui.available_width())
                .truncate()
                .selected_text(catalog::genre_label(self.prefs.catalog_genre))
                .show_ui(ui, |ui| {
                    for (genre, label) in catalog::GENRES {
                        ui.selectable_value(&mut self.prefs.catalog_genre, *genre, tr(label));
                    }
                });
            let ui = &mut columns[1];
            ui.small(tr("Статус карты"));
            egui::ComboBox::from_id_salt("catalog-map-status")
                .width(ui.available_width())
                .truncate()
                .selected_text(catalog::status_label(
                    self.prefs.catalog_map_status.as_deref(),
                ))
                .show_ui(ui, |ui| {
                    for (status, label) in catalog::STATUSES {
                        ui.selectable_value(
                            &mut self.prefs.catalog_map_status,
                            status.map(str::to_owned),
                            tr(label),
                        );
                    }
                });
        });
        if self.prefs.catalog_genre != previous_genre
            || self.prefs.catalog_map_status != previous_status
        {
            self.prefs.save(&self.root);
            self.start_catalog_search(self.catalog_query.clone());
        }
        ui.add_space(6.);
        egui::CollapsingHeader::new(tr("Профиль"))
            .id_salt("maps-profile")
            .default_open(self.account_pending.is_some())
            .show(ui, |ui| {
                if let Some(profile) = &self.account_profile {
                    let mut logout = false;
                    egui::Frame::new()
                        .fill(design_rgba(32, 18, 53, 110))
                        .corner_radius(12)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if let Some(avatar) = &self.account_avatar {
                                    ui.add(
                                        egui::Image::new((avatar.id(), Vec2::splat(40.)))
                                            .corner_radius(20),
                                    );
                                }
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&profile.username).strong(),
                                        )
                                        .truncate(),
                                    );
                                    ui.small(tr("Аккаунт подключён"));
                                    if ui.small_button(tr("Профиль")).clicked() {
                                        open_external(&format!(
                                            "https://osu.ppy.sh/users/{}",
                                            profile.id
                                        ));
                                    }
                                });
                                if ui.small_button(tr("Выйти")).clicked() {
                                    logout = true;
                                }
                            });
                        });
                    if logout {
                        match account::logout(&self.root) {
                            Ok(()) => {
                                self.account_profile = None;
                                self.account_avatar = None;
                                self.account_status.clear();
                            }
                            Err(error) => self.account_status = error,
                        }
                    }
                } else if self.account_pending.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Подключение аккаунта osu!…"));
                    });
                } else if primary_button(ui, tr("Войти в аккаунт osu!")) {
                    self.account_dialog = true;
                }
                if !self.account_status.is_empty() {
                    ui.small(i18n::display(&self.account_status));
                }
            });
        egui::CollapsingHeader::new(tr("Файлы и каталог"))
            .id_salt("maps-files")
            .show(ui, |ui| {
                if ui.button(tr("Открыть каталог на сайте")).clicked() {
                    self.set_catalog_input(false);
                    catalog(&self.search);
                }
                if primary_button(ui, tr("Импортировать файл .osz")) {
                    self.import_map()
                }
                if ui.small_button(tr("Выбрать папку загрузок")).clicked() {
                    if let Some(directory) = rfd::FileDialog::new().pick_folder() {
                        self.prefs.downloads_directory = Some(directory);
                        self.prefs.save(&self.root);
                    }
                }
                ui.small(
                    self.prefs
                        .downloads_directory
                        .clone()
                        .or_else(downloads::default_directory)
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| tr("Выберите папку загрузок").into()),
                );
                ui.small(tr("«▶ Прослушать» включает 10-секундное превью трека с официального сервера osu! (b.ppy.sh) до скачивания карты."));
                ui.small(tr("Загрузки идут через разрешённое зеркало hinai (mirror.hinamizawa.ai). Готовые .osz автоматически передаются в osu! stable."));
            });
        egui::CollapsingHeader::new(tr("Сложность ★"))
            .id_salt("maps-star-filter")
            .default_open(self.prefs.catalog_stars.is_some())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("★ от"));
                    let [low, high] = &mut self.catalog_star_draft;
                    ui.add(
                        egui::DragValue::new(low)
                            .range(0.0..=*high)
                            .speed(0.1)
                            .fixed_decimals(1),
                    );
                    ui.label(tr("до"));
                    ui.add(
                        egui::DragValue::new(high)
                            .range(*low..=50.0)
                            .speed(0.1)
                            .fixed_decimals(1),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.prefs.catalog_stars != Some(self.catalog_star_draft),
                            egui::Button::new(tr("Применить ★")).corner_radius(8),
                        )
                        .clicked()
                    {
                        self.catalog_star_draft = self
                            .catalog_star_draft
                            .map(|value| (value * 10.0).round() / 10.0);
                        self.prefs.catalog_stars = Some(self.catalog_star_draft);
                        self.prefs.save(&self.root);
                        self.start_catalog_search(self.catalog_query.clone());
                    }
                    if ui
                        .add_enabled(
                            self.prefs.catalog_stars.is_some(),
                            egui::Button::new(tr("Сбросить")),
                        )
                        .clicked()
                    {
                        self.prefs.catalog_stars = None;
                        self.prefs.save(&self.root);
                        self.start_catalog_search(self.catalog_query.clone());
                    }
                    if let Some([low, high]) = self.prefs.catalog_stars {
                        ui.small(format!("{low:.1}–{high:.1}★"));
                    }
                });
            });
        let active = self.prefs.catalog_duration;
        let mut heading = tr("Длительность").to_owned();
        if let Some([low, high]) = active {
            heading.push_str(&format!(
                "  {}–{}",
                format_clock(Duration::from_secs(low.into())),
                format_clock(Duration::from_secs(high.into()))
            ));
        }
        egui::CollapsingHeader::new(heading)
            .id_salt("maps-duration-filter")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let [low, high] = &mut self.catalog_duration_draft;
                    ui.label(tr("От"));
                    let from = map_time_field(ui, low, 0..=1_000_000_000);
                    if *low > *high {
                        *high = *low;
                    }
                    ui.label(tr("до"));
                    let to = map_time_field(ui, high, (*low).max(1)..=1_000_000_000);
                    if from.clicked() || to.clicked() {
                        self.set_catalog_input(true);
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
                    } else if (from.lost_focus() || to.lost_focus())
                        && !from.has_focus()
                        && !to.has_focus()
                        && !ui.ctx().wants_keyboard_input()
                    {
                        self.set_catalog_input(false);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            active != Some(self.catalog_duration_draft),
                            egui::Button::new(tr("Применить")).corner_radius(8),
                        )
                        .clicked()
                    {
                        self.prefs.catalog_duration = Some(self.catalog_duration_draft);
                    }
                    if ui
                        .add_enabled(active.is_some(), egui::Button::new(tr("Сбросить")))
                        .clicked()
                    {
                        self.prefs.catalog_duration = None;
                        self.catalog_duration_draft = [0, 300];
                    }
                });
            });
        if active != self.prefs.catalog_duration {
            self.prefs.save(&self.root);
            self.start_catalog_search(self.catalog_query.clone());
        }
    }

    fn preview_side_panels(&self, ctx: &egui::Context, screen: Rect, settings: Rect) {
        let scale = ctx.pixels_per_point();
        let width = (screen.width() * 0.118).clamp(145., 230.);
        let height = (screen.height() * 0.385)
            .clamp(315., 420.)
            .min(screen.height() - 24.);
        let inset = screen.width() * 0.044;
        if settings.left() - screen.left() < inset + width + 15. {
            return;
        }
        let y = (screen.top() + screen.height() * 0.26).min(screen.bottom() - height - 12.);
        for i in 0..2 {
            if i == 0 && !self.prefs.analytics_enabled {
                continue;
            }
            let name = if i == 0 {
                "Glass Rust settings analytics preview"
            } else {
                "Glass Rust settings maps preview"
            };
            let x = if i == 0 {
                screen.left() + inset
            } else {
                screen.right() - inset - width
            };
            let panel = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height));
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of(name),
                glow_viewport(name, panel, &self.prefs.gameplay.glow).with_mouse_passthrough(true),
                |ctx, _| {
                    if !on_game_screen(
                        ctx,
                        screen,
                        scale,
                        panel.expand(self.prefs.gameplay.glow.outer_padding()).min,
                    ) {
                        return;
                    }
                    glass(
                        ctx,
                        self.prefs.opacity[i] / 100.,
                        &self.prefs.gameplay.glow,
                        |ui| {
                            if i == 0 {
                                side_panel_heading(ui, 0, tr("Аналитика"));
                                for (index, tab) in TABS.iter().enumerate() {
                                    analytics_row(ui, tr(tab), index == self.tab, false);
                                }
                            } else {
                                side_panel_heading(ui, 1, tr("Карты"));
                                ui.label(tr("Жанр"));
                                ui.add_sized(
                                    [ui.available_width(), 26.],
                                    glass_button(
                                        catalog::genre_label(self.prefs.catalog_genre),
                                        false,
                                    ),
                                );
                                ui.add_space(5.);
                                for index in 0..3 {
                                    map_panel_card(6).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let (rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(27.),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                rect,
                                                6,
                                                design_rgb(119, 68, 179),
                                            );
                                            if let Some(set) = self.catalog_results.get(index) {
                                                ui.add(egui::Label::new(&set.title).truncate());
                                            } else {
                                                let (lines, _) = ui.allocate_exact_size(
                                                    Vec2::new(ui.available_width(), 25.),
                                                    egui::Sense::hover(),
                                                );
                                                for (offset, ratio) in [(3., 0.84), (15., 0.57)] {
                                                    let line = Rect::from_min_size(
                                                        lines.min + Vec2::new(0., offset),
                                                        Vec2::new(lines.width() * ratio, 5.),
                                                    );
                                                    ui.painter().rect_filled(
                                                        line,
                                                        3,
                                                        design_rgb(105, 66, 156),
                                                    );
                                                }
                                            }
                                        });
                                    });
                                }
                            }
                        },
                    )
                },
            );
            platform::nonactivating(name);
        }
    }

    fn settings_ui(&mut self, ctx: &egui::Context, opacity: f32) {
        let previous = self.prefs.clone();
        paint_glass(ctx, opacity, &self.prefs.gameplay.glow, true);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::TRANSPARENT).inner_margin(
                egui::Margin::symmetric(
                    22 + gameplay::GlowSettings::MAX_PADDING as i8,
                    14 + gameplay::GlowSettings::MAX_PADDING as i8,
                ),
            ))
            .show(ctx, |ui| {
                menu_transition(ui, opacity);
                ui.spacing_mut().item_spacing.y = 4.;
                ui.spacing_mut().interact_size.y = 24.;
                ui.spacing_mut().slider_width = (ui.available_width() * 0.38).clamp(100., 280.);
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(15.));
                ui.style_mut()
                    .text_styles
                    .entry(egui::TextStyle::Button)
                    .and_modify(|font| font.size = 14.);
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Small, egui::FontId::proportional(13.));
                let wide = ui.available_width() >= 620.;
                let preview_available = self.settings_tab != 1;
                ui.horizontal(|ui| {
                    let (logo, _) = ui.allocate_exact_size(Vec2::splat(28.), egui::Sense::hover());
                    ui.painter().add(rounded_gradient(
                        logo,
                        14.,
                        1.,
                        [153., 101., 250.],
                        [58., 32., 130.],
                        255,
                        16,
                    ));
                    panel_symbol(ui.painter(), logo.center(), 0, 1.);
                    ui.label(egui::RichText::new("OsuGlass").heading().size(23.).strong());
                    ui.separator();
                    ui.label(
                        egui::RichText::new(tr("Настройки"))
                            .heading()
                            .size(17.)
                            .color(design_rgb(220, 187, 252)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("×").size(23.))
                                    .frame(false)
                                    .min_size(Vec2::splat(30.)),
                            )
                            .on_hover_text(tr("Готово"))
                            .clicked()
                        {
                            self.settings = false;
                            self.capture = None;
                        }
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("−").size(23.))
                                    .frame(false)
                                    .min_size(Vec2::splat(30.)),
                            )
                            .on_hover_text(tr("Скрыть"))
                            .clicked()
                        {
                            self.settings = false;
                            self.visible = false;
                            self.capture = None;
                        }
                        if wide && preview_available {
                            ui.checkbox(&mut self.settings_preview, tr("Предпросмотр на экране"));
                        }
                    });
                });
                ui.separator();
                ui.add_space(4.);
                let previous_tab = self.settings_tab;
                settings_tabs(ui, &mut self.settings_tab);
                if self.settings_tab != previous_tab {
                    self.capture = None;
                }
                if !wide && self.settings_tab != 1 {
                    ui.checkbox(&mut self.settings_preview, tr("Предпросмотр на экране"));
                }
                ui.add_space(7.);
                egui::ScrollArea::vertical()
                    .id_salt(("settings-section", self.settings_tab))
                    .min_scrolled_height(30.)
                    .max_height((ui.available_height() - 50.).max(32.))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        glass_card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = if self.settings_tab == 0 {
                                if wide {
                                    2.
                                } else {
                                    0.
                                }
                            } else {
                                8.
                            };
                            match self.settings_tab {
                                0 => {
                                    settings_row(ui, tr("Язык"), |ui| {
                                        for language in Language::ALL.into_iter().rev() {
                                            if ui
                                                .add_sized(
                                                    [92., 32.],
                                                    glass_button(
                                                        language.label(),
                                                        self.prefs.language == language,
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                self.prefs.language = language;
                                                i18n::set_language(language);
                                            }
                                        }
                                    });
                                    ui.separator();
                                    theme_picker(ui, &mut self.prefs);
                                    settings_row(ui, tr("Цвет оформления"), |ui| {
                                        if ui.button(tr("По умолчанию")).clicked() {
                                            self.prefs.design_color = self
                                                .prefs
                                                .theme()
                                                .map_or(DEFAULT_DESIGN_COLOR, |t| t.accent);
                                        }
                                        ui.color_edit_button_srgb(&mut self.prefs.design_color);
                                    });
                                    ui.separator();
                                    settings_switch(
                                        ui,
                                        tr("Показывать счётчик PP"),
                                        &mut self.prefs.gameplay.show_pp,
                                    );
                                    ui.separator();
                                    settings_switch(
                                        ui,
                                        tr("Включить аналитику"),
                                        &mut self.prefs.analytics_enabled,
                                    );
                                    ui.separator();
                                    ui.add_enabled_ui(self.prefs.analytics_enabled, |ui| {
                                        settings_switch(
                                            ui,
                                            tr("Автоматическая запись"),
                                            &mut self.prefs.automatic,
                                        );
                                    });
                                    if !self.prefs.analytics_enabled {
                                        ui.small(tr(
                                            "Запись игры приостановлена, кнопка аналитики скрыта.",
                                        ));
                                    }
                                    ui.separator();
                                    settings_row(
                                        ui,
                                        tr("Сбросить настройки"),
                                        |ui| {
                                            if ui
                                                .add_sized(
                                                    [120., 27.],
                                                    glass_button(tr("Сбросить"), false),
                                                )
                                                .clicked()
                                            {
                                                let language = self.prefs.language;
                                                self.prefs = Settings::default();
                                                self.prefs.language = language;
                                            }
                                        },
                                    );
                                }
                                1 => {
                                    ui.heading(tr("Боковые панели"));
                                    paired_settings(ui, |ui, i| {
                                        ui.strong(if i == 0 {
                                            tr("Кнопка «Аналитика»")
                                        } else {
                                            tr("Кнопка «Карты»")
                                        });
                                        ui.add(
                                            egui::Slider::new(
                                                &mut self.prefs.opacity[i],
                                                25.0..=100.,
                                            )
                                            .text(tr("Непрозрачность"))
                                            .suffix("%"),
                                        );
                                        ui.add(
                                            egui::Slider::new(
                                                &mut self.prefs.horizontal[i],
                                                0.0..=100.,
                                            )
                                            .text(tr("Положение X")),
                                        );
                                        ui.add(
                                            egui::Slider::new(
                                                &mut self.prefs.vertical[i],
                                                0.0..=100.,
                                            )
                                            .text(tr("Положение Y")),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.selectable_value(
                                                &mut self.prefs.badge_horizontal[i],
                                                false,
                                                tr("Вертикально"),
                                            );
                                            ui.selectable_value(
                                                &mut self.prefs.badge_horizontal[i],
                                                true,
                                                tr("Горизонтально"),
                                            );
                                        });
                                    });
                                }
                                2 => {
                                    gameplay::visualizer_settings_ui(ui, &mut self.prefs.gameplay);
                                }
                                3 => {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.strong(tr("Клавиши таппинга"));
                                        for i in 0..2 {
                                            let value = if self.capture == Some(i) {
                                                tr("Нажмите клавишу…").into()
                                            } else {
                                                platform::key_name(self.prefs.keys[i])
                                            };
                                            if ui
                                                .button(format!(
                                                    "{}: {value}",
                                                    if i == 0 {
                                                        tr("Левая")
                                                    } else {
                                                        tr("Правая")
                                                    }
                                                ))
                                                .clicked()
                                            {
                                                self.capture = Some(i);
                                                self.captured = (8..255)
                                                    .filter(|k| platform::held(*k))
                                                    .collect();
                                            }
                                        }
                                    });
                                    ui.separator();
                                    gameplay::keys_settings_ui(
                                        ui,
                                        &mut self.prefs.gameplay,
                                        self.prefs.keys,
                                        [self.screen.width, self.screen.height],
                                    );
                                }
                                4 => {
                                    ui.heading(tr("Расположение"));
                                    let mut buttons = [
                                        [self.prefs.horizontal[0], self.prefs.vertical[0]],
                                        [self.prefs.horizontal[1], self.prefs.vertical[1]],
                                    ];
                                    gameplay::placement_settings_ui(
                                        ui,
                                        &mut self.prefs.gameplay,
                                        &mut buttons,
                                        self.prefs.badge_horizontal,
                                        self.prefs.keys,
                                        [self.screen.width, self.screen.height],
                                    );
                                    self.prefs.horizontal = [buttons[0][0], buttons[1][0]];
                                    self.prefs.vertical = [buttons[0][1], buttons[1][1]];
                                }
                                _ => {
                                    ui.heading(tr("Свечение"));
                                    self.prefs.gameplay.glow.ui(ui);
                                    ui.separator();
                                    let g=&mut self.prefs.gameplay;
                                    g.combo_aura.control(ui,"Combo Aura","Усиливает свечение виджетов каждые 100 комбо.");
                                    g.menu_blur.control(ui,tr("Размытие меню"),"Короткое размытие окна osu! при открытии через Shift + Tab.");
                                    labelled_switch(ui,tr("Результаты после карты"),&mut g.show_result);
                                }
                            }
                        });
                    });
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    let button_width = (ui.available_width() * 0.23)
                        .clamp(174., 215.)
                        .min(ui.available_width() * 0.45);
                    let gap = 18.;
                    ui.add_space(((ui.available_width() - button_width * 2. - gap) / 2.).max(0.));
                    if ui
                        .add_sized(
                            [button_width, 36.],
                            glass_button(tr("Выйти из программы"), false),
                        )
                        .clicked()
                    {
                        self.exit_requested = true;
                        self.capture = None;
                    }
                    ui.add_space((gap - ui.spacing().item_spacing.x * 2.).max(0.));
                    if ui
                        .add_sized([button_width, 36.], glass_button(tr("Готово"), true))
                        .clicked()
                    {
                        self.settings = false;
                        self.capture = None;
                    }
                });
                if self.prefs != previous {
                    if self.prefs.design_color != previous.design_color
                        || self.prefs.theme().map(|t| t.name) != previous.theme().map(|t| t.name)
                    {
                        apply_design(ctx, &self.prefs);
                        ctx.request_repaint();
                    }
                    if self.prefs.language != previous.language {
                        i18n::set_language(self.prefs.language);
                        self.report = None;
                        if let Some(tray) = &self.tray {
                            tray.relabel();
                        }
                        self.catalog_status = if self.catalog_pending.is_some() {
                            if self.catalog_query.is_empty() {
                                tr("Загрузка случайных карт…").into()
                            } else {
                                tr("Поиск карт…").into()
                            }
                        } else if self.catalog_started && !self.catalog_results.is_empty() {
                            if self.catalog_query.is_empty() {
                                crate::loc_format!(
                                    "{} случайных карт",
                                    "{} random beatmaps",
                                    "{} zufällige Beatmaps",
                                    self.catalog_results.len()
                                )
                            } else {
                                crate::loc_format!(
                                    "Найдено карт: {}",
                                    "Beatmaps found: {}",
                                    "Gefundene Beatmaps: {}",
                                    self.catalog_results.len()
                                )
                            }
                        } else {
                            i18n::display(&self.catalog_status).to_owned()
                        };
                    }
                    if self.prefs.analytics_enabled != previous.analytics_enabled {
                        if self.prefs.analytics_enabled {
                            self.last_title.clear();
                            if !self.worker_pending {
                                if let Some(session) = self.pending_session.clone().or_else(|| {
                                    self.session
                                        .as_ref()
                                        .filter(|s| s.map_analysis.is_none())
                                        .cloned()
                                }) {
                                    self.analyze(session, None);
                                }
                            }
                        } else {
                            self.open[0] = false;
                            self.fade[0] = 0.;
                            self.viewer = None;
                            self.report = None;
                            self.finish(None);
                        }
                    }
                    self.prefs.save(&self.root);
                }
            });
    }
}
fn repaint_interval(playing: bool, recording: bool, hud: bool, interactive: bool) -> u64 {
    if recording || !playing && interactive {
        16
    } else if playing && hud {
        33
    } else {
        50
    }
}

impl eframe::App for GlassApp {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0., 0., 0., 0.]
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        THEME.set(self.prefs.theme());
        DESIGN_COLOR.set(self.prefs.design_color);
        if ctx.input(|input| input.viewport().close_requested()) {
            return;
        }

        // Preview audio only belongs to an open maps panel.
        if !self.visible || self.hidden_for_minimize || self.settings || !self.open[1] {
            self.preview.stop_if_active();
        }
        if !self.map_playing {
            self.poll_covers(ctx);
        }
        self.poll_workers();
        if let Some(rx) = &self.account_pending {
            match rx.try_recv() {
                Ok(Ok(signed_in)) => {
                    self.account_avatar = signed_in.avatar.map(|image| {
                        ctx.load_texture("osu-account-avatar", image, egui::TextureOptions::LINEAR)
                    });
                    self.account_profile = Some(signed_in.profile);
                    self.account_pending = None;
                    self.account_dialog = false;
                    self.account_status = if signed_in.saved {
                        String::new()
                    } else {
                        tr("Вход выполнен. Windows не удалось сохранить сессию.").into()
                    };
                }
                Ok(Err(error)) => {
                    self.account_status = error;
                    self.account_pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.account_status = tr("Вход прерван").into();
                    self.account_pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.catalog_pending {
            match rx.try_recv() {
                Ok(Ok(results)) => {
                    self.catalog_status =
                        if results.is_empty() && self.prefs.catalog_duration.is_some() {
                            tr("Нет карт в этом диапазоне времени").into()
                        } else if self.catalog_query.is_empty() {
                            crate::loc_format!(
                                "{} случайных карт",
                                "{} random beatmaps",
                                "{} zufällige Beatmaps",
                                results.len()
                            )
                        } else {
                            crate::loc_format!(
                                "Найдено карт: {}",
                                "Beatmaps found: {}",
                                "Gefundene Beatmaps: {}",
                                results.len()
                            )
                        };
                    self.catalog_results = results;
                    let keep: HashSet<u64> =
                        self.catalog_results.iter().map(|set| set.id).collect();
                    self.cover_textures.retain(|id, _| keep.contains(id));
                    self.cover_failed.retain(|id| keep.contains(id));
                    self.covers.retain(&keep);
                    if let Some(id) = self.preview.state().id() {
                        if !self.catalog_results.iter().any(|set| set.id == id) {
                            self.preview.stop();
                        }
                    }
                    self.catalog_pending = None;
                }
                Ok(Err(error)) => {
                    self.catalog_status = error;
                    self.catalog_pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.catalog_status = tr("Поиск прерван").into();
                    self.catalog_pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        // The overlay is a global always-on-top layer tied to the osu! window:
        // it stays visible above every application, and follows osu! into the
        // taskbar when the game window is minimized.
        let osu = platform::osu_window();
        let game = osu.as_ref().filter(|g| platform::is_foreground(g.hwnd));
        if self.prefs.installation.is_none() {
            if let Some(g) = game {
                self.installation(Some(g));
            }
        }
        let osu_minimized = osu
            .as_ref()
            .is_some_and(|g| platform::minimized(g.hwnd) || !platform::window_visible(g.hwnd));
        if observe_osu_minimize(
            osu.is_some(),
            osu_minimized,
            &mut self.osu_minimized,
            &mut self.hidden_for_minimize,
        ) {
            self.open = [false; 2];
        }
        let map_playing = osu
            .as_ref()
            .is_some_and(|osu| !osu_minimized && gameplay::map_playing(&osu.title));
        if map_playing != self.map_playing {
            platform::gameplay_priority(map_playing);
        }
        if observe_map_playing(map_playing, &mut self.map_playing, &mut self.open) {
            self.preview.stop_if_active();
        }
        let shown_before = self.visible && !self.hidden_for_minimize;
        let fullscreen_app = if osu.is_none() {
            platform::foreground_fullscreen()
        } else {
            None
        };
        let scale = ctx.pixels_per_point();
        self.screen = platform::screen(osu.as_ref().map(|g| g.hwnd).or(fullscreen_app), scale);
        let combo = platform::held(0x10) && platform::held(0x09);
        if combo && !self.hotkey && self.capture.is_none() {
            self.visible = !shown_before;
            self.blur =
                if self.visible && !map_playing && self.prefs.gameplay.menu_blur.amount() > 0. {
                    game.and_then(|game| {
                        let ([x, y, w, h], image) = platform::menu_background(game)?;
                        let rect = Rect::from_min_size(
                            Pos2::new(x as f32, y as f32) / scale,
                            Vec2::new(w as f32, h as f32) / scale,
                        );
                        Some((
                            Instant::now(),
                            game.hwnd,
                            rect,
                            ctx.load_texture("osu-menu", image, egui::TextureOptions::LINEAR),
                        ))
                    })
                } else {
                    None
                };
            if self.visible {
                self.hidden_for_minimize = false;
            }
            self.open = [false; 2];
        }
        self.hotkey = combo;
        if let Some(i) = self.capture {
            let down: Vec<_> = (8..255)
                .filter(|k| !matches!(k, 16 | 17 | 18) && platform::held(*k))
                .collect();
            if let Some(&key) = down.iter().find(|k| !self.captured.contains(k)) {
                if key == 27 {
                    self.capture = None
                } else if key != self.prefs.keys[1 - i] {
                    self.prefs.keys[i] = key;
                    self.capture = None;
                    self.prefs.save(&self.root)
                }
            }
            self.captured = down;
        }
        let interval = repaint_interval(
            self.map_playing,
            self.prefs.analytics_enabled && (self.recording.is_some() || self.prefs.automatic),
            self.visible
                && (self.prefs.gameplay.edge_glow.amount() > 0.
                    || self.prefs.gameplay.visualizer
                    || self.prefs.gameplay.show_keys
                    || self.prefs.gameplay.show_title
                    || self.prefs.gameplay.show_pp),
            self.visible || self.viewer.is_some() || self.account_dialog || self.settings,
        );
        ctx.request_repaint_after(Duration::from_millis(interval));
        let tap_keys = if self.recording.is_some() {
            self.keys
        } else {
            self.prefs.keys
        };
        let keys = tap_keys.map(platform::held);
        if !combo && self.capture.is_none() {
            self.update_recording(game, if game.is_some() { keys } else { [false; 2] })
        } else if let Some(r) = &mut self.recording {
            r.last_sample = None;
        }
        self.last_keys = if game.is_some() { keys } else { [false; 2] };
        self.poll_downloads();
        if let Some(tray) = &self.tray {
            while tray.open_events.try_recv().is_ok() {
                self.visible = true;
                self.hidden_for_minimize = false;
            }
            while let Ok(event) = tray.menu_events.try_recv() {
                if event.id == *tray.open.id() {
                    self.visible = true;
                    self.hidden_for_minimize = false
                } else if event.id == *tray.hide.id() {
                    self.visible = false;
                    self.hidden_for_minimize = false;
                    self.settings = false
                } else if event.id == *tray.toggle.id() {
                    self.prefs.automatic = !self.prefs.automatic;
                    self.prefs.save(&self.root)
                } else if event.id == *tray.settings.id() {
                    self.visible = true;
                    self.hidden_for_minimize = false;
                    self.settings = true
                } else if event.id == *tray.exit.id() {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                    return;
                }
            }
        }
        let shown = self.visible && !self.hidden_for_minimize;
        if !shown || self.map_playing {
            self.settings = false;
            self.capture = None;
        }
        if !shown || self.map_playing || self.settings || !self.prefs.analytics_enabled {
            self.viewer = None;
        }
        let reviewing = self.viewer.is_some();
        if self.search_edit && (!shown || self.settings || self.map_playing || reviewing) {
            self.set_catalog_input(false);
        }
        let general_preview = self.settings && self.settings_preview && self.settings_tab == 0;
        let gear_shown = gear_visible(shown, self.map_playing) && !general_preview && !reviewing;
        let dt = ctx.input(|input| input.stable_dt).clamp(0., 0.05);
        if self.map_playing || self.hidden_for_minimize {
            self.badge_slide = 0.;
        } else if advance_transition(&mut self.badge_slide, shown, dt) {
            ctx.request_repaint();
        }
        if !shown || self.map_playing || self.settings {
            self.open = [false; 2];
        }
        if self.map_playing || self.hidden_for_minimize || self.settings || self.badge_slide == 0. {
            self.fade = [0.; 2];
        }
        let visibility = panel_ease(self.badge_slide);
        let render_badges = !reviewing
            && !self.map_playing
            && !self.hidden_for_minimize
            && self.badge_slide > 0.
            && !general_preview;
        let screen = Rect::from_min_size(
            Pos2::new(self.screen.x, self.screen.y),
            Vec2::new(self.screen.width, self.screen.height),
        );
        if gear_shown != self.was_visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(!gear_shown));
            self.was_visible = gear_shown;
        }
        if self.blur.as_ref().is_some_and(|(start, hwnd, _, _)| {
            !shown
                || self.map_playing
                || game.is_none_or(|g| g.hwnd != *hwnd)
                || start.elapsed().as_secs_f32() >= 0.75
        }) {
            self.blur = None;
        }
        if let Some((start, _, rect, texture)) = &self.blur {
            let time = start.elapsed().as_secs_f32();
            let strength = blur_opacity(time) * self.prefs.gameplay.menu_blur.amount();
            let title = "Glass Rust menu backdrop";
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of(title),
                viewport(title, rect.min, rect.size()).with_mouse_passthrough(true),
                |ctx, _| {
                    if on_game_screen(ctx, screen, scale, rect.min) {
                        ctx.layer_painter(egui::LayerId::background()).image(
                            texture.id(),
                            ctx.screen_rect(),
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                            Color32::from_white_alpha((255. * strength) as u8),
                        );
                    }
                },
            );
            platform::behind_panels(title);
        }
        if !self.map_playing && !self.settings && !reviewing && osu.is_some() {
            if let Some(color) = self.gameplay_hud.panel_accent(&self.prefs.gameplay) {
                DESIGN_COLOR.set(color);
                if let Some(mut theme) = THEME.get() {
                    let settings = &self.prefs.gameplay;
                    theme.surface =
                        settings.adapt_color(theme.surface, color.map(|channel| channel / 4));
                    theme.secondary = settings.adapt_color(theme.secondary, color);
                    THEME.set(Some(theme));
                }
            }
        }
        self.gameplay_hud.update(
            ctx,
            osu.as_ref().filter(|_| !osu_minimized),
            shown && !self.settings && !reviewing,
            tap_keys,
            keys,
            &self.prefs.gameplay,
            self.prefs.installation.as_deref(),
            self.session.as_ref(),
        );
        let (gear, _) = self.rects(0);
        // Keep the native windows on the game monitor. Slide only the painted layers.
        let body = Rect::from_min_size(
            Pos2::new(gear.center().x - 22., gear.bottom() + 10.),
            Vec2::splat(44.),
        );
        let padding = self.prefs.gameplay.glow.outer_padding();
        let bounds = body.expand(padding);
        if self.gear_bounds != Some(bounds) {
            if self
                .gear_bounds
                .is_none_or(|old| old.size() != bounds.size())
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(bounds.size()));
            }
            self.gear_bounds = Some(bounds);
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(bounds.min));
        }
        platform::nonactivating("Glass Rust settings badge");
        // Keep the native controller alive and transparent when the overlay is hidden.
        if render_badges && on_game_screen(ctx, screen, scale, bounds.min) {
            {
                let glow = &self.prefs.gameplay.glow;
                paint_glass(ctx, visibility, glow, false);
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(Color32::TRANSPARENT)
                            .inner_margin(0),
                    )
                    .show(ctx, |ui| {
                        let button = ctx.screen_rect().shrink(glow.outer_padding() + 0.7);
                        let response = ui.interact(
                            button,
                            ui.id().with("settings-gear"),
                            egui::Sense::click(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                tr("Настройки"),
                            )
                        });
                        draw_settings_gear(
                            ui.painter(),
                            button.center(),
                            visibility,
                            response.hovered(),
                        );
                        if gear_shown
                            && self.badge_slide == 1.
                            && response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                        {
                            self.settings = !self.settings;
                            self.capture = None;
                        }
                    });
                transform_menu(
                    ctx,
                    egui::emath::TSTransform::from_translation(slide_offset(
                        &self.prefs,
                        0,
                        self.badge_slide,
                    )),
                );
            }
            let cursor = platform::cursor();
            let p = Pos2::new(
                cursor[0] / ctx.pixels_per_point(),
                cursor[1] / ctx.pixels_per_point(),
            );
            for i in 0..2 {
                if i == 0 && !self.prefs.analytics_enabled {
                    self.open[0] = false;
                    self.fade[0] = 0.;
                    continue;
                }
                let (badge, panel) = self.rects(i);
                let (transform, bridge) = panel_zoom(badge, panel, self.fade[i]);
                let revealed = transform
                    .mul_rect(Rect::from_min_size(Pos2::ZERO, panel.size()))
                    .translate(panel.min.to_vec2());
                if shown
                    && self.badge_slide >= 0.99
                    && !self.settings
                    && ((i == 1 && self.search_edit)
                        || badge.contains(p)
                        || self.open[i] && (panel.contains(p) || bridge.contains(p))
                        || self.fade[i] > 0. && revealed.contains(p))
                {
                    self.open[i] = true;
                    self.hover[i] = Instant::now()
                } else if self.hover[i].elapsed() > Duration::from_millis(115) {
                    self.open[i] = false;
                }
                if advance_transition(&mut self.fade[i], self.open[i], dt) {
                    ctx.request_repaint();
                }
                let name = if i == 0 {
                    "Glass Rust analytics badge"
                } else {
                    "Glass Rust maps badge"
                };
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of(name),
                    glow_viewport(name, badge, &self.prefs.gameplay.glow),
                    |ctx, _| {
                        if !on_game_screen(ctx, screen, scale, badge.expand(padding).min) {
                            return;
                        }
                        draw_badge(
                            ctx,
                            &self.prefs.gameplay.glow,
                            i,
                            self.prefs.badge_horizontal[i],
                            self.prefs.opacity[i] / 100.,
                            visibility,
                            self.fade[i],
                        );
                        transform_menu(
                            ctx,
                            egui::emath::TSTransform::from_translation(slide_offset(
                                &self.prefs,
                                i,
                                self.badge_slide,
                            )),
                        );
                    },
                );
                platform::nonactivating(name);
                if self.fade[i] > 0. && !self.settings {
                    let name = if i == 0 {
                        ANALYTICS_PANEL
                    } else {
                        "Glass Rust library"
                    };
                    let target = panel;
                    let (transform, _) = panel_zoom(badge, panel, self.fade[i]);
                    ctx.show_viewport_immediate(
                        egui::ViewportId::from_hash_of(name),
                        glow_viewport(name, target, &self.prefs.gameplay.glow),
                        |ctx, _| {
                            if !on_game_screen(ctx, screen, scale, target.expand(padding).min) {
                                return;
                            }
                            if i == 0 {
                                self.analytics_ui(ctx)
                            } else {
                                self.library_ui(ctx)
                            }
                            let transform = egui::emath::TSTransform::new(
                                transform.translation
                                    + Vec2::splat(padding * (1. - transform.scaling)),
                                transform.scaling,
                            );
                            transform_menu(ctx, transform);
                        },
                    );
                    platform::nonactivating(name);
                }
            }
        }
        let reveal =
            ctx.animate_bool_with_time(egui::Id::new("settings-reveal"), self.settings, 0.16);
        if self.settings && !self.map_playing {
            let settings_bounds = settings_rect(screen);
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("settings"),
                settings_viewport(settings_bounds),
                |ctx, _| {
                    if !on_game_screen(
                        ctx,
                        screen,
                        scale,
                        settings_bounds
                            .expand(gameplay::GlowSettings::MAX_PADDING)
                            .min,
                    ) {
                        return;
                    }
                    let opacity = panel_ease(reveal);
                    self.settings_ui(ctx, opacity);
                    let inset = 0.025 * (1. - opacity);
                    transform_menu(
                        ctx,
                        egui::emath::TSTransform::new(
                            ctx.screen_rect().center().to_vec2() * inset,
                            1. - inset,
                        ),
                    );
                },
            );
            if self.exit_requested {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                return;
            }
            platform::nonactivating("Glass Rust settings");
            if self.settings && self.settings_preview && self.settings_tab == 0 {
                self.preview_side_panels(ctx, screen, settings_bounds);
            }
            if self.settings && self.settings_preview && matches!(self.settings_tab, 0 | 2..=5) {
                let area = osu
                    .as_ref()
                    .filter(|_| !osu_minimized)
                    .map_or(screen, |game| {
                        let [x, y, right, bottom] = game.rect;
                        let scale = ctx.pixels_per_point().max(0.5);
                        Rect::from_min_max(
                            Pos2::new(x as f32 / scale, y as f32 / scale),
                            Pos2::new(right as f32 / scale, bottom as f32 / scale),
                        )
                    });
                gameplay::settings_preview(
                    ctx,
                    area,
                    &self.prefs.gameplay,
                    self.prefs.keys,
                    matches!(self.settings_tab, 0 | 2 | 4 | 5),
                    matches!(self.settings_tab, 0 | 3 | 4 | 5),
                );
            }
        }
        if self.account_dialog {
            ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("account-login"), egui::ViewportBuilder::default().with_title(tr("OsuGlass — вход в osu!")).with_inner_size([460., 320.]), |ctx, _| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.heading(tr("Подключить аккаунт osu!"));
                    ui.label(tr("Однократно создайте OAuth-приложение в своём аккаунте с именем OsuGlass."));
                    if ui.button(tr("Открыть настройки OAuth")).clicked() { open_external("https://osu.ppy.sh/home/account/edit#oauth"); }
                    ui.label("Application Callback URL");
                    ui.horizontal(|ui| {
                        ui.label(account::CALLBACK);
                        if ui.small_button(tr("Копировать")).clicked() { ctx.copy_text(account::CALLBACK.to_owned()); }
                    });
                    ui.add(egui::TextEdit::singleline(&mut self.account_client_id).hint_text("Client ID"));
                    ui.add(egui::TextEdit::singleline(&mut self.account_secret).password(true).hint_text("Client Secret"));
                    if self.account_pending.is_some() {
                        ui.horizontal(|ui| { ui.spinner(); ui.label(tr("Разрешите вход на сайте osu!…")); });
                    } else if ui.button(tr("Войти через osu!")).clicked() {
                        if let Ok(id) = self.account_client_id.trim().parse::<u64>() {
                            if id == 0 || self.account_secret.trim().is_empty() { self.account_status = tr("Введите Client ID и Client Secret.").into(); }
                            else {
                                let secret = std::mem::take(&mut self.account_secret);
                                let root = self.root.clone();
                                let (tx, rx) = mpsc::channel();
                                self.account_pending = Some(rx);
                                self.account_status.clear();
                                std::thread::spawn(move || { let _ = tx.send(account::login(&root, id, secret.trim())); });
                            }
                        } else { self.account_status = tr("Введите числовой Client ID.").into(); }
                    }
                    ui.small(tr("Вход подтверждается на официальном сайте. Данные OAuth сохраняются зашифрованными средствами Windows."));
                    if !self.account_status.is_empty() { ui.label(i18n::display(&self.account_status)); }
                });
                if ctx.input(|i| i.viewport().close_requested()) { self.account_dialog = false; }
            });
        }
        if reviewing {
            let size = (screen.size() - Vec2::splat(2. * padding + 24.))
                .min(Vec2::new(1200., 820.))
                .max(Vec2::splat(1.));
            let bounds = Rect::from_center_size(screen.center(), size);
            let mut back = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of(ANALYTICS_PANEL),
                glow_viewport(ANALYTICS_PANEL, bounds, &self.prefs.gameplay.glow),
                |ctx, _| {
                    if !on_game_screen(ctx, screen, scale, bounds.expand(padding).min) {
                        return;
                    }
                    glass(ctx, 1., &self.prefs.gameplay.glow, |ui| {
                        if let Some(viewer) = &mut self.viewer {
                            back = viewer.ui(ui);
                        }
                    });
                },
            );
            platform::nonactivating(ANALYTICS_PANEL);
            if back {
                self.viewer = None;
                self.open[0] = true;
                self.fade[0] = 1.;
                self.hover[0] = Instant::now() + Duration::from_secs(1);
                ctx.request_repaint();
            }
        }
        platform::overlay_tick(self.map_playing);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.set_catalog_input(false);
        self.preview.stop_if_active();
        self.finish(None);
        self.tray.take();
    }
}
fn app_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}
fn main() -> eframe::Result<()> {
    let root = app_root();
    let native = eframe::NativeOptions {
        // egui already antialiases its meshes; MSAA can break WGL window alpha.
        multisampling: 0,
        // Color noise in low-alpha pixels shows through the transparent overlay.
        dithering: false,
        viewport: viewport(
            "Glass Rust settings badge",
            Pos2::new(8., 650.),
            Vec2::new(44., 44.),
        ),
        ..Default::default()
    };
    eframe::run_native(
        "Glass / osu! Rust",
        native,
        Box::new(move |cc| Ok(Box::new(GlassApp::new(cc, root.clone())))),
    )
}

#[cfg(test)]
mod glass_render_tests {
    use super::*;
    #[test]
    fn duration_input_and_saved_settings() {
        assert_eq!(parse_map_time("2:30"), Some(150.));
        assert_eq!(parse_map_time(" 4 "), Some(240.));
        assert_eq!(parse_map_time("0:00"), Some(0.));
        for invalid in ["2:60", "1:-5", ":", "1:3:0", "4294967295"] {
            assert!(parse_map_time(invalid).is_none());
        }
        let mut prefs: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.catalog_duration, None);
        prefs.catalog_duration = Some([120, 240]);
        let loaded: Settings =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(loaded.catalog_duration, Some([120, 240]));
    }
    #[test]
    fn repaint_interval_preserves_recording_and_reduces_idle_work() {
        assert_eq!(repaint_interval(true, true, true, true), 16);
        assert_eq!(repaint_interval(true, false, true, true), 33);
        assert_eq!(repaint_interval(true, false, false, true), 50);
        assert_eq!(repaint_interval(false, false, false, true), 16);
        assert_eq!(repaint_interval(false, false, false, false), 50);
    }
    #[test]
    fn side_panel_menu_is_readable_and_in_bounds() {
        let ctx = egui::Context::default();
        let glow = gameplay::GlowSettings::default();
        let bounds = Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(180., 290.) + Vec2::splat(2. * glow.outer_padding()),
        );
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ctx| {
                glass(ctx, 1., &glow, |ui| {
                    side_panel_heading(ui, 0, "Analytics");
                    for tab in [
                        "Tablet area",
                        "Tapping",
                        "Aim",
                        "Reading",
                        "Stamina",
                        "Speed",
                    ] {
                        analytics_row(ui, tab, false, false);
                    }
                    assert!(ui.min_rect().bottom() <= bounds.bottom() - glow.outer_padding());
                });
            },
        );
        let gradient = output
            .shapes
            .iter()
            .position(
                |shape| matches!(&shape.shape, Shape::Mesh(mesh) if mesh.vertices.len() > 300),
            )
            .unwrap();
        assert!(
            output.shapes[gradient + 1..]
                .iter()
                .filter(|shape| matches!(&shape.shape, Shape::Text(_)))
                .count()
                >= 7
        );
    }

    #[test]
    fn settings_gear_keeps_its_center_across_glow_changes() {
        let ctx = egui::Context::default();
        let mut previous_bounds = None;
        for intensity in [100., 50., 0.01, 0., 0.01, 100.] {
            let glow = gameplay::GlowSettings {
                outer_intensity: intensity,
                ..Default::default()
            };
            let body = Rect::from_min_size(Pos2::new(100., 100.), Vec2::splat(44.));
            let bounds = body.expand(glow.outer_padding());
            assert_eq!(bounds.center(), body.center());
            if let Some(previous) = previous_bounds {
                assert_eq!(bounds, previous);
            }
            previous_bounds = Some(bounds);
            let builder = glow_viewport("gear", body, &glow);
            assert_eq!(builder.position, Some(bounds.min));
            assert_eq!(builder.inner_size, Some(bounds.size()));
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                draw_settings_gear(
                    &ctx.layer_painter(egui::LayerId::background()),
                    bounds.center(),
                    1.,
                    false,
                );
            });
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Circle(circle) if circle.center == body.center())));
        }
    }

    #[test]
    fn settings_keep_the_same_origin_when_glow_radius_changes() {
        let ctx = egui::Context::default();
        let body = Rect::from_min_size(Pos2::new(120., 60.), Vec2::new(770., 425.));
        let viewport = settings_viewport(body);
        let size = viewport.inner_size.unwrap();
        for outer_radius in [1., 10.5, 20.] {
            let glow = gameplay::GlowSettings {
                outer_radius,
                ..Default::default()
            };
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ctx| paint_glass(ctx, 1., &glow, true),
            );
            let surface = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Mesh(mesh) if mesh.vertices[0].color.a() == 255 => {
                        Some(mesh.calc_bounds())
                    }
                    _ => None,
                })
                .unwrap()
                .translate(viewport.position.unwrap().to_vec2());
            assert!(surface.min.distance(body.min) < 1.1);
            assert!(surface.max.distance(body.max) < 1.1);
        }
    }

    #[test]
    fn fast_hover_reversals_keep_position_and_end_cleanly() {
        let mut progress = 0.;
        assert!(advance_transition(&mut progress, true, 0.1));
        let middle = panel_ease(progress);
        assert!(advance_transition(&mut progress, false, 0.01));
        assert!(panel_ease(progress) < middle && panel_ease(progress) > 0.);
        assert!(!advance_transition(&mut progress, true, 0.23));
        assert_eq!(progress, 1.);
        assert!(!advance_transition(&mut progress, false, 0.18));
        assert_eq!(progress, 0.);
    }

    #[test]
    fn menu_accepts_clicks_only_after_zoom() {
        let ctx = egui::Context::default();
        let mut center = Pos2::ZERO;
        let mut button_id = None;
        for opacity in [0.5, 1.] {
            let mut clicked = false;
            for pressed in [None, None, Some(true), Some(false)] {
                let mut input = egui::RawInput::default();
                if let Some(pressed) = pressed {
                    input.events.push(egui::Event::PointerMoved(center));
                    input.events.push(egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        menu_transition(ui, opacity);
                        let button = ui.button("Action");
                        assert_eq!(*button_id.get_or_insert(button.id), button.id);
                        center = button.rect.center();
                        clicked |= button.clicked();
                    });
                });
            }
            assert_eq!(clicked, opacity == 1.);
        }
    }

    #[test]
    fn clicking_a_difficulty_peak_seeks_to_the_aligned_start() {
        let mut session = Session {
            duration: 20.,
            ..Default::default()
        };
        session.map_analysis = Some(model::Analysis {
            offset: 1.,
            clock_rate: 1.5,
            difficulty: model::DifficultyProfile {
                start_ms: 0.,
                levels: vec![65; 80],
                peaks: vec![[12000., 18000.]],
            },
            ..Default::default()
        });
        let ctx = egui::Context::default();
        let pos = Pos2::new(145., 60.);
        let mut target = None;
        for pressed in [None, Some(true), Some(false)] {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(290., 150.))),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(pos));
            if let Some(pressed) = pressed {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| target = difficulty_chart(ui, &session));
            });
        }
        assert_eq!(target, Some(9.));
    }
    #[test]
    fn settings_bounds_match_reference_proportions() {
        for size in [
            Vec2::new(1280., 720.),
            Vec2::new(1920., 1080.),
            Vec2::new(1024., 600.),
        ] {
            let screen = Rect::from_min_size(Pos2::new(100., 40.), size);
            let settings = settings_rect(screen);
            assert!(screen.contains_rect(settings));
            assert!((settings.center().x - screen.center().x).abs() < 0.1);
            assert!(settings.width() > settings.height());
        }
        let reference = settings_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., 720.)));
        assert!((reference.width() - 779.).abs() < 3.);
        assert!((reference.height() - 425.).abs() < 3.);
        assert!((reference.top() - 104.).abs() < 2.);
    }

    #[test]
    fn opaque_settings_gradient_precedes_all_widget_shapes() {
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(779., 425.))),
                    ..Default::default()
                },
                |ctx| {
                    paint_glass(ctx, 1., &gameplay::GlowSettings::default(), true);
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .fill(Color32::TRANSPARENT)
                                .inner_margin(26),
                        )
                        .show(ctx, |ui| {
                            ui.heading("Settings");
                            ui.add_sized([120., 37.], glass_button("General", true));
                            let mut enabled = true;
                            ui.checkbox(&mut enabled, "Show PP counter");
                        });
                },
            );
            let background = output
                .shapes
                .iter()
                .position(
                    |shape| matches!(&shape.shape, Shape::Mesh(mesh) if mesh.vertices.len() > 300),
                )
                .expect("opaque background mesh");
            let text = output
                .shapes
                .iter()
                .position(|shape| matches!(&shape.shape, Shape::Text(_)))
                .expect("visible settings text");
            assert!(
                background < text,
                "the gradient must not cover the settings widgets"
            );
            assert!(
                output.shapes[background + 1..]
                    .iter()
                    .filter(|shape| matches!(&shape.shape, Shape::Text(_)))
                    .count()
                    >= 3
            );
        }
    }

    #[test]
    fn settings_rows_keep_actions_inside_the_card() {
        let context = egui::Context::default();
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(779., 425.));
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ctx| {
                paint_glass(ctx, 1., &gameplay::GlowSettings::default(), true);
                egui::CentralPanel::default().show(ctx, |ui| {
                    glass_card().show(ui, |ui| {
                        settings_row(ui, "Language", |ui| {
                            for language in Language::ALL.into_iter().rev() {
                                let response =
                                    ui.add_sized([92., 32.], glass_button(language.label(), true));
                                assert!(bounds.contains_rect(response.rect));
                            }
                        });
                        settings_row(ui, "Show PP counter", |ui| {
                            let mut value = true;
                            let response = ui.checkbox(&mut value, "");
                            assert!(bounds.contains_rect(response.rect));
                        });
                    });
                });
            },
        );
        assert!(!context
            .tessellate(output.shapes, output.pixels_per_point)
            .is_empty());
    }
    #[test]
    fn opening_blur_is_bounded_and_fades_back_to_the_game() {
        assert_eq!(blur_opacity(0.), 0.);
        assert!(blur_opacity(0.1) > 0. && blur_opacity(0.1) < 1.);
        assert_eq!(blur_opacity(0.28), 1.);
        assert!(blur_opacity(0.6) > 0. && blur_opacity(0.6) < 1.);
        assert_eq!(blur_opacity(0.75), 0.);
    }
    #[test]
    fn themes_keep_custom_colors_and_leave_other_preferences_alone() {
        let mut original: Settings =
            serde_json::from_str(r#"{"design_color":[10,20,30]}"#).unwrap();
        assert!(original.theme().is_none());
        original.gameplay.key_trail_color = Some([101, 102, 103]);
        original.gameplay.glow.outer_color = [55, 66, 77];
        let mut prefs = original.clone();
        let ctx = egui::Context::default();
        for theme in model::THEMES {
            prefs.choose_theme(Some(theme));
            prefs = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
            assert_eq!(prefs.theme().unwrap().name, theme.name);
            assert_eq!(prefs.gameplay.color, theme.accent);
            assert_eq!(prefs.gameplay.glow.outer_color, theme.secondary);
            assert_eq!(prefs.gameplay.key_trail_color, Some(theme.secondary));
            assert_eq!(prefs.gameplay.adaptive, original.gameplay.adaptive);
            apply_design(&ctx, &prefs);
            let surface = design_rgb(45, 28, 80);
            assert_eq!(surface.to_array()[..3], theme.surface);
            assert_eq!(design_rgba(174, 100, 255, 90).a(), 90);
            assert!(surface.r().max(surface.g()).max(surface.b()) < 100);
        }
        original.gameplay.glow.intensity = 0.;
        prefs.gameplay.glow.intensity = 0.;
        prefs.choose_theme(None);
        assert_eq!(prefs, original);
        apply_design(&ctx, &Settings::default());
    }

    #[test]
    fn design_color_preserves_default_and_recolors_surfaces() {
        DESIGN_COLOR.set(DEFAULT_DESIGN_COLOR);
        assert_eq!(design_rgb(73, 45, 119), Color32::from_rgb(73, 45, 119));
        DESIGN_COLOR.set([255, 40, 40]);
        assert_eq!(
            design_rgba(73, 45, 119, 125),
            Color32::from_rgba_unmultiplied(119, 45, 45, 125)
        );
        DESIGN_COLOR.set(DEFAULT_DESIGN_COLOR);
    }
    #[test]
    fn glass_bevel_keeps_opacity_and_bounds() {
        for size in [
            Vec2::splat(44.),
            Vec2::new(54., 214.),
            Vec2::new(363., 720.),
        ] {
            let rect = Rect::from_min_size(Pos2::ZERO, size);
            for alpha in [0, 115, 255] {
                let mesh =
                    rounded_gradient(rect, 22., 1.5, [60., 34., 92.], [18., 12., 32.], alpha, 32);
                assert!(mesh.is_valid());
                assert!(mesh
                    .vertices
                    .iter()
                    .all(|v| rect.expand(0.01).contains(v.pos) && v.color.a() <= alpha));
                assert_eq!(mesh.vertices[0].color.a(), alpha);
                assert_eq!(mesh.vertices.last().unwrap().color.a(), 0);
            }
        }
    }

    #[test]
    fn rounded_gradient_has_transparent_feathered_edge() {
        let context = egui::Context::default();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(54., 214.))),
                ..Default::default()
            },
            |ctx| glass(ctx, 1., &gameplay::GlowSettings::default(), |_| {}),
        );
        let mesh = output
            .shapes
            .iter()
            .find_map(|s| {
                if let Shape::Mesh(m) = &s.shape {
                    Some(m)
                } else {
                    None
                }
            })
            .expect("gradient");
        assert!(mesh.vertices.iter().any(|v| v.color.a() == 0));
        assert!(mesh.vertices.iter().any(|v| v.color.a() > 0));
        assert!(mesh.vertices.len() > 300);
    }

    #[test]
    fn minimize_state_hides_overlay_and_restores_it() {
        let (mut last, mut hidden) = (false, false);
        // No osu! window: the overlay behaves like a normal always-on-top app.
        assert!(!observe_osu_minimize(false, false, &mut last, &mut hidden));
        assert!(!hidden);
        // Minimizing osu! hides the overlay once...
        assert!(observe_osu_minimize(true, true, &mut last, &mut hidden));
        assert!(last && hidden);
        // ...and an explicit user override is not immediately undone.
        hidden = false;
        assert!(!observe_osu_minimize(true, true, &mut last, &mut hidden));
        assert!(!hidden);
        // Restoring or relaunching osu! brings the overlay back.
        assert!(!observe_osu_minimize(true, false, &mut last, &mut hidden));
        assert!(!last && !hidden);
        // Closing a minimized game keeps the overlay hidden until osu! returns.
        assert!(observe_osu_minimize(true, true, &mut last, &mut hidden));
        assert!(hidden);
        assert!(!observe_osu_minimize(false, false, &mut last, &mut hidden));
        assert!(hidden);
        assert!(!observe_osu_minimize(true, false, &mut last, &mut hidden));
        assert!(!hidden);
    }

    #[test]
    fn side_buttons_move_with_percent_position_and_panels_stay_on_screen() {
        let screen = Rect::from_min_size(Pos2::new(0., 0.), Vec2::new(2560., 1440.));
        // Defaults keep the buttons at the opposite edges and panels beside them.
        let (left, left_panel) = side_layout(screen, 0, 0., 50., false, 0.);
        assert_eq!(left.left(), 8.);
        assert_eq!(left.top(), 8. + (1440. - 214. - 58. - 16.) * 0.5);
        assert_eq!(left_panel.left(), left.right() + 3.);
        assert!(screen.contains_rect(left_panel));
        // The settings gear sits 10px below the Analytics button and stays on screen.
        assert!(left.bottom() + 10. + 44. <= screen.bottom());
        let (right, right_panel) = side_layout(screen, 1, 100., 50., false, 0.);
        assert_eq!(right.right(), screen.right() - 8.);
        assert_eq!(right.top(), 8. + (1440. - 214. - 16.) * 0.5);
        assert_eq!(right_panel.right(), right.left() - 3.);
        assert!(screen.contains_rect(right_panel));
        // Moving the Analytics button to the right half opens its panel leftwards.
        let (moved, moved_panel) = side_layout(screen, 0, 70., 20., false, 0.);
        assert!(moved.left() > screen.center().x);
        assert!(moved_panel.right() <= moved.left());
        assert!(screen.contains_rect(moved));
        assert!(screen.contains_rect(moved_panel));
        // Extreme values clamp to the edges on a small screen too.
        let small = Rect::from_min_size(Pos2::new(0., 0.), Vec2::new(640., 360.));
        for i in 0..2 {
            for (x, y) in [(0., 0.), (100., 100.), (-50., 150.)] {
                let (badge, panel) = side_layout(small, i, x, y, false, 0.);
                assert!(small.contains_rect(badge));
                assert!(small.contains_rect(panel));
            }
        }
        for i in 0..2 {
            for y in [0., 100.] {
                let (badge, panel) = side_layout(screen, i, 50., y, true, 0.);
                assert_eq!(badge.size(), Vec2::new(214., 54.));
                assert!(screen.contains_rect(badge));
                assert!(screen.contains_rect(panel));
                assert!(!badge.intersects(panel));
                if y == 0. {
                    assert!(panel.top() >= badge.bottom());
                } else {
                    assert!(panel.bottom() <= badge.top());
                }
            }
            let (badge, panel) = side_layout(small, i, 50., 50., true, 0.);
            assert!(small.contains_rect(panel));
            assert!(!badge.intersects(panel));
        }
    }

    #[test]
    fn badge_motion_follows_position_and_orientation_at_corners() {
        let mut prefs = Settings::default();
        for (i, x, y, horizontal, direction) in [
            (0, 0., 50., false, -Vec2::X),
            (1, 100., 50., false, Vec2::X),
            (0, 100., 50., false, Vec2::X),
            (1, 0., 50., false, -Vec2::X),
            (0, 0., 0., true, -Vec2::Y),
            (1, 100., 100., true, Vec2::Y),
            (0, 100., 100., false, Vec2::X),
            (0, 50., 100., false, Vec2::Y),
            (1, 80., 25., true, Vec2::X),
        ] {
            prefs.horizontal[i] = x;
            prefs.vertical[i] = y;
            prefs.badge_horizontal[i] = horizontal;
            let start = slide_offset(&prefs, i, 0.);
            assert_eq!(start.normalized(), direction);
            assert_eq!(slide_offset(&prefs, i, 0.5), start * 0.5);
            assert_eq!(slide_offset(&prefs, i, 1.), Vec2::ZERO);
        }
    }

    #[test]
    fn wrong_dpi_moves_the_viewport_before_painting() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::new(1280., 0.), Vec2::new(1280., 720.));
        let origin = Pos2::new(1290., 120.);
        for (position, ready) in [(origin, false), (origin * 1.5, true)] {
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .outer_rect = Some(Rect::from_min_size(position, Vec2::splat(64.)));
            let output = ctx.run(input, |ctx| {
                assert_eq!(on_game_screen(ctx, screen, 1.5, origin), ready);
            });
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            assert_eq!(
                commands.iter().any(|cmd| matches!(cmd,
                egui::ViewportCommand::OuterPosition(p) if *p == origin * 1.5)),
                !ready
            );
        }
    }

    #[test]
    fn native_windows_including_glow_stay_on_the_game_monitor() {
        let padding = gameplay::GlowSettings::MAX_PADDING;
        for origin in [Pos2::new(-1920., 0.), Pos2::new(1920., -720.), Pos2::ZERO] {
            let screen = Rect::from_min_size(origin, Vec2::new(1280., 720.));
            for i in 0..2 {
                for horizontal in [false, true] {
                    for (x, y) in [(0., 0.), (100., 0.), (0., 100.), (100., 100.), (50., 50.)] {
                        let (badge, panel) = side_layout(screen, i, x, y, horizontal, padding);
                        assert!(screen.contains_rect(badge.expand(padding)));
                        assert!(screen.contains_rect(panel.expand(padding)));
                        if i == 0 {
                            let gear = Rect::from_min_size(
                                Pos2::new(badge.center().x - 22., badge.bottom() + 10.),
                                Vec2::splat(44.),
                            );
                            assert!(screen.contains_rect(gear.expand(padding)));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hover_menus_zoom_from_the_button_in_all_directions() {
        let badge = Rect::from_min_size(Pos2::new(500., 500.), Vec2::new(54., 54.));
        for position in [
            Pos2::new(557., 400.),
            Pos2::new(197., 400.),
            Pos2::new(400., 557.),
            Pos2::new(400., 197.),
        ] {
            let panel = Rect::from_min_size(position, Vec2::new(300., 300.));
            let local = Rect::from_min_size(Pos2::ZERO, panel.size());
            let pivot = Pos2::new(
                badge.center().x.clamp(panel.left(), panel.right()) - panel.left(),
                badge.center().y.clamp(panel.top(), panel.bottom()) - panel.top(),
            );
            let (start, bridge) = panel_zoom(badge, panel, 0.);
            let (middle, _) = panel_zoom(badge, panel, 0.5);
            assert!((start * pivot).distance(pivot) < 0.001);
            assert!(local.expand(0.001).contains_rect(start.mul_rect(local)));
            assert!(start.mul_rect(local).area() < middle.mul_rect(local).area());
            assert!(middle.mul_rect(local).area() < local.area());
            assert_eq!(
                panel_zoom(badge, panel, 1.).0,
                egui::emath::TSTransform::IDENTITY
            );
            assert_eq!(panel_ease(0.), 0.);
            assert_eq!(panel_ease(1.), 1.);
            assert!(bridge.is_positive());
        }
    }

    #[test]
    fn hover_animation_scales_both_glass_and_content() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::new(20., 20.), Vec2::new(30., 30.));
        let transform = egui::emath::TSTransform::new(Vec2::new(3., 4.), 0.8);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            painter.rect_filled(rect, 0, Color32::WHITE);
            painter.rect_filled(rect, 0, Color32::WHITE);
            transform_menu(ctx, transform);
        });
        let rects: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Rect(rect) => Some(rect.rect),
                _ => None,
            })
            .collect();
        assert_eq!(
            rects,
            vec![transform.mul_rect(rect), transform.mul_rect(rect)]
        );
    }

    #[test]
    fn map_start_hides_side_panels_until_the_map_ends() {
        let mut last = false;
        let mut open = [true, true];
        // Starting a beatmap closes both side panels exactly once.
        assert!(observe_map_playing(true, &mut last, &mut open));
        assert_eq!(open, [false, false]);
        // While the map is still being played the panels stay closed even if
        // hover would otherwise reopen them.
        open = [true, true];
        assert!(!observe_map_playing(true, &mut last, &mut open));
        assert_eq!(open, [true, true]);
        // Returning to the menus restores normal hover behaviour.
        assert!(!observe_map_playing(false, &mut last, &mut open));
        assert_eq!(open, [true, true]);
        // The next map hides them again.
        assert!(observe_map_playing(true, &mut last, &mut open));
        assert_eq!(open, [false, false]);
    }

    #[test]
    fn settings_gear_is_hidden_during_gameplay() {
        assert!(gear_visible(true, false));
        assert!(!gear_visible(true, true));
        assert!(!gear_visible(false, false));
        assert!(!gear_visible(false, true));
    }
}
