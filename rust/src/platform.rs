use std::{
    cell::RefCell,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT},
    Graphics::{
        Dwm::{
            DwmEnableBlurBehindWindow, DwmGetWindowAttribute, DwmSetWindowAttribute,
            DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
        },
        Gdi::{
            CreateRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromWindow, MONITORINFO,
            MONITOR_DEFAULTTONEAREST,
        },
    },
    System::Threading::{
        GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, SetPriorityClass,
        BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyNameTextW, MapVirtualKeyW},
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            EnumWindows, FindWindowExW, GetClassNameW, GetCursorPos, GetForegroundWindow,
            GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
            IsWindow, IsWindowVisible, SetForegroundWindow, SetWindowLongW, SetWindowPos,
            GWL_EXSTYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW,
        },
    },
};
#[derive(Clone, Copy, Debug)]
pub struct Screen {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Default for Screen {
    fn default() -> Self {
        Self {
            x: 0.,
            y: 0.,
            width: 1920.,
            height: 1080.,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Game {
    pub hwnd: usize,
    pub pid: u32,
    pub title: String,
    pub executable: Option<PathBuf>,
    pub rect: [i32; 4],
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
pub fn held(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

pub fn is_foreground(hwnd: usize) -> bool {
    unsafe { GetForegroundWindow() as usize == hwnd }
}
// Reduce only the focused osu! client, once on opening. Never read the desktop DC.
pub fn menu_background(game: &Game) -> Option<([i32; 4], eframe::egui::ColorImage)> {
    use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::GetClientRect};
    let hwnd = game.hwnd as HWND;
    if hwnd.is_null() || !is_foreground(game.hwnd) || !process_is_osu(game.pid) {
        return None;
    }
    let mut origin = POINT { x: 0, y: 0 };
    unsafe {
        let mut client: RECT = std::mem::zeroed();
        if GetClientRect(hwnd, &mut client) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
            return None;
        }
        let (width, height) = (client.right, client.bottom);
        if !(100..=16384).contains(&width) || !(100..=16384).contains(&height) {
            return None;
        }
        let (w, h) = ((width / 10).min(512), (height / 10).min(288));
        let mut pixels = vec![0u8; (4 * w * h) as usize];
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let src = GetDC(hwnd);
        if src.is_null() {
            return None;
        }
        let dc = CreateCompatibleDC(src);
        let bitmap = CreateCompatibleBitmap(src, w, h);
        let mut ok = false;
        if !dc.is_null() && !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            if !old.is_null() {
                SetStretchBltMode(dc, HALFTONE);
                SetBrushOrgEx(dc, 0, 0, null_mut());
                let copied = StretchBlt(dc, 0, 0, w, h, src, 0, 0, width, height, SRCCOPY);
                SelectObject(dc, old);
                ok = copied != 0
                    && GetDIBits(
                        dc,
                        bitmap,
                        0,
                        h as u32,
                        pixels.as_mut_ptr().cast(),
                        &mut info,
                        DIB_RGB_COLORS,
                    ) == h;
            }
        }
        if !dc.is_null() {
            DeleteDC(dc);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        ReleaseDC(hwnd, src);
        if !ok || !is_foreground(game.hwnd) {
            return None;
        }
        let rgb = image::RgbImage::from_fn(w as u32, h as u32, |x, y| {
            let i = (y as usize * w as usize + x as usize) * 4;
            image::Rgb([pixels[i + 2], pixels[i + 1], pixels[i]])
        });
        if !rgb.as_raw().iter().any(|&v| v > 8) {
            return None;
        }
        let blurred = image::imageops::blur(&rgb, 1.3);
        Some((
            [origin.x, origin.y, width, height],
            eframe::egui::ColorImage::from_rgb([w as usize, h as usize], blurred.as_raw()),
        ))
    }
}

pub fn cursor() -> [f32; 2] {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    [p.x as f32, p.y as f32]
}
pub fn key_name(vk: u32) -> String {
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5a).contains(&vk) {
        return char::from_u32(vk).unwrap_or('?').to_string();
    }
    unsafe {
        let scan = MapVirtualKeyW(vk, 4);
        let flags = ((scan & 255) << 16) | if scan & 0xff00 != 0 { 0x01000000 } else { 0 };
        let mut name = [0u16; 80];
        let n = GetKeyNameTextW(flags as i32, name.as_mut_ptr(), name.len() as i32);
        if n > 0 {
            return String::from_utf16_lossy(&name[..n as usize]);
        }
    }
    format!("VK {vk:02X}")
}
fn osu_title(title: &str) -> bool {
    title.to_lowercase().starts_with("osu!")
}
fn process_executable(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut path = [0u16; 32768];
        let mut size = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size);
        CloseHandle(process);
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&path[..size as usize])))
    }
}
fn window_game(hwnd: HWND) -> Option<Game> {
    if hwnd.is_null() {
        return None;
    }
    let title = window_title(hwnd);
    if title.is_empty() {
        return None;
    }
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let pid = window_pid(hwnd);
    thread_local! {
        static EXECUTABLE: RefCell<Option<(u32, PathBuf)>> = const { RefCell::new(None) };
    }
    let executable = EXECUTABLE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((cached_pid, path)) = cache.as_ref() {
            if *cached_pid == pid {
                return Some(path.clone());
            }
        }
        let path = process_executable(pid)?;
        *cache = Some((pid, path.clone()));
        Some(path)
    });
    Some(Game {
        hwnd: hwnd as usize,
        pid,
        title,
        executable,
        rect: [rect.left, rect.top, rect.right, rect.bottom],
    })
}
pub fn game() -> Option<Game> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() || !osu_title(&window_title(hwnd)) {
        return None;
    }
    window_game(hwnd)
}
pub(crate) fn process_is_osu(pid: u32) -> bool {
    process_executable(pid)
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().eq_ignore_ascii_case("osu!.exe"))
        })
        .unwrap_or(false)
}
/// Finds the osu! stable top-level window even when osu! is not in the
/// foreground (for example when another application covers it or it is
/// minimized). This lets the overlay follow the osu! window rather than
/// depending on which window currently has focus.
pub fn osu_window() -> Option<Game> {
    static CACHED: Mutex<Option<usize>> = Mutex::new(None);
    let mut cached = CACHED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(hwnd) = *cached {
        let h = hwnd as HWND;
        // Keep the cached window even if it was hidden (for example minimized
        // to tray); callers detect that through `minimized`/`window_visible`.
        if unsafe { IsWindow(h) != 0 } && osu_title(&window_title(h)) {
            if let Some(game) = window_game(h) {
                return Some(game);
            }
        }
        *cached = None;
    }
    struct Context {
        found: Option<HWND>,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> i32 {
        let context = &mut *(lparam as *mut Context);
        if IsWindowVisible(hwnd) == 0 || !osu_title(&window_title(hwnd)) {
            return 1;
        }
        let pid = window_pid(hwnd);
        if pid != 0 && pid != std::process::id() && process_is_osu(pid) {
            context.found = Some(hwnd);
            return 0;
        }
        1
    }
    let mut context = Context { found: None };
    unsafe {
        EnumWindows(Some(callback), (&mut context as *mut Context) as LPARAM);
    }
    let hwnd = context.found?;
    *cached = Some(hwnd as usize);
    window_game(hwnd)
}
/// Whether the given osu! window is currently minimized to the taskbar.
pub fn minimized(hwnd: usize) -> bool {
    unsafe { IsIconic(hwnd as HWND) != 0 }
}
/// Whether the given window is currently visible (not hidden to the tray).
pub fn window_visible(hwnd: usize) -> bool {
    unsafe { IsWindowVisible(hwnd as HWND) != 0 }
}
pub fn screen(hwnd: Option<usize>, scale: f32) -> Screen {
    unsafe {
        let monitor = MonitorFromWindow(
            hwnd.map(|h| h as HWND).unwrap_or(null_mut()),
            MONITOR_DEFAULTTONEAREST,
        );
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Screen::default();
        }
        let r = info.rcMonitor;
        let scale = scale.max(0.5);
        Screen {
            x: r.left as f32 / scale,
            y: r.top as f32 / scale,
            width: (r.right - r.left) as f32 / scale,
            height: (r.bottom - r.top) as f32 / scale,
        }
    }
}
// ---------------------------------------------------------------------------
// Discord-style topmost overlay management
//
// The overlay is drawn by separate layered windows of this process. To stay on
// top of fullscreen applications the way the Discord overlay does for
// borderless / fullscreen-optimized games, every overlay window is kept as a
// non-activating topmost tool window and continuously re-asserted at the top
// of the topmost z-order band whenever another always-on-top or fullscreen
// window would cover it.
// ---------------------------------------------------------------------------

