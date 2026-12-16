//! Application shell: routing, top bar, sidebar, overlays, keyboard shortcuts.
use super::pages::*;
use crate::i18n::{t, tf};
use super::*;
use crate::api::innertube;
use crate::api::{auth, types::{PlaylistItem, VideoItem}};
use crate::player::controller::{KeyboardFeedback, Player, new_tab_player, player, set_active_player, tab_players};
use crate::player::view::PlayerView;
use crate::store;
use gpui_kit::component::input::{Input, InputEvent, InputState};

// ───────────────────────── routes ─────────────────────────

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Route {
    Home,
    Explore(usize),
    Shorts(Option<String>),
    Subscriptions,
    Channels,
    History,
    Library,
    LocalPlaylist(i64),
    Playlist(String),
    Search(String),
    Channel(String),
    Watch { id: String, playlist: Option<String>, start: Option<f64> },
    Settings,
    Downloads,
}

impl Route {
    fn title(&self) -> String {
        match self {
            Route::Home => t("Home").into(),
            Route::Explore(i) => innertube::EXPLORE.get(*i).map(|e| t(e.0).to_string()).unwrap_or_default(),
            Route::Shorts(_) => "Shorts".into(),
            Route::Subscriptions => t("Subscriptions").into(),
            Route::Channels => t("Channels").into(),
            Route::History => t("History").into(),
            Route::Library => t("Playlists").into(),
            Route::LocalPlaylist(_) | Route::Playlist(_) => t("Playlist").into(),
            Route::Search(q) => q.clone(),
            Route::Channel(_) => t("Channel").into(),
            Route::Watch { .. } => t("Watch").into(),
            Route::Settings => t("Settings").into(),
            Route::Downloads => t("Downloads").into(),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct UiState {
    pub fullscreen: bool,
    /// the Shorts page is showing
    pub shorts: bool,
    /// fullscreen layout inside the window, without OS fullscreen
    pub windowed: bool,
    pub sidebar_open: bool,
    pub tab_bar_open: bool,
    /// the menu drawer is open over the page (the player dims under its scrim)
    pub drawer_open: bool,
    /// the collapsed sidebar is expanded because the pointer is over it
    pub sidebar_hover: bool,
    /// the watch page is in its idle immersive layout (chrome hidden)
    pub idle_immersive: bool,
    /// the auto-hide left panel overlay is logically present (hovered)
    pub panel_overlay: bool,
    /// visible width of the left panel overlay (px, logical), 0 when hidden
    pub panel_overlay_width: f32,
    /// generation counter cancelling stale auto-hide timers
    pub panel_hide_gen: u64,
    /// the topbar overlay (over a playing-full video) is currently shown
    pub topbar_overlay: bool,
    /// generation counter cancelling stale topbar-overlay timers
    pub topbar_hide_gen: u64,
    /// pointer is currently over the topbar overlay zone (hover state,
    /// distinct from the shown state used for the slide)
    pub topbar_hovered: bool,
    /// last pointer x over the auto-hide zone (exit direction for the delay)
    pub panel_last_x: f32,
    /// last pointer position seen anywhere in the window (capture-phase
    /// tracking while an overlay is shown) and when it was seen; the
    /// overlay watchdog uses these to recover from a missed hover-out
    pub panel_pointer: Point<Pixels>,
    pub panel_pointer_at: Option<std::time::Instant>,
    /// the whole left panel is hidden (the panel button's show/hide state;
    /// panel_mode in Settings only picks docked vs auto-hide behaviour)
    pub panel_hidden: bool,
    pub content_width: Pixels,
    pub viewport: Size<Pixels>,
}
impl Global for UiState {}

/// Press/drag state of the topbar wordmark: a plain click navigates, a drag
/// past a few pixels moves the window instead.
#[derive(Clone, Copy, Default, PartialEq)]
enum LogoDrag {
    #[default]
    Idle,
    Pressed(Point<Pixels>),
    Moving,
}

/// One critically damped spring advance (response ≈230 ms): semi-implicit
/// Euler substepped to ≤8 ms for stability at any frame dt. Critical
/// damping reaches the target monotonically — no overshoot to jostle
/// against the sibling overlay. Reversing the target mid-flight preserves
/// position and velocity, so the slide redirects instead of restarting.
fn spring_step(mut pos: f32, mut vel: f32, target: f32, dt: f32) -> (f32, f32) {
    const OMEGA: f32 = 27.0;
    let steps = ((dt / 0.008).ceil() as u32).max(1);
    let h = dt / steps as f32;
    for _ in 0..steps {
        let a = OMEGA * OMEGA * (target - pos) - 2.0 * OMEGA * vel;
        vel += a * h;
        pos += vel * h;
    }
    (pos, vel)
}

/// Whether the pointer has demonstrably left an overlay zone long enough
/// that a missed hover-out must be assumed: the normal hide grace is at
/// most 850 ms, so past 900 ms of stillness outside the zone no hide
/// timer is coming.
fn pointer_gone(pos: Point<Pixels>, zone_w: f32, top: f32, stale: std::time::Duration) -> bool {
    stale > std::time::Duration::from_millis(900) && (f32::from(pos.x) > zone_w || f32::from(pos.y) < top)
}

/// Drag state for reordering base tabs in the panel by dragging a row.
#[derive(Clone, Copy, Default)]
struct PanelTabDrag {
    id: Option<u64>,
    start_y: f32,
    cur_y: f32,
    moved: bool,
}

const COLLAPSED_SIDEBAR_WIDTH: f32 = 88.0;
/// youtube.com's menu breakpoints: narrower than the first, the menu shrinks to the rail;
/// narrower than the second it is hidden. Either way the menu button then slides the
/// full menu over the page, as it does on watch pages.
const RAIL_BELOW: f32 = 1000.0;
const NO_SIDEBAR_BELOW: f32 = 800.0;
pub const TAB_BAR_HEIGHT: f32 = 38.0;

pub struct AppHandle(pub WeakEntity<AppView>);
impl Global for AppHandle {}

pub(crate) fn shortcut_key(key: &str) -> &str {
    // Match the US key positions when the platform reports Russian characters.
    match key {
        "ф" | "Ф" => "a",
        "и" | "И" => "b",
        "с" | "С" => "c",
        "в" | "В" => "d",
        "у" | "У" => "e",
        "а" | "А" => "f",
        "п" | "П" => "g",
        "р" | "Р" => "h",
        "ш" | "Ш" => "i",
        "о" | "О" => "j",
        "л" | "Л" => "k",
        "д" | "Д" => "l",
        "ь" | "Ь" => "m",
        "т" | "Т" => "n",
        "щ" | "Щ" => "o",
        "з" | "З" => "p",
        "й" | "Й" => "q",
        "к" | "К" => "r",
        "ы" | "Ы" => "s",
        "е" | "Е" => "t",
        "г" | "Г" => "u",
        "м" | "М" => "v",
        "ц" | "Ц" => "w",
        "ч" | "Ч" => "x",
        "н" | "Н" => "y",
        "я" | "Я" => "z",
        "б" => ",",
        "Б" => "<",
        "ю" => ".",
        "Ю" => ">",
        "э" => "'",
        "Э" => "\"",
        _ => key,
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::{AppView, Route, shortcut_key};

    #[::core::prelude::v1::test]
    fn accepts_russian_shortcut_keys() {
        assert_eq!(shortcut_key("л"), "k");
        assert_eq!(shortcut_key("Ш"), "i");
        assert_eq!(shortcut_key("е"), "t");
        assert_eq!(shortcut_key("б"), ",");
        assert_eq!(shortcut_key("Ю"), ">");
        assert_eq!(shortcut_key("э"), "'");
        assert_eq!(shortcut_key("left"), "left");
        assert_eq!(shortcut_key("m"), "m");
    }

    #[::core::prelude::v1::test]
    fn tab_route_identity_ignores_watch_start() {
        let a = Route::Watch { id: "dQw4w9WgXcQ".into(), playlist: None, start: Some(12.) };
        let b = Route::Watch { id: "dQw4w9WgXcQ".into(), playlist: None, start: None };
        let other_playlist = Route::Watch { id: "dQw4w9WgXcQ".into(), playlist: Some("PL1".into()), start: None };
        let other_video = Route::Watch { id: "aqz-KE-bpKQ".into(), playlist: None, start: None };
        assert!(AppView::same_tab_route(&a, &b));
        assert!(!AppView::same_tab_route(&a, &other_playlist));
        assert!(!AppView::same_tab_route(&a, &other_video));
        assert!(AppView::same_tab_route(&Route::Home, &Route::Home));
        assert!(!AppView::same_tab_route(&Route::Home, &Route::Subscriptions));
        assert!(AppView::same_tab_route(&Route::Channel("UCx".into()), &Route::Channel("UCx".into())));
    }
}

/// The page a YouTube (or `streamtube:`) link opens, if it's one we understand.
pub fn route_from_link(arg: &str) -> Option<Route> {
    let arg = crate::links::normalize(arg);
    let search_arg = arg
        .contains("/results?")
        .then(|| arg.split(['?', '&']).find_map(|kv| kv.strip_prefix("search_query=")))
        .flatten()
        .map(|q| crate::api::http::urldecode(&q.replace('+', " ")))
        .filter(|q| !q.trim().is_empty());
    let param = |key: &str| {
        arg.split(['?', '&', '#']).skip(1).find_map(|kv| kv.strip_prefix(key).and_then(|v| v.strip_prefix('='))).map(str::to_string)
    };
    // Path-only pages a browser would open for a YouTube link: the home page,
    // the subscription/history/library feeds and the Shorts index. Only for
    // real URLs (`://` present) so a bare word or an empty launch argument
    // still yields no route and the configured start page wins.
    let path = arg.split_once("://").map(|(_, after)| {
        let p = after.split_once('/').map(|(_, p)| format!("/{p}")).unwrap_or_else(|| "/".to_string());
        p.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').to_string()
    });
    search_arg.map(Route::Search).or_else(|| match path.as_deref() {
        Some("/feed/subscriptions") => Some(Route::Subscriptions),
        Some("/feed/history") => Some(Route::History),
        Some("/feed/library") => Some(Route::Library),
        _ => None,
    }).or_else(|| {
        innertube::parse_youtube_url(&arg).map(|r| match r {
            // a shared position (t=90, t=1m30s) and the playlist it's played from
            innertube::ResolvedUrl::Video(id) => Route::Watch {
                id,
                playlist: param("list").filter(|l| !l.is_empty()),
                start: param("t").or_else(|| param("start")).and_then(|t| parse_link_time(&t)).filter(|t| *t > 0.0),
            },
            innertube::ResolvedUrl::Channel(id) => Route::Channel(id),
            innertube::ResolvedUrl::Playlist(id) => Route::Playlist(id),
        })
    }).or_else(|| match path.as_deref() {
        Some("") => Some(Route::Home),
        Some("/shorts") => Some(Route::Shorts(None)),
        _ => None,
    })
}

/// "90", "90s", "1m30s" or "1h2m3s" in seconds.
fn parse_link_time(t: &str) -> Option<f64> {
    if let Ok(s) = t.trim_end_matches('s').parse::<f64>() {
        return Some(s);
    }
    let (mut total, mut num) = (0.0, String::new());
    for c in t.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            let n: f64 = num.parse().ok()?;
            num.clear();
            total += n * match c {
                'h' => 3600.0,
                'm' => 60.0,
                's' => 1.0,
                _ => return None,
            };
        }
    }
    (num.is_empty()).then_some(total)
}

#[cfg(test)]
mod link_tests {
    use super::{Route, parse_link_time, route_from_link};

    #[test]
    fn links_keep_time_and_playlist() {
        let r = route_from_link("streamtube://open?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ%26t%3D1m30s%26list%3DPL123");
        assert!(matches!(r, Some(Route::Watch { ref id, playlist: Some(ref l), start: Some(s) }) if id == "dQw4w9WgXcQ" && l == "PL123" && s == 90.0), "{r:?}");
        let r = route_from_link("https://youtu.be/dQw4w9WgXcQ?t=42");
        assert!(matches!(r, Some(Route::Watch { start: Some(s), playlist: None, .. }) if s == 42.0), "{r:?}");
        let r = route_from_link("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(matches!(r, Some(Route::Watch { start: None, playlist: None, .. })), "{r:?}");
        assert_eq!(parse_link_time("1h2m3s"), Some(3723.0));
        assert_eq!(parse_link_time("abc"), None);
    }

    #[test]
    fn feed_and_home_links_open_their_pages() {
        assert!(matches!(route_from_link("https://www.youtube.com/"), Some(Route::Home)));
        assert!(matches!(route_from_link("https://www.youtube.com"), Some(Route::Home)));
        assert!(matches!(route_from_link("streamtube://open?url=https%3A%2F%2Fwww.youtube.com%2Ffeed%2Fsubscriptions"), Some(Route::Subscriptions)));
        assert!(matches!(route_from_link("https://www.youtube.com/feed/history"), Some(Route::History)));
        assert!(matches!(route_from_link("https://www.youtube.com/feed/library"), Some(Route::Library)));
        assert!(matches!(route_from_link("https://www.youtube.com/shorts"), Some(Route::Shorts(None))));
        assert!(matches!(route_from_link("https://www.youtube.com/shorts/"), Some(Route::Shorts(None))));
        // no link (or not a URL) means no route: the configured start page wins
        assert_eq!(route_from_link(""), None);
        assert_eq!(route_from_link("subscriptions"), None);
    }
}

#[cfg(test)]
mod miniplayer_tests {
    use super::{Route, stop_on_leave_needed, stops_closed_tab, stops_instead_of_miniplayer};

    #[test]
    fn leaving_a_video_stops_only_when_the_miniplayer_is_off() {
        let watch = Route::Watch { id: "video".into(), playlist: None, start: None };
        let shorts = Route::Shorts(None);
        assert!(!stops_instead_of_miniplayer(true, &watch, &Route::Home));
        assert!(stops_instead_of_miniplayer(false, &watch, &Route::Home));
        assert!(!stops_instead_of_miniplayer(false, &watch, &watch));
        assert!(!stops_instead_of_miniplayer(false, &watch, &shorts));
        assert!(!stops_instead_of_miniplayer(false, &Route::Home, &Route::Home));
    }

    #[test]
    fn explicit_miniplayer_pip_and_music_keep_playing() {
        let watch = Route::Watch { id: "video".into(), playlist: None, start: None };
        assert!(stop_on_leave_needed(false, false, false, false, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(false, true, false, false, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(false, false, true, false, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(false, false, false, true, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(true, false, false, false, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(false, false, false, false, &watch, &watch));
    }

    #[test]
    fn closing_a_background_video_tab_stops_only_the_shared_video() {
        let watch = Route::Watch { id: "video".into(), playlist: None, start: None };
        assert!(stops_closed_tab(false, &Route::Home, Some("video"), Some("video")));
        assert!(!stops_closed_tab(true, &Route::Home, Some("video"), Some("video")));
        assert!(!stops_closed_tab(false, &watch, Some("video"), Some("video")));
        assert!(!stops_closed_tab(false, &Route::Home, Some("video"), Some("other")));
        assert!(!stops_closed_tab(false, &Route::Home, None, Some("video")));
    }

    #[test]
    fn forward_from_a_video_uses_the_same_stop_rule() {
        let watch = Route::Watch { id: "video".into(), playlist: None, start: None };
        assert!(stop_on_leave_needed(false, false, false, false, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(true, false, false, false, &watch, &Route::Home));
        assert!(!stop_on_leave_needed(false, false, false, false, &Route::Home, &watch));
    }
}

pub fn navigate(route: Route, window: &mut Window, cx: &mut App) {
    // Ctrl+click (Cmd+click) on any card or link opens it in a new tab, like a browser
    if window.modifiers().secondary(cx) {
        open_in_new_tab(route, false, window, cx);
        return;
    }
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.go(route, window, cx));
    }
}

/// Opens a page in a new tab, in the background unless `switch` is set.
/// youtube.com stops a Short when you leave the Shorts page (for anything but a
/// video): it doesn't play on in the mini player.
fn pause_short_on_leave(old: &Route, new: &Route, cx: &mut App) {
    if matches!(old, Route::Shorts(_)) && !matches!(new, Route::Shorts(_) | Route::Watch { .. }) {
        player(cx).update(cx, |p, cx| {
            if p.video.as_ref().is_some_and(|v| v.is_short) && !p.paused {
                p.set_paused(true, cx);
                cx.notify();
            }
        });
    }
}

/// Whether leaving `from` for `to` stops the video instead of keeping it in the
/// mini player (#282).
fn stops_instead_of_miniplayer(miniplayer: bool, from: &Route, to: &Route) -> bool {
    !miniplayer && matches!(from, Route::Watch { .. }) && !matches!(to, Route::Watch { .. } | Route::Shorts(_))
}

/// The explicit Miniplayer action and an open PiP window are requests to keep
/// the video, so automatic navigation must not undo them. Music mode replaces
/// the mini player with its own bar and keeps playing too.
fn stop_on_leave_needed(miniplayer: bool, explicit: bool, pip: bool, music: bool, from: &Route, to: &Route) -> bool {
    !explicit && !pip && !music && stops_instead_of_miniplayer(miniplayer, from, to)
}

/// Closing a tab stops its video only when that tab owns the video the shared
/// player is showing and no video page is on screen (a neighbouring watch tab
/// keeps its own video).
fn stops_closed_tab(miniplayer: bool, active: &Route, closed_video: Option<&str>, playing: Option<&str>) -> bool {
    !miniplayer
        && !matches!(active, Route::Watch { .. } | Route::Shorts(_))
        && closed_video.is_some()
        && closed_video == playing
}

/// Whether the watch page for `video_id` is the page on screen (not one kept in
/// the back history while the video plays in the mini player).
pub(crate) fn showing_watch_page(video_id: &str, cx: &App) -> bool {
    cx.try_global::<AppHandle>()
        .and_then(|h| h.0.upgrade())
        .is_some_and(|app| matches!(&app.read(cx).route, Route::Watch { id, .. } if id == video_id))
}

/// Video and channel titles seen this session, by id, for tab labels.
static KNOWN_TITLES: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn remember_title(id: &str, title: &str) {
    if id.is_empty() || title.trim().is_empty() {
        return;
    }
    let mut titles = KNOWN_TITLES.lock();
    if titles.get(id).map(String::as_str) != Some(title) {
        titles.insert(id.to_owned(), title.to_owned());
    }
}

fn known_title(id: &str) -> Option<String> {
    KNOWN_TITLES.lock().get(id).cloned()
}

/// Starts moving the mini player from a press on its video, once the pointer has
/// moved (the window-wide drag layer follows the pointer from there). Before, only
/// the title strip under the video could be dragged.
pub(crate) fn begin_mini_drag(start: Point<Pixels>, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| {
            if a.mini_drag.is_none() {
                let (right, bottom, w) = a.mini_geom;
                a.mini_drag = Some(MiniDrag { resize: false, start, right, bottom, w, moved: true, from_video: true });
                cx.notify();
            }
        });
    }
}

pub fn open_in_new_tab(route: Route, switch: bool, window: &mut Window, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.new_tab(route, switch, window, cx));
    }
}

pub fn go_back(window: &mut Window, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.back(window, cx));
    }
}

/// Leaves the watch page while keeping playback (mini player).
pub fn go_back_keep_playing(window: &mut Window, cx: &mut App) {
    exit_fullscreen(window, cx);
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.leave_to_mini_player(window, cx));
    }
}

pub fn toggle_fullscreen(window: &mut Window, cx: &mut App) {
    window.toggle_fullscreen();
    let ui = cx.global_mut::<UiState>();
    if ui.windowed {
        // windowed fullscreen -> real fullscreen, the layout stays the same
        ui.windowed = false;
    } else {
        ui.fullscreen = !ui.fullscreen;
    }
    cx.refresh_windows();
}

/// Puts this process's main window above (or back below) other windows.
/// GPUI has no always-on-top API in this build, so on Windows the window
/// is found by enumerating our own top-level windows and picking the
/// largest visible non-tool one (tool windows are popups like PiP, which
/// is topmost on its own; dialogs are smaller). Other platforms: no-op.
fn set_main_window_on_top(on: bool) -> bool {
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn EnumWindows(cb: Option<unsafe extern "system" fn(isize, isize) -> i32>, lparam: isize) -> i32;
            fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
            fn IsWindowVisible(hwnd: isize) -> i32;
            fn GetWindowLongPtrW(hwnd: isize, idx: i32) -> isize;
            fn GetWindowRect(hwnd: isize, rect: *mut RECT) -> i32;
            fn GetWindowTextW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
            fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        }
        #[repr(C)]
        struct RECT {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }
        static FOUND: AtomicIsize = AtomicIsize::new(0);
        static FOUND_AREA: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn find_cb(hwnd: isize, _lparam: isize) -> i32 {
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid != std::process::id() {
                return 1;
            }
            // The main window carries "<page> - BetterTube" as its title:
            // prefer it outright (even tray-hidden, where applicable
            // becomes false rather than restyling some other window)
            let mut title_buf = [0u16; 128];
            let title_len = unsafe { GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32) };
            if title_len > 0 {
                let title = String::from_utf16_lossy(&title_buf[..title_len as usize]);
                if title.contains("BetterTube") || title.contains("Stream Tube") {
                    if unsafe { IsWindowVisible(hwnd) } != 0 {
                        FOUND.store(hwnd, Ordering::SeqCst);
                    }
                    return 0;
                }
            }
            if unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            const GWL_EXSTYLE: i32 = -20;
            const WS_EX_TOOLWINDOW: isize = 0x80;
            if unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_TOOLWINDOW != 0 {
                return 1;
            }
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
                return 1;
            }
            let area = ((r.right - r.left).max(0) as usize).saturating_mul((r.bottom - r.top).max(0) as usize);
            if area > FOUND_AREA.load(Ordering::SeqCst) {
                FOUND_AREA.store(area, Ordering::SeqCst);
                FOUND.store(hwnd, Ordering::SeqCst);
            }
            1
        }
        FOUND.store(0, Ordering::SeqCst);
        FOUND_AREA.store(0, Ordering::SeqCst);
        unsafe { EnumWindows(Some(find_cb), 0) };
        let hwnd = FOUND.load(Ordering::SeqCst);
        if hwnd != 0 {
            const HWND_TOPMOST: isize = -1;
            const HWND_NOTOPMOST: isize = -2;
            const SWP_NOMOVE: u32 = 0x0002;
            const SWP_NOSIZE: u32 = 0x0001;
            const SWP_NOACTIVATE: u32 = 0x0010;
            (unsafe {
                SetWindowPos(
                    hwnd,
                    if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            }) != 0
        } else {
            false
        }
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        false
    }
}

pub fn toggle_theater_mode(cx: &mut App) {
    store::update_settings(|settings| settings.theater_mode = !settings.theater_mode);
    cx.refresh_windows();
}

/// The player fills the whole window (no top bar, sidebar or page) without going
/// to OS fullscreen, like the "Windowed FullScreen" browser extension.
pub fn toggle_windowed_fullscreen(window: &mut Window, cx: &mut App) {
    let ui = cx.global_mut::<UiState>();
    if ui.windowed {
        ui.windowed = false;
        ui.fullscreen = false;
    } else if ui.fullscreen {
        // real fullscreen -> windowed fullscreen
        window.toggle_fullscreen();
        ui.windowed = true;
    } else {
        ui.fullscreen = true;
        ui.windowed = true;
    }
    cx.refresh_windows();
}

/// Like `toggle_windowed_fullscreen`, but without a Window handle.
/// Safe for the normal/windowed cases (no OS fullscreen transition needed).
pub fn toggle_windowed_fullscreen_flags(cx: &mut App) {
    let ui = cx.global_mut::<UiState>();
    if ui.windowed {
        ui.windowed = false;
        ui.fullscreen = false;
    } else if ui.fullscreen {
        // real OS fullscreen -> keep fullscreen flag but mark windowed; best-effort without window
        ui.windowed = true;
    } else {
        ui.fullscreen = true;
        ui.windowed = true;
    }
    cx.refresh_windows();
}

/// Leaves either kind of fullscreen.
pub fn exit_fullscreen(window: &mut Window, cx: &mut App) {
    let ui = cx.global_mut::<UiState>();
    if ui.windowed {
        ui.windowed = false;
        ui.fullscreen = false;
        cx.refresh_windows();
    } else if ui.fullscreen {
        toggle_fullscreen(window, cx);
    }
}

/// Called by the player when the queue advances so the watch page follows.
pub fn sync_watch_route(id: String, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| {
            if let Route::Watch { .. } = a.route {
                a.pending_watch_sync = Some(id);
                cx.notify();
            }
        });
    }
}

pub fn is_current_page(page: EntityId, cx: &App) -> bool {
    cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()).is_some_and(|app| app.read(cx).page.entity_id() == page)
}

pub fn has_autoplay_next(cx: &App) -> bool {
    player(cx).read(cx).autoplay_next.is_some()
}

pub fn play_next(window: &mut Window, cx: &mut App) {
    let p = player(cx);
    let (pos, len) = {
        let pl = p.read(cx);
        (pl.queue_pos, pl.queue.len())
    };
    if let Some(i) = pos.filter(|i| i + 1 < len) {
        p.update(cx, |p, cx| p.play_queue_index(i + 1, cx));
        return;
    }
    if let Some(v) = p.read(cx).autoplay_next.clone() {
        navigate(Route::Watch { id: v.id, playlist: None, start: None }, window, cx);
    }
}

/// The previous queue item, else the video watched before this one, else the
/// start of this one.
pub fn play_previous(window: &mut Window, cx: &mut App) {
    let p = player(cx);
    if let Some(i) = p.read(cx).queue_pos.filter(|i| *i > 0) {
        p.update(cx, |p, cx| p.play_queue_index(i - 1, cx));
        return;
    }
    match p.update(cx, |p, _| p.take_played_before()) {
        Some(v) => navigate(Route::Watch { id: v.id, playlist: None, start: None }, window, cx),
        None => p.update(cx, |p, cx| {
            p.seek_to(0.0);
            cx.notify();
        }),
    }
}

// ───────────────────────── menus & dialogs ─────────────────────────

#[derive(Clone)]
pub struct MenuItem {
    pub icon: &'static str,
    pub label: SharedString,
    pub action: Arc<dyn Fn(&mut Window, &mut App)>,
    /// an on/off item: the player menu shows a checkbox at the end of the row
    pub checked: Option<bool>,
    /// a line above this item separates menu groups
    pub divider: bool,
    /// opens another menu: drawn with a chevron at the end
    pub submenu: bool,
}

impl MenuItem {
    pub fn new(icon: &'static str, label: impl Into<SharedString>, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { icon, label: label.into(), action: Arc::new(f), checked: None, divider: false, submenu: false }
    }

    pub fn submenu(mut self) -> Self {
        self.submenu = true;
        self
    }

    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    pub fn divider(mut self, on: bool) -> Self {
        self.divider = on;
        self
    }
}

#[derive(Clone)]
pub enum MenuContent {
    Items(Vec<MenuItem>),
    /// the video's right-click menu, drawn like youtube.com's player menu
    Player(Vec<MenuItem>),
    View(AnyView),
}

#[derive(Default)]
pub struct OpenMenu(pub Option<(Point<Pixels>, MenuContent)>);
impl Global for OpenMenu {}

/// The window a menu was opened in: the floating picture-in-picture window draws
/// its own menus, at the pointer, instead of the main window drawing them (#280).
#[derive(Default)]
pub struct MenuWindow(pub Option<AnyWindowHandle>);
impl Global for MenuWindow {}

pub fn open_menu(pos: Point<Pixels>, items: Vec<MenuItem>, window: &mut Window, cx: &mut App) {
    cx.set_global(MenuWindow(Some(window.window_handle())));
    cx.set_global(OpenMenu(Some((pos, MenuContent::Items(items)))));
    cx.refresh_windows();
}

/// Opens the video's right-click menu, styled like youtube.com's player menu.
pub fn open_player_menu(pos: Point<Pixels>, items: Vec<MenuItem>, window: &mut Window, cx: &mut App) {
    cx.set_global(MenuWindow(Some(window.window_handle())));
    cx.set_global(OpenMenu(Some((pos, MenuContent::Player(items)))));
    cx.refresh_windows();
}

/// Whether `window` draws the open menu: the one it was opened in, or the main
/// window when that isn't known.
fn menu_belongs_to(window: &Window, cx: &App) -> bool {
    match cx.try_global::<MenuWindow>().and_then(|m| m.0) {
        Some(owner) => owner == window.window_handle(),
        None => Some(window.window_handle()) != crate::ui::pip::handle(cx),
    }
}

pub enum Dialog {
    SignIn,
    /// signing in to youtube.com in a browser, so watches reach the account
    WebSignIn,
    SaveToPlaylist(VideoItem),
    TextPrompt { title: String, placeholder: String, on_submit: Arc<dyn Fn(String, &mut Window, &mut App)> },
    Confirm { title: String, body: String, confirm: String, on_confirm: Arc<dyn Fn(&mut Window, &mut App)> },
    /// a newer version is on GitHub
    Update,
}

/// State of the TV device-code sign-in shown in the sign-in dialog.
#[derive(Default)]
pub struct LoginFlow {
    code: Option<crate::api::auth::DeviceCode>,
    error: Option<String>,
    attempt: u64,
}

/// State of the browser sign-in dialog.
#[derive(Default)]
pub struct WebLoginFlow {
    error: Option<String>,
    browser: Option<String>,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    channel_ready: Arc<std::sync::atomic::AtomicBool>,
    channel_confirmed: Arc<std::sync::atomic::AtomicBool>,
    attempt: u64,
}

pub fn open_web_sign_in(cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.start_web_sign_in(cx));
    }
}

/// Connects the browser session from a cookies.txt file the user picks.
pub fn import_web_cookies(cx: &mut App) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use cookies".into()) });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        let res = blocking(move || crate::api::web::import_cookies_txt(&path)).await;
        let _ = cx.update(|cx| {
            if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                app.update(cx, |a, cx| {
                    if matches!(a.dialog, Some(Dialog::WebSignIn)) {
                        if let Some(c) = a.web_login.cancel.take() {
                            c.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        a.dialog = None;
                    }
                    cx.notify();
                });
            }
            match res {
                Ok(name) => {
                    toast(cx, tf!("Connected as {0}. What you watch now shows in your YouTube history.", name));
                    super::history::refresh_current(cx, false);
                }
                Err(e) => toast(cx, crate::ui::friendly_error(&format!("{e:#}"))),
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

pub fn disconnect_web(cx: &mut App) {
    crate::api::web::disconnect();
    super::history::refresh_current(cx, false);
    toast(cx, t("Browser sign-in disconnected"));
    cx.refresh_windows();
}

pub fn open_sign_in(_window: &mut Window, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.start_sign_in(cx));
    }
}

pub fn sign_out(cx: &mut App) {
    crate::api::auth::sign_out();
    super::history::refresh_current(cx, false);
    toast(cx, t("Signed out"));
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| {
            a.reload_page = true;
            cx.notify();
        });
    }
}

pub fn set_incognito(on: bool, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| a.set_incognito_mode(on, cx));
    }
}

/// The avatar menu, like youtube.com's.
fn open_account_menu(pos: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let acc = crate::api::auth::account().unwrap_or_default();
    let label = match &acc.handle {
        Some(h) => format!("{}  ·  {}", acc.name, h),
        None => acc.name.clone(),
    };
    let handle = acc.handle.clone();
    let items = vec![
        MenuItem::new("circle-user", label, |_, _| {}),
        MenuItem::new("users", t("Switch account"), move |window, cx| open_account_switcher(pos, window, cx)).submenu(),
        MenuItem::new("square-user", t("Your channel"), move |_, cx| {
            let Some(h) = handle.clone() else {
                toast(cx, t("Channel handle unknown"));
                return;
            };
            let url = format!("https://www.youtube.com/{}", if h.starts_with('@') { h } else { format!("@{h}") });
            cx.spawn(async move |cx| {
                let res = blocking(move || innertube::resolve_url(&url)).await;
                let _ = cx.update(|cx| match res {
                    Ok(innertube::ResolvedUrl::Channel(id)) => {
                        if let Some(w) = cx.active_window() {
                            let _ = w.update(cx, |_, window, cx| navigate(Route::Channel(id), window, cx));
                        }
                    }
                    _ => toast(cx, t("Could not open your channel")),
                });
            })
            .detach();
        }),
        MenuItem::new("refresh-cw", t("Sync subscriptions"), |_, cx| {
            cx.spawn(async move |cx| {
                let res = blocking(crate::api::auth::sync_subscriptions).await;
                let _ = cx.update(|cx| {
                    match res {
                        Ok((0, 0)) => toast(cx, t("Subscriptions are up to date")),
                        Ok((added, 0)) => toast(cx, tf!("Added {0} subscriptions", added)),
                        Ok((added, removed)) => toast(cx, tf!("Added {0} subscriptions, removed {1} from the previous account", added, removed)),
                        Err(e) => toast(cx, crate::ui::friendly_error(&e.to_string())),
                    }
                    cx.refresh_windows();
                });
            })
            .detach();
        }),
        MenuItem::new("incognito", t("Turn on Incognito"), |_, cx| set_incognito(true, cx)),
        MenuItem::new("log-out", t("Sign out"), |_, cx| sign_out(cx)),
    ];
    open_menu(pos, items, window, cx);
}

