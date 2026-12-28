#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod account;
mod i18n;
use i18n::{tr, Language};
mod analysis;
mod audio_meter;
mod catalog;
mod covers;
mod downloads;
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
const TABS: [&str; 6] = [
    "Область планшета",
    "Таппинг",
    "Аим",
    "Ридинг",
    "Стамина",
    "Спид",
];
const PURPLE: Color32 = Color32::from_rgb(197, 138, 255);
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
    gear_pos: Option<Pos2>,
    hover: [Instant; 2],
    tab: usize,
    session: Option<Session>,
    pending_session: Option<Session>,
    recording: Option<Recording>,
    keys: [u32; 2],
    last_keys: [bool; 2],
    hotkey: bool,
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
    review_wait: bool,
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

fn slide_offset(screen: Rect, badge: Rect, index: usize, progress: f32) -> Vec2 {
    let left = badge.left() - screen.left();
    let right = screen.right() - badge.right();
    let top = badge.top() - screen.top();
    let bottom = screen.bottom() - badge.bottom();
    let horizontal = if left < right || (left == right && index == 0) {
        (left, Vec2::new(screen.left() - badge.right() - 4., 0.))
    } else {
        (right, Vec2::new(screen.right() - badge.left() + 4., 0.))
    };
    let vertical = if top <= bottom {
        (top, Vec2::new(0., screen.top() - badge.bottom() - 4.))
    } else {
        (bottom, Vec2::new(0., screen.bottom() - badge.top() + 4.))
    };
    let offset = if horizontal.0 <= vertical.0 {
        horizontal.1
    } else {
        vertical.1
    };
    let t = progress.clamp(0., 1.);
    offset * (1. - t * t * (3. - 2. * t))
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
    let scale = 0.72 + 0.28 * panel_ease(progress);
    (
        egui::emath::TSTransform::new(pivot * (1. - scale), scale),
        bridge,
    )
}

fn panel_ease(progress: f32) -> f32 {
    let t = progress.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn transform_menu(ctx: &egui::Context, transform: egui::emath::TSTransform) {
    if transform != egui::emath::TSTransform::IDENTITY {
        ctx.transform_layer_shapes(egui::LayerId::background(), transform);
        ctx.transform_layer_shapes(
            egui::LayerId::new(egui::Order::Background, egui::Id::new("glass-gradient")),
            transform,
        );
    }
}
/// Positions a side button and its expandable panel on the screen. `x`/`y`
/// are percentages of the free travel (0 = left/top edge, 100 = right/bottom
/// edge). The panel opens on the side of the button that has more room.
fn side_layout(s: Rect, i: usize, x: f32, y: f32, horizontal: bool) -> (Rect, Rect) {
    const MARGIN: f32 = 8.;
    let badge_size = if horizontal {
        Vec2::new(214., 54.)
    } else {
        Vec2::new(54., 214.)
    };
    const GEAR_RESERVE: f32 = 58.;
    let reserve = if i == 0 { GEAR_RESERVE } else { 0. };
    let travel_x = (s.width() - badge_size.x - MARGIN * 2.).max(0.);
    let travel_y = (s.height() - badge_size.y - reserve - MARGIN * 2.).max(0.);
    let badge = Rect::from_min_size(
        Pos2::new(
            s.left() + MARGIN + travel_x * x.clamp(0., 100.) / 100.,
            s.top() + MARGIN + travel_y * y.clamp(0., 100.) / 100.,
        ),
        badge_size,
    );
    let full_w = (s.width() / 2. - 12.).clamp(1., 390.);
    let full_h = (s.height() - 24.).clamp(1., 720.);
    let panel_w = (full_w - 57.).max(1.);
    let panel_min_x = s.left() + MARGIN;
    let panel_max_x = (s.right() - MARGIN - panel_w).max(panel_min_x);
    let above = badge.top() - s.top() - MARGIN - 3.;
    let below = s.bottom() - MARGIN - badge.bottom() - reserve - 3.;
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
            (badge.left() - s.left() - MARGIN - 3.)
                .max(s.right() - MARGIN - badge.right() - 3.)
                .max(1.),
        )
    } else {
        panel_w
    };
    let panel_max_x = (s.right() - MARGIN - panel_w).max(panel_min_x);
    let panel_x = if badge.center().x <= s.center().x {
        (badge.right() + 3.).clamp(panel_min_x, panel_max_x)
    } else {
        (badge.left() - 3. - panel_w).clamp(panel_min_x, panel_max_x)
    };
    let panel_min_y = s.top() + MARGIN;
    let panel_max_y = (s.bottom() - MARGIN - full_h).max(panel_min_y);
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
fn glass(
    ctx: &egui::Context,
    opacity: f32,
    glow: &gameplay::GlowSettings,
    inner: impl FnOnce(&mut egui::Ui),
) {
    let alpha = (175. * opacity).clamp(0., 255.) as u8;
    let rect = ctx.screen_rect().shrink(0.7);
    let radius = rect.width().min(rect.height()).min(44.) / 2.;
    let mut mesh = egui::Mesh::default();
    let color = |position: Pos2| {
        let t = ((position.y - rect.top()) / rect.height().max(1.) * 0.72
            + (position.x - rect.left()) / rect.width().max(1.) * 0.28)
            .clamp(0., 1.);
        let top = [172., 127., 226.];
        let bottom = [50., 30., 82.];
        Color32::from_rgba_unmultiplied(
            (top[0] + (bottom[0] - top[0]) * t) as u8,
            (top[1] + (bottom[1] - top[1]) * t) as u8,
            (top[2] + (bottom[2] - top[2]) * t) as u8,
            alpha,
        )
    };
    mesh.colored_vertex(rect.center(), color(rect.center()));
    let feather = 1.5 / ctx.pixels_per_point().max(1.0);
    let centers = [
        Pos2::new(rect.right() - radius, rect.top() + radius),
        Pos2::new(rect.right() - radius, rect.bottom() - radius),
        Pos2::new(rect.left() + radius, rect.bottom() - radius),
        Pos2::new(rect.left() + radius, rect.top() + radius),
    ];
    let mut boundary = Vec::new();
    for (i, center) in centers.iter().enumerate() {
        for j in 0..=48 {
            let angle = (-std::f32::consts::FRAC_PI_2)
                + i as f32 * std::f32::consts::FRAC_PI_2
                + j as f32 * std::f32::consts::FRAC_PI_2 / 48.0;
            let normal = Vec2::new(angle.cos(), angle.sin());
            let point = *center + normal * radius;
            boundary.push((point, normal));
        }
    }
    for &(point, normal) in &boundary {
        let inner = point - normal * feather;
        mesh.colored_vertex(inner, color(inner));
    }
    for &(point, _) in &boundary {
        mesh.colored_vertex(point, Color32::TRANSPARENT);
    }
    let count = boundary.len() as u32;
    for i in 0..count {
        let a = 1 + i;
        let b = 1 + (i + 1) % count;
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, count + a, count + b);
        mesh.add_triangle(a, count + b, b);
    }
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::new("glass-gradient"),
    ));
    painter.add(Shape::mesh(mesh));
    glow.draw(&painter, rect.shrink(feather), radius, opacity);
    painter.rect_stroke(
        rect.shrink(feather),
        (radius - feather).max(0.).round() as u8,
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(246, 232, 255, (145.0 * opacity) as u8),
        ),
        egui::StrokeKind::Inside,
    );
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(10),
        )
        .show(ctx, inner);
}
fn purple_button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add_sized(
        [ui.available_width(), 32.],
        egui::Button::new(text)
            .fill(Color32::from_rgba_unmultiplied(181, 130, 235, 75))
            .corner_radius(13),
    )
    .clicked()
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
const COVER_SIZE: f32 = 82.;
const COVER_RADIUS: u8 = 12;