/// Titles of the overlay viewports created by this application.
fn overlay_title(title: &str) -> bool {
    title.starts_with("Glass Rust ") || title.starts_with("OsuGlass gameplay ")
}

fn window_title(hwnd: HWND) -> String {
    unsafe {
        let mut title = [0u16; 1024];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        if n <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&title[..n as usize])
        }
    }
}

fn window_class(hwnd: HWND) -> String {
    unsafe {
        let mut class = [0u16; 128];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if n <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&class[..n as usize])
        }
    }
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

fn window_rect(hwnd: HWND) -> Option<[i32; 4]> {
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        (GetWindowRect(hwnd, &mut rect) != 0).then_some([
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
        ])
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    unsafe {
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        ) == 0
            && cloaked != 0
    }
}

fn rects_intersect(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// A window covers its monitor completely, i.e. it is shown fullscreen
/// (borderless fullscreen, fullscreen-optimized game or exclusive fullscreen).
fn rect_covers_monitor(rect: [i32; 4], monitor: [i32; 4]) -> bool {
    rect[0] <= monitor[0]
        && rect[1] <= monitor[1]
        && rect[2] >= monitor[2]
        && rect[3] >= monitor[3]
        && rect[2] - rect[0] >= monitor[2] - monitor[0]
        && rect[3] - rect[1] >= monitor[3] - monitor[1]
}

fn monitor_rect(hwnd: HWND) -> Option<[i32; 4]> {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let r = info.rcMonitor;
        Some([r.left, r.top, r.right, r.bottom])
    }
}