/// youtube.com's "Switch account" page of the avatar menu: back to the menu,
/// the accounts on this device (the active one ticked), Add account, Sign out.
fn open_account_switcher(pos: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let label = |a: &crate::api::auth::Account| match &a.handle {
        Some(h) if !h.is_empty() => format!("{}  ·  {}", a.name, h),
        _ => a.name.clone(),
    };
    let mut items = vec![MenuItem::new("arrow-left", t("Accounts"), move |window, cx| open_account_menu(pos, window, cx))];
    let mut first = true;
    if let Some(current) = crate::api::auth::account() {
        items.push(MenuItem::new("check", label(&current), |_, _| {}).divider(true));
        first = false;
    }
    for (i, other) in crate::api::auth::other_accounts().iter().enumerate() {
        let item = MenuItem::new("circle-user", label(other), move |_, cx| switch_account(i, cx));
        items.push(if first { item.divider(true) } else { item });
        first = false;
    }
    items.push(MenuItem::new("user-plus", t("Add account"), |window, cx| open_sign_in(window, cx)).divider(true));
    items.push(MenuItem::new("log-out", t("Sign out"), |_, cx| sign_out(cx)));
    open_menu(pos, items, window, cx);
}

fn switch_account(index: usize, cx: &mut App) {
    let Some(acc) = crate::api::auth::switch_to(index) else { return };
    toast(cx, tf!("Switched to {0}", acc.name));
    after_account_change(cx);
}

/// What signing in does, minus the sign-in: the page, history and the local
/// subscription list follow the newly active account.
fn after_account_change(cx: &mut App) {
    super::history::refresh_current(cx, false);
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| {
            a.reload_page = true;
            cx.notify();
        });
    }
    cx.spawn(async move |cx| {
        let _ = blocking(crate::api::auth::sync_search_history).await;
        let res = blocking(crate::api::auth::sync_subscriptions).await;
        let _ = cx.update(|cx| {
            if res.is_ok() {
                store::kv_set("subs_synced_at", &crate::api::json::now().to_string());
                if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                    app.update(cx, |a, cx| {
                        a.reload_page = true;
                        cx.notify();
                    });
                }
            }
        });
    })
    .detach();
}

pub fn open_save_dialog(v: VideoItem, window: &mut Window, cx: &mut App) {
    if crate::incognito::active() {
        toast(cx, t("Turn off Incognito to save videos to playlists"));
        return;
    }
    open_dialog(Dialog::SaveToPlaylist(v), window, cx);
}

/// The signed-in account's Favorites playlist id, once its playlists have loaded.
pub fn account_favorites_id(cx: &App) -> Option<String> {
    let app = cx.try_global::<AppHandle>()?.0.upgrade()?;
    app.read(cx).yt_playlists.as_deref().and_then(account_favorites).map(|p| p.id.clone())
}

fn account_favorites(playlists: &[PlaylistItem]) -> Option<&PlaylistItem> {
    playlists.iter().find(|p| p.id.starts_with("FL")).or_else(|| {
        playlists.iter().find(|p| !p.id.is_empty() && !matches!(p.id.as_str(), "LL" | "WL") && p.title.trim().eq_ignore_ascii_case("Favorites"))
    })
}

struct FavoriteMembership {
    playlist: String,
    video: String,
    contains: Option<bool>,
    pending: bool,
    request: std::sync::Arc<()>,
}

#[cfg(test)]
mod favorite_playlist_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn account_favorites_prefers_legacy_ids_and_excludes_built_in_lists() {
        let playlist = |id: &str, title: &str| PlaylistItem { id: id.into(), title: title.into(), ..Default::default() };
        let candidates = [playlist("LL", "Favorites"), playlist("PLcustom", "Favorites"), playlist("FLlegacy", "Избранное")];
        assert_eq!(account_favorites(&candidates).unwrap().id, "FLlegacy");
        assert_eq!(account_favorites(&candidates[..2]).unwrap().id, "PLcustom");
        assert!(account_favorites(&candidates[..1]).is_none());
    }
}

pub fn open_dialog(d: Dialog, window: &mut Window, cx: &mut App) {
    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
        app.update(cx, |a, cx| {
            a.dialog_input.update(cx, |i, cx| i.set_value("", window, cx));
            if let Dialog::TextPrompt { placeholder, .. } = &d {
                a.dialog_input.update(cx, |input, cx| input.set_placeholder(t(placeholder).to_string(), window, cx));
                let fh = a.dialog_input.read(cx).focus_handle(cx);
                window.focus(&fh, cx);
            }
            a.dialog = Some(d);
            cx.notify();
        });
    }
}

pub fn prompt_text(title: &str, placeholder: &str, window: &mut Window, cx: &mut App, f: impl Fn(String, &mut Window, &mut App) + 'static) {
    open_dialog(
        Dialog::TextPrompt { title: title.into(), placeholder: placeholder.into(), on_submit: Arc::new(f) },
        window,
        cx,
    );
}

pub fn confirm(title: &str, body: &str, confirm: &str, window: &mut Window, cx: &mut App, f: impl Fn(&mut Window, &mut App) + 'static) {
    open_dialog(
        Dialog::Confirm { title: title.into(), body: body.into(), confirm: confirm.into(), on_confirm: Arc::new(f) },
        window,
        cx,
    );
}

// ───────────────────────── AppView ─────────────────────────

/// A tab that isn't the one shown. The shown tab lives in AppView's own
/// route/page/history fields; switching swaps them with one of these.
#[derive(Clone)]
struct Tab {
    id: u64,
    route: Route,
    /// built the first time the tab is shown, so a video opened in the
    /// background doesn't start playing on its own
    page: Option<AnyView>,
    history: Vec<(Route, AnyView)>,
    forward: Vec<(Route, AnyView)>,
    /// the queue and position of the video this tab was playing when it was
    /// left, so coming back resumes it with its queue (one player is shared)
    playback: Option<(String, Vec<crate::api::types::VideoItem>, Option<usize>, f64, bool)>,
    pinned: bool,
    /// a fixed base (Essentials) tab of the Zen left panel: Subscriptions,
    /// History, Downloads, ... — created at startup, hideable, not closable
    base_key: Option<&'static str>,
    player: Option<Entity<Player>>,
    last_active: std::time::Instant,
}

impl Tab {
    fn new(id: u64, route: Route, pinned: bool) -> Self {
        Self {
            id, route, pinned,
            base_key: None,
            page: None,
            history: Vec::new(),
            forward: Vec::new(),
            playback: None,
            player: None,
            last_active: std::time::Instant::now(),
        }
    }
}

/// Serializable playback snapshot of a watch tab: the video, its queue,
/// where it stopped, and whether it was left paused.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionPlayback {
    id: String,
    queue: Vec<VideoItem>,
    pos: Option<usize>,
    time: f64,
    paused: bool,
}

/// One document tab as persisted for session restore. Base (Essentials)
/// tabs are not stored: they are rebuilt at startup from their specs,
/// the persisted order and the hidden-items settings.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionTab {
    route: Route,
    pinned: bool,
    playback: Option<SessionPlayback>,
}

/// The whole tab session, saved on every tab/navigation/playback event
/// (plus every 10s of playback for the moving position) so a restart
/// reopens exactly what was left open.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionState {
    tabs: Vec<SessionTab>,
    active_route: Option<Route>,
}

const SESSION_KEY: &str = "session_tabs_v1";

impl SessionState {
    /// The playback snapshot saved for the tab showing `route`, when the
    /// snapshot is for that very video (the saved start time may differ).
    fn playback_for(&self, route: &Route) -> Option<&SessionPlayback> {
        let Route::Watch { id, .. } = route else {
            return None;
        };
        self.tabs
            .iter()
            .find(|t| AppView::same_tab_route(&t.route, route))
            .and_then(|t| t.playback.as_ref())
            .filter(|pb| &pb.id == id)
    }
}

/// At most this many tabs (base tabs included); more would only hold pages
/// nobody looks at.
const MAX_TABS: usize = 20;
const MAX_BACKGROUND_PLAYERS: usize = 2;

#[cfg(all(test, windows))]
mod tab_playback_smoke {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    async fn wait_for_playback(playback: &Entity<Player>, at: f64, cx: &mut AsyncApp) -> anyhow::Result<()> {
        for _ in 0..100 {
            let position = cx.update(|cx| playback.read(cx).time);
            if position > at { return Ok(()); }
            cx.background_executor().timer(Duration::from_millis(150)).await;
        }
        anyhow::bail!("The test video did not reach {at}s");
    }

    #[::core::prelude::v1::test]
    #[ignore = "starts native windows and plays public YouTube videos"]
    fn tabs_keep_playing_and_pip_stays_with_its_tab() {
        assert!(std::env::var_os("STREAMTUBE_DATA_DIR").is_some(), "use a dedicated test profile");
        crate::store::init();
        crate::store::update_settings(|s| {
            s.independent_tab_playback = true;
            s.start_page = "history".into();
            s.volume = 0.;
            s.sponsorblock = false;
            s.check_updates = false;
            s.default_quality = 360;
        });
        let result = Rc::new(RefCell::new(Err(anyhow::anyhow!("test did not finish"))));
        let finished = result.clone();
        gpui_kit::application().with_assets(crate::assets::Assets).run(move |cx| {
            gpui_kit::init(cx);
            crate::ui::apply_theme(None, cx);
            crate::player::preview::init(cx);
            crate::player::controller::init(cx);
            let (window, app) = gpui_kit::open_window(WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(-10000.), px(-10000.)), size(px(720.), px(480.))))),
                show: true, focus: false, ..Default::default()
            }, cx, |window, cx| cx.new(|cx| AppView::new(window, cx))).unwrap();
            let watch = |id: &str| Route::Watch { id: id.to_owned(), playlist: None, start: Some(0.) };
            window.update(cx, |_, w, cx| app.update(cx, |app, cx| app.go(watch("dQw4w9WgXcQ"), w, cx))).unwrap();
            let first = player(cx);
            cx.spawn(async move |cx| {
                let result = async {
                    wait_for_playback(&first, 0.5, cx).await?;
                    let (first_time, second) = cx.update(|cx| {
                        let first_time = first.read(cx).time;
                        window.update(cx, |_, w, cx| app.update(cx, |app, cx| app.new_tab(watch("9bZkp7q19f0"), true, w, cx))).unwrap();
                        (first_time, player(cx))
                    });
                    wait_for_playback(&second, 0.5, cx).await?;
                    wait_for_playback(&first, first_time + 0.5, cx).await?;
                    cx.update(|cx| anyhow::Result::<()>::Ok({
                        anyhow::ensure!(first != second, "tabs reused one player");
                        anyhow::ensure!(first.read(cx).mpv().and_then(|p| p.get_string("vid")).as_deref() == Some("no"), "background player still decodes video");
                        window.update(cx, |_, w, cx| app.update(cx, |app, cx| app.switch_tab(0, w, cx)))?;
                        crate::ui::pip::open(cx);
                        window.update(cx, |_, w, cx| app.update(cx, |app, cx| app.switch_tab(1, w, cx)))?;
                        anyhow::ensure!(crate::ui::pip::owner(cx).as_ref() == Some(&first), "PiP switched to the active tab");
                        // reopening an already-open video collapses into its tab
                        // (first occurrence owns the position) instead of duplicating it
                        window.update(cx, |_, w, cx| app.update(cx, |app, cx| anyhow::Result::<()>::Ok({
                            let before = app.tabs.len();
                            app.new_tab(watch("dQw4w9WgXcQ"), true, w, cx);
                            anyhow::ensure!(app.tabs.len() == before && app.active_tab == 0, "duplicate tab was created or not activated");
                        })))??;
                        window.update(cx, |_, w, cx| app.update(cx, |app, cx| {
                            app.new_tab(watch("aqz-KE-bpKQ"), true, w, cx);
                            app.new_tab(watch("LXb3EKWsInQ"), true, w, cx);
                        }))?;
                        let engines = tab_players(cx).iter().filter(|p| p.read(cx).has_engine()).count();
                        anyhow::ensure!(engines == 3, "expected three live players, got {engines}");
                        anyhow::ensure!(!second.read(cx).has_engine(), "old background player was not released");
                    }))?;
                    Ok(())
                }.await;
                let _ = cx.update(|cx| { *finished.borrow_mut() = result; cx.quit(); });
            }).detach();
        });
        result.borrow_mut().as_mut().unwrap();
    }
}

#[derive(Clone)]
struct SidebarData {
    key: u64,
    /// the protected lists only (Watch later, Favorites)
    playlists: Vec<store::LocalPlaylist>,
    subs: Vec<store::Subscription>,
}