fn cover_placeholder(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(COVER_SIZE), egui::Sense::hover());
    let radius = egui::CornerRadius::same(COVER_RADIUS);
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        radius,
        Color32::from_rgba_unmultiplied(58, 35, 92, 190),
    );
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
impl GlassApp {
    fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(Color32::from_rgb(250, 244, 255));
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(65, 43, 94);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(112, 78, 158);
        visuals.widgets.active.bg_fill = Color32::from_rgb(148, 100, 205);
        visuals.selection.bg_fill = Color32::from_rgb(125, 75, 175);
        cc.egui_ctx.set_visuals(visuals);
        cc.egui_ctx.tessellation_options_mut(|options| {
            options.feathering = true;
            options.feathering_size_in_pixels = 1.25;
        });
        cc.egui_ctx
            .style_mut(|style| style.interaction.selectable_labels = false);
        if let Ok(font) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "Segoe UI".into(),
                std::sync::Arc::new(egui::FontData::from_owned(font)),
            );
            if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                family.insert(0, "Segoe UI".into());
            }
            cc.egui_ctx.set_fonts(fonts);
        }
        let mut prefs = Settings::load(&root);
        i18n::set_language(prefs.language);
        prefs.catalog_stars = prefs
            .catalog_stars
            .filter(|[low, high]| (0.0..=50.0).contains(low) && (*low..=50.0).contains(high));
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
            gear_pos: None,
            hover: [instant; 2],
            tab: 0,
            session,
            pending_session,
            recording: None,
            keys: prefs.keys,
            last_keys: [false; 2],
            hotkey: false,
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
            review_wait: false,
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
                        let _ = std::fs::remove_file(self.root.join("sessions/pending.json"));
                        self.status = tr("Анализ готов").into()
                    }
                    Err(e) => self.status = e,
                }
            }
        }
    }
    fn open_viewer(&mut self) {
        if let Some(s) = self
            .pending_session
            .clone()
            .or_else(|| self.session.clone())
        {
            if self.worker_pending {
                self.review_wait = true;
                return;
            }
            if s.map_analysis
                .as_ref()
                .is_some_and(|a| !a.play_objects.is_empty() && (!a.relative || a.clock_rate > 0.0))
            {
                self.viewer = Some(viewer::Viewer::new(s));
                self.visible = false;
            } else {
                self.review_wait = true;
                self.analyze(s, None);
                if !self.worker_pending {
                    self.review_wait = false;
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
                    let _ = std::fs::remove_file(self.root.join("sessions/pending.json"));
                }
                Err(e) => self.status = e,
            }
            if self.review_wait {
                self.review_wait = false;
                if let Some(s) = self.session.clone() {
                    if s.map_analysis
                        .as_ref()
                        .is_some_and(|a| !a.play_objects.is_empty())
                    {
                        self.viewer = Some(viewer::Viewer::new(s));
                        self.visible = false;
                    }
                }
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
        glass(
            ctx,
            self.prefs.opacity[0] / 100. * opacity,
            &self.prefs.gameplay.glow.clone(),
            |ui| {
                if self.fade[0] < 1. {
                    ui.disable();
                }
                ui.set_opacity(opacity);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading(tr("Аналитика"));
                    for (i, tab) in TABS.iter().enumerate() {
                        if ui
                            .add_sized(
                                [ui.available_width(), 30.],
                                egui::Button::new(tr(tab))
                                    .corner_radius(8)
                                    .selected(i == self.tab),
                            )
                            .clicked()
                        {
                            self.tab = i
                        }
                    }
                    ui.separator();
                    ui.heading(tr(TABS[self.tab]));
                    if let Some(s) = &self.session {
                        let (a, b, c, d, note) = model::metrics(s, self.tab);
                        ui.horizontal(|ui| {
                            ui.group(|ui| {
                                ui.small(a);
                                ui.heading(b)
                            });
                            ui.group(|ui| {
                                ui.small(c);
                                ui.heading(d)
                            });
                        });
                        if let Some(a) = &s.map_analysis {
                            ui.small(&a.title);
                        }
                        if let Some(r) = s.replay.as_ref().or(s.auto_replay.as_ref()) {
                            ui.small(format!(
                                "{} · ACC {:.2}% · Miss {}",
                                r.player, r.accuracy, r.misses
                            ));
                        }
                        let (points, presses, duration) = s.source_parts();
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 90.),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(
                            rect,
                            14.,
                            Color32::from_rgba_unmultiplied(23, 15, 42, 80),
                        );
                        let aim: Vec<_> = s
                            .map_analysis
                            .as_ref()
                            .filter(|_| self.tab == 0 || self.tab == 2)
                            .map(|a| {
                                a.hits
                                    .iter()
                                    .filter_map(|h| h.aim.map(|p| (p, a.radius.max(1.))))
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !aim.is_empty() {
                            for (p, r) in &aim {
                                let at = Pos2::new(
                                    rect.center().x + (p[0] / (4. * r)) as f32 * rect.width(),
                                    rect.center().y + (p[1] / (4. * r)) as f32 * rect.height(),
                                );
                                ui.painter()
                                    .with_clip_rect(rect)
                                    .circle_filled(at, 1.5, PURPLE);
                            }
                        }
                        let path: Vec<_> = if !aim.is_empty() {
                            vec![]
                        } else if self.tab == 0
                            || self.tab == 2
                            || (self.tab == 3 && s.map_analysis.is_none())
                        {
                            points
                                .iter()
                                .step_by((points.len() / 700).max(1))
                                .map(|p| {
                                    Pos2::new(
                                        rect.left() + p[1] as f32 * rect.width(),
                                        rect.top() + p[2] as f32 * rect.height(),
                                    )
                                })
                                .collect()
                        } else if let Some(analysis) = &s.map_analysis {
                            let max = analysis
                                .hits
                                .iter()
                                .map(|h| h.error.abs())
                                .fold(50., f64::max);
                            analysis
                                .hits
                                .iter()
                                .map(|hit| {
                                    Pos2::new(
                                        rect.left()
                                            + (hit.time / duration.max(1.)) as f32 * rect.width(),
                                        rect.center().y
                                            - (hit.error / max) as f32 * rect.height() / 2.,
                                    )
                                })
                                .collect()
                        } else {
                            let mut bins =
                                vec![0usize; (duration.ceil() as usize + 1).clamp(1, 36000)];
                            for press in presses {
                                let i = press[0].max(0.) as usize;
                                if i < bins.len() {
                                    bins[i] += 1;
                                }
                            }
                            let peak = (*bins.iter().max().unwrap_or(&1)).max(1);
                            let len = bins.len().max(2);
                            bins.into_iter()
                                .enumerate()
                                .map(|(i, n)| {
                                    Pos2::new(
                                        rect.left() + i as f32 / (len - 1) as f32 * rect.width(),
                                        rect.bottom() - n as f32 / peak as f32 * rect.height(),
                                    )
                                })
                                .collect()
                        };
                        if path.len() > 1 {
                            ui.painter()
                                .add(Shape::line(path, Stroke::new(1.0_f32, PURPLE)));
                        }
                        ui.small(note);
                    } else {
                        ui.label(tr("Запишите игровую сессию или выберите повтор."));
                    }
                    ui.small(i18n::display(&self.status));
                    if purple_button(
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
                    ui.horizontal(|ui| {
                        if ui.button(tr("Повтор .osr")).clicked() {
                            self.import_replay()
                        }
                        if ui.button(tr("Карта .osu")).clicked() {
                            self.manual_map()
                        }
                    });
                    if purple_button(ui, tr("Просмотр повтора и ошибок")) {
                        self.open_viewer()
                    }
                });
            },
        );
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
    fn search_catalog(&mut self) {
        if let Some(id) = catalog::set_id(&self.search) {
            if self.existing_archive(id).is_some() {
                self.import_downloaded_set(id);
            } else {
                let title = self.set_title(id);
                self.queue_download(id, title);
            }
            self.search_edit = false;
            return;
        }
        self.start_catalog_search(self.search.trim().to_owned());
        self.search_edit = false;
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
        let genre = self.prefs.catalog_genre;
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
            let _ = tx.send(catalog::search(&query, stars, genre));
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
                if self.fade[1] < 1. {
                    ui.disable();
                }
                ui.set_opacity(opacity);
                ui.heading(tr("Карты"));
                if let Some(profile) = &self.account_profile {
                    let mut logout = false;
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(32, 18, 53, 110))
                        .corner_radius(12)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if let Some(avatar) = &self.account_avatar {
                                    ui.add(
                                        egui::Image::new((avatar.id(), Vec2::splat(40.)))
                                            .corner_radius(20),
                                    );
                                }
                                ui.vertical(|ui| {
                                    ui.strong(&profile.username);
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
                } else if purple_button(ui, tr("Войти в аккаунт osu!")) {
                    self.account_dialog = true;
                }
                if !self.account_status.is_empty() {
                    ui.small(i18n::display(&self.account_status));
                }
                if purple_button(ui, tr("Поиск по названию или ссылке")) {
                    self.search_edit = true;
                }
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
                ui.horizontal(|ui| {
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
                let previous_genre = self.prefs.catalog_genre;
                ui.horizontal(|ui| {
                    ui.label(tr("Жанр"));
                    egui::ComboBox::from_id_salt("catalog-genre")
                        .selected_text(catalog::genre_label(self.prefs.catalog_genre))
                        .show_ui(ui, |ui| {
                            for (genre, label) in catalog::GENRES {
                                ui.selectable_value(
                                    &mut self.prefs.catalog_genre,
                                    *genre,
                                    tr(label),
                                );
                            }
                        });
                });
                if self.prefs.catalog_genre != previous_genre {
                    self.prefs.save(&self.root);
                    self.start_catalog_search(self.catalog_query.clone());
                }
                ui.horizontal(|ui| {
                    ui.strong(if self.catalog_query.is_empty() {
                        tr("Случайные карты")
                    } else {
                        tr("Результаты поиска")
                    });
                    if ui
                        .add_enabled(
                            self.catalog_pending.is_none(),
                            egui::Button::new(tr("↻ Обновить")),
                        )
                        .clicked()
                    {
                        self.search.clear();
                        self.start_catalog_search(String::new());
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
                        if finished_count > 0 && ui.small_button(tr("Очистить")).clicked() {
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
                if !self.catalog_status.is_empty() {
                    ui.label(i18n::display(&self.catalog_status));
                }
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
                egui::ScrollArea::vertical()
                .max_height((ui.available_height() - 112.).max(100.))
                .show(ui, |ui| {
                    for set in &self.catalog_results {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(29, 17, 48, 100))
                            .corner_radius(12)
                            .inner_margin(9)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let gap = ui.spacing().item_spacing.x;
                                let right_width =
                                    (ui.available_width() - COVER_SIZE - gap).max(140.);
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
                                            ui.strong(format!(
                                                "{} — {}",
                                                set.artist, set.title
                                            ));
                                            ui.small(format!(
                                                "{} · {}",
                                                set.creator, set.status
                                            ));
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
                                                    ui.label(format!("★ {min:.2}  ·  ⏱ {}", set.duration_label()));
                                                } else {
                                                    let label =
                                                        if self.prefs.catalog_stars.is_some() {
                                                            tr("подходящих")
                                                        } else {
                                                            tr("сложностей")
                                                        };
                                                    ui.label(format!(
                                                        "★ {min:.2}–{max:.2}  ·  ⏱ {} · {} {label}",
                                                        set.duration_label(), set.beatmaps.len()
                                                    ));
                                                }
                                            }
                                            let info = states.get(&set.id);
                                            let title =
                                                format!("{} - {}", set.artist, set.title);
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
                                                        if ui.button(tr("↻ Скачать снова")).clicked() {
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
                                                preview::PreviewState::Loading { id }
                                                    if *id == set.id =>
                                                {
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
                                                        (elapsed.as_secs_f32()
                                                            / duration.as_secs_f32())
                                                            .clamp(0., 1.)
                                                    };
                                                    ui.add(
                                                        egui::ProgressBar::new(fraction)
                                                            .desired_width(ui.available_width())
                                                            .text(crate::loc_format!(
                                                                "Превью: {} / {}", "Preview: {} / {}", "Vorschau: {} / {}",
                                                                format_clock(*elapsed),
                                                                format_clock(*duration)
                                                            )),
                                                    );
                                                }
                                                preview::PreviewState::Failed { id, message }
                                                    if *id == set.id =>
                                                {
                                                    ui.colored_label(
                                                        Color32::from_rgb(255, 175, 190),
                                                        message,
                                                    );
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
                                                        let fraction =
                                                            info.fraction().unwrap_or(0.);
                                                        let text = match info.total {
                                                            Some(total) => crate::loc_format!(
                                                                "{} / {} · {}/с", "{} / {} · {}/s", "{} / {} · {}/s",
                                                                format_bytes(info.received),
                                                                format_bytes(total),
                                                                format_bytes(info.speed_bps)
                                                            ),
                                                            None => crate::loc_format!(
                                                                "{} · {}/с", "{} · {}/s", "{} · {}/s",
                                                                format_bytes(info.received),
                                                                format_bytes(info.speed_bps)
                                                            ),
                                                        };
                                                        ui.add(
                                                            egui::ProgressBar::new(fraction)
                                                                .desired_width(
                                                                    ui.available_width(),
                                                                )
                                                                .text(text)
                                                                .animate(info.total.is_none()),
                                                        );
                                                    }
                                                    downloads::DownloadState::Verifying => {
                                                        ui.horizontal(|ui| {
                                                            ui.spinner();
                                                            ui.small(
                                                                tr("Проверка целостности архива .osz…"),
                                                            );
                                                        });
                                                    }
                                                    downloads::DownloadState::Completed => {
                                                        let name = info
                                                            .saved_path
                                                            .as_ref()
                                                            .and_then(|path| path.file_name())
                                                            .map(|name| {
                                                                name.to_string_lossy().into_owned()
                                                            })
                                                            .unwrap_or_default();
                                                        let suffix = if self
                                                            .imported
                                                            .contains(&set.id)
                                                        {
                                                            tr("передана в osu!")
                                                        } else {
                                                            tr("нажмите «В osu!» для импорта")
                                                        };
                                                        ui.small(crate::loc_format!(
                                                            "Готово: {name} · {suffix}", "Done: {name} · {suffix}", "Fertig: {name} · {suffix}"
                                                        ));
                                                    }
                                                    downloads::DownloadState::Failed {
                                                        message,
                                                    } => {
                                                        ui.colored_label(
                                                            Color32::from_rgb(255, 175, 190),
                                                            crate::loc_format!("Ошибка: {message}", "Error: {message}", "Fehler: {message}"),
                                                        );
                                                    }
                                                    downloads::DownloadState::Cancelled => {
                                                        ui.small(
                                                            tr("Загрузка отменена. Можно повторить."),
                                                        );
                                                    }
                                                }
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(5.);
                    }
                });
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
                    } else if let Some(set) = self.catalog_results.iter().find(|set| set.id == id) {
                        let url = preview::resolve_url(set.id, set.preview_url.as_deref());
                        self.preview.play(set.id, url);
                    }
                }
                if purple_button(ui, tr("Импортировать файл .osz")) {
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
            },
        );
    }
    fn settings_ui(&mut self, ctx: &egui::Context) {
        let previous = self.prefs.clone();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(31, 22, 48))
                    .corner_radius(18)
                    .inner_margin(18.),
            )
            .show(ctx, |ui| {
                self.prefs
                    .gameplay
                    .glow
                    .draw(ui.painter(), ctx.screen_rect().shrink(1.), 18., 1.);
                ui.heading(tr("Настройки"));
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    for (i, title) in [
                        tr("Общие"),
                        tr("Панели"),
                        tr("Визуализатор"),
                        tr("Клавиши"),
                        tr("Расположение"),
                        tr("Свечение"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        if ui
                            .selectable_value(&mut self.settings_tab, i, *title)
                            .clicked()
                        {
                            self.capture = None;
                        }
                    }
                });
                ui.separator();
                if matches!(self.settings_tab, 2..=5) {
                    ui.checkbox(&mut self.settings_preview, tr("Предпросмотр на экране"));
                }
                ui.add_space(8.);
                egui::ScrollArea::vertical()
                    .id_salt(("settings-section", self.settings_tab))
                    .max_height((ui.available_height() - 58.).max(80.))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 9.;
                        match self.settings_tab {
                            0 => {
                                ui.heading(tr("Общие"));
                                ui.horizontal(|ui| {
                                    ui.label(tr("Язык"));
                                    egui::ComboBox::from_id_salt("app-language")
                                        .selected_text(self.prefs.language.label())
                                        .show_ui(ui, |ui| {
                                            for language in Language::ALL {
                                                ui.selectable_value(
                                                    &mut self.prefs.language,
                                                    language,
                                                    language.label(),
                                                );
                                            }
                                        });
                                });
                                if i18n::language() != self.prefs.language {
                                    i18n::set_language(self.prefs.language);
                                }

                                ui.checkbox(
                                    &mut self.prefs.gameplay.show_pp,
                                    tr("Показывать счётчик PP"),
                                );
                                ui.checkbox(
                                    &mut self.prefs.analytics_enabled,
                                    tr("Включить аналитику"),
                                );
                                if !self.prefs.analytics_enabled {
                                    ui.small(tr(
                                        "Запись игры приостановлена, кнопка аналитики скрыта.",
                                    ));
                                }
                                ui.add_enabled_ui(self.prefs.analytics_enabled, |ui| {
                                    ui.checkbox(
                                        &mut self.prefs.automatic,
                                        tr("Автоматическая запись"),
                                    );
                                });
                                ui.separator();
                                if ui.button(tr("Сбросить настройки")).clicked() {
                                    let language = self.prefs.language;
                                    self.prefs = Settings::default();
                                    self.prefs.language = language;
                                }
                            }
                            1 => {
                                ui.heading(tr("Боковые панели"));
                                for i in 0..2 {
                                    ui.strong(if i == 0 {
                                        tr("Кнопка «Аналитика»")
                                    } else {
                                        tr("Кнопка «Карты»")
                                    });
                                    ui.add(
                                        egui::Slider::new(&mut self.prefs.opacity[i], 25.0..=100.)
                                            .text(tr("Прозрачность")),
                                    );
                                    ui.add(
                                        egui::Slider::new(
                                            &mut self.prefs.horizontal[i],
                                            0.0..=100.,
                                        )
                                        .text(tr("Положение X")),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut self.prefs.vertical[i], 0.0..=100.)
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
                                }
                            }
                            2 => {
                                ui.heading(tr("Визуализатор"));
                                gameplay::visualizer_settings_ui(ui, &mut self.prefs.gameplay);
                            }
                            3 => {
                                ui.heading(tr("Клавиши"));
                                ui.strong(tr("Клавиши таппинга"));
                                ui.horizontal(|ui| {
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
                                            self.captured =
                                                (8..255).filter(|k| platform::held(*k)).collect();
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
                            }
                        }
                    });
                ui.add_space(8.);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(tr("Выйти из программы"))
                                .fill(egui::Color32::from_rgb(125, 49, 76)),
                        )
                        .clicked()
                    {
                        self.exit_requested = true;
                        self.capture = None;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr("Готово")).clicked() {
                            self.settings = false;
                            self.capture = None;
                        }
                    });
                });
                if self.prefs != previous {
                    if self.prefs.language != previous.language {
                        i18n::set_language(self.prefs.language);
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
                            self.review_wait = false;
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
                    self.catalog_status = if self.catalog_query.is_empty() {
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
        self.screen = platform::screen(
            osu.as_ref()
                .filter(|_| !osu_minimized)
                .map(|g| g.hwnd)
                .or(fullscreen_app),
            ctx.pixels_per_point(),
        );
        let combo = platform::held(0x10) && platform::held(0x09);
        if combo && !self.hotkey && self.capture.is_none() {
            self.visible = !shown_before;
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
                && (self.prefs.gameplay.visualizer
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
        if self.map_playing {
            self.settings = false;
        }
        let shown = self.visible && !self.hidden_for_minimize;
        let gear_shown = gear_visible(shown, self.map_playing);
        let dt = ctx.input(|input| input.stable_dt).clamp(0., 0.05);
        if self.map_playing || self.hidden_for_minimize {
            self.badge_slide = 0.;
        } else {
            let direction = if shown { 1. } else { -1. };
            self.badge_slide = (self.badge_slide + direction * dt / 0.30).clamp(0., 1.);
        }
        if !shown || self.map_playing {
            self.open = [false; 2];
            self.fade = [0.; 2];
        }
        let render_badges = !self.map_playing && !self.hidden_for_minimize && self.badge_slide > 0.;
        let screen = Rect::from_min_size(
            Pos2::new(self.screen.x, self.screen.y),
            Vec2::new(self.screen.width, self.screen.height),
        );
        if gear_shown != self.was_visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(!gear_shown));
            self.was_visible = gear_shown;
        }
        self.gameplay_hud.update(
            ctx,
            osu.as_ref().filter(|_| !osu_minimized),
            shown && !self.settings,
            tap_keys,
            keys,
            &self.prefs.gameplay,
        );
        let (gear, _) = self.rects(0);
        let offset = if render_badges {
            slide_offset(screen, gear, 0, self.badge_slide)
        } else {
            Vec2::ZERO
        };
        let pos = Pos2::new(gear.center().x - 22., gear.bottom() + 10.) + offset;
        if self.gear_pos != Some(pos) {
            self.gear_pos = Some(pos);
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        platform::nonactivating("Glass Rust settings badge");
        // Keep the native controller alive and transparent when the overlay is hidden.
        if render_badges {
            if gear_shown {
                glass(
                    ctx,
                    self.badge_slide,
                    &self.prefs.gameplay.glow.clone(),
                    |ui| {
                        ui.set_opacity(self.badge_slide);
                        ui.centered_and_justified(|ui| {
                            if ui.button("⚙").clicked() {
                                self.settings = !self.settings;
                            }
                        });
                    },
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
                let animated_badge =
                    badge.translate(slide_offset(screen, badge, i, self.badge_slide));
                let (transform, bridge) = panel_zoom(badge, panel, self.fade[i]);
                let revealed = transform
                    .mul_rect(Rect::from_min_size(Pos2::ZERO, panel.size()))
                    .translate(panel.min.to_vec2());
                if shown
                    && self.badge_slide >= 0.99
                    && !self.map_playing
                    && (badge.contains(p)
                        || self.open[i] && (panel.contains(p) || bridge.contains(p))
                        || self.fade[i] > 0. && revealed.contains(p))
                {
                    self.open[i] = true;
                    self.hover[i] = Instant::now()
                } else if self.hover[i].elapsed() > Duration::from_millis(180) {
                    self.open[i] = false
                }
                let target = if shown && self.open[i] && !self.settings && !self.map_playing {
                    1.
                } else {
                    0.
                };
                let direction = if target > 0. { 1. } else { -1. };
                self.fade[i] = (self.fade[i] + direction * dt / 0.28).clamp(0., 1.);
                // When a beatmap starts, the side badges and panels are hidden
                // completely so they never cover the gameplay area.
                if self.map_playing {
                    continue;
                }
                let name = if i == 0 {
                    "Glass Rust analytics badge"
                } else {
                    "Glass Rust maps badge"
                };
                ctx.show_viewport_immediate(
                    egui::ViewportId::from_hash_of(name),
                    viewport(name, animated_badge.min, animated_badge.size()),
                    |ctx, _| {
                        glass(
                            ctx,
                            self.prefs.opacity[i] / 100. * self.badge_slide,
                            &self.prefs.gameplay.glow.clone(),
                            |ui| {
                                ui.set_opacity(self.badge_slide);
                                ui.centered_and_justified(|ui| {
                                    ui.add(
                                        egui::Label::new(if self.prefs.badge_horizontal[i] {
                                            if i == 0 {
                                                tr("Аналитика")
                                            } else {
                                                tr("☁  Карты")
                                            }
                                        } else if i == 0 {
                                            tr("А\nН\nА\nЛ\nИ\nТ\nИ\nК\nА")
                                        } else {
                                            tr("☁\nК\nА\nР\nТ\nЫ")
                                        })
                                        .selectable(false),
                                    );
                                });
                            },
                        );
                    },
                );
                platform::nonactivating(name);
                if self.fade[i] > 0. && !self.settings {
                    let name = if i == 0 {
                        "Glass Rust analytics"
                    } else {
                        "Glass Rust library"
                    };
                    let target = panel;
                    let (transform, _) = panel_zoom(badge, panel, self.fade[i]);
                    ctx.show_viewport_immediate(
                        egui::ViewportId::from_hash_of(name),
                        viewport(name, target.min, target.size()),
                        |ctx, _| {
                            if i == 0 {
                                self.analytics_ui(ctx)
                            } else {
                                self.library_ui(ctx)
                            }
                            transform_menu(ctx, transform);
                        },
                    );
                    platform::nonactivating(name);
                }
            }
        }
        if self.settings && !self.map_playing {
            let pos = Pos2::new(
                self.screen.x + self.screen.width / 2. - 310.,
                self.screen.y + self.screen.height / 2. - 330.,
            );
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("settings"),
                viewport("Glass Rust settings", pos, Vec2::new(620., 660.)),
                |ctx, _| self.settings_ui(ctx),
            );
            if self.exit_requested {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                return;
            }
            platform::nonactivating("Glass Rust settings");
            if self.settings && self.settings_preview && matches!(self.settings_tab, 2..=5) {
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
                    matches!(self.settings_tab, 2 | 4 | 5),
                    matches!(self.settings_tab, 3 | 4 | 5),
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
        if self.search_edit {
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("search"),
                egui::ViewportBuilder::default()
                    .with_title(tr("Поиск карт osu!"))
                    .with_inner_size([430., 160.]),
                |ctx, _| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.heading(tr("Поиск карт"));
                        let query = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text(tr("Название, артист, ссылка или ID набора")),
                        );
                        if ui
                            .button(if catalog::set_id(&self.search).is_some() {
                                tr("Скачать карту")
                            } else {
                                tr("Найти карты")
                            })
                            .clicked()
                            || (query.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            self.search_catalog();
                        }
                        if let Some(id) = catalog::set_id(&self.search) {
                            if ui.button(tr("Передать скачанную карту в osu!")).clicked() {
                                self.import_downloaded_set(id);
                                self.search_edit = false;
                            }
                        }
                        ui.separator();
                        ui.small(tr("Поиск и загрузка работают без ключей: файлы отдаёт разрешённое зеркало hinai (mirror.hinamizawa.ai). Вход в аккаунт osu! нужен только для профиля."));
                        if !self.catalog_status.is_empty() {
                            ui.label(i18n::display(&self.catalog_status));
                        }
                        if ui.button(tr("Открыть каталог на сайте")).clicked() {
                            catalog(&self.search);
                        }
                    });
                    if ctx.input(|i| i.viewport().close_requested()) {
                        self.search_edit = false
                    }
                },
            );
        }
        if self.viewer.is_some() {
            let mut close = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("review"),
                egui::ViewportBuilder::default()
                    .with_title(tr("Glass / Просмотр повтора"))
                    .with_inner_size([1050., 680.])
                    .with_min_inner_size([800., 560.]),
                |ctx, _| {
                    if let Some(v) = &mut self.viewer {
                        v.ui(ctx)
                    }
                    close = ctx.input(|i| i.viewport().close_requested());
                },
            );
            if close {
                self.viewer = None;
            }
        }
        platform::overlay_tick(self.map_playing);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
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
    fn repaint_interval_preserves_recording_and_reduces_idle_work() {
        assert_eq!(repaint_interval(true, true, true, true), 16);
        assert_eq!(repaint_interval(true, false, true, true), 33);
        assert_eq!(repaint_interval(true, false, false, true), 50);
        assert_eq!(repaint_interval(false, false, false, true), 16);
        assert_eq!(repaint_interval(false, false, false, false), 50);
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
        let (left, left_panel) = side_layout(screen, 0, 0., 50., false);
        assert_eq!(left.left(), 8.);
        assert_eq!(left.top(), 8. + (1440. - 214. - 58. - 16.) * 0.5);
        assert_eq!(left_panel.left(), left.right() + 3.);
        assert!(screen.contains_rect(left_panel));
        // The settings gear sits 10px below the Analytics button and stays on screen.
        assert!(left.bottom() + 10. + 44. <= screen.bottom());
        let (right, right_panel) = side_layout(screen, 1, 100., 50., false);
        assert_eq!(right.right(), screen.right() - 8.);
        assert_eq!(right.top(), 8. + (1440. - 214. - 16.) * 0.5);
        assert_eq!(right_panel.right(), right.left() - 3.);
        assert!(screen.contains_rect(right_panel));
        // Moving the Analytics button to the right half opens its panel leftwards.
        let (moved, moved_panel) = side_layout(screen, 0, 70., 20., false);
        assert!(moved.left() > screen.center().x);
        assert!(moved_panel.right() <= moved.left());
        assert!(screen.contains_rect(moved));
        assert!(screen.contains_rect(moved_panel));
        // Extreme values clamp to the edges on a small screen too.
        let small = Rect::from_min_size(Pos2::new(0., 0.), Vec2::new(640., 360.));
        for i in 0..2 {
            for (x, y) in [(0., 0.), (100., 100.), (-50., 150.)] {
                let (badge, panel) = side_layout(small, i, x, y, false);
                assert!(small.contains_rect(badge));
                assert!(small.contains_rect(panel));
            }
        }
        for i in 0..2 {
            for y in [0., 100.] {
                let (badge, panel) = side_layout(screen, i, 50., y, true);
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
            let (badge, panel) = side_layout(small, i, 50., 50., true);
            assert!(small.contains_rect(panel));
            assert!(!badge.intersects(panel));
        }
    }

    #[test]
    fn badges_slide_from_their_nearest_screen_edges() {
        let screen = Rect::from_min_size(Pos2::new(-1920., 0.), Vec2::new(1920., 1080.));
        for (index, x, y, horizontal, direction) in [
            (0, 0., 50., false, Vec2::new(-1., 0.)),
            (1, 100., 50., false, Vec2::new(1., 0.)),
            (0, 100., 50., false, Vec2::new(1., 0.)),
            (1, 0., 50., false, Vec2::new(-1., 0.)),
            (0, 50., 0., true, Vec2::new(0., -1.)),
            (1, 50., 100., true, Vec2::new(0., 1.)),
        ] {
            let (badge, _) = side_layout(screen, index, x, y, horizontal);
            let start = slide_offset(screen, badge, index, 0.);
            assert_eq!(start.normalized(), direction);
            assert!(!screen.intersects(badge.translate(start)));
            assert!(slide_offset(screen, badge, index, 0.5).length() < start.length());
            assert_eq!(slide_offset(screen, badge, index, 1.), Vec2::ZERO);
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
            for layer in [
                egui::LayerId::background(),
                egui::LayerId::new(egui::Order::Background, egui::Id::new("glass-gradient")),
            ] {
                ctx.layer_painter(layer)
                    .rect_filled(rect, 0, Color32::WHITE);
            }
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