fn shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

fn fullscreen_candidate(hwnd: HWND) -> bool {
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || is_cloaked(hwnd) {
            return false;
        }
        let Some(rect) = window_rect(hwnd) else {
            return false;
        };
        if rect[2] - rect[0] < 200 || rect[3] - rect[1] < 200 {
            return false;
        }
        let Some(monitor) = monitor_rect(hwnd) else {
            return false;
        };
        rect_covers_monitor(rect, monitor) && !shell_class(&window_class(hwnd))
    }
}

/// Handle of the foreground window if it is shown fullscreen by any
/// application (not only osu!), so overlay panels can attach to the monitor
/// of that fullscreen application just like the Discord overlay does.
pub fn foreground_fullscreen() -> Option<usize> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || !fullscreen_candidate(hwnd) {
            return None;
        }
        Some(hwnd as usize)
    }
}

fn find_own_window(title: &str) -> HWND {
    let name = wide(title);
    let me = std::process::id();
    let mut after: HWND = null_mut();
    loop {
        let hwnd = unsafe { FindWindowExW(null_mut(), after, null(), name.as_ptr()) };
        if hwnd.is_null() {
            return null_mut();
        }
        if window_pid(hwnd) == me {
            return hwnd;
        }
        after = hwnd;
    }
}

const LIBRARY_WINDOW: &str = "Glass Rust library";
static LIBRARY_INPUT: AtomicBool = AtomicBool::new(false);
static LIBRARY_RETURN_FOCUS: AtomicUsize = AtomicUsize::new(0);