// GPUI copies a cached view's hitboxes into frames that reuse it, but not its
// window-control regions. While a video plays only the player redraws and the
// cached `AppView` is reused, so the top bar's drag gaps and caption buttons
// dropped out of the frame: the window couldn't be moved until something
// redrew the page (#286). The top bar records where its regions are, and
// `Shell`, which renders every frame, adds them again over it.
thread_local! {
    static CONTROL_RECTS: std::cell::RefCell<(Vec<(WindowControlArea, Bounds<Pixels>)>, Vec<(WindowControlArea, Bounds<Pixels>)>)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// Fills its parent and records it as a window-control region for `Shell`.
fn control_rect(area: WindowControlArea) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let moved = CONTROL_RECTS.with(|r| {
                let mut r = r.borrow_mut();
                r.0.push((area, bounds));
                // `Shell` drew last frame's regions: draw again when they moved
                let i = r.0.len() - 1;
                r.1.get(i) != Some(&(area, bounds))
            });
            if moved {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

fn control_overlays() -> Vec<AnyElement> {
    if !cfg!(windows) {
        return Vec::new();
    }
    CONTROL_RECTS.with(|r| {
        let mut r = r.borrow_mut();
        r.1 = r.0.clone();
        r.1.iter()
            .enumerate()
            .map(|(i, (area, b))| {
                div()
                    .id(("win-area", i))
                    .absolute()
                    .left(b.origin.x)
                    .top(b.origin.y)
                    .w(b.size.width)
                    .h(b.size.height)
                    .window_control_area(*area)
                    .into_any_element()
            })
            .collect()
    })
}

/// The window's root. GPUI renders the root view on every frame it draws, and a
/// view that notifies dirties all views above it, so the players live here, beside
/// the (cached) `AppView` instead of inside it: a video frame re-renders this thin
/// view and the player, while the page, sidebar and top bar are reused as drawn.
pub struct Shell {
    app: Entity<AppView>,
}

impl Shell {
    pub fn new(app: Entity<AppView>) -> Self {
        Self { app }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::display::mark_drawn();
        let rem = ui_rem_size();
        if (f32::from(window.rem_size()) - f32::from(rem)).abs() > 0.01 {
            window.set_rem_size(rem);
        }
        let a = self.app.read(cx);
        let music = super::music::state(cx);
        // music mode's "Now playing" shows the cover art unless the video is asked
        // for (fullscreen always shows the video)
        let has_slot = match a.route {
            Route::Watch { .. } => !music.on || music.video || cx.global::<UiState>().fullscreen,
            Route::Shorts(_) => true,
            _ => false,
        };
        let clip = cx.global::<crate::ui::slot::PageClip>().0.clone();
        let main = has_slot.then(|| crate::ui::pip::main_surface(&a.main_view, cx).clip(clip.clone()));
        // only over a thumbnail drawn on this page (the slot is cleared when a
        // preview stops or moves to another video)
        let preview = (crate::player::preview::showing(cx).is_some() && cx.global::<crate::player::preview::PreviewSlot>().0.get().is_some()).then(|| {
            let slot = cx.global::<crate::player::preview::PreviewSlot>().0.clone();
            crate::ui::slot::SlotFollower::with_slot(slot, AnyView::from(a.preview_view.clone())).clip(clip.clone())
        });
        // the same conditions as `AppView::render_mini_player` (fullscreen is a watch page)
        // in music mode the bar along the bottom takes the mini player's place
        let mini = (!has_slot && !music.on && AppView::mini_video(player(cx).read(cx)).is_some()).then(|| {
            let slot = cx.global::<crate::ui::slot::MiniSlot>().0.clone();
            crate::ui::slot::SlotFollower::with_slot(slot, a.mini_view.clone())
        });
        div()
            .image_cache(a.images.clone())
            .size_full()
            .relative()
            .child(AnyView::from(self.app.clone()).cached(StyleRefinement::default().size_full()))
            .children(control_overlays())
            .children(main)
            .children(preview)
            .children(mini)
    }
}

pub struct AppView {
    /// every tab in order; the entry at `active_tab` is a placeholder for the
    /// tab shown through the fields below
    tabs: Vec<Tab>,
    active_tab: usize,
    next_tab_id: u64,
    independent_tab_playback: bool,
    pub route: Route,
    /// space is down: released quickly it toggles pause, held it plays at 2x
    space_down: bool,
    page: AnyView,
    pub history: Vec<(Route, AnyView)>,
    forward: Vec<(Route, AnyView)>,
    search: Entity<InputState>,
    suggestions: Vec<String>,
    history_suggestions: Vec<String>,
    show_suggestions: bool,
    suggestion_serial: u64,
    sel_suggestion: Option<usize>,
    mini_view: Entity<PlayerView>,
    /// The player bar in music mode
    music_bar: Entity<super::music::MusicBar>,
    /// Mini player placement: distance from the window's right and bottom edges, and width
    mini_geom: (f32, f32, f32),
    mini_drag: Option<MiniDrag>,
    /// the last press on the mini player's title moved it (so its click doesn't open the video)
    mini_dragged: bool,
    /// the user asked for the mini player explicitly; automatic navigation must
    /// not stop that video while the setting would otherwise do so
    explicit_miniplayer: bool,
    main_view: Entity<PlayerView>,
    player_observer: Subscription,
    preview_view: Entity<crate::player::preview::PreviewView>,
    /// bounded cache for every thumbnail and avatar in this window
    images: Entity<crate::ui::image_cache::LruImageCache>,
    /// sidebar lists read from the database, refreshed when `store::generation` moves
    sidebar_cache: Option<SidebarData>,
    last_bounds_save: std::time::Instant,
    dialog: Option<Dialog>,
    /// the signed-in account's playlists for the Save dialog (None while loading)
    yt_playlists: Option<Vec<PlaylistItem>>,
    yt_playlist_session: Option<std::sync::Arc<()>>,
    favorite_membership: Option<FavoriteMembership>,
    /// the video whose YouTube playlists were checked for it in the Save dialog
    yt_membership_for: Option<String>,
    /// account playlists a video was saved to or removed from in the Save dialog,
    /// by (playlist, video): (saved, request pending)
    yt_saved: std::collections::HashMap<(String, String), (bool, bool)>,
    dialog_input: Entity<InputState>,
    focus: FocusHandle,
    pending_watch_sync: Option<String>,
    login: LoginFlow,
    web_login: WebLoginFlow,
    reload_page: bool,
    rebuild_page: bool,
    /// slide-over sidebar on the watch page
    drawer_open: bool,
    /// sidebar subscriptions list: all channels instead of the first few
    subs_expanded: bool,
    /// downloads dropdown under the topbar button
    dl_panel: bool,
    _subs: Vec<Subscription>,
    had_mini_video: bool,
    /// last observed paused state of the current player; its transitions
    /// are a session-save trigger (pause has no discrete player event)
    session_paused: bool,
    /// overlay chrome springs (auto-hide panel + topbar): progress
    /// 0 = hidden, 1 = shown, stepped once per render from wall-clock
    /// elapsed. Owned here, not in per-element keyed state, so element
    /// remounts cannot reset an in-flight slide.
    chrome_panel_pos: f32,
    chrome_panel_vel: f32,
    chrome_topbar_pos: f32,
    chrome_topbar_vel: f32,
    chrome_last_step: std::time::Instant,
    /// last window-on-top state this root view applied (see `render`)
    on_top_applied: bool,
}

impl AppView {
    /// Leaves the watch page for the page before it, the video playing on in the
    /// mini player. Earlier watch pages (videos picked from "Up next") are
    /// skipped: going back to one would load that video instead (#321).
    fn leave_to_mini_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.explicit_miniplayer = true;
        while matches!(self.history.last(), Some((Route::Watch { .. } | Route::Shorts(_), _))) {
            self.history.pop();
        }
        if self.history.is_empty() {
            self.go_inner(Route::Home, true, window, cx);
        } else {
            self.back_inner(true, window, cx);
        }
    }

    /// A video page on screen ends the explicit mini-player session: leaving that
    /// page again follows the setting again.
    fn note_video_page(&mut self) {
        if matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) {
            self.explicit_miniplayer = false;
        }
    }

    /// Remembers the video the active tab was watching, so closing the tab can
    /// stop it when it is still playing in the mini player (#282).
    fn remember_tab_video(&mut self, video_id: &str, cx: &mut Context<Self>) {
        let pl = player(cx).read(cx);
        let playback = pl.video.as_ref().filter(|v| v.id == video_id).map(|v| (v.id.clone(), pl.queue.clone(), pl.queue_pos, pl.time, pl.paused));
        self.tabs[self.active_tab].playback = playback;
    }

    /// Stops the video instead of leaving it in the mini player when the user
    /// turned that behavior off (#282). An explicit mini player, an open PiP
    /// window and music mode are left alone.
    fn stop_on_leave(&mut self, from: &Route, to: &Route, cx: &mut Context<Self>) {
        let p = player(cx);
        let pip = crate::ui::pip::owner(cx).as_ref() == Some(&p);
        let music = super::music::on(cx);
        if !stop_on_leave_needed(
            store::settings_snapshot().miniplayer_on_leave,
            self.explicit_miniplayer,
            pip,
            music,
            from,
            to,
        ) {
            return;
        }
        self.stop_shared_video(cx);
    }

    /// Stops the shared player, closing its PiP window first.
    fn stop_shared_video(&mut self, cx: &mut Context<Self>) {
        let p = player(cx);
        if p.read(cx).video.is_none() {
            return;
        }
        if crate::ui::pip::owner(cx).as_ref() == Some(&p) {
            if let Some(pip) = crate::ui::pip::handle(cx) {
                let _ = pip.update(cx, |_, window, cx| crate::ui::pip::close(window, cx));
            }
        }
        p.update(cx, |p, cx| p.stop(cx));
        self.explicit_miniplayer = false;
    }

    fn mini_video(player: &Player) -> Option<&VideoItem> {
        // a finished video leaves the mini player, unless autoplay is about to play
        // the next one in it; a paused Short (left on the Shorts page) isn't shown
        let continues = player.autoplay_next.is_some() && store::settings_snapshot().autoplay_next;
        player.video.as_ref().filter(|v| (!player.eof || continues) && !(v.is_short && player.paused))
    }

    /// When a video ends while another page is open, the next one plays in the mini
    /// player, like youtube.com; the watch page handles it while it's on screen.
    fn autoplay_in_mini_player(&mut self, playback: Entity<Player>, cx: &mut Context<Self>) {
        if matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) || player(cx) != playback {
            return;
        }
        if !store::settings_snapshot().autoplay_next || !store::settings_snapshot().miniplayer_on_leave {
            return;
        }
        let p = playback.read(cx);
        let (Some(next), Some(finished)) = (p.autoplay_next.clone(), p.video.as_ref().map(|v| v.id.clone())) else { return };
        toast(cx, tf!("Up next: {0}", next.title));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                let p = playback.read(cx);
                let still_ended = player(cx) == playback && p.eof && p.video.as_ref().is_some_and(|v| v.id == finished);
                if still_ended && !matches!(this.route, Route::Watch { .. } | Route::Shorts(_)) {
                    crate::ui::pages::watch::play_in_mini_player(playback.clone(), next, cx);
                }
            });
        })
        .detach();
    }

    /// Window-on-top follows playback on the shown page, owned here at the
    /// root so per-tab view swaps cannot race the release. Called from the
    /// player observer (pause/resume), on render (backstop), and whenever
    /// route or PiP ownership changes.
    fn sync_on_top(&mut self, cx: &mut Context<Self>) {
        let playing_on_page = {
            let pl = player(cx).read(cx);
            !pl.paused && !pl.eof && pl.error.is_none() && pl.init_error.is_none() && pl.video.is_some()
        };
        let on_top = store::settings_snapshot().on_top_while_playing
            && matches!(self.route, Route::Watch { .. } | Route::Shorts(_))
            && playing_on_page
            && crate::ui::pip::owner(cx).is_none();
        // Commit only when the change was actually applied: with the
        // window hidden in the tray there is no visible window to restyle,
        // and committing would desync the state until the next transition.
        if on_top != self.on_top_applied && set_main_window_on_top(on_top) {
            self.on_top_applied = on_top;
        }
    }

    fn observe_current_player(player: &Entity<Player>, cx: &mut Context<Self>) -> Subscription {
        let events = cx.subscribe(player, |this: &mut Self, player, event: &crate::player::controller::PlayerEvent, cx| {
            use crate::player::controller::PlayerEvent;
            match event {
                PlayerEvent::Ended => this.autoplay_in_mini_player(player, cx),
                // Feedback is deliberately not a save trigger: it fires on
                // both show and hide of every keypress feedback, and each
                // save serializes every tab's queue to the DB. Position is
                // covered by Loaded/QueueChanged, pause transitions, the
                // 10s playing loop and window close.
                PlayerEvent::Loaded | PlayerEvent::QueueChanged => {}
                _ => return,
            }
            // playback state moved: persist the session on the event,
            // not on a timer
            this.save_session(cx);
        });
        let observed = cx.observe(player, |this: &mut Self, player, cx| {
            // pause/resume transitions reach the root only through here:
            // AppView itself is a cached child and is not re-rendered by
            // player notifies, so window-on-top must sync from the observer
            this.sync_on_top(cx);
            // pause/resume has no discrete event of its own: persist the
            // session on the transition, capturing position and paused
            let paused_now = player.read(cx).paused;
            if paused_now != this.session_paused {
                this.session_paused = paused_now;
                this.save_session(cx);
            }
            let has_mini_video = Self::mini_video(player.read(cx)).is_some();
            if has_mini_video != this.had_mini_video {
                this.had_mini_video = has_mini_video;
                if !has_mini_video && this.mini_drag.is_some() {
                    this.end_mini_drag(cx);
                    this.mini_dragged = false;
                } else {
                    cx.notify();
                }
            }
        });
        Subscription::join(observed, events)
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::idle_inhibit::set_main_window(cx, window);
        cx.set_global(AppHandle(cx.entity().downgrade()));
        let sidebar_open = store::kv_get("sidebar_open").and_then(|s| s.parse().ok()).unwrap_or(true);
        // one-time migration: the old hidden flag and hover-expand switch
        // become the panel mode, then the hover switch is consumed
        if store::kv_get("panel_mode_migrated_v1").is_none() {
            let was_hidden = store::kv_get("left_panel_hidden").and_then(|s| s.parse().ok()).unwrap_or(false);
            let was_hover = store::settings_snapshot().sidebar_hover;
            let mode = if was_hidden { "hidden" } else if was_hover { "auto" } else { "open" };
            store::update_settings(|s| {
                s.panel_mode = mode.to_string();
                s.sidebar_hover = false;
            });
            store::kv_set("panel_mode_migrated_v1", "1");
        }
        // visibility is its own state again (the panel button is a plain
        // show/hide toggle); a stored "hidden" mode becomes hidden + docked
        if store::kv_get("panel_auto_migrated_v1").is_none() {
            if store::settings_snapshot().panel_mode == "hidden" {
                store::kv_set("left_panel_hidden", "true");
                store::update_settings(|s| s.panel_mode = "open".to_string());
            }
            store::kv_set("panel_auto_migrated_v1", "1");
        }
        // the floating mini-player is opt-in now: it used to be the code
        // default, so existing profiles carry it on without ever choosing
        // it. Turn it off once; the Settings switch is the way back on.
        if store::kv_get("miniplayer_off_by_default_v1").is_none() {
            store::update_settings(|s| s.miniplayer_on_leave = false);
            store::kv_set("miniplayer_off_by_default_v1", "1");
        }
        let panel_hidden = store::kv_get("left_panel_hidden").and_then(|s| s.parse().ok()).unwrap_or(false);
        cx.set_global(UiState { sidebar_open, panel_hidden, ..Default::default() });
        cx.set_global(OpenMenu::default());
        crate::downloads::load_history(cx);
        cx.set_global(crate::ui::cards::Watched(store::progress_map()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search or paste a YouTube link")));
        let dialog_input = cx.new(|cx| InputState::new(window, cx));
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&search, window, |this: &mut Self, state, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => {
                let q = if let Some(i) = this.sel_suggestion {
                    this.all_suggestions().get(i).cloned().unwrap_or_default()
                } else {
                    state.read(cx).value().to_string()
                };
                this.submit_search(q, window, cx);
            }
            InputEvent::Change => {
                this.sel_suggestion = None;
                let q = state.read(cx).value().to_string();
                this.update_suggestions(q, cx);
            }
            InputEvent::Focus => {
                this.show_suggestions = true;
                let q = state.read(cx).value().to_string();
                this.update_suggestions(q, cx);
            }
            InputEvent::Blur => {
                // delay so clicks on suggestions register
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                    let _ = this.update(cx, |a, cx| {
                        a.show_suggestions = false;
                        cx.notify();
                    });
                })
                .detach();
            }
        }));
        subs.push(cx.subscribe_in(&dialog_input, window, |this: &mut Self, state, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let v = state.read(cx).value().to_string();
                if let Some(Dialog::TextPrompt { on_submit, .. }) = this.dialog.take() {
                    if !v.trim().is_empty() {
                        on_submit(v.trim().to_string(), window, cx);
                    }
                }
                cx.notify();
            }
        }));
        let p = player(cx);
        // Only re-render the shell when the mini player's video changes; the player
        // views are drawn outside it (see `Shell`) and re-render themselves per frame.
        let player_observer = Self::observe_current_player(&p, cx);
        // The shell is a cached view: it re-renders when it or a view inside it notifies,
        // and when one of the globals it draws from changes.
        subs.push(cx.observe_global::<Pal>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<UiState>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<OpenMenu>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<Toasts>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<crate::downloads::Downloads>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<crate::updater::Updates>(|_, cx| cx.notify()));
        subs.push(cx.observe_global::<crate::ui::pip::PipWindow>(|this, cx| {
            this.sync_on_top(cx);
            cx.notify();
        }));
        subs.push(cx.observe_window_bounds(window, |this: &mut Self, window, cx| {
            // persist placement at most twice a second while the user drags/resizes
            if this.last_bounds_save.elapsed() > std::time::Duration::from_millis(500) {
                this.last_bounds_save = std::time::Instant::now();
                crate::save_window_bounds(window, cx);
            }
        }));
        // "Background play" off: pause when the window is minimized, resume when restored
        // a hold-for-2x can't outlive the window losing focus (the key/button release goes elsewhere)
        subs.push(cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if window.is_window_active() {
                super::history::refresh_current(cx, false);
            } else {
                this.space_down = false;
                player(cx).update(cx, |p, cx| {
                    p.end_boost();
                    cx.notify();
                });
            }
        }));
        subs.push(window.observe_window_visibility({
            let paused_by_us = std::rc::Rc::new(std::cell::RefCell::new(Vec::<WeakEntity<Player>>::new()));
            move |vis, window, cx| {
                // minimized or in the tray, nobody sees the video: stop decoding it (audio
                // and a picture-in-picture window go on). Only when Windows says minimized:
                // elsewhere "not visible" can also mean covered by another window.
                let hidden = cfg!(windows) && !vis.is_visible() && window_minimized(window);
                for player in tab_players(cx) {
                    player.update(cx, |p, cx| p.set_window_hidden(hidden, cx));
                }
                if !vis.is_visible() {
                    if store::settings_snapshot().background_play || !window_minimized(window) {
                        return;
                    }
                    let pip = crate::ui::pip::owner(cx);
                    for player in tab_players(cx) {
                        let playback = player.read(cx);
                        if pip.as_ref() == Some(&player) || playback.paused || playback.video.is_none() { continue; }
                        player.update(cx, |p, cx| p.set_paused(true, cx));
                        paused_by_us.borrow_mut().push(player.downgrade());
                    }
                } else {
                    let paused = std::mem::take(&mut *paused_by_us.borrow_mut());
                    for player in paused.into_iter().filter_map(|player| player.upgrade()) {
                        player.update(cx, |p, cx| {
                            if p.video.is_some() { p.set_paused(false, cx); }
                        });
                    }
                }
            }
        }));
        subs.push(cx.observe_window_appearance(window, |_, window, cx| {
            if store::settings_snapshot().theme == "system" {
                apply_theme(Some(window), cx);
            }
        }));
        window.on_window_should_close(cx, |window, cx| {
            crate::save_window_bounds(window, cx);
            if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                let _ = app.update(cx, |a, cx| a.save_session(cx));
            }
            if hide_to_tray(window) {
                return false;
            }
            true
        });
        let mini_view = cx.new(|cx| PlayerView::new(p.clone(), true, cx));
        super::music::init(cx);
        let music_bar = cx.new(super::music::MusicBar::new);
        subs.push(cx.observe_global::<super::music::MusicMode>(|_, cx| cx.notify()));
        let main_view = cx.new(|cx| PlayerView::new(p.clone(), false, cx));
        let preview_view = cx.new(crate::player::preview::PreviewView::new);
        let images = crate::ui::image_cache::init(cx);
        // re-render (to add or drop the preview layer) only when a preview starts or ends
        subs.push(cx.subscribe(&crate::player::preview::preview(cx), |this, _, event, cx| {
            if matches!(event, crate::player::preview::PreviewEvent::TargetChanged) {
                // Repaint the cached page once so the hovered thumbnail records its bounds.
                App::notify(cx, this.page.entity_id());
            }
            cx.notify();
        }));
        cx.set_global(crate::ui::slot::PlayerSlot::default());
        cx.set_global(crate::ui::slot::MiniSlot::default());
        cx.set_global(crate::ui::slot::PageClip::default());
        // a YouTube link passed on the command line opens directly
        let launch_arg = std::env::args().nth(1).unwrap_or_default();
        let arg_route = route_from_link(&launch_arg);
        // channel handles are not routable locally; resolve them after the
        // window is up (the running-instance path does the same in main.rs)
        let resolve_launch = arg_route.is_none() && (launch_arg.contains("youtube.com/") || launch_arg.contains("youtu.be/"));
        let mut start = arg_route.clone().unwrap_or_else(|| match store::settings_snapshot().start_page.as_str() {
            "subscriptions" => Route::Subscriptions,
            "history" => Route::History,
            _ => Route::Home,
        });
        // restore the previous session: the tab that was active comes
        // back active — with its video, queue and place — unless a
        // launch link says otherwise
        let session = Self::load_session();
        if arg_route.is_none() {
            if let Some(s) = &session {
                if let Some(ar) = &s.active_route {
                    start = ar.clone();
                }
                let pb = s.playback_for(&start).cloned();
                if let (Route::Watch { id, start: start_at, .. }, Some(pb)) = (&mut start, pb) {
                    if pb.time > 1.0 {
                        *start_at = Some(pb.time);
                    }
                    if pb.queue.iter().any(|v| v.id == *id) {
                        p.update(cx, |pl, _| pl.replace_queue(pb.queue.clone(), pb.pos));
                    }
                    if pb.paused {
                        p.update(cx, |pl, _| pl.start_paused_for = Some(id.clone()));
                    }
                }
            }
        }
        crate::perf::mark("app shell");
        let page = build_page(&start, window, cx);
        super::history::refresh_current(cx, false);
        if resolve_launch {
            let url = crate::links::normalize(&launch_arg);
            cx.spawn(async move |_, cx| {
                if let Ok(resolved) = blocking(move || innertube::resolve_url(&url)).await {
                    let route = match resolved {
                        innertube::ResolvedUrl::Video(id) => Route::Watch { id, playlist: None, start: None },
                        innertube::ResolvedUrl::Channel(id) => Route::Channel(id),
                        innertube::ResolvedUrl::Playlist(id) => Route::Playlist(id),
                    };
                    let _ = cx.update(|cx| {
                        if let Some(w) = cx.active_window() {
                            let _ = w.update(cx, |_, window, cx| navigate(route, window, cx));
                        }
                    });
                }
            })
            .detach();
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(super::history::REFRESH_INTERVAL).await;
            if this.update(cx, |_, cx| super::history::refresh_current(cx, false)).is_err() {
                break;
            }
        }).detach();
        crate::perf::mark("start page");
        crate::updater::check_on_startup(cx);
        if let Route::Search(q) = &start {
            let q = q.clone();
            search.update(cx, |st, cx| st.set_value(q, window, cx));
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // keep the local subscription list (sidebar, local feed) in step with the
        // account: immediately when it's empty, otherwise once a day
        if crate::api::auth::signed_in() {
            cx.spawn(async move |_, _| {
                let _ = blocking(crate::api::auth::sync_search_history).await;
            }).detach();
            let last = store::kv_get("subs_synced_at").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            if store::subscriptions().is_empty() || crate::api::json::now() - last > 24 * 3600 {
                cx.spawn(async move |this, cx| {
                    let res = blocking(crate::api::auth::sync_subscriptions).await;
                    if res.is_ok() {
                        store::kv_set("subs_synced_at", &crate::api::json::now().to_string());
                    }
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        }
        let mut tabs: Vec<Tab> = Vec::new();
        let independent_tab_playback = store::settings_snapshot().independent_tab_playback;
        let mut next_tab_id = 1u64;
        // the saved session's document tabs come back first (routes,
        // pinned flags, watch playback snapshots); without a session the
        // pinned-tabs list is the fallback, as before
        match &session {
            Some(s) => {
                let (restored, next) = Self::tabs_from_session(s, next_tab_id);
                tabs = restored;
                next_tab_id = next;
            }
            // no session yet (a pre-session profile): the legacy pinned
            // list is the one-time upgrade path, read only here and never
            // written again — an existing-but-empty session must not fall
            // through to it and resurrect long-closed tabs
            None => {
                let pinned_routes: Vec<Route> = store::kv_get("pinned_tabs")
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                for r in pinned_routes {
                    if tabs.len() >= MAX_TABS.saturating_sub(1) {
                        break;
                    }
                    // first occurrence wins; later duplicates collapse into it
                    if tabs.iter().any(|t| Self::same_tab_route(&t.route, &r)) {
                        continue;
                    }
                    tabs.push(Tab::new(next_tab_id, r, true));
                    next_tab_id += 1;
                }
            }
        }
        // the starting tab: when the restored session already has it open,
        // that tab is the active one; otherwise a fresh start tab is added
        let active_id = if session.is_some() {
            if let Some(pos) = tabs.iter().position(|t| Self::same_tab_route(&t.route, &start)) {
                if independent_tab_playback {
                    tabs[pos].player = Some(p.clone());
                }
                tabs[pos].id
            } else {
                let mut first = Tab::new(next_tab_id, start.clone(), false);
                next_tab_id += 1;
                if independent_tab_playback { first.player = Some(p.clone()); }
                let id = first.id;
                tabs.push(first);
                id
            }
        } else {
            let mut first = Tab::new(next_tab_id, start.clone(), false);
            if independent_tab_playback { first.player = Some(p.clone()); }
            let id = first.id;
            next_tab_id += 1;
            tabs.push(first);
            id
        };
        // Zen essentials: the fixed destinations are real tabs at the front
        // of the list (restored pinned tabs with the same route are absorbed)
        if store::settings_snapshot().vertical_tabs {
            let mut bases: Vec<Tab> = Vec::new();
            for (key, route) in Self::base_tab_specs() {
                let tab = if let Some(pos) = tabs.iter().position(|t| Self::same_tab_route(&t.route, &route)) {
                    let mut t = tabs.remove(pos);
                    t.base_key = Some(key);
                    t.pinned = true;
                    t
                } else {
                    let mut t = Tab::new(next_tab_id, route, true);
                    next_tab_id += 1;
                    t.base_key = Some(key);
                    t
                };
                bases.push(tab);
            }
            bases.extend(tabs);
            tabs = bases;
        }
        let active_tab = tabs.iter().position(|t| t.id == active_id).unwrap_or(0);
        // periodically unload tabs left inactive past the configured limit
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(20)).await;
            let alive = this.update(cx, |this, cx| {
                this.unload_idle_tabs(cx);
                true
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        })
        .detach();
        // the one continuously moving part of the session is the playing
        // video's position: while something plays (a single video), persist
        // it every 10s so even a hard kill resumes where playback had got
        // to. Tab/playback mutations save on their events; nothing else
        // is written on a timer.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(10)).await;
            let alive = this.update(cx, |this, cx| {
                let pl = player(cx).read(cx);
                if pl.video.is_some() && !pl.paused {
                    this.save_session(cx);
                }
                true
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        })
        .detach();
        // Overlay watchdog: recover hides whose hover-out event was lost
        // (pointer left the window, overlay unmounted mid-hover). Cheap
        // no-op while no overlay is shown.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let alive = this.update(cx, |this, cx| {
                this.check_overlay_pointer(cx);
                true
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        })
        .detach();
        let mut this = Self {
            tabs,
            active_tab,
            next_tab_id,
            independent_tab_playback,
            had_mini_video: false,
            session_paused: false,
            chrome_panel_pos: 0.0,
            chrome_panel_vel: 0.0,
            chrome_topbar_pos: 0.0,
            chrome_topbar_vel: 0.0,
            chrome_last_step: std::time::Instant::now(),
            on_top_applied: false,
            route: start,
            page,
            history: Vec::new(),
            forward: Vec::new(),
            search,
            suggestions: Vec::new(),
            history_suggestions: Vec::new(),
            show_suggestions: false,
            suggestion_serial: 0,
            sel_suggestion: None,
            mini_view,
            music_bar,
            mini_geom: load_mini_geom(),
            mini_drag: None,
            mini_dragged: false,
            explicit_miniplayer: false,
            main_view,
            player_observer,
            preview_view,
            images,
            sidebar_cache: None,
            last_bounds_save: std::time::Instant::now(),
            dialog: None,
            yt_playlists: None,
            yt_playlist_session: None,
            favorite_membership: None,
            yt_membership_for: None,
            yt_saved: Default::default(),
            dialog_input,
            focus,
            pending_watch_sync: None,
            login: LoginFlow::default(),
            web_login: WebLoginFlow::default(),
            reload_page: false,
            rebuild_page: false,
            drawer_open: false,
            subs_expanded: false,
            dl_panel: false,
            space_down: false,
            _subs: subs,
        };
        // Warm the sidebar cache now: the first panel slide-in would
        // otherwise pay the playlists/subscriptions DB reads mid-animation.
        this.sidebar_data();
        this
    }

    fn sign_in_pending(&self, attempt: u64) -> bool {
        self.login.attempt == attempt && matches!(self.dialog, Some(Dialog::SignIn))
    }

    fn open_sign_in_browser(&self, cx: &mut Context<Self>) {
        let Some(code) = &self.login.code else { return };
        let url = code.sign_in_url();
        let attempt = self.login.attempt;
        cx.spawn(async move |this, cx| {
            if let Err(error) = blocking(move || open::that_detached(url.as_str())).await {
                let _ = this.update(cx, |this, cx| {
                    if this.sign_in_pending(attempt) {
                        toast(cx, tf!("Could not open link: {0}", crate::ui::friendly_error(&error.to_string())));
                    }
                });
            }
        })
        .detach();
    }

    fn start_sign_in(&mut self, cx: &mut Context<Self>) {
        use crate::api::auth::{self, PollResult};
        use std::time::{Duration, Instant};
        self.login.attempt += 1;
        let attempt = self.login.attempt;
        self.login.code = None;
        self.login.error = None;
        self.dialog = Some(Dialog::SignIn);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let fail = |this: &WeakEntity<Self>, cx: &mut AsyncApp, msg: String| {
                let _ = this.update(cx, |t, cx| {
                    if t.sign_in_pending(attempt) {
                        t.login.error = Some(msg);
                        cx.notify();
                    }
                });
            };
            let dc = match blocking(auth::start_login).await {
                Ok(dc) => dc,
                Err(e) => return fail(&this, cx, crate::ui::friendly_error(&e.to_string())),
            };
            let deadline = Instant::now() + Duration::from_secs(dc.expires_in);
            let mut interval = dc.interval.max(3);
            let started = this
                .update(cx, |t, cx| {
                    if !t.sign_in_pending(attempt) {
                        return false;
                    }
                    t.login.code = Some(dc.clone());
                    t.open_sign_in_browser(cx);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !started {
                return;
            }
            let mut errors = 0;
            loop {
                cx.background_executor().timer(Duration::from_secs(interval)).await;
                let waiting = this
                    .update(cx, |t, _| t.sign_in_pending(attempt))
                    .unwrap_or(false);
                if !waiting {
                    return;
                }
                if Instant::now() > deadline {
                    return fail(&this, cx, t("The code expired. Try again.").into());
                }
                let d = dc.clone();
                match blocking(move || auth::poll_login(&d)).await {
                    Ok(PollResult::Pending) => errors = 0,
                    Ok(PollResult::SlowDown) => interval += 2,
                    Ok(PollResult::Approved(grant)) => {
                        let activated = this
                            .update(cx, |t, cx| {
                                if !t.sign_in_pending(attempt) {
                                    return false;
                                }
                                let acc = grant.activate();
                                t.dialog = None;
                                t.login.code = None;
                                t.reload_page = true;
                                toast(cx, tf!("Signed in as {0}", acc.name));
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !activated {
                            return;
                        }
                        // bring the account's history and subscriptions to this device
                        let _ = cx.update(|cx| super::history::refresh_current(cx, false));
                        let _ = blocking(auth::sync_search_history).await;
                        let res = blocking(auth::sync_subscriptions).await;
                        let _ = this.update(cx, |t, cx| {
                            if let Ok((added, removed)) = res {
                                if added > 0 {
                                    toast(cx, tf!("Added {0} subscriptions from your account", added));
                                }
                                if added > 0 || removed > 0 {
                                    t.reload_page = true;
                                    cx.notify();
                                }
                            }
                        });
                        return;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        // network hiccups don't end the sign-in; a refusal from Google does
                        errors += 1;
                        let refused = msg.contains("expired") || msg.contains("cancelled") || msg.contains("failed");
                        if !refused && errors < 4 {
                            continue;
                        }
                        return fail(&this, cx, crate::ui::friendly_error(&msg));
                    }
                }
            }
        })
        .detach();
    }

    fn start_web_sign_in(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicBool, Ordering};
        if let Some(c) = self.web_login.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.web_login.attempt += 1;
        let attempt = self.web_login.attempt;
        let cancel = Arc::new(AtomicBool::new(false));
        self.web_login.cancel = Some(cancel.clone());
        let ready = Arc::new(AtomicBool::new(false));
        self.web_login.channel_ready = ready.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        self.web_login.channel_confirmed = confirmed.clone();
        self.web_login.error = None;
        self.web_login.browser = crate::api::web::browser_name();
        self.dialog = Some(Dialog::WebSignIn);
        cx.notify();
        // closing the dialog any way at all stops the sign-in and closes the browser
        let watch = cancel.clone();
        let channel_ready = ready.clone();
        cx.spawn(async move |this, cx| {
            let mut showed_channel = false;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(700)).await;
                if watch.load(Ordering::Relaxed) { return; }
                let changed = !showed_channel && channel_ready.load(Ordering::Relaxed);
                let open = this.update(cx, |t, cx| {
                    let open = t.web_login.attempt == attempt && matches!(t.dialog, Some(Dialog::WebSignIn));
                    if open && changed { cx.notify(); }
                    open
                }).unwrap_or(false);
                if !open {
                    watch.store(true, Ordering::Relaxed);
                    return;
                }
                showed_channel |= changed;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let c2 = cancel.clone();
            let res = blocking(move || crate::api::web::browser_sign_in(c2, ready, confirmed)).await;
            let _ = this.update(cx, |t, cx| {
                if t.web_login.attempt != attempt {
                    return;
                }
                t.web_login.cancel = None;
                match res {
                    Ok(name) => {
                        if matches!(t.dialog, Some(Dialog::WebSignIn)) {
                            t.dialog = None;
                        }
                        toast(cx, tf!("Connected as {0}. What you watch now shows in your YouTube history.", name));
                        super::history::refresh_current(cx, false);
                        cx.refresh_windows();
                    }
                    Err(e) => {
                        if !cancel.load(Ordering::Relaxed) {
                            t.web_login.error = Some(crate::ui::friendly_error(&format!("{e:#}")));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_web_sign_in(&self, cx: &mut Context<Self>) -> AnyElement {
        use std::sync::atomic::Ordering;
        let p = pal(cx);
        let browser = self.web_login.browser.clone().unwrap_or_else(|| "browser".into());
        let mut col = div().flex().flex_col().gap_4().child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(icon("history").size_6().text_color(p.text))
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t("Connect your YouTube history"))),
        );
        let cookies_link = div()
            .id("wsi-cookies")
            .text_xs()
            .text_color(p.link)
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(t("Use a cookies.txt file instead"))
            .on_click(|_, _, cx| import_web_cookies(cx));
        let cancel = pill("wsi-cancel", None, "Cancel", cx).on_click(cx.listener(|this, _, _, cx| {
            if let Some(c) = this.web_login.cancel.take() {
                c.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            this.dialog = None;
            cx.notify();
        }));
        if let Some(err) = &self.web_login.error {
            col = col.child(div().text_sm().text_color(p.text2).child(err.clone())).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(cookies_link)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(cancel)
                            .child(pill("wsi-retry", Some("refresh-cw"), "Try again", cx).on_click(cx.listener(|this, _, _, cx| this.start_web_sign_in(cx)))),
                    ),
            );
        } else if self.web_login.channel_ready.load(Ordering::Relaxed) {
            let confirmed = self.web_login.channel_confirmed.load(Ordering::Relaxed);
            col = col
                .child(div().text_sm().text_color(p.text2).child(t(
                    "In the browser, open your YouTube profile menu and choose the channel for your watch history.",
                )))
                .child(div().flex().flex_wrap().justify_end().gap_2().child(cancel).child(
                    pill("wsi-use-channel", None, if confirmed { "Waiting for sign-in…" } else { "Use current YouTube channel" }, cx)
                        .when(!confirmed, |button| button.on_click(cx.listener(|this, _, _, cx| {
                            this.web_login.channel_confirmed.store(true, Ordering::Relaxed);
                            cx.notify();
                        }))),
                ));
        } else {
            col = col
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_sm()
                        .text_color(p.text2)
                        .child(tf!("Sign in to YouTube in the {0} window that opened.", browser))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text3)
                                .child(t("Videos you watch in BetterTube then show in your YouTube history, and your phone and TV resume them where you stopped. The window uses its own empty profile, which is deleted afterwards.")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text3)
                                .child(t("If Google says the browser or app may not be secure, use a cookies.txt file exported from a browser where you're signed in.")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().flex().items_center().gap_2().child(spinner(cx)).child(div().text_xs().text_color(p.text3).child(t("Waiting for sign-in…"))))
                        .child(cancel),
                )
                .child(cookies_link);
        }
        col.into_any_element()
    }

    fn render_sign_in(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let cancel = pill("si-cancel", None, "Cancel", cx).on_click(cx.listener(|this, _, _, cx| {
            this.dialog = None;
            cx.notify();
        }));
        let mut col = div().flex().flex_col().gap_4().child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(icon("circle-user").size_6().text_color(p.text))
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t("Sign in to YouTube"))),
        );
        if let Some(err) = &self.login.error {
            col = col.child(div().text_sm().text_color(p.text2).child(err.clone())).child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(pill("si-retry", Some("refresh-cw"), "Try again", cx).on_click(cx.listener(|this, _, _, cx| this.start_sign_in(cx)))),
            );
        } else if let Some(dc) = &self.login.code {
            let code = dc.user_code.clone();
            col = col
                .child(div().text_sm().text_color(p.text2).child(t("Google opened in your browser with this code filled in. Pick your account and allow access.")))
                .child(
                    div()
                        .id("si-code")
                        .flex()
                        .items_center()
                        .justify_center()
                        .py_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.bg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover))
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text)
                        .child(code.clone())
                        .on_click(move |_, _, cx| copy_to_clipboard(code.clone(), cx)),
                )
                .child(div().text_xs().text_color(p.text3).child(tf!(
                    "On another device, go to {0} and enter the code",
                    crate::api::auth::DeviceCode::manual_url()
                )))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(p.text3).child(t("Waiting for approval…")))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(cancel)
                                .child(pill("si-open", Some("external-link"), "Open browser", cx).bg(p.link).text_color(white()).on_click(
                                    cx.listener(|this, _, _, cx| this.open_sign_in_browser(cx)),
                                )),
                        ),
                );
        } else {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().flex().items_center().gap_3().child(spinner(cx)).child(div().text_sm().text_color(p.text2).child(t("Getting a code…"))))
                    .child(cancel),
            );
        }
        col.into_any_element()
    }

    fn set_incognito_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        if crate::incognito::active() == on {
            return;
        }
        cx.set_global(OpenMenu(None));
        crate::player::preview::stop(cx);
        self.dialog = None;
        self.drawer_open = false;
        self.dl_panel = false;
        self.show_suggestions = false;
        self.sel_suggestion = None;
        self.history_suggestions.clear();
        self.suggestions.clear();
        self.pending_watch_sync = None;
        if let Some(pip) = crate::ui::pip::handle(cx) {
            let _ = pip.update(cx, |_, window, cx| crate::ui::pip::close(window, cx));
        }
        crate::ui::music::set(false, cx);
        // Stop playback before toggling so entering Incognito flushes the normal
        // session's final progress/ping and exiting drops Incognito playback silently.
        let active_player = player(cx);
        let mut players: Vec<Entity<Player>> = vec![active_player];
        for tab in &self.tabs {
            if let Some(p) = &tab.player {
                if !players.contains(p) {
                    players.push(p.clone());
                }
            }
        }
        for p in players {
            p.update(cx, |pl, cx| pl.stop(cx));
        }
        crate::incognito::set(on);
        self.history.clear();
        self.forward.clear();
        self.yt_playlists = None;
        self.yt_playlist_session = None;
        self.yt_saved.clear();
        self.favorite_membership = None;
        self.sidebar_cache = None;
        for tab in &mut self.tabs {
            tab.page = None;
            tab.history.clear();
            tab.forward.clear();
            tab.playback = None;
            if matches!(tab.route, Route::Watch { .. } | Route::Shorts(_) | Route::LocalPlaylist(_)) {
                tab.route = Route::Home;
            }
        }
        if matches!(self.route, Route::Watch { .. } | Route::Shorts(_) | Route::LocalPlaylist(_)) {
            self.route = Route::Home;
        }
        self.rebuild_page = true;
        super::history::refresh_current(cx, false);
        toast(cx, t(if on { "Incognito mode is on" } else { "Incognito mode is off" }));
        cx.notify();
        cx.refresh_windows();
    }

    /// The account's avatar, or the "Sign in" button (just its icon when `compact`).
    fn account_button(&mut self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        if crate::incognito::active() {
            return div()
                .id("account-incognito")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size_9()
                .ml_2()
                .rounded_full()
                .bg(p.chip)
                .border_1()
                .border_color(p.border)
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .child(icon("incognito").size_5().text_color(p.text))
                .on_click(|ev, window, cx| {
                    let items = vec![
                        MenuItem::new("incognito", t("You're incognito"), |_, _| {}),
                        MenuItem::new("settings", t("Settings"), |window, cx| navigate(Route::Settings, window, cx)),
                        MenuItem::new("incognito", t("Turn off Incognito"), |_, cx| set_incognito(false, cx)),
                    ];
                    open_menu(ev.position(), items, window, cx);
                })
                .into_any_element();
        }
        if !crate::api::auth::signed_in() {
            return div()
                .id("sign-in")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap_2()
                .h_9()
                .when(compact, |d| d.w_9())
                .when(!compact, |d| d.px_3())
                .ml_2()
                .rounded_full()
                .border_1()
                .border_color(p.border)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.link)
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .child(icon("circle-user").size_5().text_color(p.link))
                .when(!compact, |d| d.child(t("Sign in")))
                .when(compact, |d| d.tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(t("Sign in")).build(window, cx)))
                .on_click(cx.listener(|this, _, _, cx| this.start_sign_in(cx)))
                .into_any_element();
        }
        let acc = crate::api::auth::account().unwrap_or_default();
        div()
            .id("account")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size_10()
            .ml_1()
            .rounded_full()
            .cursor_pointer()
            .hover(move |s| s.bg(p.hover))
            .child(crate::ui::avatar(acc.avatar.as_deref(), spx(30.), &acc.name, cx))
            .on_click(move |ev, window, cx| open_account_menu(ev.position(), window, cx))
            .into_any_element()
    }

    pub fn go(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        // A base (Essentials) tab is a permanent place: following a link
        // from it opens a new document tab below the block (deduped by
        // new_tab) instead of repainting the base tab itself.
        if self.tabs.get(self.active_tab).is_some_and(|t| t.base_key.is_some()) && !Self::same_tab_route(&self.route, &route) {
            self.new_tab(route, true, window, cx);
            return;
        }
        self.go_inner(route, false, window, cx);
    }

    /// `keep_playing` is set only by the explicit Miniplayer action, which must
    /// still minimize even when automatic minimization is turned off.
    fn go_inner(&mut self, route: Route, keep_playing: bool, window: &mut Window, cx: &mut Context<Self>) {
        // items without a known channel/video/playlist have nothing to open
        match &route {
            Route::Channel(id) | Route::Playlist(id) | Route::Watch { id, .. } if id.is_empty() => return,
            _ => {}
        }
        cx.set_global(OpenMenu(None));
        crate::player::preview::stop(cx);
        crate::ui::image_cache::on_navigate(cx);
        self.drawer_open = false;
        if route == self.route {
            // re-navigating to the same place refreshes it (like clicking Home again)
            if !matches!(route, Route::Watch { .. }) {
                crate::ui::slot::clear_slot(cx);
                self.page = build_page(&route, window, cx);
                cx.notify();
            }
            return;
        }
        crate::ui::slot::clear_slot(cx);
        if cx.global::<UiState>().fullscreen && !matches!(route, Route::Watch { .. } | Route::Shorts(_)) {
            exit_fullscreen(window, cx);
        }
        // youtube.com empties the search box when you go back to Home
        if route == Route::Home && !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let page = build_page(&route, window, cx);
        let old_route = std::mem::replace(&mut self.route, route);
        let old_page = std::mem::replace(&mut self.page, page);
        pause_short_on_leave(&old_route, &self.route, cx);
        self.note_video_page();
        if !keep_playing {
            let new_route = self.route.clone();
            self.stop_on_leave(&old_route, &new_route, cx);
        }
        if let Route::Watch { id, .. } = &old_route {
            let id = id.clone();
            self.remember_tab_video(&id, cx);
        }
        // Don't keep stale watch pages in history for the same video
        self.history.push((old_route, old_page));
        if self.history.len() > 40 {
            self.history.remove(0);
        }
        self.forward.clear();
        window.set_window_title(&format!("{} - BetterTube", self.route.title()));
        window.focus(&self.focus, cx);
        self.save_session(cx);
        cx.notify();
    }

    // ───── tabs ─────

    /// Tab identity for de-duplication: the same page, wherever it sits.
    /// A watch tab is its video in its playlist context (the start time
    /// doesn't make a new tab); everything else compares by route value.
    fn same_tab_route(a: &Route, b: &Route) -> bool {
        match (a, b) {
            (Route::Watch { id: x, playlist: px, .. }, Route::Watch { id: y, playlist: py, .. }) => x == y && px == py,
            _ => a == b,
        }
    }

    pub fn new_tab(&mut self, route: Route, switch: bool, window: &mut Window, cx: &mut Context<Self>) {
        match &route {
            Route::Channel(id) | Route::Playlist(id) | Route::Watch { id, .. } if id.is_empty() => return,
            _ => {}
        }
        cx.set_global(OpenMenu(None));
        // already open: collapse into the existing tab (the first
        // occurrence owns its position) instead of duplicating it.
        // Home is exempt: the + button and Ctrl+T always make a fresh
        // tab. A background open (Ctrl/middle-click) of an already-open
        // page stays in the background instead of stealing focus.
        let home_is_base = matches!(route, Route::Home) && self.tabs.iter().any(|t| t.base_key == Some("home"));
        let existing = (!matches!(route, Route::Home) || home_is_base).then(|| {
            self.tabs.iter().enumerate().find_map(|(i, tab)| {
                let r = if i == self.active_tab { &self.route } else { &tab.route };
                Self::same_tab_route(r, &route).then_some(i)
            })
        }).flatten();
        if let Some(i) = existing {
            if i != self.active_tab && switch {
                self.switch_tab(i, window, cx);
            }
            return;
        }
        if self.tabs.len() >= MAX_TABS {
            toast(cx, tf!("You can have up to {0} tabs open", MAX_TABS));
            return;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        // Right after the current tab, like a browser — but never inside
        // the base (Essentials) block: from a base tab the new document
        // tab opens after the whole block, keeping it intact.
        let base_end = self.tabs.iter().position(|t| t.base_key.is_none()).unwrap_or(self.tabs.len());
        let at = (self.active_tab + 1).max(base_end);
        self.tabs.insert(at, Tab::new(id, route, false));
        if switch {
            self.switch_tab(at, window, cx);
        } else {
            // no toast: the tab appearing in the panel is the feedback
            self.save_session(cx);
            cx.notify();
        }
    }

    pub fn switch_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        let old_route = self.route.clone();
        cx.set_global(OpenMenu(None));
        crate::player::preview::stop(cx);
        crate::ui::image_cache::on_navigate(cx);
        self.drawer_open = false;
        // park the shown tab
        let cur = &mut self.tabs[self.active_tab];
        cur.last_active = std::time::Instant::now();
        cur.route = self.route.clone();
        cur.page = Some(self.page.clone());
        cur.history = std::mem::take(&mut self.history);
        cur.forward = std::mem::take(&mut self.forward);
        if self.independent_tab_playback {
            player(cx).update(cx, |p, cx| {
                p.end_boost();
                p.set_foreground(false, cx);
            });
            self.space_down = false;
            self.pending_watch_sync = None;
        }
        if let Route::Watch { id, .. } = &cur.route {
            let id = id.clone();
            let pl = player(cx).read(cx);
            cur.playback = pl.video.as_ref().filter(|v| v.id == id).map(|v| (v.id.clone(), pl.queue.clone(), pl.queue_pos, pl.time, pl.paused));
        }
        // a tab that left its watch page keeps the video it owned, so closing
        // it can still stop that video
        // and show the other one
        self.active_tab = index;
        self.tabs[index].last_active = std::time::Instant::now();
        if self.independent_tab_playback {
            self.activate_tab_player(index, cx);
        }
        let next = self.tabs[index].clone();
        self.route = next.route;
        self.history = next.history;
        self.forward = next.forward;
        // a watch page for another video than the one playing is built again,
        // which starts its video (the same as going back to it)
        let playing = player(cx).read(cx).video.as_ref().map(|v| v.id.clone());
        let mut stale = matches!(&self.route, Route::Watch { id, .. } if playing.as_deref() != Some(id.as_str()));
        if self.independent_tab_playback {
            if stale {
                if let Some(id) = playing.as_ref() {
                    self.route = Route::Watch { id: id.clone(), playlist: None, start: None };
                }
            }
            stale |= matches!(&self.route, Route::Shorts(_)) && playing.is_none();
        }
        // a rebuilt page (unloaded, or stale) restarts playback via
        // WatchPage::new -> play; a snapshot taken paused must restore paused
        let will_rebuild = stale || next.page.is_none();
        let mut paused_after_build = will_rebuild
            && matches!((&self.route, &next.playback), (Route::Watch { id, .. }, Some((vid, _, _, _, true))) if id == vid);
        if stale {
            // put back this tab's queue (the watch page keeps a queue its video is in)
            // and carry on where it left off
            if let (Route::Watch { id, start, .. }, Some((vid, queue, pos, time, paused))) = (&mut self.route, next.playback) {
                if *id == vid {
                    paused_after_build = paused;
                    if queue.iter().any(|v| v.id == vid) {
                        player(cx).update(cx, |p, _| p.replace_queue(queue, pos));
                    }
                    if time > 1.0 {
                        *start = Some(time);
                    }
                }
            }
        }
        if paused_after_build {
            if let Route::Watch { id, .. } = &self.route {
                let id = id.clone();
                player(cx).update(cx, |p, _| p.start_paused_for = Some(id));
            }
        }
        self.page = match next.page {
            Some(p) if !stale => p,
            _ => build_page(&self.route.clone(), window, cx),
        };
        // Rebuilding a watch page starts playback; a tab parked paused (or
        // unloaded while paused) must come back paused, at its place. The
        // intent is consumed by load_current as pause=yes on the loadfile;
        // if no load followed (the shared player was already on this
        // video), apply it directly instead of leaving it armed.
        if paused_after_build {
            let ent = player(cx);
            let (armed, loading) = {
                let pl = ent.read(cx);
                (pl.start_paused_for.is_some(), pl.loading)
            };
            // play() sets loading synchronously and load_current consumes
            // the intent on its loadfile; only when no load followed (the
            // shared player was already on this video) pause directly
            if armed && !loading {
                ent.update(cx, |p, cx| {
                    p.start_paused_for = None;
                    p.set_paused(true, cx);
                });
            }
        }
        if matches!(self.route, Route::Shorts(_)) {
            if let Ok(page) = self.page.clone().downcast::<shorts::ShortsPage>() {
                page.update(cx, |page, cx| page.resume(cx));
            }
        }
        crate::ui::slot::clear_slot(cx);
        if cx.global::<UiState>().fullscreen && !matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) {
            exit_fullscreen(window, cx);
        }
        self.note_video_page();
        // with independent playback the old tab keeps its own player running in
        // the background; the mini player setting only covers the shared player
        if !self.independent_tab_playback {
            let new_route = self.route.clone();
            self.stop_on_leave(&old_route, &new_route, cx);
        }
        window.set_window_title(&format!("{} - BetterTube", self.route.title()));
        window.focus(&self.focus, cx);
        self.save_session(cx);
        cx.notify();
    }

    fn activate_tab_player(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tabs[index].last_active = std::time::Instant::now();
        let selected = self.tabs[index].player.get_or_insert_with(|| new_tab_player(cx)).clone();
        set_active_player(selected.clone(), cx);
        selected.update(cx, |p, cx| p.set_foreground(true, cx));
        self.had_mini_video = Self::mini_video(selected.read(cx)).is_some();
        self.player_observer = Self::observe_current_player(&selected, cx);
        self.main_view = cx.new(|cx| PlayerView::new(selected.clone(), false, cx));
        self.mini_view = cx.new(|cx| PlayerView::new(selected.clone(), true, cx));

        let pip = crate::ui::pip::owner(cx);
        let mut running: Vec<_> = self.tabs.iter().enumerate().filter_map(|(i, tab)| {
            let player = tab.player.as_ref()?;
            (i != index && player.read(cx).has_engine()).then(|| (tab.last_active, i, player.clone()))
        }).collect();
        running.sort_by_key(|(last_active, _, player)| (pip.as_ref() == Some(player), *last_active));
        let excess = running.len().saturating_sub(MAX_BACKGROUND_PLAYERS);
        for (_, i, player) in running.into_iter().take(excess) {
            let playback = player.read(cx);
            if let Some(video) = &playback.video {
                let tab = &mut self.tabs[i];
                if matches!(&tab.route, Route::Watch { id, .. } if id != &video.id) {
                    tab.route = Route::Watch { id: video.id.clone(), playlist: None, start: None };
                }
                tab.playback = Some((video.id.clone(), playback.queue.clone(), playback.queue_pos, playback.time, playback.paused));
            }
            player.update(cx, |p, cx| p.release_tab_engine(cx));
        }
    }

    /// Unloads tabs left inactive past the configured limit: their built
    /// pages (and history views) are dropped, the route stays, and coming
    /// back rebuilds the page. Pinned tabs, the PiP owner, and tabs with
    /// playback running are kept.
    fn unload_idle_tabs(&mut self, cx: &mut Context<Self>) {
        let limit_min = store::settings_snapshot().inactive_tab_unload_min;
        if limit_min == 0 {
            return;
        }
        let limit = std::time::Duration::from_secs(limit_min as u64 * 60);
        let now = std::time::Instant::now();
        let pip_owner = crate::ui::pip::owner(cx);
        let mut changed = false;
        for i in 0..self.tabs.len() {
            if i == self.active_tab {
                continue;
            }
            let (route, own_player) = {
                let tab = &self.tabs[i];
                if tab.pinned || tab.page.is_none() {
                    continue;
                }
                if now.duration_since(tab.last_active) < limit {
                    continue;
                }
                // never unload out from under an open comment composer,
                // wherever its page sits (current, history or forward)
                let view_has_draft = |view: &AnyView| {
                    if let Ok(w) = view.clone().downcast::<crate::ui::pages::watch::WatchPage>() {
                        if w.read(cx).has_comment_draft() {
                            return true;
                        }
                    }
                    if let Ok(s) = view.clone().downcast::<shorts::ShortsPage>() {
                        if s.read(cx).has_comment_draft() {
                            return true;
                        }
                    }
                    false
                };
                let draft_open = tab.page.as_ref().is_some_and(|v| view_has_draft(v))
                    || tab.history.iter().any(|(_, v)| view_has_draft(v))
                    || tab.forward.iter().any(|(_, v)| view_has_draft(v));
                if draft_open {
                    continue;
                }
                (tab.route.clone(), tab.player.clone())
            };
            // snapshot playback and release a paused own engine; a tab that
            // is playing (its own player, or the shared one in the mini
            // player) stays loaded
            let mut skip = false;
            let snapshot = |pl: &Player| -> Option<(String, Vec<crate::api::types::VideoItem>, Option<usize>, f64, bool)> {
                let id = match &route {
                    Route::Watch { id, .. } => id.clone(),
                    _ => return None,
                };
                pl.video.as_ref().filter(|v| v.id == id).map(|v| (v.id.clone(), pl.queue.clone(), pl.queue_pos, pl.time, pl.paused))
            };
            if let Some(own) = &own_player {
                if pip_owner.as_ref() == Some(own) {
                    continue;
                }
                let pl = own.read(cx);
                if !pl.paused && !pl.eof && pl.video.is_some() {
                    skip = true;
                } else if pl.has_engine() {
                    let snap = snapshot(pl);
                    if let Some(snap) = snap {
                        self.tabs[i].playback = Some(snap);
                    }
                    own.update(cx, |p, cx| p.release_tab_engine(cx));
                }
            } else if !self.independent_tab_playback {
                let shared = player(cx);
                let pl = shared.read(cx);
                let playing_this = !pl.paused
                    && !pl.eof
                    && matches!(&route, Route::Watch { id, .. } if pl.video.as_ref().is_some_and(|v| &v.id == id));
                if playing_this {
                    skip = true;
                } else if let Some(snap) = snapshot(pl) {
                    self.tabs[i].playback = Some(snap);
                }
            }
            if skip {
                continue;
            }
            let tab = &mut self.tabs[i];
            tab.page = None;
            tab.history.clear();
            tab.forward.clear();
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub fn close_tab(&mut self, index: usize, allow_pinned: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() < 2 || index >= self.tabs.len() || (self.tabs[index].pinned && !allow_pinned) {
            return;
        }
        let was_active = index == self.active_tab;
        let closed_is_subs = if was_active {
            matches!(self.route, Route::Subscriptions)
        } else {
            matches!(self.tabs[index].route, Route::Subscriptions)
        };
        if index == self.active_tab {
            // show the neighbour first, then drop this one; when the closed
            // tab was the last, jump to the very top (Subscriptions)
            let to = if index + 1 < self.tabs.len() { index + 1 } else { 0 };
            self.switch_tab(to, window, cx);
        }
        let tab = self.tabs.remove(index);
        let closed_video = tab.playback.as_ref().map(|(id, ..)| id.clone());
        let had_own_player = tab.player.is_some();
        if let Some(player) = tab.player {
            if crate::ui::pip::owner(cx).as_ref() == Some(&player) {
                if let Some(pip) = crate::ui::pip::handle(cx) {
                    let _ = pip.update(cx, |_, window, cx| crate::ui::pip::close(window, cx));
                }
            }
            player.update(cx, |p, cx| p.release_tab_engine(cx));
        }
        // A shared player has no player on the tab: when the closed tab owned the
        // video still showing in the mini player, stop that video too.
        if !had_own_player {
            let playing = player(cx).read(cx).video.as_ref().map(|v| v.id.clone());
            if stops_closed_tab(
                store::settings_snapshot().miniplayer_on_leave,
                &self.route,
                closed_video.as_deref(),
                playing.as_deref(),
            ) {
                self.stop_shared_video(cx);
            }
        }
        if index < self.active_tab {
            self.active_tab -= 1;
        }
        // closing the active Subscriptions tab lands on Subscriptions again
        // (the base entry in the panel), not on an arbitrary neighbour
        if was_active && closed_is_subs {
            self.go(Route::Subscriptions, window, cx);
        }
        self.save_session(cx);
        cx.notify();
    }

    fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len() as isize;
        if n > 1 {
            let i = (self.active_tab as isize + step).rem_euclid(n) as usize;
            self.switch_tab(i, window, cx);
        }
    }

    /// A short name for a tab's page.
    /// A tab's label. A background tab's video isn't the one playing, and a channel
    /// may not be subscribed: both fall back to the titles seen this session (#386).
    fn tab_label(route: &Route, tab_player: Option<&Entity<Player>>, cx: &App) -> String {
        match route {
            Route::Watch { id, .. } => {
                let playing = |p: &Entity<Player>| {
                    p.read(cx).video.as_ref().filter(|v| &v.id == id && !v.title.is_empty()).map(|v| v.title.clone())
                };
                let title = playing(&player(cx)).or_else(|| tab_player.and_then(playing));
                if let Some(title) = &title {
                    remember_title(id, title);
                }
                title.or_else(|| known_title(id)).unwrap_or_else(|| t("Video").into())
            }
            Route::Channel(id) => store::subscriptions()
                .into_iter()
                .find(|s| &s.channel_id == id)
                .map(|s| s.name)
                .or_else(|| known_title(id))
                .unwrap_or_else(|| t("Channel").into()),
            r => r.title(),
        }
    }

    fn tab_icon(route: &Route) -> &'static str {
        match route {
            Route::Home | Route::Explore(_) => "house",
            Route::Shorts(_) => "zap",
            Route::Subscriptions | Route::Channels => "tv",
            Route::History => "history",
            Route::Library | Route::LocalPlaylist(_) | Route::Playlist(_) => "list-video",
            Route::Search(_) => "search",
            Route::Channel(_) => "circle-user",
            Route::Watch { .. } => "play",
            Route::Settings => "settings",
            Route::Downloads => "download",
        }
    }

    fn wl_route() -> Route {
        if crate::api::auth::signed_in() {
            Route::Playlist("WL".into())
        } else {
            store::playlists()
                .into_iter()
                .find(|pl| pl.name == "Watch later")
                .map(|pl| Route::LocalPlaylist(pl.id))
                .unwrap_or_else(|| Route::Playlist("WL".into()))
        }
    }

    fn favorites_route() -> Option<Route> {
        store::playlists()
            .into_iter()
            .find(|pl| pl.name == "Favorites")
            .map(|pl| Route::LocalPlaylist(pl.id))
    }

    /// The fixed base (Essentials) tabs of the Zen left panel, in order.
    fn base_tab_specs() -> Vec<(&'static str, Route)> {
        let s = store::settings_snapshot();
        let hidden = |k: &str| s.hidden_panel_items.iter().any(|x| x == k);
        let mut v: Vec<(&'static str, Route)> = Vec::new();
        if !s.hide_subscriptions_section && !hidden("subscriptions") {
            v.push(("subscriptions", Route::Subscriptions));
        }
        if !hidden("home") {
            v.push(("home", Route::Home));
        }
        if !s.hide_shorts && !hidden("shorts") {
            v.push(("shorts", Route::Shorts(None)));
        }
        if !hidden("history") {
            v.push(("history", Route::History));
        }
        if !hidden("playlists") {
            v.push(("playlists", Route::Library));
        }
        if !hidden("watch-later") {
            v.push(("watch-later", Self::wl_route()));
        }
        if !hidden("favorites") {
            if let Some(r) = Self::favorites_route() {
                v.push(("favorites", r));
            }
        }
        if !hidden("liked") && crate::api::auth::signed_in() {
            v.push(("liked", Route::Playlist("LL".into())));
        }
        if !hidden("downloads") {
            v.push(("downloads", Route::Downloads));
        }
        // a previously dragged order wins over the default one
        let order: Vec<String> = store::kv_get("base_tab_order").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if !order.is_empty() {
            v.sort_by_key(|(k, _)| order.iter().position(|o| o == k).unwrap_or(usize::MAX));
        }
        v
    }

    fn base_tab_icon(key: Option<&'static str>) -> Option<&'static str> {
        match key {
            Some("subscriptions") => Some("tv"),
            Some("shorts") => Some("zap"),
            Some("history") => Some("history"),
            Some("playlists") => Some("list-video"),
            Some("watch-later") => Some("clock"),
            Some("favorites") => Some("bookmark"),
            Some("liked") => Some("thumbs-up"),
            Some("downloads") => Some("download"),
            Some("home") => Some("house"),
            _ => None,
        }
    }

    fn base_tab_label(key: Option<&'static str>, fallback: String) -> String {
        match key {
            Some("watch-later") => t("Watch Later").to_string(),
            Some("favorites") => t("Favorites").to_string(),
            Some("liked") => t("Liked videos").to_string(),
            _ => fallback,
        }
    }

    pub fn restore_base_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        // the startup specs gate Liked on sign-in; restore must too, or
        // Settings resurrects a tab that vanishes again next restart
        if key == "liked" && !auth::signed_in() {
            return;
        }
        let route = match key {
            "subscriptions" => Route::Subscriptions,
            "shorts" => Route::Shorts(None),
            "history" => Route::History,
            "playlists" => Route::Library,
            "watch-later" => Self::wl_route(),
            "favorites" => match Self::favorites_route() {
                Some(r) => r,
                None => return,
            },
            "liked" => Route::Playlist("LL".into()),
            "downloads" => Route::Downloads,
            "home" => Route::Home,
            _ => return,
        };
        let static_key: &'static str = match key {
            "subscriptions" => "subscriptions",
            "shorts" => "shorts",
            "history" => "history",
            "playlists" => "playlists",
            "watch-later" => "watch-later",
            "favorites" => "favorites",
            "liked" => "liked",
            "downloads" => "downloads",
            "home" => "home",
            _ => return,
        };
        let vertical = store::settings_snapshot().vertical_tabs;
        if let Some(pos) = self.tabs.iter().position(|t| Self::same_tab_route(&t.route, &route)) {
            if vertical {
                // converting in place would strand a base tab among the
                // document tabs (the base block is a prefix invariant the
                // drag clamp and new-tab placement rely on): move it to
                // the end of the block instead
                let active_id = self.tabs[self.active_tab].id;
                let mut t = self.tabs.remove(pos);
                t.base_key = Some(static_key);
                t.pinned = true;
                let at = self.tabs.iter().position(|x| x.base_key.is_none()).unwrap_or(self.tabs.len());
                self.tabs.insert(at, t);
                self.active_tab = self.tabs.iter().position(|x| x.id == active_id).unwrap_or(0);
                self.save_session(cx);
            }
            cx.notify();
            return;
        }
        if !vertical {
            return;
        }
        let mut tab = Tab::new(self.next_tab_id, route, true);
        self.next_tab_id += 1;
        tab.base_key = Some(static_key);
        let at = self.tabs.iter().position(|t| t.base_key.is_none()).unwrap_or(self.tabs.len());
        self.tabs.insert(at, tab);
        self.save_session(cx);
        cx.notify();
    }

    fn base_row_pitch() -> f32 {
        let scale = store::settings_snapshot().ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
        (38. * scale).max(26.) + 4. * scale
    }

    /// Where a dragged base tab would land, clamped inside the base block.
    fn drag_insert_pos(from: usize, base_count: usize, pitch: f32, start_y: f32, cur_y: f32) -> usize {
        if base_count == 0 {
            return from;
        }
        let steps = ((cur_y - start_y) / pitch).round() as i32;
        (from as i32 + steps).clamp(0, base_count as i32 - 1) as usize
    }

    fn base_drag_insert_pos(&self, from: usize, start_y: f32, cur_y: f32) -> usize {
        let base_count = self.tabs.iter().take_while(|t| t.base_key.is_some()).count();
        Self::drag_insert_pos(from, base_count, Self::base_row_pitch(), start_y, cur_y)
    }

    /// Move the base tab with `id` to `to` (clamped to the block); the
    /// active tab index follows its tab. Returns true when order changed.
    fn apply_base_reorder(tabs: &mut Vec<Tab>, active_tab: &mut usize, id: u64, to: usize) -> bool {
        let Some(from) = tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        if tabs[from].base_key.is_none() {
            return false;
        }
        let base_count = tabs.iter().take_while(|t| t.base_key.is_some()).count();
        let to = to.min(base_count - 1);
        if to == from {
            return false;
        }
        let active_id = tabs[*active_tab].id;
        let tab = tabs.remove(from);
        tabs.insert(to, tab);
        *active_tab = tabs.iter().position(|t| t.id == active_id).unwrap_or(0);
        true
    }

    /// Move a base tab within the base block by drag distance; persists the
    /// base order so it survives restarts.
    fn reorder_base_tab(&mut self, id: u64, start_y: f32, cur_y: f32, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        if self.tabs[from].base_key.is_none() {
            return;
        }
        let to = self.base_drag_insert_pos(from, start_y, cur_y);
        if !Self::apply_base_reorder(&mut self.tabs, &mut self.active_tab, id, to) {
            return;
        }
        let order: Vec<String> = self.tabs.iter().filter_map(|t| t.base_key.map(|k| k.to_string())).collect();
        store::kv_set("base_tab_order", &serde_json::to_string(&order).unwrap_or_default());
        cx.notify();
    }

    fn hide_base_tab_at_key(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.base_key == Some(key)) else {
            return;
        };
        if self.tabs.len() < 2 {
            return;
        }
        if index == self.active_tab {
            let to = if index + 1 < self.tabs.len() { index + 1 } else { index - 1 };
            self.switch_tab(to, window, cx);
        }
        self.tabs.remove(index);
        if index < self.active_tab {
            self.active_tab -= 1;
        }
        store::update_settings(|s| {
            if !s.hidden_panel_items.iter().any(|k| k == key) {
                s.hidden_panel_items.push(key.to_string());
            }
        });
        self.save_session(cx);
        cx.notify();
    }

    fn playback_snapshot(route: &Route, ent: &Entity<Player>, cx: &App) -> Option<(String, Vec<VideoItem>, Option<usize>, f64, bool)> {
        let Route::Watch { id, .. } = route else {
            return None;
        };
        let pl = ent.read(cx);
        pl.video.as_ref().filter(|v| &v.id == id).map(|v| (v.id.clone(), pl.queue.clone(), pl.queue_pos, pl.time, pl.paused))
    }

    /// The playback snapshot that describes tab `i` right now: the live
    /// player for the shown tab (or a background tab's own player), else
    /// the snapshot parked on the tab when it was left — but only while
    /// that snapshot is still for the video the tab shows.
    fn effective_playback(&self, i: usize, cx: &App) -> Option<(String, Vec<VideoItem>, Option<usize>, f64, bool)> {
        let tab = &self.tabs[i];
        let route = if i == self.active_tab { &self.route } else { &tab.route };
        let parked = tab.playback.clone().filter(|(vid, ..)| matches!(route, Route::Watch { id, .. } if id == vid));
        if i == self.active_tab {
            Self::playback_snapshot(route, &player(cx), cx).or(parked)
        } else if let Some(ent) = &tab.player {
            Self::playback_snapshot(route, ent, cx).or(parked)
        } else {
            parked
        }
    }

    /// Persist the open document tabs (routes, pinned flags, watch
    /// playback) and which tab is active, so the next launch reopens the
    /// session exactly as left.
    fn save_session(&self, cx: &App) {
        let mut tabs = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            if tab.base_key.is_some() {
                continue;
            }
            let route = if i == self.active_tab { self.route.clone() } else { tab.route.clone() };
            let playback = self.effective_playback(i, cx).map(|(id, queue, pos, time, paused)| SessionPlayback { id, queue, pos, time, paused });
            tabs.push(SessionTab { route, pinned: tab.pinned, playback });
        }
        let active_route = Some(if self.tabs[self.active_tab].base_key.is_some() {
            self.tabs[self.active_tab].route.clone()
        } else {
            self.route.clone()
        });
        let state = SessionState { tabs, active_route };
        // never overwrite a good session with an empty value: a failed
        // serialization keeps the previous save instead of destroying it
        match serde_json::to_string(&state) {
            Ok(json) => store::kv_set(SESSION_KEY, &json),
            Err(error) => eprintln!("streamtube: could not serialize the tab session: {error}"),
        }
    }

    fn load_session() -> Option<SessionState> {
        store::kv_get(SESSION_KEY).and_then(|s| serde_json::from_str(&s).ok())
    }

    /// Rebuild document tabs from a saved session (deduped, capped);
    /// returns the tabs and the next free tab id.
    fn tabs_from_session(session: &SessionState, mut next_id: u64) -> (Vec<Tab>, u64) {
        let mut tabs: Vec<Tab> = Vec::new();
        for st in &session.tabs {
            if tabs.len() >= MAX_TABS.saturating_sub(1) {
                break;
            }
            if tabs.iter().any(|t| Self::same_tab_route(&t.route, &st.route)) {
                continue;
            }
            let mut tab = Tab::new(next_id, st.route.clone(), st.pinned);
            next_id += 1;
            tab.playback = st.playback.as_ref().map(|pb| (pb.id.clone(), pb.queue.clone(), pb.pos, pb.time, pb.paused));
            tabs.push(tab);
        }
        (tabs, next_id)
    }

    fn toggle_pin_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tabs.get(index).is_some_and(|t| t.base_key.is_some()) {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.pinned = !tab.pinned;
            self.save_session(cx);
            cx.notify();
        }
    }

    fn tab_bar_visible(&self) -> bool {
        self.tabs.len() >= 2 || store::settings_snapshot().always_show_tab_bar
    }

    /// The docked left panel in Zen mode: shown at sidebar widths and up,
    /// on every route, unless hidden by the panel toggle or set to
    /// auto-hide (which docks nothing; see the overlay instead).
    fn browser_tab_bar_shown(&self, cx: &App) -> bool {
        let s = store::settings_snapshot();
        s.vertical_tabs && s.panel_mode == "open" && !cx.global::<UiState>().panel_hidden && cx.global::<UiState>().viewport.width >= spx(NO_SIDEBAR_BELOW)
    }

    /// Advance both overlay springs toward their logical targets
    /// (`panel_overlay` / `topbar_overlay`) by the elapsed wall-clock
    /// time (clamped, so a backgrounded window cannot jump). Called at
    /// the top of both overlay renders; the second call in a frame sees
    /// ~zero elapsed and no-ops. While either spring is unsettled the
    /// next frame is requested, so a slide never freezes mid-flight
    /// waiting for unrelated input to trigger a render.
    fn step_chrome_springs(&mut self, window: &mut Window, cx: &App) {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.chrome_last_step).as_secs_f32().clamp(0.0, 0.05);
        self.chrome_last_step = now;
        if dt <= 0.0 {
            return;
        }
        let ui = cx.global::<UiState>();
        let panel_target = if ui.panel_overlay { 1.0 } else { 0.0 };
        let topbar_target = if ui.topbar_overlay { 1.0 } else { 0.0 };
        let (pos, vel) = spring_step(self.chrome_panel_pos, self.chrome_panel_vel, panel_target, dt);
        self.chrome_panel_pos = pos;
        self.chrome_panel_vel = vel;
        let (pos, vel) = spring_step(self.chrome_topbar_pos, self.chrome_topbar_vel, topbar_target, dt);
        self.chrome_topbar_pos = pos;
        self.chrome_topbar_vel = vel;
        let settled = |pos: f32, vel: f32, target: f32| (pos - target).abs() < 0.001 && vel.abs() < 0.01;
        if settled(self.chrome_panel_pos, self.chrome_panel_vel, panel_target) {
            self.chrome_panel_pos = panel_target;
            self.chrome_panel_vel = 0.0;
        }
        if settled(self.chrome_topbar_pos, self.chrome_topbar_vel, topbar_target) {
            self.chrome_topbar_pos = topbar_target;
            self.chrome_topbar_vel = 0.0;
        }
        if !settled(self.chrome_panel_pos, self.chrome_panel_vel, panel_target) || !settled(self.chrome_topbar_pos, self.chrome_topbar_vel, topbar_target) {
            window.request_animation_frame();
        }
    }

    /// Watchdog for missed hover-outs: a shown overlay whose pointer was
    /// last seen outside its zone long ago has no hide coming (the event
    /// was lost to a window exit or a zone unmount), so clear the shown
    /// flag directly; the springs animate the exit. The pointer position
    /// comes from the capture canvas in `render_panel_auto_overlay`.
    fn check_overlay_pointer(&mut self, cx: &mut Context<Self>) {
        let (pos, at, panel_shown, topbar_shown, idle) = {
            let ui = cx.global::<UiState>();
            (ui.panel_pointer, ui.panel_pointer_at, ui.panel_overlay, ui.topbar_overlay, ui.idle_immersive)
        };
        if !panel_shown && !topbar_shown {
            return;
        }
        let (Some(pos), Some(at)) = (Some(pos), at) else { return };
        let stale = at.elapsed();
        let scale = store::settings_snapshot().ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
        let pw = (232. * scale).max(168.);
        let zone_w = pw * self.chrome_panel_pos.clamp(0.0, 1.0) + 64.;
        let top = if idle { 0.0 } else { f32::from(spx(44.)) };
        let mut changed = false;
        {
            let ui = cx.global_mut::<UiState>();
            if panel_shown && pointer_gone(pos, zone_w, top, stale) {
                ui.panel_overlay = false;
                ui.panel_overlay_width = 0.0;
                ui.panel_hide_gen = ui.panel_hide_gen.wrapping_add(1);
                changed = true;
            }
            if ui.topbar_overlay
                && !ui.panel_overlay
                && stale > std::time::Duration::from_millis(900)
                && f32::from(pos.y) > f32::from(spx(44.))
            {
                // pointer demonstrably below the topbar strip for a beat:
                // the hover state is stale too, clear both
                ui.topbar_overlay = false;
                ui.topbar_hovered = false;
                ui.topbar_hide_gen = ui.topbar_hide_gen.wrapping_add(1);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn set_topbar_overlay(&mut self, visible: bool, cx: &mut Context<Self>) {
        let (hide_gen, was_visible) = {
            let ui = cx.global_mut::<UiState>();
            ui.topbar_hide_gen = ui.topbar_hide_gen.wrapping_add(1);
            ui.topbar_hovered = visible;
            (ui.topbar_hide_gen, ui.topbar_overlay)
        };
        if visible {
            if was_visible {
                return;
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                let _ = this.update(cx, |_, cx| {
                    let ui = cx.global_mut::<UiState>();
                    if ui.topbar_hide_gen == hide_gen && !ui.topbar_overlay {
                        ui.topbar_overlay = true;
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        if !was_visible {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(700)).await;
            let _ = this.update(cx, |_, cx| {
                let ui = cx.global_mut::<UiState>();
                if ui.topbar_hide_gen == hide_gen && ui.topbar_overlay && !ui.panel_overlay {
                    ui.topbar_overlay = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn set_panel_overlay(&mut self, visible: bool, cx: &mut Context<Self>) {
        // Every hover transition bumps the generation, cancelling the
        // opposite pending timer: borderline jitter at the zone edge then
        // neither flashes the panel in nor collapses it mid-glance.
        let (hide_gen, was_visible, last_x) = {
            let ui = cx.global_mut::<UiState>();
            ui.panel_hide_gen = ui.panel_hide_gen.wrapping_add(1);
            (ui.panel_hide_gen, ui.panel_overlay, ui.panel_last_x)
        };
        if visible {
            if was_visible {
                // already open: the generation bump alone cancels a
                // pending hide
                return;
            }
            // Show only after a short sustained hover, so sweeping the
            // pointer along the left edge (e.g. toward the topbar buttons)
            // doesn't flash the panel in on the way past.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                let _ = this.update(cx, |_, cx| {
                    let ui = cx.global_mut::<UiState>();
                    if ui.panel_hide_gen == hide_gen && !ui.panel_overlay {
                        let scale = store::settings_snapshot().ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
                        ui.panel_overlay_width = (232.0 * scale).max(168.0);
                        ui.panel_overlay = true;
                        // the side panel never appears without the top bar
                        ui.topbar_overlay = true;
                        ui.topbar_hide_gen = ui.topbar_hide_gen.wrapping_add(1);
                        crate::player::controller::player(cx).update(cx, |_, cx| cx.notify());
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        if !was_visible {
            return;
        }
        // Brief excursions off the panel shouldn't collapse it: only drop
        // the logical presence after a grace period; the spring in the
        // render then slides it out (and reverses smoothly on re-entry).
        // Leaving toward the window's left edge gets a longer grace than
        // leaving rightward into the page.
        let scale = store::settings_snapshot().ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
        let pw = (232. * scale).max(168.);
        let delay = if last_x < pw * 0.5 { 850 } else { 700 };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
            let _ = this.update(cx, |_, cx| {
                let ui = cx.global_mut::<UiState>();
                if ui.panel_hide_gen == hide_gen && ui.panel_overlay {
                    ui.panel_overlay = false;
                    ui.panel_overlay_width = 0.0;
                    // cancel the top bar's own timers; it goes away with
                    // the panel below, not before it
                    ui.topbar_hide_gen = ui.topbar_hide_gen.wrapping_add(1);
                    crate::player::controller::player(cx).update(cx, |_, cx| cx.notify());
                    cx.notify();
                }
            });
            cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
            let _ = this.update(cx, |_, cx| {
                let ui = cx.global_mut::<UiState>();
                if !ui.panel_overlay && !ui.topbar_hovered {
                    ui.topbar_overlay = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Navigate like a tab switch when the destination is already open
    /// (Zen panel mode): never repurpose the current document tab for a
    /// page that already has its own tab.
    fn go_or_switch(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if store::settings_snapshot().vertical_tabs {
            let found = self.tabs.iter().enumerate().find_map(|(i, t)| {
                let r = if i == self.active_tab { &self.route } else { &t.route };
                Self::same_tab_route(r, &route).then_some(i)
            });
            if let Some(i) = found {
                if i != self.active_tab {
                    self.switch_tab(i, window, cx);
                }
                return;
            }
        }
        self.go(route, window, cx);
    }

    /// The panel button beside the hamburger: a plain show/hide toggle for
    /// the docked side panel (docked behaviour vs auto-hide is a Settings
    /// choice, like in Zen; in auto-hide mode a press docks the panel
    /// instead of hiding its hover trigger). In classic mode it collapses
    /// the sidebar to its rail and back; in drawer contexts it toggles
    /// the drawer.
    fn toggle_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if store::settings_snapshot().vertical_tabs && window.viewport_size().width >= spx(NO_SIDEBAR_BELOW) {
            // The button shows/hides the docked side panel. In auto-hide
            // mode the panel is invisibly armed at rest, so a press docks
            // it (back to the side panel) instead of hiding the trigger;
            // auto-hide itself is re-enabled from Settings or the menu.
            let mode = store::settings_snapshot().panel_mode.clone();
            let hidden = cx.global::<UiState>().panel_hidden;
            if hidden {
                cx.global_mut::<UiState>().panel_hidden = false;
                store::kv_set("left_panel_hidden", "false");
            } else if mode == "auto" {
                store::update_settings(|s| s.panel_mode = "open".to_string());
                let ui = cx.global_mut::<UiState>();
                ui.panel_overlay = false;
                ui.sidebar_hover = false;
            } else {
                cx.global_mut::<UiState>().panel_hidden = true;
                cx.global_mut::<UiState>().panel_overlay = false;
                store::kv_set("left_panel_hidden", "true");
            }
        } else if self.menu_is_drawer(window) {
            self.drawer_open ^= true;
        } else {
            // classic sidebar: the toggle collapses it to the rail and back
            let open = {
                let ui = cx.global_mut::<UiState>();
                ui.sidebar_open = !ui.sidebar_open;
                ui.sidebar_hover = false;
                ui.sidebar_open
            };
            store::kv_set("sidebar_open", &open.to_string());
        }
        cx.refresh_windows();
    }

    /// The hamburger menu: app commands, not the panel (that has its own
    /// panel icon beside it, like in VS Code).
    fn open_app_menu(&mut self, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let s = store::settings_snapshot();
        let mut items = vec![
            MenuItem::new("plus", t("New Tab"), |window, cx| {
                if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                    app.update(cx, |a, cx| a.new_tab(Route::Home, true, window, cx));
                }
            }),
            MenuItem::new("history", t("History"), |window, cx| {
                if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                    app.update(cx, |a, cx| a.go_or_switch(Route::History, window, cx));
                }
            }),
            MenuItem::new("list-video", t("Playlists"), |window, cx| {
                if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                    app.update(cx, |a, cx| a.go_or_switch(Route::Library, window, cx));
                }
            }),
            MenuItem::new("download", t("Downloads"), |window, cx| {
                if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                    app.update(cx, |a, cx| a.go_or_switch(Route::Downloads, window, cx));
                }
            }),
            MenuItem::new("settings", t("Settings"), |window, cx| {
                if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                    app.update(cx, |a, cx| a.go_or_switch(Route::Settings, window, cx));
                }
            }),
        ];
        if s.vertical_tabs {
            // show/hide lives on the panel button; the menu only carries the
            // auto-hide behaviour toggle (also in Settings)
            let auto = s.panel_mode == "auto";
            items.push(
                MenuItem::new(if auto { "check" } else { "panel-left" }, t("Auto-hide panel"), |_, cx| {
                    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                        app.update(cx, |_, cx| {
                            store::update_settings(|s| s.panel_mode = if s.panel_mode == "auto" { "open".into() } else { "auto".into() });
                            cx.refresh_windows();
                        });
                    }
                })
                .divider(true),
            );
        } else {
            let (icon, label) = if cx.global::<UiState>().sidebar_open {
                ("panel-left-close", t("Collapse panel"))
            } else {
                ("panel-left-open", t("Expand panel"))
            };
            items.push(
                MenuItem::new(icon, label, |window, cx| {
                    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                        app.update(cx, |a, cx| a.toggle_panel(window, cx));
                    }
                })
                .divider(true),
            );
        }
        open_menu(pos, items, window, cx);
    }

    fn render_tabs(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // with the Zen left panel shown (docked or auto-hide) the strip is redundant
        {
            let s = store::settings_snapshot();
            if s.vertical_tabs && !cx.global::<UiState>().panel_hidden && cx.global::<UiState>().viewport.width >= spx(NO_SIDEBAR_BELOW) {
                return None;
            }
        }
        if !self.tab_bar_visible() {
            return None;
        }
        let p = pal(cx);
        let mut strip = div()
            .id("tabs")
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(spx(TAB_BAR_HEIGHT))
            .px_3()
            .bg(p.bg)
            .border_b_1()
            .border_color(p.border)
            .overflow_x_scroll();
        for i in 0..self.tabs.len() {
            let active = i == self.active_tab;
            let pinned = self.tabs[i].pinned;
            let route = if active { self.route.clone() } else { self.tabs[i].route.clone() };
            let id = self.tabs[i].id;
            let label = Self::tab_label(&route, self.tabs[i].player.as_ref(), cx);
            let label = Self::base_tab_label(self.tabs[i].base_key, label);
            strip = strip.child(
                div()
                    .id(("tab", id))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(spx(30.).max(px(22.)))
                    .pl_3()
                    .pr_1()
                    .w(if pinned { spx(160.).max(px(80.)) } else { spx(200.).max(px(90.)) })
                    .rounded_lg()
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.surface2))
                    .when(!active, |d| d.hover(|d| d.bg(p.hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                            this.switch_tab(i, window, cx);
                        }
                    }))
                    // middle click closes (unless pinned), like a browser tab
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                this.close_tab(i, false, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let can_close = this.tabs.len() > 1;
                            let mut items = vec![MenuItem::new(
                                "pin",
                                t(if pinned { "Unpin tab" } else { "Pin tab" }),
                                move |_, cx| {
                                    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                                        app.update(cx, |a, cx| {
                                            if let Some(idx) = a.tabs.iter().position(|t| t.id == id) {
                                                a.toggle_pin_tab(idx, cx);
                                            }
                                        });
                                    }
                                },
                            )];
                            if can_close {
                                items.push(MenuItem::new("x", t("Close tab"), move |window, cx| {
                                    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                                        app.update(cx, |a, cx| {
                                            if let Some(idx) = a.tabs.iter().position(|t| t.id == id) {
                                                a.close_tab(idx, true, window, cx);
                                            }
                                        });
                                    }
                                }));
                            }
                            open_menu(ev.position, items, window, cx);
                        }),
                    )
                    .child(icon(Self::tab_icon(&route)).size_4().text_color(if active { p.accent } else { p.text2 }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_sm()
                            .text_color(if active { p.text } else { p.text2 })
                            .child(label),
                    )
                    .when(pinned, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(spx(22.))
                                .child(icon("pin").size_3p5().text_color(p.accent)),
                        )
                        .child(
                            div()
                                .id(("tab-close", id))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(spx(22.))
                                .rounded_md()
                                .hover(|d| d.bg(p.hover))
                                .child(icon("x").size_3p5().text_color(p.text2))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                        this.close_tab(i, true, window, cx);
                                    }
                                })),
                        )
                    })
                    .when(!pinned, |d| {
                        d.child(
                            div()
                                .id(("tab-close", id))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(spx(22.))
                                .rounded_md()
                                .hover(|d| d.bg(p.hover))
                                .child(icon("x").size_3p5().text_color(p.text2))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                        this.close_tab(i, true, window, cx);
                                    }
                                })),
                        )
                    }),
            );
        }
        strip = strip.child(
            div()
                .id("tab-new")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(spx(30.))
                .rounded_lg()
                .cursor_pointer()
                .hover(|d| d.bg(p.hover))
                .child(icon("plus").size_4().text_color(p.text2))
                .on_click(cx.listener(|this, _, window, cx| this.new_tab(Route::Home, true, window, cx))),
        );
        Some(strip.into_any_element())
    }

    /// The open-tab rows of the left panel: icon-only when compact (panel
    /// rail), icon + label + close/pin affordances when expanded.
    fn render_panel_tab_rows(&mut self, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let drag_state = window
            .use_state(cx, |_, _| std::rc::Rc::new(std::cell::Cell::new(PanelTabDrag::default())))
            .read(cx)
            .clone();
        let scale = store::settings_snapshot().ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
        let m = move |v: f32| px(v * scale);
        // which video each live player is on, and whether it is playing
        let mut playing_by_video: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        {
            let mut entities = vec![player(cx)];
            for e in tab_players(cx) {
                if e.entity_id() != entities[0].entity_id() {
                    entities.push(e);
                }
            }
            for e in &entities {
                let pl = e.read(cx);
                if let Some(v) = &pl.video {
                    let playing = !pl.paused && !pl.eof && pl.error.is_none() && pl.init_error.is_none();
                    playing_by_video.insert(v.id.clone(), playing);
                }
            }
        }
        let mut col = div().relative().flex().flex_col().gap_1();
        let mut base_divider_done = false;
        let drag = drag_state.get();
        let drag_active = drag.id.is_some() && drag.moved;
        let drag_from = drag.id.and_then(|did| self.tabs.iter().position(|t| t.id == did));
        let drag_to = drag_from.map(|from| self.base_drag_insert_pos(from, drag.start_y, drag.cur_y));
        let row_pitch = Self::base_row_pitch();
        let base_count = self.tabs.iter().take_while(|t| t.base_key.is_some()).count();
        for i in 0..self.tabs.len() {
            let active = i == self.active_tab;
            let pinned = self.tabs[i].pinned;
            let route = if active { self.route.clone() } else { self.tabs[i].route.clone() };
            let id = self.tabs[i].id;
            let label = Self::tab_label(&route, self.tabs[i].player.as_ref(), cx);
            let label = Self::base_tab_label(self.tabs[i].base_key, label);
            if !base_divider_done && self.tabs[i].base_key.is_none() {
                base_divider_done = true;
                if self.tabs.iter().any(|t| t.base_key.is_some()) {
                    col = col.child(div().mx_1().my_1().h(px(1.)).bg(p.border));
                }
            }
            // Essentials: rendered like the old navigation entries, but
            // behave as tabs (switch on click, Hide on right-click, no
            // close affordances at all)
            if let Some(key) = self.tabs[i].base_key {
                let hide_menu = cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let items = vec![MenuItem::new("eye-off", t("Hide"), move |window, cx| {
                        if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                            app.update(cx, |a, cx| a.hide_base_tab_at_key(key, window, cx));
                        }
                    })];
                    open_menu(ev.position, items, window, cx);
                });
                if compact {
                    col = col.child(
                        div()
                            .id(("vtab", id))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1p5()
                            .py_3p5()
                            .w_full()
                            .px_1()
                            .rounded_xl()
                            .cursor_pointer()
                            .when(active, |d| d.bg(p.chip))
                            .hover(move |s| s.bg(p.hover))
                            .child(icon(Self::base_tab_icon(Some(key)).unwrap_or_else(|| Self::tab_icon(&route))).size_5().text_color(if active { p.accent } else { p.text }))
                            .child(div().w_full().truncate().text_center().text_size(spx(10.)).text_color(p.text).child(label))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                    this.switch_tab(i, window, cx);
                                }
                            }))
                            .on_mouse_down(MouseButton::Right, hide_menu),
                    );
                } else {
                    let drag = drag_state.get();
                    let dragged = drag.id == Some(id);
                    // the ghost itself stops at the block's edges: a base
                    // tab cannot be dragged above or below the block
                    let dy = if dragged {
                        (drag.cur_y - drag.start_y).clamp(
                            -(i as f32) * row_pitch,
                            ((base_count - 1).saturating_sub(i) as f32) * row_pitch,
                        )
                    } else {
                        0.
                    };
                    // neighbours slide aside with a spring while dragging
                    let shift = if drag_active && !dragged {
                        let target = match (drag_from, drag_to) {
                            (Some(from), Some(to)) if to > from && i > from && i <= to => -row_pitch,
                            (Some(from), Some(to)) if to < from && i >= to && i < from => row_pitch,
                            _ => 0.,
                        };
                        gpui_kit::base::spring(
                            format!("reorder-shift-{id}"),
                            target,
                            gpui_kit::base::Spring::new(std::time::Duration::from_millis(260)).with_epsilon(1.0),
                            window,
                            cx,
                        )
                    } else {
                        0.
                    };
                    let row = div()
                            .id(("vtab", id))
                            .relative()
                            .top(px(if dragged { dy } else { shift }))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_5()
                            .px_3()
                            .h(spx(38.).max(px(26.)))
                            .w_full()
                            .rounded_lg()
                            .cursor_pointer()
                            .text_sm()
                            .text_color(p.text)
                            .when(active, |d| d.bg(p.chip).font_weight(FontWeight::MEDIUM))
                            .when(dragged, |d| d.bg(p.surface2).shadow_lg())
                            .hover(move |s| s.bg(p.hover))
                            .child(div().flex().flex_none().items_center().justify_center().size(spx(24.).max(px(16.))).child(icon(Self::base_tab_icon(Some(key)).unwrap_or_else(|| Self::tab_icon(&route))).size_5().text_color(if active { p.accent } else { p.text })))
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let drag_state = drag_state.clone();
                                    move |_, ev: &MouseDownEvent, _, cx| {
                                        drag_state.set(PanelTabDrag {
                                            id: Some(id),
                                            start_y: f32::from(ev.position.y),
                                            cur_y: f32::from(ev.position.y),
                                            moved: false,
                                        });
                                        // mount the capture canvas (below) right away
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_click(cx.listener({
                                let drag_state = drag_state.clone();
                                move |this, _, window, cx| {
                                    let d = drag_state.get();
                                    // any moved drag suppresses this click: the
                                    // pointer may be released over a different row
                                    let was_moved = d.id.is_some() && d.moved;
                                    drag_state.set(PanelTabDrag::default());
                                    if was_moved {
                                        return;
                                    }
                                    if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                        this.switch_tab(i, window, cx);
                                    }
                                }
                            }))
                            .on_mouse_down(MouseButton::Right, hide_menu);
                    // the dragged row floats above its neighbours
                    col = if dragged { col.child(deferred(row)) } else { col.child(row) };
                }
                continue;
            }
            if compact {
                col = col.child(
                    div()
                        .id(("vtab", id))
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(m(34.).max(px(24.)))
                        .w_full()
                        .rounded_lg()
                        .cursor_pointer()
                        .when(active, |d| d.bg(p.surface2))
                        .when(!active, |d| d.hover(|d| d.bg(p.hover)))
                        .child(icon(Self::tab_icon(&route)).size_4().text_color(if active { p.accent } else { p.text2 }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                this.switch_tab(i, window, cx);
                            }
                        })),
                );
                continue;
            }
            let playing = match &route {
                Route::Watch { id, .. } => playing_by_video.get(id).copied(),
                Route::Shorts(Some(id)) => playing_by_video.get(id).copied(),
                _ => None,
            };
            col = col.child(
                div()
                    .id(("vtab", id))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(m(34.).max(px(24.)))
                    .w_full()
                    .px_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.surface2))
                    .when(!active, |d| d.hover(|d| d.bg(p.hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                            this.switch_tab(i, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                this.close_tab(i, false, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let base_key = this.tabs[i].base_key;
                            let mut items: Vec<MenuItem> = Vec::new();
                            if let Some(key) = base_key {
                                items.push(MenuItem::new("eye-off", t("Hide"), move |window, cx| {
                                    if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                                        app.update(cx, |a, cx| a.hide_base_tab_at_key(key, window, cx));
                                    }
                                }));
                            } else {
                                items.push(MenuItem::new(
                                    "pin",
                                    t(if pinned { "Unpin tab" } else { "Pin tab" }),
                                    move |_, cx| {
                                        if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                                            app.update(cx, |a, cx| {
                                                if let Some(idx) = a.tabs.iter().position(|t| t.id == id) {
                                                    a.toggle_pin_tab(idx, cx);
                                                }
                                            });
                                        }
                                    },
                                ));
                                if this.tabs.len() > 1 {
                                    items.push(MenuItem::new("x", t("Close tab"), move |window, cx| {
                                        if let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) {
                                            app.update(cx, |a, cx| {
                                                if let Some(idx) = a.tabs.iter().position(|t| t.id == id) {
                                                    a.close_tab(idx, true, window, cx);
                                                }
                                            });
                                        }
                                    }));
                                }
                            }
                            open_menu(ev.position, items, window, cx);
                        }),
                    )
                    .child(icon(Self::tab_icon(&route)).size_4().text_color(if active { p.accent } else { p.text2 }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_sm()
                            .text_color(if active { p.text } else { p.text2 })
                            .child(label),
                    )
                    .when(playing == Some(true), |d| {
                        d.child(icon("volume-2").size_3p5().text_color(p.accent))
                    })
                    .when(playing == Some(false), |d| {
                        d.child(icon("volume-x").size_3p5().text_color(p.text2))
                    })
                    .when(pinned, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .child(icon("pin").size_3p5().text_color(p.accent)),
                        )
                        .child(
                            div()
                                .id(("vtab-close", id))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded_md()
                                .hover(|d| d.bg(p.hover))
                                .child(icon("x").size_3p5().text_color(p.text2))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                        if let Some(key) = this.tabs[i].base_key {
                                            this.hide_base_tab_at_key(key, window, cx);
                                        } else {
                                            this.close_tab(i, true, window, cx);
                                        }
                                    }
                                })),
                        )
                    })
                    .when(!pinned, |d| {
                        d.child(
                            div()
                                .id(("vtab-close", id))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded_md()
                                .hover(|d| d.bg(p.hover))
                                .child(icon("x").size_3p5().text_color(p.text2))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                                        this.close_tab(i, true, window, cx);
                                    }
                                })),
                        )
                    }),
            );
        }
        if drag_active {
            if let Some(to) = drag_to {
                let y = to as f32 * row_pitch - 2. * scale - 5.;
                col = col.child(
                    div()
                        .id("reorder-insert-line")
                        .absolute()
                        .left(spx(6.))
                        .right(spx(6.))
                        .top(px(y))
                        .h(px(10.))
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().flex_none().size(px(8.)).rounded_full().bg(p.accent))
                        .child(div().flex_1().h(px(2.)).rounded_full().bg(p.accent)),
                );
            }
        }
        // Track the pointer at window level (capture phase) while the
        // expanded rows are mounted: row-local handlers lose fast flicks
        // that leave the row, which used to strand the drag state and eat
        // the next click. Always mounted in expanded mode so the handlers
        // are registered before the first press, not after it.
        if !compact {
            let ent_drag = drag_state.clone();
            let ent = cx.entity().downgrade();
            col = col.child(
                canvas(|_, _, _| (), {
                    let ent_drag = ent_drag.clone();
                    let ent = ent.clone();
                    move |_, _, window, _| {
                        window.on_mouse_event({
                            let ent_drag = ent_drag.clone();
                            let ent = ent.clone();
                            move |ev: &MouseMoveEvent, phase, _, cx| {
                                if !phase.capture() {
                                    return;
                                }
                                let mut d = ent_drag.get();
                                if d.id.is_none() {
                                    return;
                                }
                                if ev.pressed_button != Some(MouseButton::Left) {
                                    // released outside the window between
                                    // moves: abandon the stranded drag
                                    ent_drag.set(PanelTabDrag::default());
                                    if let Some(ent) = ent.upgrade() {
                                        let _ = ent.update(cx, |_, cx| cx.notify());
                                    }
                                    return;
                                }
                                d.cur_y = f32::from(ev.position.y);
                                if (d.cur_y - d.start_y).abs() > 6. {
                                    d.moved = true;
                                }
                                ent_drag.set(d);
                                if let Some(ent) = ent.upgrade() {
                                    let _ = ent.update(cx, |_, cx| cx.notify());
                                }
                            }
                        });
                        window.on_mouse_event({
                            let ent_drag = ent_drag.clone();
                            let ent = ent.clone();
                            move |ev: &MouseUpEvent, phase, _, cx| {
                                if !phase.capture() || ev.button != MouseButton::Left {
                                    return;
                                }
                                let d = ent_drag.get();
                                if d.id.is_none() || !d.moved {
                                    return;
                                }
                                if let Some(ent) = ent.upgrade() {
                                    let cur_y = f32::from(ev.position.y);
                                    let _ = ent.update(cx, |a, cx| a.reorder_base_tab(d.id.unwrap(), d.start_y, cur_y, cx));
                                }
                                // consume the drop: reset here and keep the
                                // following click from switching tabs
                                ent_drag.set(PanelTabDrag::default());
                                cx.stop_propagation();
                            }
                        });
                        window.on_mouse_event({
                            let ent_drag = ent_drag.clone();
                            let ent = ent.clone();
                            move |ev: &MouseDownEvent, phase, _, cx| {
                                if !phase.capture() || ev.button != MouseButton::Left {
                                    return;
                                }
                                // a fresh press while a drag is still marked
                                // active means the release happened outside
                                // the window: abandon the stranded drag
                                if ent_drag.get().id.is_some() {
                                    ent_drag.set(PanelTabDrag::default());
                                    if let Some(ent) = ent.upgrade() {
                                        let _ = ent.update(cx, |_, cx| cx.notify());
                                    }
                                }
                            }
                        });
                    }
                })
                .absolute()
                .inset_0(),
            );
        }
        col.into_any_element()
    }

    /// The single left panel (Zen mode): the scrollable tab list (fixed
    /// base/Essentials tabs first, then open document tabs), new-tab /
    /// Settings row, and mini-player at the bottom. Collapsed is an icon
    /// rail of the same list.
    fn render_left_panel(&mut self, force_expanded: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let s = store::settings_snapshot();
        let ui = *cx.global::<UiState>();
        let expanded = force_expanded || ui.sidebar_open || (s.sidebar_hover && ui.sidebar_hover);
        let scale = s.ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
        let m = move |v: f32| px(v * scale);
        if !expanded {
            let rail_col = div()
                .id("left-panel-rail")
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .w(spx(COLLAPSED_SIDEBAR_WIDTH).max(px(52.)))
                .h_full()
                .px_1()
                .pt_1()
                .bg(p.bg)
                .border_r_1()
                .border_color(p.border)
                .child(
                    div()
                        .id("left-panel-tabs-rail")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap_1()
                        .overflow_y_scroll()
                        .child(self.render_panel_tab_rows(true, window, cx)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .pt_1()
                        .child(icon_button("lp-new-rail", "plus", cx).on_click(cx.listener(|this, _, window, cx| this.new_tab(Route::Home, true, window, cx))))
                        .child(icon_button("lp-settings-rail", "settings", cx).on_click(cx.listener(|this, _, window, cx| this.go_or_switch(Route::Settings, window, cx)))),
                );
            if s.sidebar_hover {
                return div()
                    .id("left-panel-hover-zone")
                    .flex()
                    .flex_none()
                    .h_full()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_sidebar_hover(*hovered, cx)))
                    .child(rail_col)
                    .into_any_element();
            }
            return rail_col.into_any_element();
        }
        let mut col = div()
            .id("left-panel")
            .flex()
            .flex_col()
            .flex_none()
            .w(m(232.).max(px(168.)))
            .h_full()
            .px_2()
            .pt_1()
            .pb_2()
            .bg(p.bg)
            .border_r_1()
            .border_color(p.border);
        col = col
            .child(
                div()
                    .id("left-panel-tabs")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_1()
                    .overflow_y_scroll()
                    .child(self.render_panel_tab_rows(false, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .pt_2()
                    .child(
                        div()
                            .id("left-panel-new")
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .h(m(30.).max(px(22.)))
                            .rounded_lg()
                            .cursor_pointer()
                            .hover(|d| d.bg(p.hover))
                            .child(icon("plus").size_4().text_color(p.text2))
                            .on_click(cx.listener(|this, _, window, cx| this.new_tab(Route::Home, true, window, cx))),
                    )
                    .child(icon_button("left-panel-settings", "settings", cx).on_click(cx.listener(|this, _, window, cx| this.go_or_switch(Route::Settings, window, cx)))),
            );
        if let Some(mini) = self.render_tab_mini_player(cx) {
            col = col.child(div().mx_1().mt_2().h(px(1.)).bg(p.border)).child(mini);
        }
        if s.sidebar_hover && !ui.sidebar_open {
            return div()
                .id("left-panel-hover-zone")
                .flex()
                .flex_none()
                .h_full()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_sidebar_hover(*hovered, cx)))
                .child(col)
                .into_any_element();
        }
        col.into_any_element()
    }

    /// While a video fills the window, the top bar is an overlay: a strip
    /// at the top edge slides it in over the video on hover.
    fn render_topbar_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.step_chrome_springs(window, cx);
        if !cx.global::<UiState>().idle_immersive {
            // not over a playing-full video any more: a standalone topbar
            // overlay must not stay latched for the next video (the panel
            // coupling re-arms it when the panel actually shows)
            let ui = cx.global_mut::<UiState>();
            if ui.topbar_overlay && !ui.panel_overlay {
                ui.topbar_overlay = false;
                ui.topbar_hide_gen = ui.topbar_hide_gen.wrapping_add(1);
            }
            return None;
        }
        // same spring dynamics as the panel slide, so the two overlays
        // travel together instead of racing different clocks; the zone
        // grows continuously with progress (14px trigger strip hidden,
        // 44px bar shown) instead of jumping between heights
        let pos = self.chrome_topbar_pos.clamp(0.0, 1.0);
        let mut zone = div()
            .id("topbar-auto-zone")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(spx((44. * pos).max(14.)))
            .occlude()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_topbar_overlay(*hovered, cx)));
        if pos > 0.002 || cx.global::<UiState>().topbar_overlay {
            let bar = self.render_topbar(window, cx);
            zone = zone.child(
                div()
                    .id("topbar-auto")
                    .relative()
                    .h(spx(44.))
                    .top(spx(-44. * (1. - pos)))
                    .shadow_lg()
                    .child(bar),
            );
        }
        Some(zone.into_any_element())
    }

    /// Auto-hide mode: an invisible strip at the left edge; hovering it (or
    /// the panel it reveals) slides the expanded panel in over the page.
    /// The slide is a target-driven spring owned by AppView (see
    /// `step_chrome_springs`), so reversing direction mid-flight keeps
    /// position and velocity, and remounts cannot reset it.
    fn render_panel_auto_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.step_chrome_springs(window, cx);
        let s = store::settings_snapshot();
        // auto-hide mode, or a playing-full video (where the docked panel
        // is hidden by the shell and only the overlay can appear)
        let playing_full = cx.global::<UiState>().idle_immersive;
        if !s.vertical_tabs || (s.panel_mode != "auto" && !playing_full) || cx.global::<UiState>().panel_hidden || cx.global::<UiState>().viewport.width < spx(NO_SIDEBAR_BELOW) {
            // the overlay context is gone (mode switch, panel hidden by
            // its button, narrow window): don't let stale shown-flags
            // resurrect the overlay on the next visit to this mode
            let ui = cx.global_mut::<UiState>();
            if ui.panel_overlay || ui.topbar_overlay {
                ui.panel_overlay = false;
                ui.panel_overlay_width = 0.0;
                ui.topbar_overlay = false;
                ui.panel_hide_gen = ui.panel_hide_gen.wrapping_add(1);
                ui.topbar_hide_gen = ui.topbar_hide_gen.wrapping_add(1);
            }
            return None;
        }
        let scale = s.ui_scale.clamp(store::UI_SCALE_MIN, store::UI_SCALE_MAX);
        let pw = (232. * scale).max(168.);
        let pos = self.chrome_panel_pos.clamp(0.0, 1.0);
        let x = -pw * (1.0 - pos);
        let mut zone = div()
            .id("panel-auto-zone")
            .absolute()
            .left_0()
            .bottom_0()
            // continuous with the slide: a 56px trigger strip when hidden,
            // the panel's width plus a hover margin once shown — no abrupt
            // zone jump for the pointer to fall out of mid-gesture
            .w(spx((pw * pos + 64.).max(56.)))
            // block hover/clicks from reaching the page under the panel
            .occlude()
            .on_mouse_move(cx.listener(|_, ev: &MouseMoveEvent, _, cx| {
                cx.global_mut::<UiState>().panel_last_x = f32::from(ev.position.x);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_panel_overlay(*hovered, cx)));
        // While a video fills the window the top bar is hidden, so the
        // panel zone extends to the very top (the topbar overlay, which
        // always appears together with it, paints over the corner).
        zone = if playing_full { zone.top_0() } else { zone.top(spx(44.)) };
        // Keep the panel mounted even when fully slid out (x == -pw, off the
        // left edge): unmounting it would reset the tab list's scroll to top.
        let panel = self.render_left_panel(true, window, cx);
        zone = zone.child(
            div()
                .id("panel-auto")
                .relative()
                .left(px(x))
                .h_full()
                .when(pos > 0.02, |d| d.shadow_2xl())
                .child(panel),
        );
        // Track the pointer at window level while shown, so the watchdog
        // (check_overlay_pointer) can see a leave that no hover event
        // reported (window exit, zone unmount) and recover the hide.
        if cx.global::<UiState>().panel_overlay || cx.global::<UiState>().topbar_overlay || pos > 0.01 {
            zone = zone.child(
                canvas(|_, _, _| (), move |_, _, window, _| {
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if !phase.capture() {
                            return;
                        }
                        let ui = cx.global_mut::<UiState>();
                        ui.panel_pointer = ev.position;
                        ui.panel_pointer_at = Some(std::time::Instant::now());
                        ui.panel_last_x = f32::from(ev.position.x);
                    });
                })
                .absolute()
                .inset_0(),
            );
        }
        Some(zone.into_any_element())
    }

    /// Which tab owns a video: by its live route, its parked playback
    /// snapshot, or its own player in independent-tab-playback mode.
    fn tab_index_for_video(&self, vid: &str, cx: &App) -> Option<usize> {
        for i in 0..self.tabs.len() {
            let route = if i == self.active_tab { &self.route } else { &self.tabs[i].route };
            let route_id = match route {
                Route::Watch { id, .. } => Some(id.as_str()),
                Route::Shorts(Some(id)) => Some(id.as_str()),
                _ => None,
            };
            if route_id == Some(vid) {
                return Some(i);
            }
            if let Some((pid, ..)) = &self.tabs[i].playback {
                if pid == vid {
                    return Some(i);
                }
            }
            if let Some(pl) = &self.tabs[i].player {
                if pl.read(cx).video.as_ref().is_some_and(|v| v.id == vid) {
                    return Some(i);
                }
            }
        }
        None
    }

    /// The latest playing video as a compact player at the bottom of the
    /// browser tab bar: title, play/pause and mute. Only the most recently
    /// playing tab is shown.
    fn render_tab_mini_player(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = pal(cx);
        // no mini-player anywhere when the user turned the behaviour off
        // (independent background playback keeps its controls either way)
        let s = store::settings_snapshot();
        if !s.miniplayer_on_leave && !s.independent_tab_playback {
            return None;
        }
        let mut entities = vec![player(cx)];
        for e in tab_players(cx) {
            if e.entity_id() != entities[0].entity_id() {
                entities.push(e);
            }
        }
        let mut latest: Option<(Entity<Player>, String, String, String, bool, bool)> = None;
        for e in entities {
            let pl = e.read(cx);
            if let Some(v) = &pl.video {
                if !pl.eof {
                    latest = Some((e.clone(), v.id.clone(), v.title.clone(), v.channel_name.clone(), pl.paused, pl.muted));
                }
            }
        }
        let (entity, vid, title, channel, paused, muted) = latest?;
        let owner = self.tab_index_for_video(&vid, cx);
        let ent_play = entity.clone();
        let ent_mute = entity.clone();
        let mut card = div()
            .id("tab-mini-player")
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .bg(p.surface2)
            .child(
                div()
                    .id("tab-mini-title")
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(title))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(i) = owner {
                            this.switch_tab(i, window, cx);
                        }
                    })),
            );
        if !channel.is_empty() {
            card = card.child(div().px_2().truncate().text_xs().text_color(p.text2).child(channel));
        }
        card = card.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("tab-mini-playpause")
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .h(spx(26.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover))
                        .child(icon(if paused { "play-fill" } else { "pause-fill" }).size_4().text_color(p.text))
                        .on_click(move |_, _, cx| {
                            ent_play.update(cx, |pl, cx| pl.toggle_pause_with_feedback(cx));
                        }),
                )
                .child(
                    div()
                        .id("tab-mini-mute")
                        .flex()
                        .flex_none()
                        .size(spx(26.))
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover))
                        .child(icon(if muted { "volume-x" } else { "volume-2" }).size_4().text_color(p.text))
                        .on_click(move |_, _, cx| {
                            ent_mute.update(cx, |pl, cx| pl.toggle_mute_with_feedback(cx));
                        }),
                )
        );
        Some(card.into_any_element())
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.back_inner(false, window, cx);
    }

    /// `keep_playing` is set only by the explicit Miniplayer action, which must
    /// still minimize even when automatic minimization is turned off.
    fn back_inner(&mut self, keep_playing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((r, p)) = self.history.pop() {
            crate::ui::slot::clear_slot(cx);
            let cur_r = std::mem::replace(&mut self.route, r);
            let cur_p = std::mem::replace(&mut self.page, p);
            pause_short_on_leave(&cur_r, &self.route, cx);
            self.note_video_page();
            if !keep_playing {
                let new_route = self.route.clone();
                self.stop_on_leave(&cur_r, &new_route, cx);
            }
            if let Route::Watch { id, .. } = &cur_r {
                let id = id.clone();
                self.remember_tab_video(&id, cx);
            }
            self.forward.push((cur_r, cur_p));
            if cx.global::<UiState>().fullscreen && !matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) {
                toggle_fullscreen(window, cx);
            }
            // If we return to a watch page for a different video than is playing, rebuild it
            if let Route::Watch { id, .. } = &self.route {
                let playing = player(cx).read(cx).video.as_ref().map(|v| v.id.clone());
                if playing.as_deref() != Some(id.as_str()) {
                    self.page = build_page(&self.route.clone(), window, cx);
                }
            }
            window.set_window_title(&format!("{} - BetterTube", self.route.title()));
            self.save_session(cx);
            cx.notify();
        }
    }

    pub fn forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((r, p)) = self.forward.pop() {
            crate::ui::slot::clear_slot(cx);
            let cur_r = std::mem::replace(&mut self.route, r);
            let cur_p = std::mem::replace(&mut self.page, p);
            pause_short_on_leave(&cur_r, &self.route, cx);
            self.note_video_page();
            let new_route = self.route.clone();
            self.stop_on_leave(&cur_r, &new_route, cx);
            if let Route::Watch { id, .. } = &cur_r {
                let id = id.clone();
                self.remember_tab_video(&id, cx);
            }
            self.history.push((cur_r, cur_p));
            if cx.global::<UiState>().fullscreen && !matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) {
                toggle_fullscreen(window, cx);
            }
            if let Route::Watch { id, .. } = &self.route {
                let playing = player(cx).read(cx).video.as_ref().map(|v| v.id.clone());
                if playing.as_deref() != Some(id.as_str()) {
                    self.page = build_page(&self.route.clone(), window, cx);
                }
            }
            window.set_window_title(&format!("{} - BetterTube", self.route.title()));
            self.save_session(cx);
            cx.notify();
        }
    }

    fn all_suggestions(&self) -> Vec<String> {
        let mut v = self.history_suggestions.clone();
        for s in &self.suggestions {
            if !v.contains(s) {
                v.push(s.clone());
            }
        }
        v.truncate(14);
        v
    }

    fn update_suggestions(&mut self, q: String, cx: &mut Context<Self>) {
        self.show_suggestions = true;
        self.history_suggestions = if crate::incognito::active() {
            Vec::new()
        } else {
            store::search_history(&q, if q.is_empty() { 10 } else { 4 })
        };
        self.suggestion_serial += 1;
        let serial = self.suggestion_serial;
        if q.trim().is_empty() || q.contains("youtu") {
            self.suggestions.clear();
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let still = this.update(cx, |a, _| a.suggestion_serial == serial).unwrap_or(false);
            if !still {
                return;
            }
            let res = blocking(move || innertube::suggestions(&q).unwrap_or_default()).await;
            let _ = this.update(cx, |a, cx| {
                if a.suggestion_serial == serial {
                    a.suggestions = res;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn submit_search(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.show_suggestions = false;
        self.sel_suggestion = None;
        self.search.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
        window.focus(&self.focus, cx);
        // Direct links
        if let Some(r) = innertube::parse_youtube_url(&q) {
            let route = match r {
                innertube::ResolvedUrl::Video(id) => {
                    let t = q.split(['?', '&']).find_map(|kv| kv.strip_prefix("t=")).and_then(|t| t.trim_end_matches('s').parse::<f64>().ok());
                    let list = q.split(['?', '&']).find_map(|kv| kv.strip_prefix("list=")).map(str::to_string);
                    Route::Watch { id, playlist: list, start: t }
                }
                innertube::ResolvedUrl::Channel(id) => Route::Channel(id),
                innertube::ResolvedUrl::Playlist(id) => Route::Playlist(id),
            };
            self.go(route, window, cx);
            return;
        }
        if q.contains("youtube.com/") || q.starts_with('@') {
            let url = if q.starts_with('@') { format!("https://www.youtube.com/{q}") } else { q.clone() };
            cx.spawn_in(window, async move |this, cx| {
                let r = blocking(move || innertube::resolve_url(&url)).await;
                let _ = this.update_in(cx, |a, window, cx| match r {
                    Ok(innertube::ResolvedUrl::Channel(id)) => a.go(Route::Channel(id), window, cx),
                    Ok(innertube::ResolvedUrl::Playlist(id)) => a.go(Route::Playlist(id), window, cx),
                    Ok(innertube::ResolvedUrl::Video(id)) => a.go(Route::Watch { id, playlist: None, start: None }, window, cx),
                    Err(e) => toast(cx, tf!("Could not open link: {0}", crate::ui::friendly_error(&e.to_string()))),
                });
            })
            .detach();
            return;
        }
        store::search_history_add(&q);
        self.go(Route::Search(q), window, cx);
    }

    /// Reloads the current page (the watch page keeps the player going).
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_global(OpenMenu(None));
        if let Route::Watch { id, playlist, .. } = self.route.clone() {
            let t = player(cx).read(cx).time;
            self.route = Route::Watch { id, playlist, start: Some(t) };
        }
        self.page = build_page(&self.route, window, cx);
        cx.notify();
    }

    fn render_dl_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let (active, prog) = crate::downloads::summary(cx);
        let open = self.dl_panel;
        let mut btn = div()
            .id("dl")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size_10()
            .rounded_full()
            .cursor_pointer()
            .when(open, |d| d.bg(p.hover))
            .hover(move |s| s.bg(p.hover))
            .on_click(cx.listener(|this, _, _, cx| {
                this.dl_panel ^= true;
                cx.notify();
            }));
        if active > 0 {
            btn = btn
                .child(
                    icon("arrow-down-to-line").size_5().text_color(p.accent).with_animation(
                        "dl-bob",
                        Animation::new(std::time::Duration::from_millis(1100)).repeat().with_easing(pulsating_between(0.35, 1.0)),
                        |svg, d| svg.opacity(d),
                    ),
                )
                // progress track under the icon
                .child(
                    div()
                        .absolute()
                        .left(spx(9.))
                        .right(spx(9.))
                        .bottom(spx(5.))
                        .h(spx(3.))
                        .rounded_full()
                        .bg(p.border)
                        .child(div().h_full().rounded_full().bg(p.accent).w(relative(prog.clamp(0.04, 1.0)))),
                )
                .child(
                    div()
                        .absolute()
                        .top(spx(1.))
                        .right(spx(0.))
                        .min_w(spx(16.))
                        .h(spx(16.))
                        .px(spx(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(p.accent)
                        .text_size(spx(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(white())
                        .child(active.to_string())
                        .with_animation(
                            SharedString::from(format!("dl-badge-{active}")),
                            Animation::new(std::time::Duration::from_millis(350)).with_easing(ease_out_quint()),
                            |d, t| d.opacity(t),
                        ),
                );
        } else {
            btn = btn.child(icon("download").text_color(p.text));
        }
        btn.into_any_element()
    }

    fn render_dl_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.dl_panel {
            return None;
        }
        use crate::downloads::{self, JobStatus};
        let p = pal(cx);
        let radius = rems(0.375 * thumbnail_corner_scale());
        let mut jobs = cx.try_global::<downloads::Downloads>().map(|d| d.jobs.lock().clone()).unwrap_or_default();
        jobs.reverse();
        let small_btn = |id: SharedString, ic: &'static str, tip: &'static str| {
            let _ = tip;
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size_7()
                .rounded_full()
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .child(icon(ic).size_4().text_color(p.text2))
        };
        let mut list = div().id("dlp-list").flex().flex_col().max_h(spx(420.)).overflow_y_scroll().py_1();
        if jobs.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_8()
                    .child(icon("download").size_8().text_color(p.text3))
                    .child(div().text_sm().text_color(p.text2).child(t("No downloads yet"))),
            );
        }
        for j in jobs.iter().take(50) {
            let id = j.id;
            let title = if j.video.title.is_empty() { j.video.id.clone() } else { j.video.title.clone() };
            let (line, color, running) = match &j.status {
                JobStatus::Queued => (t("Waiting…").to_string(), p.text2, true),
                JobStatus::Running => (format!("{:.0}%{}", j.progress * 100.0, j.detail.split("at").nth(1).map(|s| format!(", {}", s.trim())).unwrap_or_default()), p.text2, true),
                JobStatus::Done(path) => (
                    std::fs::metadata(path).map(|m| tf!("{0} MB, {1}", format_args!("{:.1}", m.len() as f64 / 1e6), j.format)).unwrap_or_else(|_| t("File missing").into()),
                    p.text2,
                    false,
                ),
                JobStatus::Failed(e) => (tf!("Failed: {0}", e), rgb(0xff4e45).into(), false),
                JobStatus::Cancelled => (t("Cancelled").into(), p.text2, false),
            };
            let done_path = if let JobStatus::Done(pth) = &j.status { Some(pth.clone()) } else { None };
            let open_path = done_path.clone();
            let mut row = div()
                .id(SharedString::from(format!("dlp-{id}")))
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .mx_1()
                .rounded_lg()
                .hover(move |s| s.bg(p.hover))
                .when(open_path.is_some(), |d| d.cursor_pointer())
                .on_click(move |_, _, cx| {
                    if let Some(pth) = &open_path {
                        downloads::open_file(pth, cx);
                    }
                })
                .child(
                    div()
                        .flex_none()
                        .w(spx(72.))
                        .h(spx(40.))
                        .rounded(radius)
                        .overflow_hidden()
                        .bg(p.chip)
                        .child(img(j.video.thumbnail.clone()).size_full().aspect_ratio(72. / 40.).rounded(radius).object_fit(ObjectFit::Cover)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).truncate().child(title))
                        .child(div().text_xs().text_color(color).truncate().child(line))
                        .when(running, |d| {
                            d.child(
                                div()
                                    .mt_1()
                                    .h(spx(3.))
                                    .w_full()
                                    .rounded_full()
                                    .bg(p.border)
                                    .child(div().h_full().rounded_full().bg(p.accent).w(relative(j.progress.clamp(0.02, 1.0)))),
                            )
                        }),
                );
            if running {
                row = row.child(small_btn(SharedString::from(format!("dlp-c-{id}")), "x", "Cancel").on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    downloads::cancel(id, cx)
                }));
            } else {
                if let Some(pth) = done_path.clone() {
                    row = row.child(small_btn(SharedString::from(format!("dlp-f-{id}")), "folder-open", t("Show in folder")).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        reveal_in_folder(&pth, cx);
                    }));
                    row = row.child(small_btn(SharedString::from(format!("dlp-d-{id}")), "trash-2", t("Delete file")).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        downloads::delete_file(id, cx)
                    }));
                }
                row = row.child(small_btn(SharedString::from(format!("dlp-r-{id}")), "x", t("Remove from list")).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    downloads::remove(id, cx)
                }));
            }
            list = list.child(row);
        }
        let footer_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1p5()
                .rounded_full()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.link)
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .child(t(label))
        };
        let has_finished = jobs.iter().any(|j| !matches!(j.status, JobStatus::Running | JobStatus::Queued));
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .child(
                        div().id("dlp-scrim").absolute().inset_0().occlude().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dl_panel = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div()
                            .id("dlp")
                            .occlude()
                            .absolute()
                            .top(spx(52.))
                            .right(spx(150.))
                            .w(spx(400.))
                            .rounded_xl()
                            .bg(p.surface2)
                            .border_1()
                            .border_color(p.border)
                            .shadow_2xl()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px_4()
                                    .pt_3()
                                    .pb_2()
                                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t("Downloads")))
                                    .when(has_finished, |d| {
                                        d.child(footer_btn("dlp-clear", "Clear list").on_click(|_, _, cx| downloads::clear_history(cx)))
                                    }),
                            )
                            .child(list)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px_2()
                                    .py_2()
                                    .border_t_1()
                                    .border_color(p.border)
                                    .child(footer_btn("dlp-folder", "Open folder").on_click(|_, _, _| {
                                        let d = store::settings_snapshot().download_dir.clone();
                                        let _ = std::fs::create_dir_all(&d);
                                        let _ = open::that(d);
                                    }))
                                    .child(footer_btn("dlp-page", "Open downloads page").on_click(cx.listener(|this, _, window, cx| {
                                        this.dl_panel = false;
                                        this.go(Route::Downloads, window, cx)
                                    }))),
                            ),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    // ───── keyboard ─────

    fn capture_fullscreen_escape(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape"
            && cx.global::<UiState>().fullscreen
            && !self.dl_panel
            && self.dialog.is_none()
            && cx.global::<OpenMenu>().0.is_none()
        {
            exit_fullscreen(window, cx);
            cx.stop_propagation();
        }
    }

    fn on_key_up(&mut self, ev: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key != "space" || !std::mem::take(&mut self.space_down) {
            return;
        }
        player(cx).update(cx, |pl, cx| {
            if pl.boost.is_some() {
                pl.end_boost();
            } else {
                pl.toggle_pause_with_feedback(cx);
            }
            cx.notify();
        });
    }

    /// Ctrl + + / -: move interface scale one `UI_SCALE_STEP`; stops at the bounds.
    fn adjust_ui_scale(&mut self, steps: i32, window: &mut Window, cx: &mut Context<Self>) {
        store::update_settings(|s| s.ui_scale = store::ui_scale_step(s.ui_scale, steps));
        crate::ui::apply_theme(Some(window), cx);
        cx.refresh_windows();
    }

    /// Ctrl + 0: reset interface scale to `UI_SCALE_DEFAULT`.
    fn reset_ui_scale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        store::update_settings(|s| s.ui_scale = store::UI_SCALE_DEFAULT);
        crate::ui::apply_theme(Some(window), cx);
        cx.refresh_windows();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let search_focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let dialog_focused = self.dialog_input.read(cx).focus_handle(cx).is_focused(window);
        let k = shortcut_key(&ev.keystroke.key);
        let m = &ev.keystroke.modifiers;
        if k == "f5" || (m.control && k == "r" && !search_focused && !dialog_focused) {
            self.refresh(window, cx);
            return;
        }
        // tabs: Ctrl+T new, Ctrl+W close, Ctrl+Tab / Ctrl+Shift+Tab next / previous, Ctrl+1..9 pick
        if m.control && !m.alt {
            // Ctrl + + / - / 0: interface scale, no Shift needed; works on any layout
            if !m.platform {
                let typed = ev.keystroke.key_char.as_deref().unwrap_or("");
                if k == "+" || k == "=" || typed == "+" || typed == "=" {
                    self.adjust_ui_scale(1, window, cx);
                    return;
                }
                if k == "-" || typed == "-" {
                    self.adjust_ui_scale(-1, window, cx);
                    return;
                }
                if k == "0" && !m.shift {
                    self.reset_ui_scale(window, cx);
                    return;
                }
            }
            match k {
                "t" if !m.shift => {
                    self.new_tab(Route::Home, true, window, cx);
                    return;
                }
                "w" if !m.shift && self.tabs.len() > 1 => {
                    self.close_tab(self.active_tab, false, window, cx);
                    return;
                }
                "c" if !m.shift && !search_focused && !dialog_focused => {
                    let p = player(cx);
                    p.update(cx, |pl: &mut Player, cx| {
                        pl.cycle_captions(cx);
                    });
                    return;
                }
                "v" if !m.shift && !search_focused && !dialog_focused => {
                    let p = player(cx);
                    p.update(cx, |pl: &mut Player, cx| {
                        pl.cycle_audio_track(cx);
                    });
                    return;
                }
                "tab" => {
                    self.cycle_tab(if m.shift { -1 } else { 1 }, window, cx);
                    return;
                }
                "pageup" | "pagedown" if self.tabs.len() > 1 => {
                    self.cycle_tab(if k == "pageup" { -1 } else { 1 }, window, cx);
                    return;
                }
                d if self.tabs.len() > 1 && matches!(d, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") => {
                    let n: usize = d.parse().unwrap_or(1);
                    // Ctrl+9 is the last tab, as in browsers
                    let i = if n == 9 { self.tabs.len() - 1 } else { (n - 1).min(self.tabs.len() - 1) };
                    self.switch_tab(i, window, cx);
                    return;
                }
                _ => {}
            }
        }
        if k == "escape" && self.dl_panel {
            self.dl_panel = false;
            cx.notify();
            return;
        }
        if k == "escape" {
            if self.dialog.is_some() {
                self.dialog = None;
                cx.notify();
                return;
            }
            if cx.global::<OpenMenu>().0.is_some() {
                cx.set_global(OpenMenu(None));
                cx.notify();
                return;
            }
            // the player's gear menu, like youtube.com: Esc closes it and stays on the video
            if self.main_view.update(cx, |v, cx| v.close_menu(cx)) || self.mini_view.update(cx, |v, cx| v.close_menu(cx)) {
                cx.notify();
                return;
            }
            // an open menu drawer closes before Esc goes back a page
            if self.drawer_open {
                self.drawer_open = false;
                cx.notify();
                return;
            }
            if search_focused {
                self.show_suggestions = false;
                window.focus(&self.focus, cx);
                cx.notify();
                return;
            }
            if !dialog_focused && !self.history.is_empty() {
                self.back(window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if search_focused || dialog_focused {
            if search_focused && (k == "down" || k == "up") {
                let n = self.all_suggestions().len();
                if n > 0 {
                    self.sel_suggestion = Some(match (self.sel_suggestion, k) {
                        (None, "down") => 0,
                        (None, _) => n - 1,
                        (Some(i), "down") => (i + 1) % n,
                        (Some(i), _) => (i + n - 1) % n,
                    });
                    cx.notify();
                }
            }
            return;
        }
        if m.alt && k == "left" {
            self.back(window, cx);
            return;
        }
        if m.alt && k == "right" {
            self.forward(window, cx);
            return;
        }
        if m.control && (k == "l" || k == "k") || k == "/" {
            let fh = self.search.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            return;
        }
        // Ctrl+Left / Ctrl+Right: previous / next chapter (not while typing)
        if m.control && !m.shift && (k == "left" || k == "right") && window.focused(cx).map(|f| f == self.focus).unwrap_or(true) {
            let p = player(cx);
            if p.read(cx).video.is_some() {
                p.update(cx, |pl: &mut Player, cx| {
                    if pl.seek_chapter(if k == "right" { 1 } else { -1 }) {
                        cx.notify();
                    }
                });
            }
            return;
        }
        if m.control || m.platform || m.alt {
            return;
        }
        if matches!(self.route, Route::Shorts(_)) {
            if let Some(page) = self.page.clone().downcast::<shorts::ShortsPage>().ok() {
                if k == "down" || k == "up" {
                    page.update(cx, |s, cx| s.step(if k == "down" { 1 } else { -1 }, cx));
                    return;
                }
            }
        }
        // typing in a text field (chat, filters, channel search...) isn't a shortcut
        if window.focused(cx).map(|f| f != self.focus).unwrap_or(false) {
            return;
        }
        // scrolling from the keyboard: PageUp/PageDown everywhere; the arrows,
        // Home/End and Space too on pages without a big player (on the watch page
        // they seek, change the volume and pause)
        let watching = matches!(self.route, Route::Watch { .. } | Route::Shorts(_));
        let scroll_key = matches!(k, "pageup" | "pagedown")
            || (!watching && matches!(k, "up" | "down" | "home" | "end"))
            || (!watching && k == "space" && player(cx).read(cx).video.is_none());
        if scroll_key && crate::ui::widgets::scroll_page_key(k, m.shift, window) {
            return;
        }
        // keyboard playback control is activity too: reset the idle clock
        // (and leave immersive) exactly like pointer activity does
        self.main_view.update(cx, |v, cx| v.poke(cx));
        let p = player(cx);
        if p.read(cx).video.is_none() {
            return;
        }
        let step = store::settings_snapshot().seek_step;
        let playback_key = match ev.keystroke.key_char.as_deref() {
            Some(key @ ("-" | "+" | "<" | ">")) => key,
            _ => k,
        };
        let held = ev.is_held;
        if k == "space" {
            self.space_down = true;
        }
        let handled = p.update(cx, |pl: &mut Player, cx| {
            let handled = match (playback_key, m.shift) {
                ("space", _) => {
                    // acted on at release (tap) or while held (2x)
                    if held {
                        pl.start_boost(cx);
                        cx.notify();
                    }
                    true
                }
                ("k", false) => {
                    pl.toggle_pause_with_feedback(cx);
                    true
                }
                ("i", true) => {
                    pl.show_stats = !pl.show_stats;
                    cx.notify();
                    true
                }
                ("j", false) => {
                    pl.seek_by_with_feedback(-10.0, cx);
                    true
                }
                ("l", false) => {
                    pl.seek_by_with_feedback(10.0, cx);
                    true
                }
                ("left" | "right", _) => {
                    pl.seek_by_with_feedback(if k == "left" { -step } else { step }, cx);
                    true
                }
                ("up" | "down", _) => {
                    let delta = if k == "up" { 5.0 } else { -5.0 };
                    pl.set_volume(pl.volume + delta);
                    pl.show_keyboard_feedback(KeyboardFeedback::Volume(pl.volume), cx);
                    true
                }
                ("m", false) => {
                    pl.toggle_mute_with_feedback(cx);
                    true
                }
                ("c", false) if !m.control => {
                    pl.toggle_captions(cx);
                    true
                }
                ("z", false) => {
                    pl.seek_by_with_feedback(-10.0, cx);
                    true
                }
                ("x", false) => {
                    pl.seek_by_with_feedback(10.0, cx);
                    true
                }
                (",", false) if pl.paused => {
                    pl.frame_step(false);
                    true
                }
                (".", false) if pl.paused => {
                    pl.frame_step(true);
                    true
                }
                ("," | "." | "=", true) | ("<" | ">" | "-" | "+", _) => {
                    // shown over the video, like youtube.com, not as a toast
                    pl.step_speed_with_feedback(matches!(playback_key, "." | "=" | ">" | "+"), cx);
                    true
                }
                ("home", _) => {
                    pl.seek_to(0.0);
                    true
                }
                ("end", _) => {
                    let d = pl.duration;
                    pl.seek_to(d - 1.0);
                    true
                }
                (d, false) if d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => {
                    let n: f64 = d.parse().unwrap();
                    let dur = pl.duration;
                    pl.seek_interactive(dur * n / 10.0);
                    true
                }
                ("a", false) => {
                    let a = !pl.audio_only;
                    pl.set_audio_only(a, cx);
                    true
                }
                // A-B repeat: Shift+A / Shift+B mark the points, Shift+X clears
                ("a", true) => {
                    pl.ab_mark_a(cx);
                    true
                }
                ("b", true) => {
                    pl.ab_mark_b(cx);
                    true
                }
                ("x", true) => {
                    pl.ab_clear(cx);
                    true
                }
                // aspect ratio: Original, Auto, Zoom to fill, Stretch, 21:9...
                ("z", false) => {
                    let next = crate::player::aspect::next_mode(&store::settings_snapshot().aspect_mode);
                    crate::player::view::set_aspect_mode(next, cx);
                    crate::ui::toast(cx, tf!("Aspect ratio: {0}", t(crate::player::aspect::label(next))));
                    true
                }
                _ => false,
            };
            cx.notify();
            handled
        });
        if handled {
            return;
        }
        match (k, m.shift) {
            ("f", false) => toggle_fullscreen(window, cx),
            ("'", _) => toggle_windowed_fullscreen(window, cx),
            ("t", false) => toggle_theater_mode(cx),
            ("i", false) => {
                if matches!(self.route, Route::Watch { .. }) && store::settings_snapshot().pip_always_on_top {
                    // like the player's Miniplayer button: the floating window when chosen
                    exit_fullscreen(window, cx);
                    crate::ui::pip::open(cx);
                } else if matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) {
                    exit_fullscreen(window, cx);
                    self.leave_to_mini_player(window, cx);
                } else if let Some(v) = p.read(cx).video.clone() {
                    let route = if v.is_short && !store::settings_snapshot().shorts_in_player {
                        Route::Shorts(Some(v.id))
                    } else {
                        Route::Watch { id: v.id, playlist: None, start: None }
                    };
                    self.go(route, window, cx);
                }
            }
            ("n", true) => play_next(window, cx),
            ("p", true) => play_previous(window, cx),
            _ => {}
        }
    }

    // ───── chrome ─────

    fn render_topbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        localize_placeholder(&self.search, "Search or paste a YouTube link", window, cx);
        let p = pal(cx);
        let can_back = !self.history.is_empty();
        let can_forward = !self.forward.is_empty();
        let suggestions = if self.show_suggestions { self.all_suggestions() } else { Vec::new() };
        let hist: std::collections::HashSet<String> = self.history_suggestions.iter().cloned().collect();
        let sel = self.sel_suggestion;
        let maximized = window.is_maximized();
        // a narrow window drops the extras first, so the search box and the window's own
        // buttons always fit (they used to be pushed off the right edge)
        let width = window.viewport_size().width;
        let rem = window.rem_size();
        let roomy = width >= rem * 62.5;
        let wide = width >= rem * 56.;
        // with the vertical browser tab bar, the topbar's + and Settings would
        // duplicate the bar's own buttons, and the downloads button only
        // earns its space while there are downloads
        let panel_hidden = cx.global::<UiState>().panel_hidden;
        let show_vtabs = store::settings_snapshot().vertical_tabs && !panel_hidden && width >= spx(NO_SIDEBAR_BELOW);
        let panel_icon = if store::settings_snapshot().vertical_tabs {
            if panel_hidden {
                "panel-left-open"
            } else if store::settings_snapshot().panel_mode == "auto" {
                "panel-left"
            } else {
                "panel-left-close"
            }
        } else if cx.global::<UiState>().sidebar_open {
            "panel-left-close"
        } else {
            "panel-left-open"
        };
        let dl_show = store::settings_snapshot().show_downloads_button
            && !Self::panel_item_hidden("tb-downloads")
            && cx
                .try_global::<crate::downloads::Downloads>()
                .is_some_and(|d| !d.jobs.lock().is_empty());
        let logo_gesture = window
            .use_state(cx, |_, _| std::rc::Rc::new(std::cell::Cell::new(LogoDrag::Idle)))
            .read(cx)
            .clone();
        let bar = div()
            .id("topbar")
            .flex()
            .flex_none()
            .items_center()
            .h(spx(44.))
            .pl_4()
            .bg(p.bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon_button("menu", "menu", cx).on_click(cx.listener(|this, ev, window, cx| {
                        let pos = match &ev {
                            ClickEvent::Mouse(click) => click.down.position,
                            _ => return,
                        };
                        this.open_app_menu(pos, window, cx);
                    })))
                    .child(
                        icon_button("toggle-panel", panel_icon, cx)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_panel(window, cx))),
                    )
                    .when(!Self::panel_item_hidden("tb-back"), |d| {
                        d.child(
                            Self::bind_hide_control(
                                icon_button("back", "arrow-left", cx)
                                    .when(!can_back, |d| d.opacity(0.35))
                                    .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                                "tb-back",
                                cx,
                            ),
                        )
                    })
                    .when(!Self::panel_item_hidden("tb-forward"), |d| {
                        d.child(
                            Self::bind_hide_control(
                                icon_button("forward", "arrow-right", cx)
                                    .when(!can_forward, |d| d.opacity(0.35))
                                    .on_click(cx.listener(|this, _, window, cx| this.forward(window, cx))),
                                "tb-forward",
                                cx,
                            ),
                        )
                    })
                    .when(roomy, |d| {
                        d.when(!Self::panel_item_hidden("tb-refresh"), |d| {
                            d.child(Self::bind_hide_control(icon_button("refresh", "rotate-cw", cx).on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))), "tb-refresh", cx))
                        })
                            .when(!show_vtabs, |d| {
                                d.child(
                                    icon_button("new-tab", "plus", cx)
                                        .on_click(cx.listener(|this, _, window, cx| this.new_tab(Route::Home, true, window, cx))),
                                )
                            })
                    })
                    .child(
                        div()
                            .id("logo")
                            .flex()
                            .items_center()
                            .gap_1()
                            .ml_2()
                            .px_1()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let gesture = logo_gesture.clone();
                                    move |_, ev: &MouseDownEvent, _, _| gesture.set(LogoDrag::Pressed(ev.position))
                                }),
                            )
                            .on_mouse_move(cx.listener({
                                let gesture = logo_gesture.clone();
                                move |_, ev: &MouseMoveEvent, window, _| {
                                    if let LogoDrag::Pressed(origin) = gesture.get() {
                                        if (ev.position - origin).magnitude() >= 5. {
                                            gesture.set(LogoDrag::Moving);
                                            crate::ui::pip::begin_window_move(window);
                                        }
                                    }
                                }
                            }))
                            .on_click(cx.listener({
                                let gesture = logo_gesture.clone();
                                move |this, _, window, cx| {
                                    // a drag moved the window; a plain click goes to Subscriptions
                                    if gesture.replace(LogoDrag::Idle) == LogoDrag::Moving {
                                        return;
                                    }
                                    if window.modifiers().secondary(cx) {
                                        this.new_tab(Route::Subscriptions, false, window, cx);
                                    } else {
                                        this.go_or_switch(Route::Subscriptions, window, cx);
                                    }
                                }
                            }))
                            .on_aux_click(Self::middle_click_new_tab(Route::Subscriptions, cx))
                            .child(crate::ui::wordmark(cx)),
                    ),
            )
            // Native caption hit testing must leave the controls clickable.
            // Bounded drag gap: the search box sits near the middle, and the
            // remaining drag space is to its right.
            .child(drag_gap("drag-l").flex_1().max_w(spx(360.)))
            .when(!Self::panel_item_hidden("tb-search"), |d| {
                d.child(Self::bind_hide_control(
                    div()
                        .id("topbar-search")
                        .relative()
                        .flex()
                        .items_center()
                        // search box that gives way on narrow windows
                        .flex_shrink(1.)
                    .min_w(spx(160.))
                    .w(spx(320.))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .h_8()
                            .items_center()
                            .pl_4()
                            .rounded_l_full()
                            .border_1()
                            .border_color(p.border)
                            .bg(if p.dark { rgb(0x121212).into() } else { p.bg })
                            .child(Input::new(&self.search).appearance(false).cleanable(true)),
                    )
                    .child(
                        div()
                            .id("search-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(spx(64.))
                            .h_8()
                            .rounded_r_full()
                            .border_1()
                            .border_l_0()
                            .border_color(p.border)
                            .bg(p.chip)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .child(icon("search").text_color(p.text))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let q = this.search.read(cx).value().to_string();
                                this.submit_search(q, window, cx);
                            })),
                    )
                    .when(!suggestions.is_empty(), |d| {
                        d.child(
                            deferred(
                                div()
                                    .id("suggestions")
                                    .when(cfg!(target_os = "linux"), |d| d.occlude())
                                    .absolute()
                                    .top(spx(36.))
                                    .left_0()
                                    .right(spx(64.))
                                    .py_2()
                                    .rounded_xl()
                                    .bg(p.surface2)
                                    .border_1()
                                    .border_color(p.border)
                                    .shadow_lg()
                                    .children(suggestions.into_iter().enumerate().map(|(i, s)| {
                                        let is_hist = hist.contains(&s);
                                        let s2 = s.clone();
                                        let s3 = s.clone();
                                        div()
                                            .id(SharedString::from(format!("sug-{i}")))
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .px_4()
                                            .py_1p5()
                                            .cursor_pointer()
                                            .when(sel == Some(i), |d| d.bg(p.hover))
                                            .hover(move |st| st.bg(p.hover))
                                            .child(icon(if is_hist { "history" } else { "search" }).size_4().text_color(p.text2))
                                            .child(div().flex_1().text_color(p.text).font_weight(FontWeight::MEDIUM).child(s))
                                            .when(is_hist, |d| {
                                                d.child(
                                                    div()
                                                        .id(SharedString::from(format!("sugx-{i}")))
                                                        .text_xs()
                                                        .text_color(p.link)
                                                        .child(t("Remove"))
                                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            store::search_history_remove(&s3);
                                                            let q = this.search.read(cx).value().to_string();
                                                            this.update_suggestions(q, cx);
                                                        })),
                                                )
                                            })
                                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                                                this.submit_search(s2.clone(), window, cx);
                                            }))
                                    })),
                            )
                            .with_priority(2),
                        )
                    }),
                    "tb-search",
                    cx,
                ))
            })
            .child(drag_gap("drag-r").flex_1().min_w(spx(8.)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .when(dl_show, |d| d.child(Self::bind_hide_control(div().id("tb-dl-wrap").child(self.render_dl_button(cx)), "tb-downloads", cx)))
                    .when(!show_vtabs && !Self::panel_item_hidden("tb-settings"), |d| d.child(Self::bind_hide_control(icon_button("settings", "settings", cx).on_click(cx.listener(|this, _, window, cx| this.go(Route::Settings, window, cx))), "tb-settings", cx)))
                    .child(self.account_button(!wide, cx))
                    .child(drag_gap("drag-c").w_3())
                    .child(window_controls(maximized, cx)),
            );
        #[cfg(target_os = "linux")]
        let bar = super::topbar_drag::wrap(bar, self.search.clone(), window, cx);
        bar
    }

    fn sync_account_playlists(&mut self, cx: &mut Context<Self>) {
        let session = auth::session_identity();
        let unchanged = match (&self.yt_playlist_session, &session) {
            (Some(old), Some(new)) => std::sync::Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        self.yt_playlists = None;
        self.favorite_membership = None;
        self.yt_playlist_session = session.clone();
        let Some(session) = session else { return };
        cx.spawn(async move |this, cx| {
            let list = blocking(auth::my_playlists).await.unwrap_or_default();
            let _ = this.update(cx, |a, cx| {
                if auth::is_current_session(&session) {
                    a.yt_playlists = Some(list);
                    cx.notify();
                }
            });
        }).detach();
    }

    fn sync_favorite_membership(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::SaveToPlaylist(video)) = &self.dialog else {
            self.favorite_membership = None;
            self.yt_membership_for = None;
            return;
        };
        // tick the YouTube playlists that already hold the video, also when it was
        // added on youtube.com (#336)
        if self.yt_playlists.is_some() && self.yt_membership_for.as_deref() != Some(video.id.as_str()) {
            if let Some(session) = self.yt_playlist_session.clone() {
                let vid = video.id.clone();
                self.yt_membership_for = Some(vid.clone());
                cx.spawn(async move |this, cx| {
                    let (account, video) = (session.clone(), vid.clone());
                    let found = blocking(move || auth::playlists_containing(&account, &video)).await.unwrap_or_default();
                    let _ = this.update(cx, |a, cx| {
                        if !auth::is_current_session(&session) {
                            return;
                        }
                        for (playlist, contains) in found {
                            // a choice made in the dialog meanwhile wins
                            a.yt_saved.entry((playlist, vid.clone())).or_insert((contains, false));
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let Some(Dialog::SaveToPlaylist(video)) = &self.dialog else { return };
        let Some(playlist) = self.yt_playlists.as_deref().and_then(account_favorites) else { return };
        if self.favorite_membership.as_ref().is_none_or(|favorite| favorite.video != video.id || favorite.playlist != playlist.id) {
            self.update_favorite_membership(None, cx);
        }
    }

    fn update_favorite_membership(&mut self, save: Option<bool>, cx: &mut Context<Self>) {
        let Some(Dialog::SaveToPlaylist(video)) = &self.dialog else { return };
        let Some(playlist) = self.yt_playlists.as_deref().and_then(account_favorites) else { return };
        let Some(session) = self.yt_playlist_session.clone() else { return };
        let (playlist, video) = (playlist.id.clone(), video.id.clone());
        let request = std::sync::Arc::new(());
        self.favorite_membership = Some(FavoriteMembership {
            playlist: playlist.clone(),
            video: video.clone(),
            contains: save.map(|value| !value),
            pending: true,
            request: request.clone(),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (pid, vid, account) = (playlist.clone(), video.clone(), session.clone());
            let result = blocking(move || match save {
                Some(saved) => auth::set_account_playlist_saved(&account, &pid, &vid, saved).map(|()| saved),
                None => auth::account_playlist_contains(&account, &pid, &vid),
            }).await;
            let _ = this.update(cx, |a, cx| {
                if !auth::is_current_session(&session) { return; }
                let Some(favorite) = a.favorite_membership.as_mut().filter(|f| std::sync::Arc::ptr_eq(&f.request, &request)) else { return; };
                favorite.pending = false;
                match result {
                    Ok(saved) => {
                        favorite.contains = Some(saved);
                        if save.is_some() {
                            toast(cx, t(if saved { "Added to YouTube Favorites" } else { "Removed from YouTube Favorites" }));
                        }
                    }
                    Err(_) if save.is_some() => toast(cx, t("Couldn't update YouTube Favorites")),
                    Err(_) => {}
                }
                cx.notify();
            });
        }).detach();
    }

    /// The sidebar's lists, read from the database only after something was written
    /// (the sidebar is drawn on every shell render).
    fn sidebar_data(&mut self) -> SidebarData {
        let key = store::generation();
        match &self.sidebar_cache {
            Some(c) if c.key == key => c.clone(),
            _ => {
                let d = SidebarData {
                    key,
                    playlists: store::playlists().into_iter().filter(|p| p.protected).collect(),
                    subs: store::subscriptions(),
                };
                self.sidebar_cache = Some(d.clone());
                d
            }
        }
    }

    fn open_route_click(route: Route, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| {
            if window.modifiers().secondary(cx) {
                this.new_tab(route.clone(), false, window, cx);
            } else {
                this.go(route.clone(), window, cx);
            }
        })
    }

    fn middle_click_new_tab(route: Route, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &ClickEvent, window, cx| {
            if let ClickEvent::Mouse(click) = event {
                if click.down.button == MouseButton::Middle && click.up.button == MouseButton::Middle {
                    cx.stop_propagation();
                    this.new_tab(route.clone(), false, window, cx);
                }
            }
        })
    }

    /// Right-click Hide for a topbar control, same hidden-items store as the panel.
    fn bind_hide_control(el: Stateful<Div>, hide_key: &'static str, _cx: &mut Context<Self>) -> Stateful<Div> {
        el.on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let items = vec![MenuItem::new("eye-off", t("Hide"), move |_, cx| {
                store::update_settings(|s| {
                    if !s.hidden_panel_items.iter().any(|k| k == hide_key) {
                        s.hidden_panel_items.push(hide_key.to_string());
                    }
                });
                cx.refresh_windows();
            })];
            open_menu(ev.position, items, window, cx);
        })
    }

    fn panel_item_hidden(key: &str) -> bool {
        store::settings_snapshot().hidden_panel_items.iter().any(|k| k == key)
    }

    fn bind_sidebar_nav(el: Stateful<Div>, route: Route, unsub: Option<(String, String)>, hide_key: Option<&'static str>, cx: &mut Context<Self>) -> Stateful<Div> {
        let menu_route = route.clone();
        el.on_click(Self::open_route_click(route.clone(), cx))
            .on_aux_click(Self::middle_click_new_tab(route, cx))
            .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let r = menu_route.clone();
                let mut items = vec![MenuItem::new("app-window", t("Open in new tab"), move |window, cx| {
                    open_in_new_tab(r.clone(), false, window, cx);
                })];
                if let Some((cid, name)) = unsub.clone() {
                    items.push(MenuItem::new("user-minus", t("Unsubscribe"), move |_, cx| {
                        store::unsubscribe(&cid);
                        crate::ui::cards::sync_subscription(cid.clone(), false, cx);
                        toast(cx, tf!("Unsubscribed from {0}", name));
                        cx.refresh_windows();
                    }));
                }
                if let Some(key) = hide_key {
                    items.push(MenuItem::new("eye-off", t("Hide"), move |_, cx| {
                        store::update_settings(|s| {
                            if !s.hidden_panel_items.iter().any(|k| k == key) {
                                s.hidden_panel_items.push(key.to_string());
                            }
                        });
                        cx.refresh_windows();
                    }));
                }
                open_menu(ev.position, items, window, cx);
            })
    }

    /// The menu slides over the page, instead of sitting beside it, on watch pages and
    /// in narrow windows.
    fn menu_is_drawer(&self, window: &Window) -> bool {
        matches!(self.route, Route::Watch { .. }) || window.viewport_size().width < spx(RAIL_BELOW)
    }

    /// The full menu, or the compact rail of the main destinations.
    fn render_sidebar(&mut self, _full: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let route = self.route.clone();
        let s = store::settings_snapshot();
        let ui = *cx.global::<UiState>();
        let is_watch = matches!(route, Route::Watch { .. });
        let hovered = s.sidebar_hover && ui.sidebar_hover;
        let expanded = ui.sidebar_open || hovered;
        if !expanded && !is_watch {
            // compact rail
            let rail = |id: &'static str, ic: &'static str, label: &'static str, r: Route, active: bool, hide_key: Option<&'static str>, cx: &mut Context<Self>| {
                if hide_key.is_some_and(Self::panel_item_hidden) {
                    return div().id(id);
                }
                Self::bind_sidebar_nav(
                    div()
                        .id(id)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1p5()
                        .py_3p5()
                        .w_full()
                        .px_1()
                        .rounded_xl()
                        .cursor_pointer()
                        .when(active, |d| d.bg(p.chip))
                        .hover(move |s| s.bg(p.hover))
                        .child(icon(ic).size_5().text_color(if active { p.accent } else { p.text }))
                        .child(div().w_full().truncate().text_center().text_size(spx(10.)).text_color(p.text).child(label)),
                    r,
                    None,
                    hide_key,
                    cx,
                )
            };
            let mut rail_col = div()
                .id("sidebar-rail")
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .w(spx(COLLAPSED_SIDEBAR_WIDTH).max(px(52.)))
                .px_1()
                .pt_1();
            rail_col = rail_col
                .child(rail("r-home", "house", "Home", Route::Home, route == Route::Home, Some("home"), cx))
                .when(!s.hide_shorts, |d| d.child(rail("r-shorts", "zap", "Shorts", Route::Shorts(None), matches!(route, Route::Shorts(_)), Some("shorts"), cx)))
                .when(!s.hide_subscriptions_section, |d| d.child(rail("r-subs", "tv", "Subscriptions", Route::Subscriptions, route == Route::Subscriptions, Some("subscriptions"), cx)))
                .child(rail("r-you", "circle-user", "You", Route::Library, route == Route::Library, Some("playlists"), cx))
                .child(rail("r-dl", "download", "Downloads", Route::Downloads, route == Route::Downloads, Some("downloads"), cx));
            if s.sidebar_hover {
                return div()
                    .id("sidebar-hover-zone")
                    .flex()
                    .flex_none()
                    .h_full()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_sidebar_hover(*hovered, cx)))
                    .child(rail_col)
                    .into_any_element();
            }
            return div().id("sidebar-hover-zone").flex().flex_none().h_full().child(rail_col).into_any_element();
        }
        // one row: icon (or avatar) + label, YouTube-like density
        let row = |id: SharedString, lead: AnyElement, label: String, active: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap_5()
                .px_3()
                .h(spx(38.).max(px(26.)))
                .rounded_lg()
                .cursor_pointer()
                .text_sm()
                .text_color(p.text)
                .when(active, |d| d.bg(p.chip).font_weight(FontWeight::MEDIUM))
                .hover(move |s| s.bg(p.hover))
                .child(div().flex().flex_none().items_center().justify_center().size(spx(24.).max(px(16.))).child(lead))
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        let ic = |name: &str, active: bool| -> AnyElement {
            icon(name).size_5().text_color(if active { p.accent } else { p.text }).into_any_element()
        };
        let entry = |id: &'static str, name: &'static str, label: &str, r: Route, active: bool, hide_key: Option<&'static str>, cx: &mut Context<Self>| {
            if hide_key.is_some_and(Self::panel_item_hidden) {
                return div().id(id);
            }
            Self::bind_sidebar_nav(row(id.into(), ic(name, active), t(label).to_string(), active), r, None, hide_key, cx)
        };
        let heading = |title: &str| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_3()
                .pt_1()
                .pb_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(t(title).to_string())
        };
        let sep = || div().flex_none().mx_3().my_3().h(px(1.)).bg(p.border);

        let mut col = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(spx(232.).max(px(150.)))
            .h_full()
            .px_2()
            .pt_1()
            .pb_4()
            .overflow_y_scroll();
        col = col
            .child(entry("s-home", "house", "Home", Route::Home, route == Route::Home, Some("home"), cx))
            .when(!s.hide_shorts, |d| d.child(entry("s-shorts", "zap", "Shorts", Route::Shorts(None), matches!(route, Route::Shorts(_)), Some("shorts"), cx)))
            .when(!s.hide_subscriptions_section, |d| d.child(entry("s-subs", "tv", "Subscriptions", Route::Subscriptions, route == Route::Subscriptions, Some("subscriptions"), cx)))
            .child(sep())
            .child(Self::bind_sidebar_nav(
                heading("You").id("s-you").cursor_pointer().rounded_lg().h(spx(38.).max(px(26.))).hover(move |s| s.bg(p.hover)).child(icon("chevron-right").size_4().text_color(p.text)),
                Route::Library,
                None,
                None,
                cx,
            ))
            .child(entry("s-hist", "history", "History", Route::History, route == Route::History, Some("history"), cx))
            .child(entry("s-pl", "list-video", "Playlists", Route::Library, route == Route::Library, Some("playlists"), cx));
        let incognito = crate::incognito::active();
        let SidebarData { playlists, subs, .. } = if incognito {
            SidebarData { key: 0, playlists: Vec::new(), subs: Vec::new() }
        } else {
            self.sidebar_data()
        };
        let account = !incognito && self.yt_playlist_session.is_some();
        let favorites = self.yt_playlists.as_deref().and_then(account_favorites);
        for pl in playlists {
            let watch_later = pl.name == "Watch later";
            let name = if watch_later { "clock" } else { "bookmark" };
            let target = match (watch_later, account, favorites) {
                (true, true, _) => Route::Playlist("WL".into()),
                (false, true, Some(playlist)) if pl.name == "Favorites" => Route::Playlist(playlist.id.clone()),
                _ => Route::LocalPlaylist(pl.id),
            };
            let active = route == target;
            col = col.child(Self::bind_sidebar_nav(
                row(SharedString::from(format!("s-lp-{}", pl.id)), ic(name, active), t(&pl.name).to_string(), active),
                target,
                None,
                None,
                cx,
            ));
        }
        if account {
            let liked = Route::Playlist("LL".into());
            let active = route == liked;
            col = col.child(entry("s-account-liked", "thumbs-up", "Liked videos", liked, active, Some("liked"), cx));
        }
        col = col.child(entry("s-dl", "download", "Downloads", Route::Downloads, route == Route::Downloads, Some("downloads"), cx));

        if !s.hide_subscriptions_section && !subs.is_empty() {
            const SHOWN: usize = 7;
            col = col.child(sep()).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pr_1()
                    .child(heading("Subscriptions"))
                    .child(Self::bind_sidebar_nav(
                        div()
                            .id("s-manage")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .text_color(p.text2)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover).text_color(p.text))
                            .child(t("Manage")),
                        Route::Channels,
                        None,
                        None,
                        cx,
                    )),
            );
            let n = if self.subs_expanded { subs.len() } else { subs.len().min(SHOWN) };
            for sub in subs.iter().take(n) {
                let cid = sub.channel_id.clone();
                let active = route == Route::Channel(cid.clone());
                col = col.child(Self::bind_sidebar_nav(
                    row(SharedString::from(format!("s-sub-{}", sub.channel_id)), avatar(sub.avatar.as_deref(), spx(24.), &sub.name, cx), sub.name.clone(), active),
                    Route::Channel(cid.clone()),
                    Some((cid, sub.name.clone())),
                    None,
                    cx,
                ));
            }
            if subs.len() > SHOWN {
                let expanded = self.subs_expanded;
                col = col.child(
                    row(
                        "s-subs-more".into(),
                        icon(if expanded { "chevron-up" } else { "chevron-down" }).size_5().text_color(p.text).into_any_element(),
                        if expanded { t("Show fewer").into() } else { tf!("Show {0} more", subs.len() - SHOWN) },
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subs_expanded ^= true;
                        cx.notify();
                    })),
                );
            }
        }
        if !s.hide_explore {
            col = col.child(sep()).child(heading("Explore"));
            let icons = ["music", "gamepad-2", "newspaper", "trophy", "radio", "shirt", "lightbulb"];
            for (i, (name, _)) in innertube::EXPLORE.iter().enumerate() {
                let active = route == Route::Explore(i);
                col = col.child(Self::bind_sidebar_nav(
                    row(SharedString::from(format!("s-ex-{i}")), ic(icons.get(i).copied().unwrap_or("compass"), active), t(name).to_string(), active),
                    Route::Explore(i),
                    None,
                    None,
                    cx,
                ));
            }
        }
        col = col
            .child(sep())
            .child(entry("s-set", "settings", "Settings", Route::Settings, route == Route::Settings, None, cx));
        if s.sidebar_hover && !ui.sidebar_open {
            return div()
                .id("sidebar-hover-zone")
                .flex()
                .flex_none()
                .h_full()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_sidebar_hover(*hovered, cx)))
                .child(col)
                .into_any_element();
        }
        div().id("sidebar-hover-zone").flex().flex_none().h_full().child(col).into_any_element()
    }

    fn set_sidebar_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let ui = cx.global_mut::<UiState>();
        if ui.sidebar_hover != hovered {
            ui.sidebar_hover = hovered;
            cx.notify();
        }
    }

    /// The sidebar as a slide-over (watch pages and narrow windows).
    fn render_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.drawer_open || !self.menu_is_drawer(window) {
            return None;
        }
        let p = pal(cx);
        let side = if store::settings_snapshot().vertical_tabs {
            self.render_left_panel(true, window, cx)
        } else {
            self.render_sidebar(true, cx)
        };
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .top(spx(44.))
                // like youtube.com, the menu slides in over a fading scrim (the animations
                // run once per opening: a closed drawer drops their state)
                .child(
                    div()
                        .id("drawer-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.drawer_open = false;
                            cx.notify();
                        }))
                        .with_animation(
                            "drawer-scrim-in",
                            Animation::new(std::time::Duration::from_millis(200)),
                            |d, t| d.bg(hsla(0., 0., 0., 0.45 * t)),
                        ),
                )
                .child(
                    div()
                        .id("drawer")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .bg(p.bg)
                        .border_r_1()
                        .border_color(p.border)
                        .shadow_2xl()
                        .occlude()
                        .child(side)
                        .with_animation(
                            "drawer-slide-in",
                            Animation::new(std::time::Duration::from_millis(220)).with_easing(ease_out_quint()),
                            |d, t| d.left(spx(-250. * (1. - t))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_mini_player(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if crate::ui::pip::owner(cx).as_ref() == Some(&player(cx)) || super::music::on(cx) {
            return None;
        }
        // opt-in behaviour: without the Settings switch (or a deliberate
        // Miniplayer action this session) the floating window never appears
        if !store::settings_snapshot().miniplayer_on_leave && !self.explicit_miniplayer {
            return None;
        }
        let p = pal(cx);
        let pl = player(cx);
        let video = Self::mini_video(pl.read(cx))?.clone();
        if matches!(self.route, Route::Watch { .. } | Route::Shorts(_)) {
            return None;
        }
        let id = video.id.clone();
        let is_short = video.is_short;
        let (right, bottom, w) = self.mini_geom;
        let h = w * 9.0 / 16.0;
        let start = |resize: bool| {
            cx.listener(move |this: &mut Self, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let (right, bottom, w) = this.mini_geom;
                this.mini_drag = Some(MiniDrag { resize, start: ev.position, right, bottom, w, moved: false, from_video: false });
                cx.notify();
            })
        };
        Some(
            div()
                .absolute()
                .right(px(right))
                .bottom(px(bottom))
                .w(px(w))
                .rounded(crate::player::view::mini_player_radius())
                .overflow_hidden()
                .bg(p.surface2)
                .shadow_2xl()
                .border_1()
                .border_color(p.border)
                // the cards under the mini player must not get its clicks and hovers
                // (a click on the video opened the video beneath it instead)
                .occlude()
                // the video itself is drawn over this slot by `Shell`
                .child(div().w_full().h(px(h)).child(crate::ui::slot::slot_canvas(cx.global::<crate::ui::slot::MiniSlot>().0.clone())))
                .child(
                    div()
                        .id("mini-info")
                        .flex()
                        .flex_col()
                        .px_3()
                        .py_2()
                        // drag to move; a click without dragging opens the video
                        .cursor_grab()
                        .on_mouse_down(MouseButton::Left, start(false))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if std::mem::take(&mut this.mini_dragged) {
                                return;
                            }
                            let route = if is_short && !store::settings_snapshot().shorts_in_player {
                                Route::Shorts(Some(id.clone()))
                            } else {
                                Route::Watch { id: id.clone(), playlist: None, start: None }
                            };
                            this.go(route, window, cx)
                        }))
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(video.title.clone()))
                        .child(div().text_xs().text_color(p.text2).truncate().child(video.channel_name.clone())),
                )
                // resize from the top and left edges (the player is anchored bottom-right);
                // thin strips, so the player's own buttons stay clickable
                .child(deferred(div().id("mini-resize-top").absolute().top_0().left_0().right_0().h(px(6.)).cursor(CursorStyle::ResizeUpDown).on_mouse_down(MouseButton::Left, start(true))))
                .child(deferred(div().id("mini-resize-left").absolute().top_0().left_0().bottom_0().w(px(6.)).cursor(CursorStyle::ResizeLeftRight).on_mouse_down(MouseButton::Left, start(true))))
                .child(deferred(div().id("mini-resize-corner").absolute().top_0().left_0().size(px(12.)).cursor(CursorStyle::ResizeUpLeftDownRight).on_mouse_down(MouseButton::Left, start(true))))
                .into_any_element(),
        )
    }

    /// While the mini player is dragged: a layer over the whole window that follows
    /// the pointer (so nothing underneath reacts) and ends the drag on release.
    fn render_mini_drag(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.mini_drag.as_ref()?;
        Some(
            // deferred: above the mini player's video, which `Shell` draws over this view
            deferred(div()
                .id("mini-drag")
                .absolute()
                .inset_0()
                .occlude()
                .cursor(if self.mini_drag.as_ref().is_some_and(|d| d.resize) { CursorStyle::ResizeUpLeftDownRight } else { CursorStyle::ClosedHand })
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                    let Some(d) = this.mini_drag.as_mut() else { return };
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.end_mini_drag(cx);
                        return;
                    }
                    let dx: f32 = (ev.position.x - d.start.x).into();
                    let dy: f32 = (ev.position.y - d.start.y).into();
                    if dx.abs() + dy.abs() > 4.0 {
                        d.moved = true;
                    }
                    let vp = window.viewport_size();
                    let (vw, vh): (f32, f32) = (vp.width.into(), vp.height.into());
                    let (right, bottom, w) = if d.resize {
                        // the edge moved furthest decides (the top edge in width units)
                        let delta = if dx.abs() >= (dy * 16.0 / 9.0).abs() { dx } else { dy * 16.0 / 9.0 };
                        let w = (d.w - delta).clamp(MINI_MIN_W, (vw - d.right - 8.0).max(MINI_MIN_W).min(MINI_MAX_W));
                        (d.right, d.bottom, w)
                    } else {
                        (d.right - dx, d.bottom - dy, d.w)
                    };
                    this.mini_geom = clamp_mini((right, bottom, w), vw, vh);
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_mini_drag(cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_mini_drag(cx)))
                )
                .into_any_element(),
        )
    }

    fn end_mini_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.mini_drag.take() {
            // the title strip's click after a drag from it isn't a click; a drag from
            // the video ends on the overlay, so no click follows it there
            self.mini_dragged = d.moved && !d.from_video;
            let (r, b, w) = self.mini_geom;
            store::kv_set("mini_geom", &format!("{r:.0},{b:.0},{w:.0}"));
        }
        cx.notify();
    }

    fn render_menu(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        menu_element(window, cx)
    }

    fn render_update(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use crate::updater::Status;
        let p = pal(cx);
        let Some(status) = cx.try_global::<crate::updater::Updates>().map(|u| u.status.clone()) else {
            return div().into_any_element();
        };
        let (rel, progress) = match status {
            Status::Available(r) => (r, None),
            Status::Downloading(r, f) => (r, Some(f)),
            _ => {
                return div().p_5().text_sm().text_color(p.text2).child(t("No update available")).into_any_element();
            }
        };
        // release notes are Markdown; long ones are cut at a line break
        let mut notes = strip_download_section(&rel.notes.replace("\r\n", "\n"));
        if notes.chars().count() > 1400 {
            let cut: String = notes.chars().take(1400).collect();
            notes = cut.rsplit_once('\n').map(|(a, _)| a.to_string()).unwrap_or(cut) + "\n\n…";
        }
        let has_installer = cfg!(windows) && rel.asset.is_some();
        let size = rel.asset.as_ref().map(|a| a.size).filter(|s| *s > 0).map(|s| format!("{:.0} MB", s as f64 / 1_048_576.0));
        let version = rel.name.trim_start_matches("Stream Tube").trim_start_matches("BetterTube").trim().trim_start_matches('v').to_string();
        let accent = crate::ui::app_icon::icon_accent(store::settings_snapshot().accent);
        let [c0, _, c2] = crate::ui::app_icon::accent_stops(accent);
        let mut meta = vec![tf!("You have {0}", crate::updater::current_version())];
        if rel.prerelease {
            meta.push(t("Pre-release").into());
        }
        if let Some(sz) = size {
            meta.push(sz);
        }

        // hero: accent gradient, glowing logo, the new version in big type
        let hero = div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt_8()
            .pb_6()
            .px_6()
            .overflow_hidden()
            .bg(linear_gradient(135., linear_color_stop(rgb(c0), 0.), linear_color_stop(rgb(c2), 1.)))
            // soft light spots
            .child(div().absolute().top(spx(-60.)).left(spx(-40.)).size(spx(180.)).rounded_full().bg(hsla(0., 0., 1., 0.12)))
            .child(div().absolute().bottom(spx(-80.)).right(spx(-30.)).size(spx(220.)).rounded_full().bg(hsla(0., 0., 0., 0.12)))
            .child(
                div()
                    .relative()
                    .size(spx(84.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div().absolute().inset_0().rounded_full().bg(hsla(0., 0., 1., 0.25)).with_animation(
                            "upd-glow",
                            Animation::new(std::time::Duration::from_millis(1800)).repeat().with_easing(pulsating_between(0.0, 1.0)),
                            |d, t| d.opacity(0.25 + 0.55 * t),
                        ),
                    )
                    .child(crate::ui::logo(spx(64.))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .mt_2()
                    .px_3()
                    .py_0p5()
                    .rounded_full()
                    .bg(hsla(0., 0., 1., 0.18))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(white())
                    .child(icon("sparkles").size_3p5().text_color(white()))
                    .child(t("New version")),
            )
            .child(div().text_3xl().font_weight(FontWeight::BOLD).text_color(white()).child(format!("BetterTube {version}")))
            .child(div().text_sm().text_color(hsla(0., 0., 1., 0.85)).child(meta.join(", ")));

        let mut body = div().flex().flex_col().gap_4().p_6();
        if !notes.trim().is_empty() {
            body = body.child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text2).child(t("WHAT'S NEW"))).child(
                div()
                    .id("upd-notes")
                    .when(notes.len() > 280, |d| d.h(spx(230.)))
                    .flex_none()
                    .overflow_y_scroll()
                    .pr_2()
                    .text_sm()
                    .text_color(p.text)
                    .child(gpui_kit::base::TextView::markdown("upd-notes-md", notes).on_link_click(|url, _, _, _| {
                        open_web(url.as_ref());
                    })),
            );
        }
        if let Some(f) = progress {
            let f = f.clamp(0.0, 1.0);
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_sm()
                            .child(div().text_color(p.text).font_weight(FontWeight::MEDIUM).child(if f >= 0.999 { t("Installing…") } else { t("Downloading…") }))
                            .child(div().text_color(p.text2).child(format!("{:.0}%", f * 100.0))),
                    )
                    .child(
                        div().relative().w_full().h(spx(8.)).rounded_full().overflow_hidden().bg(p.hover).child(
                            div()
                                .relative()
                                .h_full()
                                .rounded_full()
                                .w(relative(f.max(0.02)))
                                .bg(linear_gradient(90., linear_color_stop(rgb(c0), 0.), linear_color_stop(rgb(c2), 1.)))
                                .overflow_hidden()
                                // moving shine
                                .child(
                                    div().absolute().top_0().bottom_0().w(spx(60.)).bg(linear_gradient(
                                        90.,
                                        linear_color_stop(hsla(0., 0., 1., 0.), 0.),
                                        linear_color_stop(hsla(0., 0., 1., 0.45), 1.),
                                    ))
                                    .with_animation(
                                        "upd-shine",
                                        Animation::new(std::time::Duration::from_millis(1200)).repeat(),
                                        |d, t| d.left(relative(-0.3 + 1.3 * t)),
                                    ),
                                ),
                        ),
                    )
                    .child(div().text_xs().text_color(p.text2).child(t("BetterTube restarts by itself when it's done."))),
            );
            return div().flex().flex_col().child(hero).child(body).into_any_element();
        }
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt_1()
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .text_sm()
                        .text_color(p.text2)
                        .child(div().id("upd-skip").cursor_pointer().hover(|s| s.text_color(p.text)).child(t("Skip this version")).on_click(cx.listener(|this, _, _, cx| {
                            crate::updater::skip(cx);
                            this.dialog = None;
                            cx.notify();
                        })))
                        .child(div().id("upd-later").cursor_pointer().hover(|s| s.text_color(p.text)).child(t("Later")).on_click(cx.listener(|this, _, _, cx| {
                            this.dialog = None;
                            cx.notify();
                        }))),
                )
                .child(
                    div()
                        .id("upd-go")
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(spx(44.))
                        .px_6()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(linear_gradient(90., linear_color_stop(rgb(c0), 0.), linear_color_stop(rgb(c2), 1.)))
                        .shadow_lg()
                        .hover(|s| s.opacity(0.92))
                        .active(|s| s.opacity(0.8))
                        .text_color(white())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon(if has_installer { "download" } else { "external-link" }).size_4().text_color(white()))
                        .child(if has_installer { t("Update now") } else { t("Download") })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !has_installer {
                                this.dialog = None;
                            }
                            crate::updater::install(cx);
                            cx.notify();
                        })),
                ),
        );
        div().flex().flex_col().child(hero).child(body).into_any_element()
    }

    fn render_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = pal(cx);
        let d = self.dialog.as_ref()?;
        let wide = matches!(d, Dialog::SignIn | Dialog::WebSignIn);
        let hero = matches!(d, Dialog::Update);
        let body: AnyElement = match d {
            Dialog::SignIn => self.render_sign_in(cx),
            Dialog::WebSignIn => self.render_web_sign_in(cx),
            Dialog::SaveToPlaylist(v) => {
                let v = v.clone();
                let hide_local = store::settings_snapshot().only_youtube_playlists_in_save && crate::api::auth::signed_in();
                let pls = if hide_local { Vec::new() } else { store::playlists() };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pb_2()
                            .child(div().flex_1().text_base().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t("Save video to…")))
                            .child(icon_button("dlg-save-close", "x", cx).on_click(cx.listener(|this, _, _, cx| {
                                this.dialog = None;
                                cx.notify();
                            }))),
                    )
                    .children(pls.into_iter().map(|pl| {
                        let contains = store::playlist_contains(pl.id, &v.id);
                        let v2 = v.clone();
                        div()
                            .id(SharedString::from(format!("dlg-pl-{}", pl.id)))
                            .flex()
                            .items_center()
                            .gap_3()
                            .py_2()
                            .px_2()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .child(icon(if contains { "square-check" } else { "square" }).text_color(p.text))
                            .child(div().flex_1().text_sm().text_color(p.text).child(if pl.protected { t(&pl.name).to_string() } else { pl.name.clone() }))
                            .child(icon(if pl.protected { "lock" } else { "globe-lock" }).size_4().text_color(p.text3))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if store::playlist_contains(pl.id, &v2.id) {
                                    store::playlist_remove(pl.id, &v2.id);
                                    toast(cx, tf!("Removed from {0}", pl.name));
                                } else {
                                    store::playlist_add(pl.id, &v2);
                                    toast(cx, tf!("Saved to playlist “{0}”", pl.name));
                                    this.dialog = None;
                                }
                                cx.notify();
                            }))
                    }))
                    .when(crate::api::auth::signed_in(), |d| {
                        let favorite = self.yt_playlists.as_deref().and_then(account_favorites);
                        let rows: Vec<AnyElement> = match &self.yt_playlists {
                            None => vec![div().py_2().px_2().text_sm().text_color(p.text2).child(t("Loading your YouTube playlists…")).into_any_element()],
                            Some(list) => list
                                .iter()
                                .filter(|pl| pl.id != "LL" && favorite.is_none_or(|favorite| pl.id != favorite.id))
                                .map(|pl| {
                                    let (pid, name, vid) = (pl.id.clone(), pl.title.clone(), v.id.clone());
                                    let state = self.yt_saved.get(&(pid.clone(), vid.clone())).copied();
                                    let (saved, pending) = state.unwrap_or((false, false));
                                    div()
                                        .id(SharedString::from(format!("dlg-yt-{}", pl.id)))
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .py_2()
                                        .px_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(p.hover))
                                        .child(icon(if pending { "loader" } else if saved { "square-check" } else { "square" }).text_color(p.text))
                                        .child(div().flex_1().text_sm().text_color(p.text).truncate().child(pl.title.clone()))
                                        .child(icon("list-video").size_4().text_color(p.text3))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if pending {
                                                return;
                                            }
                                            // a second click removes it again, like youtube.com's checkboxes (#268)
                                            let save = !saved;
                                            let key = (pid.clone(), vid.clone());
                                            this.yt_saved.insert(key.clone(), (saved, true));
                                            cx.notify();
                                            let (pid, name, vid) = (pid.clone(), name.clone(), vid.clone());
                                            cx.spawn(async move |this, cx| {
                                                let res = blocking(move || {
                                                    if save {
                                                        crate::api::auth::add_to_playlist(&pid, &vid)
                                                    } else {
                                                        crate::api::auth::remove_many_from_playlist(&pid, &[vid])
                                                    }
                                                })
                                                .await;
                                                let _ = this.update(cx, |this, cx| {
                                                    match res {
                                                        Ok(()) => {
                                                            this.yt_saved.insert(key, (save, false));
                                                            toast(cx, if save { tf!("Saved to playlist “{0}”", name) } else { tf!("Removed from {0}", name) });
                                                            if save && matches!(this.dialog, Some(Dialog::SaveToPlaylist(_))) {
                                                                this.dialog = None;
                                                            }
                                                        }
                                                        Err(_) => {
                                                            this.yt_saved.insert(key, (saved, false));
                                                            toast(cx, t("Couldn't save to that YouTube playlist"));
                                                        }
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                            .detach();
                                        }))
                                        .into_any_element()
                                })
                                .collect(),
                        };
                        d.child(div().pt_3().pb_1().px_2().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text2).child(t("Your YouTube playlists")))
                            .when_some(self.favorite_membership.as_ref().filter(|f| f.video == v.id), |d, favorite| {
                                let pending = favorite.pending;
                                let contains = favorite.contains;
                                d.child(div()
                                    .id("dlg-account-favorites")
                                    .flex().items_center().gap_3().py_2().px_2().rounded_md()
                                    .child(icon(match (pending, contains) {
                                        (true, _) => "loader",
                                        (false, Some(true)) => "square-check",
                                        (false, Some(false)) => "square",
                                        (false, None) => "refresh-cw",
                                    }).text_color(p.text))
                                    .child(div().flex_1().text_sm().text_color(p.text).child(t("Favorites")))
                                    .when(!pending, |row| row.cursor_pointer().hover(move |s| s.bg(p.hover)).on_click(
                                        cx.listener(move |a, _, _, cx| a.update_favorite_membership(contains.map(|saved| !saved), cx)),
                                    )))
                            })
                            .children(rows)
                    })
                    .child(
                        div()
                            .id("dlg-new")
                            .flex()
                            .items_center()
                            .gap_3()
                            .mt_2()
                            .py_2()
                            .px_2()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .child(icon("plus").text_color(p.text))
                            .child(div().text_sm().text_color(p.text).child(t("Create new playlist")))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let v3 = v.clone();
                                this.dialog = None;
                                cx.notify();
                                let v4 = v3.clone();
                                // window.defer, not defer_in: prompt_text updates this same
                                // AppView, which defer_in would still be holding (a crash)
                                window.defer(cx, move |window, cx| {
                                    prompt_text("New playlist", "Playlist name", window, cx, move |name, _, cx| {
                                        let id = store::playlist_create(&name);
                                        store::playlist_add(id, &v4);
                                        toast(cx, tf!("Saved to playlist “{0}”", name));
                                    });
                                });
                            })),
                    )
                    .into_any_element()
            }
            Dialog::TextPrompt { title, .. } => div()
                .flex()
                .flex_col()
                .gap_4()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t(title).to_string()))
                .child(div().border_b_1().border_color(p.text2).pb_1().child(Input::new(&self.dialog_input).appearance(false)))
                .child(
                    div().flex().justify_end().gap_2().child(pill("dlg-cancel", None, "Cancel", cx).on_click(cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    }))).child(
                        pill("dlg-ok", None, "Create", cx).bg(p.link).text_color(white()).on_click(cx.listener(|this, _, window, cx| {
                            let v = this.dialog_input.read(cx).value().to_string();
                            if let Some(Dialog::TextPrompt { on_submit, .. }) = this.dialog.take() {
                                if !v.trim().is_empty() {
                                    on_submit(v.trim().to_string(), window, cx);
                                }
                            }
                            cx.notify();
                        })),
                    ),
                )
                .into_any_element(),
            Dialog::Update => self.render_update(cx),
            Dialog::Confirm { title, body, confirm, .. } => div()
                .flex()
                .flex_col()
                .gap_4()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t(title).to_string()))
                .child(div().text_sm().text_color(p.text2).child(t(body).to_string()))
                .child(
                    div().flex().justify_end().gap_2().child(pill("dlg-cancel", None, "Cancel", cx).on_click(cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    }))).child(
                        pill("dlg-ok", None, confirm.clone(), cx).bg(rgb(0xcc0000)).text_color(white()).on_click(cx.listener(|this, _, window, cx| {
                            if let Some(Dialog::Confirm { on_confirm, .. }) = this.dialog.take() {
                                on_confirm(window, cx);
                            }
                            cx.notify();
                        })),
                    ),
                )
                .into_any_element(),
        };
        Some(
            deferred(
                div()
                    .id("dialog-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hsla(0., 0., 0., 0.5))
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id("dialog")
                            .w(spx(if hero { 520. } else if wide { 420. } else { 380. }))
                            .max_h(spx(if hero { 640. } else { 520. }))
                            .when(!hero, |d| d.overflow_y_scroll().p_5())
                            .when(hero, |d| d.overflow_hidden())
                            .rounded(spx(if hero { 20. } else { 12. }))
                            .bg(p.surface2)
                            .shadow_2xl()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(body)
                            // open: fade in while rising a little
                            .with_animation(
                                "dialog-in",
                                Animation::new(std::time::Duration::from_millis(220)).with_easing(ease_out_quint()),
                                |d, t| d.opacity(t).mt(spx((1. - t) * 18.)),
                            ),
                    ),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }

    fn render_toasts(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let toasts = cx.try_global::<Toasts>().map(|t| t.items.clone()).unwrap_or_default();
        div()
            .absolute()
            .right_4()
            .bottom_4()
            .flex()
            .flex_col()
            .gap_2()
            .children(toasts.into_iter().map(|t| {
                let anim_id = SharedString::from(format!("toast-in-{}", t.id));
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .bg(rgb(0x323232))
                    .text_sm()
                    .text_color(white())
                    .shadow_lg()
                    .child(t.text.clone())
                    .when_some(t.action.clone(), |d, (label, f)| {
                        let id = t.id;
                        d.child(
                            div()
                                .id(SharedString::from(format!("toast-{id}")))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_color(rgb(0x3ea6ff))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(undo_countdown(t.id, t.life, rgb(0x3ea6ff).into()))
                                .child(label)
                                .on_click(move |_, window, cx| {
                                    f(window, cx);
                                    cx.default_global::<Toasts>().items.retain(|x| x.id != id);
                                    cx.refresh_windows();
                                }),
                        )
                    })
                    .children(t.extra.clone().into_iter().enumerate().map(|(i, (label, f))| {
                        let id = t.id;
                        div()
                            .id(SharedString::from(format!("toast-{id}-{i}")))
                            .text_color(rgb(0x3ea6ff))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(label)
                            .on_click(move |_, window, cx| {
                                f(window, cx);
                                cx.default_global::<Toasts>().items.retain(|x| x.id != id);
                                cx.refresh_windows();
                            })
                    }))
                .with_animation(
                    anim_id,
                    Animation::new(std::time::Duration::from_millis(240)).with_easing(ease_out_quint()),
                    |d, t| d.opacity(t).mr(spx((1. - t) * -24.)),
                )
            }))
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::perf::add(&crate::perf::APP_RENDERS, 1);
        CONTROL_RECTS.with(|r| r.borrow_mut().0.clear());
        {
            static FIRST: std::sync::Once = std::sync::Once::new();
            FIRST.call_once(|| crate::perf::mark("first frame"));
        }
        if std::mem::take(&mut self.rebuild_page) {
            crate::ui::slot::clear_slot(cx);
            self.page = build_page(&self.route, window, cx);
            window.set_window_title(&format!("{} - BetterTube", self.route.title()));
        } else if std::mem::take(&mut self.reload_page) {
            // account changed: feeds that depend on it are rebuilt (the watch page keeps playing)
            if matches!(self.route, Route::Home | Route::Subscriptions | Route::Channels) {
                self.page = build_page(&self.route, window, cx);
            }
        }
        self.sync_account_playlists(cx);
        self.sync_favorite_membership(cx);
        if let Some(id) = self.pending_watch_sync.take() {
            if let Route::Watch { id: cur, playlist, .. } = &self.route {
                if *cur != id {
                    let r = Route::Watch { id, playlist: playlist.clone(), start: None };
                    let page = build_page(&r, window, cx);
                    let old = std::mem::replace(&mut self.route, r);
                    let old_page = std::mem::replace(&mut self.page, page);
                    self.history.push((old, old_page));
                }
            }
        }
        let p = pal(cx);

        let is_watch = matches!(self.route, Route::Watch { .. });
        let is_shorts = matches!(self.route, Route::Shorts(_));
        // only on a change: writing a global notifies its observers, this view among them
        let vp = window.viewport_size();
        let tab_bar_open = self.tab_bar_visible();
        if !self.menu_is_drawer(window) {
            // widened past the breakpoint: the menu sits beside the page again
            self.drawer_open = false;
        }
        let drawer_open = self.drawer_open;
        let ui = *cx.global::<UiState>();
        if ui.viewport != vp || ui.shorts != is_shorts || ui.tab_bar_open != tab_bar_open || ui.drawer_open != drawer_open || (ui.idle_immersive && !is_watch) {
            let ui = cx.global_mut::<UiState>();
            ui.viewport = vp;
            ui.shorts = is_shorts;
            ui.tab_bar_open = tab_bar_open;
            ui.drawer_open = drawer_open;
            // leaving the watch page ends any idle immersive episode
            ui.idle_immersive = ui.idle_immersive && is_watch;
        }
        // backstop sync (the timely path is the player observer, above):
        // AppView is a cached child and does not re-render on pause alone
        self.sync_on_top(cx);
        let fullscreen = (ui.fullscreen && (is_watch || is_shorts)) || ui.idle_immersive;
        let mut root = div()
            .image_cache(self.images.clone())
            .id("app-root")
            .track_focus(&self.focus)
            .key_context("StreamTube")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .font_family(".SystemUIFont")
            .capture_key_down(cx.listener(Self::capture_fullscreen_escape))
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.forward(window, cx)),
            );
        if !is_shorts {
            crate::player::shorts_preload::clear();
        }
        let page_id = self.page.entity_id();
        let clip = cx.global::<crate::ui::slot::PageClip>().0.clone();
        let page_area = div()
            .relative()
            .overflow_hidden()
            // the players drawn over this area (by `Shell`) are clipped to it
            .child(canvas(move |b, _, _| clip.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
            // Measure inside the page's px_6 gutters before the cached page lays out its cards.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let width = bounds.size.width;
                        if cx.global::<UiState>().content_width != width {
                            cx.global_mut::<UiState>().content_width = width;
                            cx.notify(page_id);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .left_6()
                .right_6()
                .top_0()
                .h_0(),
            )
            .child(
                // each newly shown page fades in; the animation stops after 160 ms
                div()
                    .size_full()
                    .child(self.page.clone().cached(StyleRefinement::default().size_full()))
                    .with_animation(
                        SharedString::from(format!("page-in-{}", self.page.entity_id())),
                        Animation::new(std::time::Duration::from_millis(160)).with_easing(ease_out_quint()),
                        |d, t| d.opacity(0.35 + 0.65 * t),
                    ),
            )
            // youtube.com's thin bar across the top while a page opens: it runs to the
            // end and fades, once for each page shown (back and forward too)
            .child({
                let accent = pal(cx).accent;
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h(spx(3.))
                    .bg(accent)
                    .with_animation(
                        SharedString::from(format!("page-bar-{}", self.page.entity_id())),
                        Animation::new(std::time::Duration::from_millis(650)),
                        |d, t| {
                            let grow = ease_out_quint()((t / 0.7).min(1.0));
                            d.w(relative(grow)).opacity(if t < 0.7 { 1.0 } else { 1.0 - (t - 0.7) / 0.3 })
                        },
                    )
            });
        if fullscreen {
            root = root.child(page_area.size_full());
        } else {
            let sidebar = if self.browser_tab_bar_shown(cx) {
                // Zen mode: one left panel (main + library + open tabs)
                Some(self.render_left_panel(false, window, cx))
            } else if store::settings_snapshot().vertical_tabs && vp.width >= spx(NO_SIDEBAR_BELOW) {
                // panel hidden by its toggle: no left column at all
                None
            } else if is_watch || vp.width < spx(NO_SIDEBAR_BELOW) {
                // on watch pages and very narrow windows the menu is only the drawer (like YouTube)
                None
            } else {
                Some(self.render_sidebar(ui.sidebar_open && vp.width >= spx(RAIL_BELOW), cx))
            };
            let incognito_banner = crate::incognito::active().then(|| {
                div()
                    .id("incognito-banner")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .h(spx(30.))
                    .px_4()
                    .bg(p.surface2)
                    .border_b_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.text2)
                    .child(icon("incognito").size_4().text_color(p.text))
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(p.text).child(t("You're incognito")))
                    .child(
                        div()
                            .id("incognito-banner-off")
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.link)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.hover))
                            .child(t("Turn off"))
                            .on_click(|_, _, cx| set_incognito(false, cx)),
                    )
            });
            root = root.child(self.render_topbar(window, cx)).children(self.render_tabs(cx)).children(incognito_banner).child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(sidebar)
                    .child(page_area.flex_1().min_w_0().h_full()),
            );
            // Shorts keep their own player
            if super::music::on(cx) && !is_shorts {
                root = root.child(self.music_bar.clone());
            }
            {
                // a smaller window keeps the mini player on screen
                let vp = window.viewport_size();
                self.mini_geom = clamp_mini(self.mini_geom, vp.width.into(), vp.height.into());
            }
            root = root.children(self.render_mini_player(cx)).children(self.render_mini_drag(cx));
            // deferred: drawn above the player, which `Shell` draws over this view
            root = root.children(self.render_drawer(window, cx).map(deferred));
        }
        // Panel/topbar overlays over a playing-full video (both live outside
        // the layout so the video never resizes when they come and go).
        // deferred: above the player's video, which `Shell` draws over this view
        root = root.children(self.render_panel_auto_overlay(window, cx).map(deferred));
        root = root.children(self.render_topbar_overlay(window, cx).map(deferred));
        root = root.children(self.render_dl_panel(cx));
        root = root.children(self.render_menu(window, cx)).children(self.render_dialog(cx)).child(deferred(self.render_toasts(cx)).with_priority(5));
        root
    }
}

/// Maximizes, or restores a maximized window.
pub fn toggle_maximize(window: &mut Window) {
    if cfg!(target_os = "linux") || !window.is_maximized() {
        window.zoom_window();
        return;
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn ShowWindowAsync(hwnd: isize, cmd: i32) -> i32;
        }
        if let Ok(h) = HasWindowHandle::window_handle(&*window) {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                const SW_RESTORE: i32 = 9;
                unsafe { ShowWindowAsync(w.hwnd.get(), SW_RESTORE) };
            }
        }
    }
}

/// Release notes without their "Download" section (the app installs the update itself).
fn strip_download_section(notes: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in notes.lines() {
        if line.starts_with("## ") {
            skipping = line.trim_start_matches('#').trim().eq_ignore_ascii_case("download");
        }
        if !skipping {
            out.push(line);
        }
    }
    out.join("\n").trim().to_string()
}

fn hide_to_tray(window: &Window) -> bool {
    #[cfg(windows)]
    { crate::tray::hide(window) }
    #[cfg(not(windows))]
    { let _ = window; false }
}

/// Brings a minimized window back (leaves maximized/normal windows as they are).
pub fn restore_window(window: &mut Window) {
    #[cfg(windows)]
    if crate::tray::restore(window) {
        return;
    }
    if !window_minimized(window) {
        return;
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn ShowWindowAsync(hwnd: isize, cmd: i32) -> i32;
        }
        if let Ok(h) = HasWindowHandle::window_handle(&*window) {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                const SW_RESTORE: i32 = 9;
                unsafe { ShowWindowAsync(w.hwnd.get(), SW_RESTORE) };
            }
        }
    }
}