fn overlay_style(style: u32, accepts_keyboard: bool) -> u32 {
    let style = (style | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
    if accepts_keyboard {
        style & !WS_EX_NOACTIVATE
    } else {
        style | WS_EX_NOACTIVATE
    }
}

/// Permit ordinary Windows keyboard focus only during an explicit search-field edit.
pub fn set_library_input(active: bool) {
    if LIBRARY_INPUT.swap(active, Ordering::Relaxed) == active {
        return;
    }
    unsafe {
        let hwnd = find_own_window(LIBRARY_WINDOW);
        if active {
            let previous = GetForegroundWindow();
            LIBRARY_RETURN_FOCUS.store(
                if previous == hwnd {
                    0
                } else {
                    previous as usize
                },
                Ordering::Relaxed,
            );
            if !hwnd.is_null() {
                nonactivating(LIBRARY_WINDOW);
                SetForegroundWindow(hwnd);
            }
        } else {
            let previous = LIBRARY_RETURN_FOCUS.swap(0, Ordering::Relaxed) as HWND;
            if !hwnd.is_null() {
                nonactivating(LIBRARY_WINDOW);
                if !previous.is_null()
                    && GetForegroundWindow() == hwnd
                    && IsWindow(previous) != 0
                    && IsWindowVisible(previous) != 0
                {
                    SetForegroundWindow(previous);
                }
            }
        }
    }
}

/// Adds the non-activating tool-window styles used by all overlay windows.
/// Returns `true` when the window style had to be changed.
unsafe fn ensure_overlay_style(hwnd: HWND) -> bool {
    let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let accepts_keyboard =
        LIBRARY_INPUT.load(Ordering::Relaxed) && window_title(hwnd) == LIBRARY_WINDOW;
    let wanted = overlay_style(style, accepts_keyboard);
    if wanted == style {
        return false;
    }
    SetWindowLongW(hwnd, GWL_EXSTYLE, wanted as i32);
    true
}

/// Makes one of this application's overlay viewports a non-activating
/// topmost overlay window. Unlike the previous implementation it only touches
/// windows created by the current process, so several OsuGlass instances
/// cannot restyle each other.
pub fn nonactivating(title: &str) {
    unsafe {
        let hwnd = find_own_window(title);
        if hwnd.is_null() {
            return;
        }
        let changed = ensure_overlay_style(hwnd);
        if changed {
            configure_transparency(hwnd);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        }
    }
}

pub fn behind_panels(title: &str) {
    nonactivating(title);
    let background = find_own_window(title);
    let gear = find_own_window("Glass Rust settings badge");
    if !background.is_null() && !gear.is_null() {
        unsafe {
            SetWindowPos(
                background,
                gear,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

unsafe extern "system" fn collect_visible_windows(hwnd: HWND, lparam: LPARAM) -> i32 {
    let windows = &mut *(lparam as *mut Vec<HWND>);
    if IsWindowVisible(hwnd) != 0 {
        windows.push(hwnd);
    }
    1
}

fn reinforce_overlays() {
    let me = std::process::id();
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect_visible_windows),
            (&mut windows as *mut Vec<HWND>) as LPARAM,
        );
    }
    let mut ours: Vec<(HWND, [i32; 4])> = Vec::new();
    let mut style_changed = false;
    for &hwnd in &windows {
        if window_pid(hwnd) != me || !overlay_title(&window_title(hwnd)) {
            continue;
        }
        let Some(rect) = window_rect(hwnd) else {
            continue;
        };
        if unsafe { ensure_overlay_style(hwnd) } {
            style_changed = true;
        }
        ours.push((hwnd, rect));
    }
    if ours.is_empty() {
        return;
    }

    // Walk the z-order from top to bottom. A foreign visible window that sits
    // above one of our overlays and intersects it means the overlay is buried
    // (for example under a topmost fullscreen application or another overlay).
    let mut blocked = style_changed;
    let mut foreign: Vec<(HWND, [i32; 4])> = Vec::new();
    'windows: for &hwnd in &windows {
        let pid = window_pid(hwnd);
        if pid == me {
            if overlay_title(&window_title(hwnd)) {
                if let Some((_, rect)) = ours.iter().find(|(h, _)| *h == hwnd) {
                    for &(other, other_rect) in &foreign {
                        if rects_intersect(other_rect, *rect) && !is_cloaked(other) {
                            blocked = true;
                            break 'windows;
                        }
                    }
                }
            }
            continue;
        }
        // Modal dialogs and popup menus (file picker, tray menu) must never be
        // covered by the overlay.
        let class = window_class(hwnd);
        if matches!(class.as_str(), "#32770" | "#32768") {
            continue;
        }
        if let Some(rect) = window_rect(hwnd) {
            if rect[2] > rect[0] && rect[3] > rect[1] {
                foreign.push((hwnd, rect));
            }
        }
    }
    if !blocked {
        return;
    }

    let flags = SWP_NOMOVE
        | SWP_NOSIZE
        | SWP_NOACTIVATE
        | SWP_NOOWNERZORDER
        | SWP_NOSENDCHANGING
        | if style_changed { SWP_FRAMECHANGED } else { 0 };
    // Raise in reverse order so the existing relative stacking between our own
    // viewports (controller, badges, panels) is preserved.
    for (hwnd, _) in ours.iter().rev() {
        unsafe {
            SetWindowPos(*hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
        }
    }
}

/// Called once per frame from the UI loop. Re-checks the overlay z-order
/// immediately when the foreground window changes and otherwise a few times
/// per second, which keeps the overlay above fullscreen and always-on-top
/// applications without wasting CPU.
pub fn overlay_tick(playing: bool) {
    static LAST: Mutex<Option<(Instant, isize)>> = Mutex::new(None);
    let foreground = unsafe { GetForegroundWindow() as isize };
    let now = Instant::now();
    let run = {
        let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match *last {
            Some((at, previous))
                if previous == foreground
                    && now.duration_since(at)
                        < Duration::from_millis(if playing { 500 } else { 100 }) =>
            {
                false
            }
            _ => {
                *last = Some((now, foreground));
                true
            }
        }
    };
    if run {
        reinforce_overlays();
    }
}

pub fn gameplay_priority(playing: bool) {
    unsafe {
        SetPriorityClass(
            GetCurrentProcess(),
            if playing {
                BELOW_NORMAL_PRIORITY_CLASS
            } else {
                NORMAL_PRIORITY_CLASS
            },
        );
    }
}

fn configure_transparency(hwnd: HWND) {
    unsafe {
        // Let the compositor use the rendered alpha instead of a binary GDI window region.
        let region = CreateRectRgn(0, 0, -1, -1);
        let blur = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: 1,
            hRgnBlur: region,
            fTransitionOnMaximized: 0,
        };
        DwmEnableBlurBehindWindow(hwnd, &blur);
        DeleteObject(region);
        let corner = DWMWCP_DONOTROUND;
        let border = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&corner as *const i32).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&border as *const u32).cast(),
            std::mem::size_of_val(&border) as u32,
        );
    }
}