/// Empty top-bar space that moves the window (with snap and double-click maximize).
fn drag_gap(id: &'static str) -> Stateful<Div> {
    let gap = div()
        .id(id)
        .relative()
        .h(spx(44.))
        .window_control_area(WindowControlArea::Drag)
        .child(control_rect(WindowControlArea::Drag));
    #[cfg(target_os = "linux")]
    let gap = gap.on_mouse_down(MouseButton::Left, |event, window, cx| {
        if event.click_count == 2 {
            toggle_maximize(window);
            cx.stop_propagation();
        }
    });
    gap
}

/// Minimize / maximize / close, drawn in the top bar. The OS handles the clicks
/// (WindowControlArea), so Snap Layouts on the maximize button work as usual.
fn window_controls(maximized: bool, cx: &App) -> impl IntoElement {
    let p = pal(cx);
    let btn = |id: &'static str, icon_name: &'static str, area: WindowControlArea, close: bool| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(spx(46.))
            .h(spx(44.))
            .relative()
            .text_color(p.text)
            .window_control_area(area)
            .child(control_rect(area))
            .when(close, |d| d.hover(|s| s.bg(rgb(0xc42b1c)).text_color(white())))
            .when(!close, move |d| d.hover(move |s| s.bg(p.hover)))
            .child(icon(icon_name).size_4().text_color(p.text))
            // Handle the click ourselves too: Windows only routes it to the caption button
            // when its hit test caught up with the cursor, which isn't always the case.
            // Stopping propagation keeps Windows from acting on it a second time.
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match area {
                    WindowControlArea::Min => {
                        if !hide_to_tray(window) {
                            window.minimize_window();
                        }
                    }
                    WindowControlArea::Max => toggle_maximize(window),
                    WindowControlArea::Close => {
                        crate::save_window_bounds(window, cx);
                        if !hide_to_tray(window) {
                            window.remove_window();
                        }
                    }
                    WindowControlArea::Drag => {}
                }
            })
    };
    div()
        .flex()
        .h_full()
        .self_start()
        .child(btn("win-min", "minus", WindowControlArea::Min, false))
        .child(btn("win-max", if maximized { "copy" } else { "square" }, WindowControlArea::Max, false))
        .child(btn("win-close", "x", WindowControlArea::Close, true))
}

fn build_page(route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    match route {
        Route::Home => cx.new(|cx| home::HomePage::new(0, window, cx)).into(),
        Route::Explore(i) => cx.new(|cx| home::HomePage::new(i + 1, window, cx)).into(),
        Route::Shorts(id) => cx.new(|cx| shorts::ShortsPage::new(id.clone(), window, cx)).into(),
        Route::Subscriptions => cx.new(|cx| subscriptions::FeedPage::new(window, cx)).into(),
        Route::Channels => cx.new(|cx| subscriptions::ChannelsPage::new(window, cx)).into(),
        Route::History => cx.new(|cx| library::HistoryPage::new(window, cx)).into(),
        Route::Library => cx.new(|cx| library::LibraryPage::new(window, cx)).into(),
        Route::LocalPlaylist(id) => cx.new(|cx| playlist::PlaylistPage::local(*id, window, cx)).into(),
        Route::Playlist(id) => cx.new(|cx| playlist::PlaylistPage::remote(id.clone(), window, cx)).into(),
        Route::Search(q) => cx.new(|cx| search::SearchPage::new(q.clone(), window, cx)).into(),
        Route::Channel(id) => cx.new(|cx| channel::ChannelPage::new(id.clone(), window, cx)).into(),
        Route::Watch { id, playlist, start } => {
            cx.new(|cx| watch::WatchPage::new(id.clone(), playlist.clone(), *start, window, cx)).into()
        }
        Route::Settings => cx.new(|cx| settings::SettingsPage::new(window, cx)).into(),
        Route::Downloads => cx.new(|cx| downloads::DownloadsPage::new(window, cx)).into(),
    }
}