pub fn open(target: &str) -> bool {
    unsafe {
        let operation = wide("open");
        let target = wide(target);
        ShellExecuteW(
            null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            1,
        ) as isize
            > 32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Graphics::Gdi::{CreateRectRgn, DeleteObject, GetWindowRgn},
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
    };
    #[test]
    fn search_input_can_activate_only_its_tool_window() {
        let original = WS_EX_APPWINDOW | WS_EX_NOACTIVATE;
        let active = overlay_style(original, true);
        assert_eq!(active & WS_EX_NOACTIVATE, 0);
        assert_ne!(active & WS_EX_TOOLWINDOW, 0);
        assert_eq!(active & WS_EX_APPWINDOW, 0);
        let inactive = overlay_style(active, false);
        assert_ne!(inactive & WS_EX_NOACTIVATE, 0);
        assert_ne!(inactive & WS_EX_TOOLWINDOW, 0);
    }

    #[test]
    fn overlay_titles_fullscreen_bounds_and_styles_are_classified() {
        for title in [
            "Glass Rust settings badge",
            "Glass Rust analytics badge",
            "Glass Rust maps badge",
            "Glass Rust analytics",
            "Glass Rust library",
            "Glass Rust settings",
            "OsuGlass gameplay title",
            "OsuGlass gameplay visualizer",
        ] {
            assert!(overlay_title(title), "{title} should be an overlay");
        }
        for title in [
            "Glass / osu! Rust",
            "Glass / Просмотр повтора",
            "OsuGlass — вход в osu!",
            "Поиск карт osu!",
            "osu!",
            "",
        ] {
            assert!(!overlay_title(title), "{title} should not be an overlay");
        }
        assert!(rects_intersect([0, 0, 100, 100], [50, 50, 150, 150]));
        assert!(!rects_intersect([0, 0, 100, 100], [100, 0, 200, 100]));
        assert!(rect_covers_monitor([0, 0, 1920, 1080], [0, 0, 1920, 1080]));
        assert!(rect_covers_monitor(
            [-1920, 0, 0, 1080],
            [-1920, 0, 0, 1080]
        ));
        assert!(rect_covers_monitor(
            [-8, -1, 1928, 1081],
            [0, 0, 1920, 1080]
        ));
        assert!(!rect_covers_monitor(
            [100, 0, 1920, 1080],
            [0, 0, 1920, 1080]
        ));
        assert!(!rect_covers_monitor([0, 0, 1920, 1000], [0, 0, 1920, 1080]));

        unsafe {
            let class = wide("STATIC");
            let title = wide("Overlay style test");
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                54,
                214,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!hwnd.is_null());
            assert!(ensure_overlay_style(hwnd));
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            assert_ne!(style & WS_EX_NOACTIVATE, 0);
            assert_ne!(style & WS_EX_TOOLWINDOW, 0);
            assert_eq!(style & WS_EX_APPWINDOW, 0);
            assert!(!ensure_overlay_style(hwnd), "second pass must be a no-op");
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn osu_window_title_and_minimized_state_are_detected() {
        assert!(osu_title("osu!"));
        assert!(osu_title("osu!  - Artist - Song [Diff]"));
        assert!(osu_title("OSU!stable"));
        assert!(!osu_title("Glass Rust settings badge"));
        assert!(!osu_title("Поиск карт osu!"));
        assert!(!osu_title(""));
        unsafe {
            let class = wide("STATIC");
            let title = wide("osu window probe");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                320,
                180,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!hwnd.is_null());
            assert!(!minimized(hwnd as usize));
            assert!(!window_visible(hwnd as usize));
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn transparency_does_not_use_hard_window_mask() {
        unsafe {
            let class = wide("STATIC");
            let title = wide("Glass alpha test");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                54,
                214,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!hwnd.is_null());
            configure_transparency(hwnd);
            let region = CreateRectRgn(0, 0, 0, 0);
            assert_eq!(GetWindowRgn(hwnd, region), 0);
            DeleteObject(region);
            DestroyWindow(hwnd);
        }
    }
}