/// Shows a download in the system file manager.
pub fn reveal_in_folder(path: &str, cx: &mut App) {
    let path = std::path::Path::new(path);
    if !path.exists() {
        toast(cx, t("File not found (moved or deleted)"));
        return;
    }
    if path.is_dir() {
        let _ = open::that(path);
        return;
    }
    #[cfg(windows)]
    {
        // SHOpenFolderAndSelectItems can block and run its own message loop (it shows
        // an error dialog when Explorer can't open the folder). That must not happen on
        // GPUI's thread, so it runs on its own thread with its own COM apartment.
        let path = path.to_path_buf();
        let _ = std::thread::Builder::new().name("reveal-in-folder".into()).spawn(move || {
            if !select_in_explorer(&path) {
                if let Some(folder) = path.parent() {
                    let _ = open::that(folder);
                }
            }
        });
    }
    #[cfg(not(windows))]
    if let Some(folder) = path.parent() {
        let _ = open::that(folder);
    }
}

#[cfg(windows)]
fn select_in_explorer(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    use windows::core::PCWSTR;

    let Ok(path) = std::path::absolute(path) else { return false };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let item = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        let ok = !item.is_null() && {
            let result = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
            result.is_ok()
        };
        if com {
            CoUninitialize();
        }
        ok
    }
}

/// Redraws every built page (current, back and forward history). Pages are cached
/// views, so a settings change (density, corners, columns, accent...) only shows
/// after their entities are notified.
pub fn refresh_all_pages(cx: &mut App) {
    let Some(app) = cx.try_global::<AppHandle>().and_then(|h| h.0.upgrade()) else { return };
    let ids: Vec<EntityId> = {
        let a = app.read(cx);
        [a.page.entity_id(), a.mini_view.entity_id()].into_iter()
            .chain(a.history.iter().map(|(_, v)| v.entity_id()))
            .chain(a.forward.iter().map(|(_, v)| v.entity_id()))
            .collect()
    };
    for id in ids {
        cx.notify(id);
    }
    app.update(cx, |_, cx| cx.notify());
    cx.refresh_windows();
}

/// True when the window is minimized (iconic). Elsewhere a hidden window counts as minimized.
fn window_minimized(window: &Window) -> bool {
    #[cfg(windows)]
    {
        if crate::tray::is_hidden(window) {
            return true;
        }
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsIconic(hwnd: isize) -> i32;
        }
        if let Ok(h) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                return unsafe { IsIconic(w.hwnd.get()) } != 0;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        true
    }
}

struct MiniDrag {
    resize: bool,
    start: Point<Pixels>,
    right: f32,
    bottom: f32,
    w: f32,
    moved: bool,
    /// started by dragging the video (`begin_mini_drag`), not the title strip
    from_video: bool,
}

const MINI_MIN_W: f32 = 260.0;
const MINI_MAX_W: f32 = 960.0;

/// Keeps the mini player (right, bottom, width) inside a vw x vh window.
fn clamp_mini((right, bottom, w): (f32, f32, f32), vw: f32, vh: f32) -> (f32, f32, f32) {
    let w = w.clamp(MINI_MIN_W, MINI_MAX_W).min((vw - 16.0).max(MINI_MIN_W));
    // video plus the title strip
    let h = w * 9.0 / 16.0 + 52.0;
    let right = right.clamp(8.0, (vw - w - 8.0).max(8.0));
    let bottom = bottom.clamp(8.0, (vh - h - 8.0).max(8.0));
    (right, bottom, w)
}

fn load_mini_geom() -> (f32, f32, f32) {
    store::kv_get("mini_geom")
        .and_then(|s| {
            let v: Vec<f32> = s.split(',').filter_map(|x| x.parse().ok()).collect();
            (v.len() == 3).then(|| (v[0], v[1], v[2]))
        })
        .map(|(r, b, w)| (r.max(8.0), b.max(8.0), w.clamp(MINI_MIN_W, MINI_MAX_W)))
        .unwrap_or((16.0, 16.0, 400.0))
}

/// youtube.com's player menu: dark and translucent, rounded, 40 px rows with a
/// 24 px icon, and a switch-like checkbox at the end of on/off rows.
/// The open menu, drawn in the window it was opened in. A long menu scrolls
/// rather than running off a small window (the picture-in-picture one).
pub(crate) fn menu_element(window: &Window, cx: &App) -> Option<AnyElement> {
    if !menu_belongs_to(window, cx) {
        return None;
    }
    let p = pal(cx);
    let max_h = (window.viewport_size().height - spx(16.)).max(spx(80.));
    let (pos, content) = cx.global::<OpenMenu>().0.clone()?;
    if let MenuContent::Player(items) = content {
        return Some(player_menu(pos, items, max_h));
    }
    let body = match content {
        MenuContent::View(view) => view.into_any_element(),
        MenuContent::Player(_) => unreachable!(),
        MenuContent::Items(items) => div()
            .children(items.into_iter().enumerate().flat_map(|(i, it)| {
                let mut elements = Vec::new();
                if it.divider {
                    elements.push(div().mx_2().my_1().h(px(1.)).bg(p.border).into_any_element());
                }
                let act = it.action.clone();
                elements.push(
                    div()
                        .id(SharedString::from(format!("mi-{i}")))
                        .flex()
                        .items_center()
                        .gap_4()
                        .px_4()
                        .h_9()
                        .cursor_pointer()
                        .text_sm()
                        .text_color(p.text)
                        .hover(move |s| s.bg(p.hover))
                        .child(icon(it.icon).size_5().text_color(p.text))
                        .child(div().flex_1().child(it.label.clone()))
                        .when(it.submenu, |d| d.child(icon("chevron-right").size_4().text_color(p.text2)))
                        .on_click(move |_, window, cx| {
                            cx.set_global(OpenMenu(None));
                            act(window, cx);
                            cx.refresh_windows();
                        })
                        .into_any_element(),
                );
                elements
            }))
            .into_any_element(),
    };
    Some(
        deferred(
            anchored().position(pos).snap_to_window_with_margin(spx(8.)).child(
                div()
                    .id("ctx-menu")
                    .occlude()
                    .min_w(spx(240.))
                    .max_h(max_h)
                    .overflow_y_scroll()
                    .py_2()
                    .rounded_xl()
                    .bg(p.surface2)
                    .border_1()
                    .border_color(p.border)
                    .shadow_xl()
                    .on_mouse_down_out(|_, _, cx| {
                        cx.set_global(OpenMenu(None));
                        cx.refresh_windows();
                    })
                    .child(body),
            ),
        )
        .with_priority(3)
        .into_any_element(),
    )
}

fn player_menu(pos: Point<Pixels>, items: Vec<MenuItem>, max_h: Pixels) -> AnyElement {
    let text = hsla(0., 0., 0.933, 1.);
    let rows = items.into_iter().enumerate().map(move |(i, it)| {
        let act = it.action.clone();
        div()
            .when(it.divider, |d| d.child(div().mx_0().my_1().h(px(1.)).bg(hsla(0., 0., 1., 0.2))))
            .child(
                div()
                    .id(SharedString::from(format!("pm-{i}")))
                    .debug_selector(move || format!("pm-{i}"))
                    .flex()
                    .items_center()
                    .h(spx(40.))
                    .pr(spx(15.))
                    .cursor_pointer()
                    .text_size(spx(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text)
                    .hover(|s| s.bg(hsla(0., 0., 1., 0.1)))
                    .child(
                        div()
                            .debug_selector(move || format!("pm-{i}-icon"))
                            .w(spx(44.))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .child(icon(it.icon).size(spx(20.)).text_color(text)),
                    )
                    .child(div().flex_1().pr_4().child(it.label.clone()))
                    .when_some(it.checked, move |d, on| d.child(menu_checkbox(on).debug_selector(move || format!("pm-{i}-check"))))
                    .on_click(move |_, window, cx| {
                        cx.set_global(OpenMenu(None));
                        act(window, cx);
                        cx.refresh_windows();
                    }),
            )
    });
    deferred(
        anchored().position(pos).snap_to_window_with_margin(spx(8.)).child(
            div()
                .id("ctx-menu")
                .debug_selector(|| "player-menu".to_string())
                .occlude()
                .w(spx(270.))
                .max_h(max_h)
                .overflow_y_scroll()
                .py_2()
                .rounded(spx(12.))
                // youtube.com blurs what's behind its 60% black; without a blur, a darker fill keeps it readable
                .bg(hsla(0., 0., 0.08, 0.9))
                .on_mouse_down_out(|_, _, cx| {
                    cx.set_global(OpenMenu(None));
                    cx.refresh_windows();
                })
                .children(rows),
        ),
    )
    .with_priority(3)
    .into_any_element()
}

/// youtube.com's on/off checkbox in its menus: a small pill with a knob.
fn menu_checkbox(on: bool) -> Div {
    div()
        .flex_none()
        .w(spx(34.))
        .h(spx(14.))
        .rounded_full()
        .bg(if on { hsla(0., 0., 1., 0.45) } else { hsla(0., 0., 1., 0.3) })
        .relative()
        .child(
            div()
                .absolute()
                .top(spx(-3.))
                .when(on, |d| d.right(spx(-2.)))
                .when(!on, |d| d.left(spx(-2.)))
                .size(spx(18.))
                .rounded_full()
                .bg(if on { hsla(0., 0., 1., 1.) } else { hsla(0., 0., 0.75, 1.) })
                .shadow_sm(),
        )
}

#[cfg(test)]
mod session_tests {
    // no `use super::*`: it would bring GPUI's `test` macro into scope and
    // `#[test]` would recurse into itself (see scale_tests)
    use super::{AppView, Route, SessionPlayback, SessionState, SessionTab};
    use crate::api::types::VideoItem;

    fn watch(id: &str, start: Option<f64>) -> Route {
        Route::Watch { id: id.to_string(), playlist: None, start }
    }

    #[test]
    fn session_roundtrip_preserves_tabs_playback_and_active() {
        let state = SessionState {
            tabs: vec![
                SessionTab { route: Route::Subscriptions, pinned: true, playback: None },
                SessionTab {
                    route: watch("v1", None),
                    pinned: false,
                    playback: Some(SessionPlayback {
                        id: "v1".to_string(),
                        queue: vec![VideoItem::default()],
                        pos: Some(0),
                        time: 42.5,
                        paused: true,
                    }),
                },
            ],
            active_route: Some(watch("v1", None)),
        };
        let json = serde_json::to_string(&state).unwrap();
        let back: SessionState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
    }

    #[test]
    fn playback_for_matches_the_video_ignoring_start_and_rejects_others() {
        let state = SessionState {
            tabs: vec![SessionTab {
                route: watch("v1", None),
                pinned: false,
                playback: Some(SessionPlayback {
                    id: "v1".to_string(),
                    queue: Vec::new(),
                    pos: None,
                    time: 7.0,
                    paused: false,
                }),
            }],
            active_route: Some(watch("v1", None)),
        };
        // a different saved start still finds the same video's snapshot
        assert_eq!(state.playback_for(&watch("v1", Some(99.0))).map(|pb| pb.time), Some(7.0));
        // another video, and non-watch routes, have no snapshot
        assert!(state.playback_for(&watch("v2", None)).is_none());
        assert!(state.playback_for(&Route::Home).is_none());
    }

    #[test]
    fn tabs_from_session_dedupes_keeps_order_and_carries_playback() {
        let session = SessionState {
            tabs: vec![
                SessionTab {
                    route: watch("v1", None),
                    pinned: false,
                    playback: Some(SessionPlayback {
                        id: "v1".to_string(),
                        queue: Vec::new(),
                        pos: Some(2),
                        time: 11.0,
                        paused: true,
                    }),
                },
                // same video again (start differs): collapses into the first
                SessionTab { route: watch("v1", Some(5.0)), pinned: true, playback: None },
                SessionTab { route: Route::History, pinned: true, playback: None },
            ],
            active_route: Some(Route::History),
        };
        let (tabs, next_id) = AppView::tabs_from_session(&session, 10);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].id, 10);
        assert_eq!(tabs[0].route, watch("v1", None));
        assert!(!tabs[0].pinned);
        let (_, _, pos, time, paused) = tabs[0].playback.clone().unwrap();
        assert_eq!((pos, time, paused), (Some(2), 11.0, true));
        assert_eq!(tabs[1].route, Route::History);
        assert!(tabs[1].pinned);
        assert_eq!(next_id, 12);
    }
}

#[cfg(test)]
mod chrome_tests {
    // no `use super::*`: it would bring GPUI's `test` macro into scope and
    // `#[test]` would recurse into itself (see scale_tests)
    use super::{pointer_gone, spring_step};
    use gpui_kit::{point, px};

    #[test]
    fn pointer_gone_requires_staleness_and_outside_zone() {
        let inside = point(px(100.), px(200.));
        let right = point(px(500.), px(200.));
        let above = point(px(100.), px(10.));
        let fresh = std::time::Duration::from_millis(500);
        let stale = std::time::Duration::from_millis(1000);
        // inside the zone never counts as gone, however stale
        assert!(!pointer_gone(inside, 300.0, 44.0, stale));
        // outside but recently seen: the normal grace may still be running
        assert!(!pointer_gone(right, 300.0, 44.0, fresh));
        assert!(!pointer_gone(above, 300.0, 44.0, fresh));
        // outside and stale: a missed hover-out must be assumed
        assert!(pointer_gone(right, 300.0, 44.0, stale));
        assert!(pointer_gone(above, 300.0, 44.0, stale));
    }

    #[test]
    fn overlay_spring_reaches_target_monotonically_without_overshoot() {
        let (mut pos, mut vel) = (0.0f32, 0.0f32);
        for _ in 0..120 {
            let (p, v) = spring_step(pos, vel, 1.0, 1.0 / 60.0);
            assert!(p.is_finite() && v.is_finite());
            assert!(p >= pos - 1e-6, "critical damping never moves backwards");
            assert!(p <= 1.001, "no overshoot past the target");
            pos = p;
            vel = v;
        }
        assert!((pos - 1.0).abs() < 0.001, "settles on target, pos={pos}");
    }

    #[test]
    fn overlay_spring_reverses_mid_flight_and_returns() {
        // fly halfway in, then reverse: it should keep its velocity briefly,
        // come back, and settle at 0 without NaN or runaway values
        let (mut pos, mut vel) = (0.0f32, 0.0f32);
        for _ in 0..6 {
            (pos, vel) = spring_step(pos, vel, 1.0, 1.0 / 60.0);
        }
        assert!(pos > 0.2 && pos < 0.9, "mid-flight, pos={pos}");
        let mut peak = pos;
        for _ in 0..180 {
            (pos, vel) = spring_step(pos, vel, 0.0, 1.0 / 60.0);
            assert!(pos.is_finite() && vel.is_finite());
            peak = peak.max(pos);
        }
        assert!(peak < 1.0);
        assert!(pos.abs() < 0.001, "settles back at 0, pos={pos}");
    }
}

#[cfg(test)]
mod drag_tests {
    // no `use super::*`: it would bring GPUI's `test` macro into scope and
    // `#[test]` would recurse into itself (see scale_tests)
    use super::{AppView, Route, Tab};

    fn tab(id: u64, base: Option<&'static str>) -> Tab {
        let mut t = Tab::new(id, Route::Home, base.is_some());
        t.base_key = base;
        t
    }

    #[test]
    fn insert_pos_clamps_inside_the_block() {
        // 4 base tabs at pitch 42: down two rows, up past the top, snap back
        assert_eq!(AppView::drag_insert_pos(0, 4, 42., 100., 184.), 2);
        assert_eq!(AppView::drag_insert_pos(0, 4, 42., 100., 100. - 500.), 0);
        assert_eq!(AppView::drag_insert_pos(3, 4, 42., 100., 600.), 3);
        assert_eq!(AppView::drag_insert_pos(1, 4, 42., 100., 110.), 1);
        assert_eq!(AppView::drag_insert_pos(2, 4, 42., 200., 158.), 1);
    }

    #[test]
    fn reordering_a_non_active_base_tab_keeps_the_active_one() {
        let mut tabs = vec![
            tab(1, Some("subscriptions")),
            tab(2, Some("home")),
            tab(3, Some("shorts")),
            tab(4, Some("history")),
            tab(5, None),
        ];
        let mut active = 0usize; // Subscriptions is the active tab
        // drag Shorts (id 3, index 2) to the top: active follows Subscriptions
        assert!(AppView::apply_base_reorder(&mut tabs, &mut active, 3, 0));
        assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), vec![3, 1, 2, 4, 5]);
        assert_eq!(active, 1);
        assert_eq!(tabs[active].base_key, Some("subscriptions"));
        // a document tab cannot be reordered as a base tab
        assert!(!AppView::apply_base_reorder(&mut tabs, &mut active, 5, 0));
        // dropping back at the same spot is a no-op
        assert!(!AppView::apply_base_reorder(&mut tabs, &mut active, 3, 0));
        // dragging past the bottom clamps to the last base slot
        assert!(AppView::apply_base_reorder(&mut tabs, &mut active, 3, 99));
        assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), vec![1, 2, 4, 3, 5]);
        assert_eq!(active, 0);
    }
}

#[cfg(test)]
mod scale_tests {
    // no `use super::*`: it would also bring GPUI's `test` macro into scope and
    // `#[gpui::test]` expands to `#[test]`, which then recurses into itself
    use gpui_kit::prelude::*;
    use gpui_kit::{TestAppContext, Window, div, point, px};

    use crate::ui::{set_ui_scale_for_test, spx};

    use super::{MenuItem, player_menu};

    struct MenuHarness;

    impl Render for MenuHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let items = vec![
                MenuItem::new("copy", "Copy", |_, _| {}),
                MenuItem::new("bookmark", "Save", |_, _| {}).checked(true),
            ];
            div().size_full().child(player_menu(point(px(10.), px(10.)), items, spx(600.)))
        }
    }

    /// Lays the menu out in a fresh headless window and returns the widths and
    /// heights the tests pin: menu width, row height, icon cell width, checkbox.
    fn menu_sizes(cx: &mut TestAppContext) -> (f32, f32, f32, (f32, f32)) {
        let (_, mut cx) = cx.add_window_view(|_, _| MenuHarness);
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        let menu = cx.debug_bounds("player-menu").expect("menu laid out");
        let row = cx.debug_bounds("pm-0").expect("row laid out");
        let icon = cx.debug_bounds("pm-0-icon").expect("icon cell laid out");
        let check = cx.debug_bounds("pm-1-check").expect("checkbox laid out");
        (menu.size.width.into(), row.size.height.into(), icon.size.width.into(), (check.size.width.into(), check.size.height.into()))
    }

    /// A context menu is drawn with explicit pixel sizes, so it used to stay huge
    /// when the interface size shrank the rest of the UI. Every fixed size in it
    /// must follow the setting.
    ///
    /// GPUI records element bounds only in debug builds with `test-support`, so a
    /// release test run (as the CI workflows do) has nothing to measure and marks
    /// this ignored instead of failing or silently passing.
    #[cfg_attr(not(debug_assertions), ignore)]
    #[gpui::test]
    fn player_menu_follows_the_interface_size(cx: &mut TestAppContext) {
        for scale in [0.5f32, 1.0, 1.5] {
            let _scale = set_ui_scale_for_test(scale);
            let (menu_w, row_h, icon_w, (check_w, check_h)) = menu_sizes(cx);
            assert_eq!(menu_w, 270.0 * scale, "menu width at {scale}");
            assert_eq!(row_h, 40.0 * scale, "row height at {scale}");
            assert_eq!(icon_w, 44.0 * scale, "icon cell width at {scale}");
            assert_eq!(check_w, 34.0 * scale, "checkbox width at {scale}");
            assert_eq!(check_h, 14.0 * scale, "checkbox height at {scale}");
        }
    }
}
