use crate::avatar_loader::{self, AvatarImageData};
use crate::config;
use crate::converter::{self, ConversionProgress};
use crate::easing;
use crate::graphics::GraphicsEngine;
use crate::updater::{self, UpdateStatus};
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;
use windows::core::{implement, Interface, Ref, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Brush, ID2D1Geometry, ID2D1Layer, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient, UpdateWindow};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT,
    FORMATETC, TYMED_HGLOBAL,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_F5,
};
use windows::Win32::UI::Shell::{
    DragQueryFileW, FileOpenDialog, IFileOpenDialog, ShellExecuteW, FOS_FORCEFILESYSTEM,
    FOS_PICKFOLDERS, HDROP, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetWindowLongPtrW, GetWindowRect, IsIconic, LoadCursorW, LoadIconW, PeekMessageW,
    PostQuitMessage, RegisterClassExW, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TranslateMessage, WaitMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, IDC_ARROW, IDC_HAND, MSG, PM_REMOVE, SPI_GETWORKAREA, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_MINIMIZE, SW_SHOW, SW_SHOWNORMAL, WM_CAPTURECHANGED, WM_DESTROY,
    WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_QUIT,
    WM_SETCURSOR, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows_numerics::{Matrix3x2, Vector2};

const WM_MOUSELEAVE: u32 = 0x02A3;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn to_u16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[inline]
fn rect_f(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

#[inline]
fn point_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[inline]
fn color_with_alpha(c: D2D1_COLOR_F, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a * alpha,
    }
}

#[inline]
fn lerp_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: easing::lerp(a.r, b.r, t),
        g: easing::lerp(a.g, b.g, t),
        b: easing::lerp(a.b, b.b, t),
        a: easing::lerp(a.a, b.a, t) * alpha,
    }
}

#[inline]
fn get_x_lparam(lparam: LPARAM) -> f32 {
    (lparam.0 & 0xFFFF) as i16 as f32
}

#[inline]
fn get_y_lparam(lparam: LPARAM) -> f32 {
    ((lparam.0 >> 16) & 0xFFFF) as i16 as f32
}

fn open_shell_target(hwnd: HWND, target: &str) {
    let verb = to_wide("open");
    let target_w = to_wide(target);
    unsafe {
        ShellExecuteW(
            Some(hwnd),
            PCWSTR(verb.as_ptr()),
            PCWSTR(target_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn pick_folder(hwnd: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .ok()?;
        let title_w = to_wide(title);
        let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        if dialog.Show(Some(hwnd)).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        path_str.map(PathBuf::from)
    }
}

fn truncate_path_display(path: &str, max_chars: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max_chars {
        return path.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let head = keep / 3;
    let tail = keep - head;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{start}...{end}")
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Phase {
    SplashFadeIn,
    SplashLoading,
    ExpandingToMain,
    Ready,
    Closing,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Tab {
    Converter,
    About,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum DropZone {
    None,
    Source,
    Dest,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum HitTarget {
    None,
    Minimize,
    Close,
    NavConverter,
    NavAbout,
    UpdateBadge,
    PickSourceBtn,
    PickDestBtn,
    ResetDestBtn,
    ConvertBtn,
    OpenFolderBtn,
    AboutCheckUpdateBtn,
    AboutWebsiteBtn,
    AboutReplaySplashBtn,
    DragArea,
}

struct FrameLayout {
    card_rect: D2D_RECT_F,
    corner_radius: f32,
    global_alpha: f32,
    expand_t: f32,
    main_reveal: f32,
}

struct AppState {
    hwnd: HWND,
    gfx: GraphicsEngine,
    phase: Phase,
    phase_time: f32,
    total_time: f32,
    load_progress: f32,
    active_tab: Tab,
    prev_tab: Option<Tab>,
    tab_anim: f32,
    tab_dir: f32,
    nav_indicator_t: f32,

    // Splash status text transition animation
    splash_status_cur: String,
    splash_status_prev: String,
    splash_status_anim: f32,

    // Web loading state
    avatar_rx: Option<mpsc::Receiver<Option<AvatarImageData>>>,
    avatar_loaded: bool,
    avatar_fade: f32,
    window_shown: bool,
    update_rx: Option<mpsc::Receiver<UpdateStatus>>,
    update_status: UpdateStatus,

    // RAW Converter state
    source_folder: Option<PathBuf>,
    dest_folder: Option<PathBuf>,
    found_files: Vec<PathBuf>,
    converting: bool,
    cancel_flag: Arc<AtomicBool>,
    conv_rx: Option<mpsc::Receiver<ConversionProgress>>,
    conv_completed: usize,
    conv_total: usize,
    conv_errors: usize,
    conv_elapsed: f32,
    conv_done: bool,
    conv_cancelled: bool,
    conv_dest_used: Option<PathBuf>,
    conv_last_error: Option<String>,
    display_progress: f32,

    // Pointer / drag state
    hovered: HitTarget,
    mouse_inside: bool,
    tracking_mouse: bool,
    cursor_dip_x: f32,
    cursor_dip_y: f32,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_window: POINT,

    // Drag & drop zone states
    drag_hover_zone: DropZone,
    drag_any_over: bool,
    drag_src_anim: f32,
    drag_dst_anim: f32,
    drag_any_anim: f32,

    // Smooth hover interpolations
    hover_min: f32,
    hover_close: f32,
    hover_nav_conv: f32,
    hover_nav_about: f32,
    hover_pick_src: f32,
    hover_pick_dst: f32,
    hover_reset_dst: f32,
    hover_convert: f32,
    hover_open_folder: f32,
    hover_about_check: f32,
    hover_about_web: f32,
    hover_about_replay: f32,

    // Closing snapshot
    close_start_w: f32,
    close_start_h: f32,
    close_start_r: f32,

    last_frame: Instant,
}

// --- Layout helpers (DIPs) ---

fn minimize_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(card.right - 84.0, card.top + 16.0, card.right - 52.0, card.top + 46.0)
}

fn close_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(card.right - 46.0, card.top + 16.0, card.right - 14.0, card.top + 46.0)
}

fn nav_conv_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(card.left + 14.0, card.top + 92.0, card.left + config::SIDEBAR_WIDTH - 14.0, card.top + 130.0)
}

fn nav_about_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(card.left + 14.0, card.top + 136.0, card.left + config::SIDEBAR_WIDTH - 14.0, card.top + 174.0)
}

fn update_badge_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(
        card.left + 16.0,
        card.bottom - 94.0,
        card.left + config::SIDEBAR_WIDTH - 16.0,
        card.bottom - 66.0,
    )
}

fn content_left(card: D2D_RECT_F) -> f32 {
    card.left + config::SIDEBAR_WIDTH + 28.0
}

fn content_right(card: D2D_RECT_F) -> f32 {
    card.right - 28.0
}

fn src_card_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(content_left(card), card.top + 114.0, content_right(card), card.top + 206.0)
}

fn pick_src_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    let sc = src_card_rect(card);
    rect_f(sc.right - 108.0, sc.top + 48.0, sc.right - 16.0, sc.top + 78.0)
}

fn dst_card_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(content_left(card), card.top + 220.0, content_right(card), card.top + 312.0)
}

fn pick_dst_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    let dc = dst_card_rect(card);
    rect_f(dc.right - 108.0, dc.top + 48.0, dc.right - 16.0, dc.top + 78.0)
}

fn reset_dst_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    let dc = dst_card_rect(card);
    rect_f(dc.right - 196.0, dc.top + 48.0, dc.right - 116.0, dc.top + 78.0)
}

fn convert_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(content_left(card), card.top + 332.0, content_left(card) + 188.0, card.top + 374.0)
}

fn open_folder_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(content_left(card) + 200.0, card.top + 332.0, content_left(card) + 348.0, card.top + 374.0)
}

fn about_card_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    rect_f(content_left(card), card.top + 114.0, content_right(card), card.top + 412.0)
}

fn about_check_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    let ac = about_card_rect(card);
    let cx = (ac.left + ac.right) * 0.5;
    rect_f(cx - 180.0, ac.bottom - 62.0, cx - 10.0, ac.bottom - 24.0)
}

fn about_web_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    let ac = about_card_rect(card);
    let cx = (ac.left + ac.right) * 0.5;
    rect_f(cx + 10.0, ac.bottom - 62.0, cx + 180.0, ac.bottom - 24.0)
}

fn about_replay_btn_rect(card: D2D_RECT_F) -> D2D_RECT_F {
    let ac = about_card_rect(card);
    let cx = (ac.left + ac.right) * 0.5;
    rect_f(cx - 95.0, ac.bottom + 14.0, cx + 95.0, ac.bottom + 46.0)
}

thread_local! {
    static APP_PTR: RefCell<*mut AppState> = const { RefCell::new(std::ptr::null_mut()) };
}

impl AppState {
    fn new(hwnd: HWND, gfx: GraphicsEngine) -> Self {
        let mut s = Self {
            hwnd,
            gfx,
            phase: Phase::SplashFadeIn,
            phase_time: 0.0,
            total_time: 0.0,
            load_progress: 0.0,
            active_tab: Tab::Converter,
            prev_tab: None,
            tab_anim: 1.0,
            tab_dir: 1.0,
            nav_indicator_t: 0.0,

            splash_status_cur: "Запуск...".to_string(),
            splash_status_prev: String::new(),
            splash_status_anim: 1.0,

            avatar_rx: None,
            avatar_loaded: false,
            avatar_fade: 0.0,
            window_shown: false,
            update_rx: None,
            update_status: UpdateStatus::Checking,

            source_folder: None,
            dest_folder: None,
            found_files: Vec::new(),
            converting: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            conv_rx: None,
            conv_completed: 0,
            conv_total: 0,
            conv_errors: 0,
            conv_elapsed: 0.0,
            conv_done: false,
            conv_cancelled: false,
            conv_dest_used: None,
            conv_last_error: None,
            display_progress: 0.0,

            hovered: HitTarget::None,
            mouse_inside: false,
            tracking_mouse: false,
            cursor_dip_x: -1000.0,
            cursor_dip_y: -1000.0,
            dragging: false,
            drag_start_cursor: POINT::default(),
            drag_start_window: POINT::default(),

            drag_hover_zone: DropZone::None,
            drag_any_over: false,
            drag_src_anim: 0.0,
            drag_dst_anim: 0.0,
            drag_any_anim: 0.0,

            hover_min: 0.0,
            hover_close: 0.0,
            hover_nav_conv: 0.0,
            hover_nav_about: 0.0,
            hover_pick_src: 0.0,
            hover_pick_dst: 0.0,
            hover_reset_dst: 0.0,
            hover_convert: 0.0,
            hover_open_folder: 0.0,
            hover_about_check: 0.0,
            hover_about_web: 0.0,
            hover_about_replay: 0.0,

            close_start_w: config::EXPANDED_WIDTH,
            close_start_h: config::EXPANDED_HEIGHT,
            close_start_r: config::EXPANDED_RADIUS,

            last_frame: Instant::now(),
        };
        s.start_web_tasks();
        s
    }

    fn start_web_tasks(&mut self) {
        if !self.avatar_loaded && self.avatar_rx.is_none() {
            self.avatar_rx = Some(avatar_loader::spawn_avatar_fetch(config::WEBSITE_URL));
        }
        self.update_status = UpdateStatus::Checking;
        self.update_rx = Some(updater::spawn_update_check(
            config::GITHUB_REPO,
            config::APP_VERSION,
        ));
    }

    fn restart_animation(&mut self) {
        self.phase = Phase::SplashFadeIn;
        self.phase_time = 0.0;
        self.load_progress = 0.0;
        self.hovered = HitTarget::None;
        self.splash_status_cur = "Запуск...".to_string();
        self.splash_status_prev.clear();
        self.splash_status_anim = 0.0;
        self.start_web_tasks();
    }

    fn switch_tab(&mut self, next: Tab) {
        if self.active_tab == next {
            return;
        }
        self.tab_dir = if matches!((self.active_tab, next), (Tab::Converter, Tab::About)) {
            1.0
        } else {
            -1.0
        };
        self.prev_tab = Some(self.active_tab);
        self.active_tab = next;
        self.tab_anim = 0.0;
    }

    fn begin_closing(&mut self) {
        if self.phase != Phase::Closing {
            self.cancel_flag.store(true, Ordering::Relaxed);
            let layout = self.compute_layout();
            self.close_start_w = (layout.card_rect.right - layout.card_rect.left).max(1.0);
            self.close_start_h = (layout.card_rect.bottom - layout.card_rect.top).max(1.0);
            self.close_start_r = layout.corner_radius;
            self.phase = Phase::Closing;
            self.phase_time = 0.0;
        }
    }

    fn get_dpi(&self) -> f32 {
        let d = unsafe { GetDpiForWindow(self.hwnd) };
        if d > 0 {
            d as f32
        } else {
            96.0
        }
    }

    fn set_source_folder(&mut self, folder: PathBuf) {
        if !folder.is_dir() {
            return;
        }
        let files = converter::scan_arw_files(&folder);
        self.source_folder = Some(folder);
        self.found_files = files;
        self.conv_done = false;
        self.conv_cancelled = false;
        self.conv_completed = 0;
        self.conv_total = self.found_files.len();
        self.conv_errors = 0;
        self.conv_elapsed = 0.0;
        self.conv_last_error = None;
        self.display_progress = 0.0;
    }

    fn start_or_cancel_conversion(&mut self) {
        if self.converting {
            self.cancel_flag.store(true, Ordering::Relaxed);
            return;
        }
        let Some(ref src) = self.source_folder else {
            return;
        };
        if self.found_files.is_empty() {
            return;
        }
        let dest = self
            .dest_folder
            .clone()
            .unwrap_or_else(|| converter::default_output_folder(src));

        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.converting = true;
        self.conv_done = false;
        self.conv_cancelled = false;
        self.conv_completed = 0;
        self.conv_total = self.found_files.len();
        self.conv_errors = 0;
        self.conv_elapsed = 0.0;
        self.conv_last_error = None;
        self.conv_dest_used = Some(dest.clone());
        self.display_progress = 0.0;

        self.conv_rx = Some(converter::start_conversion(
            self.found_files.clone(),
            dest,
            Arc::clone(&self.cancel_flag),
        ));
    }

    fn poll_background_tasks(&mut self, dt: f32) {
        // Avatar web fetch
        if let Some(ref rx) = self.avatar_rx {
            if let Ok(result) = rx.try_recv() {
                self.avatar_rx = None;
                if let Some(data) = result {
                    self.gfx.set_avatar_from_bgra(&data);
                    self.avatar_loaded = true;
                    // Show immediately at 100% opacity once preloaded before splash appears
                    self.avatar_fade = if self.window_shown { 0.0 } else { 1.0 };
                }
            }
        }
        if !self.window_shown && self.avatar_rx.is_none() {
            self.window_shown = true;
            self.phase = Phase::SplashFadeIn;
            self.phase_time = 0.0;
            self.last_frame = Instant::now();
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = UpdateWindow(self.hwnd);
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        if self.avatar_loaded && self.avatar_fade < 1.0 {
            self.avatar_fade = (self.avatar_fade + dt * 3.5).min(1.0);
        }

        // Update check & auto self-update
        let mut update_done = false;
        let mut should_restart = false;
        if let Some(ref rx) = self.update_rx {
            while let Ok(status) = rx.try_recv() {
                match &status {
                    UpdateStatus::Checking | UpdateStatus::Downloading { .. } => {}
                    UpdateStatus::ReadyToRestart { .. } => {
                        should_restart = true;
                        update_done = true;
                    }
                    _ => {
                        update_done = true;
                    }
                }
                self.update_status = status;
            }
        }
        if update_done {
            self.update_rx = None;
        }
        if should_restart {
            updater::relaunch_self();
            std::process::exit(0);
        }

        // Conversion progress
        let mut finished = false;
        if let Some(ref rx) = self.conv_rx {
            while let Ok(msg) = rx.try_recv() {
                self.conv_completed = msg.completed;
                self.conv_total = msg.total;
                self.conv_errors = msg.errors;
                self.conv_elapsed = msg.elapsed_secs;
                self.conv_dest_used = Some(msg.dest_folder);
                if msg.last_error.is_some() {
                    self.conv_last_error = msg.last_error;
                }
                if msg.done {
                    self.conv_done = true;
                    self.conv_cancelled = msg.cancelled;
                    self.converting = false;
                    finished = true;
                }
            }
        }
        if finished {
            self.conv_rx = None;
        }
        if self.converting {
            self.conv_elapsed += dt;
        }

        let target_p = if self.conv_total > 0 {
            self.conv_completed as f32 / self.conv_total as f32
        } else {
            0.0
        };
        self.display_progress = easing::spring_lerp(self.display_progress, target_p, 10.0, dt);
    }

    fn update(&mut self, dt: f32) {
        self.poll_background_tasks(dt);
        if !self.window_shown {
            return;
        }
        self.phase_time += dt;
        self.total_time += dt;

        match self.phase {
            Phase::SplashFadeIn => {
                if self.phase_time >= config::SPLASH_FADE_IN_DURATION {
                    self.phase = Phase::SplashLoading;
                    self.phase_time -= config::SPLASH_FADE_IN_DURATION;
                }
            }
            Phase::SplashLoading => {
                // If an update is actively downloading, stay on splash and show exact progress in the wavy ring
                if let UpdateStatus::Downloading { progress, .. } = &self.update_status {
                    self.load_progress = easing::spring_lerp(self.load_progress, *progress, 8.0, dt);
                } else {
                    let waiting_web = self.avatar_rx.is_some() || self.update_rx.is_some();
                    let max_wait = 3.2;
                    let min_wait = config::SPLASH_MIN_LOAD_DURATION;
                    let t = easing::clamp01(self.phase_time / min_wait);
                    let mut p = easing::lerp(easing::ease_out_cubic(t), t, 0.3);
                    if waiting_web && self.phase_time < max_wait {
                        p = p.min(0.86);
                    }
                    self.load_progress = easing::clamp01(p);

                    let ready_to_expand = (self.phase_time >= min_wait && !waiting_web)
                        || self.phase_time >= max_wait;
                    if ready_to_expand {
                        self.load_progress = 1.0;
                        self.phase = Phase::ExpandingToMain;
                        self.phase_time = 0.0;
                    }
                }
            }
            Phase::ExpandingToMain => {
                if self.phase_time >= config::EXPAND_TO_MAIN_DURATION {
                    self.phase = Phase::Ready;
                    self.phase_time = 0.0;
                    let layout = self.compute_layout();
                    self.hovered = self.hit_test(self.cursor_dip_x, self.cursor_dip_y, &layout);
                }
            }
            Phase::Ready => {}
            Phase::Closing => {
                if self.phase_time >= config::CLOSE_DURATION {
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                    return;
                }
            }
        }

        // Splash status text transition
        let desired_status = self.splash_status_text();
        if desired_status != self.splash_status_cur {
            self.splash_status_prev = std::mem::replace(&mut self.splash_status_cur, desired_status);
            self.splash_status_anim = 0.0;
        }
        if self.splash_status_anim < 1.0 {
            self.splash_status_anim = (self.splash_status_anim + dt / 0.28).min(1.0);
        }

        // Nav indicator & tab view transition
        let nav_target = if self.active_tab == Tab::About { 1.0 } else { 0.0 };
        self.nav_indicator_t = easing::spring_lerp(self.nav_indicator_t, nav_target, 14.0, dt);
        if self.tab_anim < 1.0 {
            self.tab_anim = (self.tab_anim + dt / 0.30).min(1.0);
            if self.tab_anim >= 1.0 {
                self.prev_tab = None;
            }
        }

        let sp = 14.0;
        let dz = self.drag_hover_zone;
        self.drag_src_anim = easing::spring_lerp(self.drag_src_anim, if dz == DropZone::Source { 1.0 } else { 0.0 }, sp, dt);
        self.drag_dst_anim = easing::spring_lerp(self.drag_dst_anim, if dz == DropZone::Dest { 1.0 } else { 0.0 }, sp, dt);
        self.drag_any_anim = easing::spring_lerp(self.drag_any_anim, if self.drag_any_over { 1.0 } else { 0.0 }, sp, dt);
        let h = self.hovered;
        self.hover_min = easing::spring_lerp(self.hover_min, if h == HitTarget::Minimize { 1.0 } else { 0.0 }, sp, dt);
        self.hover_close = easing::spring_lerp(self.hover_close, if h == HitTarget::Close { 1.0 } else { 0.0 }, sp, dt);
        self.hover_nav_conv = easing::spring_lerp(self.hover_nav_conv, if h == HitTarget::NavConverter { 1.0 } else { 0.0 }, sp, dt);
        self.hover_nav_about = easing::spring_lerp(self.hover_nav_about, if h == HitTarget::NavAbout { 1.0 } else { 0.0 }, sp, dt);
        self.hover_pick_src = easing::spring_lerp(self.hover_pick_src, if h == HitTarget::PickSourceBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_pick_dst = easing::spring_lerp(self.hover_pick_dst, if h == HitTarget::PickDestBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_reset_dst = easing::spring_lerp(self.hover_reset_dst, if h == HitTarget::ResetDestBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_convert = easing::spring_lerp(self.hover_convert, if h == HitTarget::ConvertBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_open_folder = easing::spring_lerp(self.hover_open_folder, if h == HitTarget::OpenFolderBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_about_check = easing::spring_lerp(self.hover_about_check, if h == HitTarget::AboutCheckUpdateBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_about_web = easing::spring_lerp(self.hover_about_web, if h == HitTarget::AboutWebsiteBtn { 1.0 } else { 0.0 }, sp, dt);
        self.hover_about_replay = easing::spring_lerp(self.hover_about_replay, if h == HitTarget::AboutReplaySplashBtn { 1.0 } else { 0.0 }, sp, dt);
    }

    fn compute_layout(&self) -> FrameLayout {
        let cx = config::CANVAS_WIDTH * 0.5;
        let cy = config::CANVAS_HEIGHT * 0.5;

        let (mut w, mut h, mut r, mut alpha, mut expand_t, mut main_reveal) = (
            config::EXPANDED_WIDTH,
            config::EXPANDED_HEIGHT,
            config::EXPANDED_RADIUS,
            1.0f32,
            1.0f32,
            10.0f32,
        );

        match self.phase {
            Phase::SplashFadeIn => {
                let t = easing::clamp01(self.phase_time / config::SPLASH_FADE_IN_DURATION);
                let scale = easing::lerp(0.84, 1.0, easing::ease_out_back(t, 0.9));
                w = config::SPLASH_WIDTH * scale;
                h = config::SPLASH_HEIGHT * scale;
                r = config::SPLASH_RADIUS * scale;
                alpha = easing::ease_out_cubic(t);
                expand_t = 0.0;
                main_reveal = 0.0;
            }
            Phase::SplashLoading => {
                w = config::SPLASH_WIDTH;
                h = config::SPLASH_HEIGHT;
                r = config::SPLASH_RADIUS;
                expand_t = 0.0;
                main_reveal = 0.0;
            }
            Phase::ExpandingToMain => {
                let raw_t = easing::clamp01(self.phase_time / config::EXPAND_TO_MAIN_DURATION);
                let e = easing::ease_in_out_quart(raw_t);
                w = easing::lerp(config::SPLASH_WIDTH, config::EXPANDED_WIDTH, e);
                h = easing::lerp(config::SPLASH_HEIGHT, config::EXPANDED_HEIGHT, e);
                r = easing::lerp(config::SPLASH_RADIUS, config::EXPANDED_RADIUS, e);
                expand_t = e;
                main_reveal = (self.phase_time - config::EXPAND_TO_MAIN_DURATION * 0.42).max(0.0);
            }
            Phase::Ready => {
                expand_t = 1.0;
                main_reveal = config::EXPAND_TO_MAIN_DURATION * 0.58 + self.phase_time;
            }
            Phase::Closing => {
                let t = easing::clamp01(self.phase_time / config::CLOSE_DURATION);
                let s = easing::lerp(1.0, 0.94, easing::ease_out_cubic(t));
                w = self.close_start_w * s;
                h = self.close_start_h * s;
                r = self.close_start_r;
                alpha = 1.0 - easing::ease_out_cubic(t);
            }
        }

        w = w.max(1.0);
        h = h.max(1.0);
        FrameLayout {
            card_rect: rect_f(cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5),
            corner_radius: r,
            global_alpha: alpha,
            expand_t,
            main_reveal,
        }
    }

    fn hit_test(&self, x: f32, y: f32, layout: &FrameLayout) -> HitTarget {
        if !self.mouse_inside || !point_in_rect(x, y, layout.card_rect) {
            return HitTarget::None;
        }
        if self.phase != Phase::Ready {
            return HitTarget::DragArea;
        }

        let card = layout.card_rect;
        if point_in_rect(x, y, close_rect(card)) {
            return HitTarget::Close;
        }
        if point_in_rect(x, y, minimize_rect(card)) {
            return HitTarget::Minimize;
        }
        if point_in_rect(x, y, nav_conv_rect(card)) {
            return HitTarget::NavConverter;
        }
        if point_in_rect(x, y, nav_about_rect(card)) {
            return HitTarget::NavAbout;
        }
        if matches!(self.update_status, UpdateStatus::UpdateAvailable { .. })
            && point_in_rect(x, y, update_badge_rect(card))
        {
            return HitTarget::UpdateBadge;
        }

        match self.active_tab {
            Tab::Converter => {
                if !self.converting && point_in_rect(x, y, pick_src_btn_rect(card)) {
                    return HitTarget::PickSourceBtn;
                }
                if !self.converting && point_in_rect(x, y, pick_dst_btn_rect(card)) {
                    return HitTarget::PickDestBtn;
                }
                if !self.converting
                    && self.dest_folder.is_some()
                    && point_in_rect(x, y, reset_dst_btn_rect(card))
                {
                    return HitTarget::ResetDestBtn;
                }
                if (self.converting || !self.found_files.is_empty())
                    && point_in_rect(x, y, convert_btn_rect(card))
                {
                    return HitTarget::ConvertBtn;
                }
                if self.conv_done
                    && self.conv_dest_used.is_some()
                    && point_in_rect(x, y, open_folder_btn_rect(card))
                {
                    return HitTarget::OpenFolderBtn;
                }
            }
            Tab::About => {
                if point_in_rect(x, y, about_check_btn_rect(card)) {
                    return HitTarget::AboutCheckUpdateBtn;
                }
                if point_in_rect(x, y, about_web_btn_rect(card)) {
                    return HitTarget::AboutWebsiteBtn;
                }
                if point_in_rect(x, y, about_replay_btn_rect(card)) {
                    return HitTarget::AboutReplaySplashBtn;
                }
            }
        }

        HitTarget::DragArea
    }

    fn handle_click(&mut self, target: HitTarget) {
        match target {
            HitTarget::Close => self.begin_closing(),
            HitTarget::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            HitTarget::AboutReplaySplashBtn => self.restart_animation(),
            HitTarget::NavConverter => self.switch_tab(Tab::Converter),
            HitTarget::NavAbout => self.switch_tab(Tab::About),
            HitTarget::UpdateBadge => {
                if let UpdateStatus::UpdateAvailable { ref url, .. } = self.update_status {
                    open_shell_target(self.hwnd, url);
                }
            }
            HitTarget::PickSourceBtn => {
                if let Some(dir) = pick_folder(self.hwnd, "Выберите папку с RAW-файлами (.ARW)") {
                    self.set_source_folder(dir);
                }
            }
            HitTarget::PickDestBtn => {
                if let Some(dir) = pick_folder(self.hwnd, "Выберите папку для сохранения JPG") {
                    self.dest_folder = Some(dir);
                }
            }
            HitTarget::ResetDestBtn => {
                self.dest_folder = None;
            }
            HitTarget::ConvertBtn => self.start_or_cancel_conversion(),
            HitTarget::OpenFolderBtn => {
                if let Some(ref dest) = self.conv_dest_used {
                    open_shell_target(self.hwnd, &dest.to_string_lossy());
                }
            }
            HitTarget::AboutCheckUpdateBtn => {
                if let UpdateStatus::UpdateAvailable { ref url, .. } = self.update_status {
                    open_shell_target(self.hwnd, url);
                } else {
                    self.update_status = UpdateStatus::Checking;
                    self.update_rx = Some(updater::spawn_update_check(
                        config::GITHUB_REPO,
                        config::APP_VERSION,
                    ));
                }
            }
            HitTarget::AboutWebsiteBtn => open_shell_target(self.hwnd, config::WEBSITE_URL),
            HitTarget::DragArea => {
                self.dragging = true;
                unsafe {
                    SetCapture(self.hwnd);
                    let _ = GetCursorPos(&mut self.drag_start_cursor);
                    let mut wr = RECT::default();
                    let _ = GetWindowRect(self.hwnd, &mut wr);
                    self.drag_start_window = POINT {
                        x: wr.left,
                        y: wr.top,
                    };
                }
            }
            HitTarget::None => {}
        }
    }

    fn splash_status_text(&self) -> String {
        if let UpdateStatus::Downloading { version, progress } = &self.update_status {
            return format!("Обновление {version}... {}%", (progress * 100.0).round() as i32);
        }
        if let UpdateStatus::ReadyToRestart { version } = &self.update_status {
            return format!("Перезапуск {version}...");
        }
        if self.phase == Phase::SplashFadeIn || self.phase_time < 0.45 {
            return "Запуск...".to_string();
        }
        if self.update_rx.is_some() {
            return "Проверка обновлений...".to_string();
        }
        if self.avatar_rx.is_some() {
            return "Загрузка профиля...".to_string();
        }
        match &self.update_status {
            UpdateStatus::Checking => "Проверка обновлений...".to_string(),
            UpdateStatus::UpToDate => "Обновление не требуется".to_string(),
            UpdateStatus::Downloading { version, progress } => {
                format!("Обновление {version}... {}%", (progress * 100.0).round() as i32)
            }
            UpdateStatus::ReadyToRestart { version } => format!("Перезапуск {version}..."),
            UpdateStatus::UpdateAvailable { version, .. } => {
                format!("Доступно обновление {version}")
            }
            UpdateStatus::NotConfigured => "Готово к работе".to_string(),
            UpdateStatus::Offline => "Запуск без сети".to_string(),
        }
    }

    // --- Rendering ---

    fn render(&self) {
        if !self.gfx.begin_frame() {
            return;
        }
        let ctx = &self.gfx.ctx;
        let layout = self.compute_layout();

        self.draw_drop_shadow(layout.card_rect, layout.corner_radius, layout.global_alpha);

        let rr = D2D1_ROUNDED_RECT {
            rect: layout.card_rect,
            radiusX: layout.corner_radius,
            radiusY: layout.corner_radius,
        };

        unsafe {
            if let Ok(clip_geo) = self.gfx.d2d_factory.CreateRoundedRectangleGeometry(&rr) {
                let mask: ID2D1Geometry = clip_geo.cast().unwrap();
                let lp = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: layout.card_rect,
                    geometricMask: ManuallyDrop::new(Some(mask)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: layout.global_alpha,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                ctx.PushLayer(&lp, None::<&ID2D1Layer>);

                // Background
                if let Ok(bg) = ctx.CreateSolidColorBrush(&config::BG_COLOR, None) {
                    ctx.FillRectangle(&layout.card_rect, &bg);
                }

                // Subtle outer border inside the clipped card
                if let Ok(border) =
                    ctx.CreateSolidColorBrush(&color_with_alpha(config::CARD_BORDER, 0.7), None)
                {
                    ctx.DrawRoundedRectangle(&rr, &border, 1.0, None);
                }

                // Avatar interpolation: Splash center -> Sidebar top-left
                let card_cx = (layout.card_rect.left + layout.card_rect.right) * 0.5;
                let card_cy = (layout.card_rect.top + layout.card_rect.bottom) * 0.5;

                let splash_ax = card_cx;
                let splash_ay = card_cy - 18.0;
                let splash_r = 44.0;

                let main_ax = layout.card_rect.left + 40.0;
                let main_ay = layout.card_rect.top + 42.0;
                let main_r = 20.0;

                let ax = easing::lerp(splash_ax, main_ax, layout.expand_t);
                let ay = easing::lerp(splash_ay, main_ay, layout.expand_t);
                let ar = easing::lerp(splash_r, main_r, layout.expand_t);

                if layout.expand_t < 0.99 {
                    self.draw_splash_overlay(&layout, splash_ax, splash_ay, splash_r);
                }
                if layout.expand_t > 0.01 {
                    self.draw_main_content(&layout);
                }

                self.draw_circular_avatar(ax, ay, ar, 1.0);

                ctx.PopLayer();
                ManuallyDrop::into_inner(lp.geometricMask);
                ManuallyDrop::into_inner(lp.opacityBrush);
            }
        }

        let _ = self.gfx.end_frame();
    }

    fn draw_drop_shadow(&self, rect: D2D_RECT_F, radius: f32, alpha: f32) {
        let ctx = &self.gfx.ctx;
        unsafe {
            let Ok(brush) = ctx.CreateSolidColorBrush(&config::rgba(0x000000, 1.0), None) else {
                return;
            };
            let layers = 9;
            for i in (1..=layers).rev() {
                let frac = i as f32 / layers as f32;
                let spread = frac * 18.0;
                let y_off = frac * 4.0;
                let layer_alpha = (1.0 - frac * 0.88).powf(2.2) * 0.14 * alpha;
                brush.SetOpacity(layer_alpha);
                let sr = D2D1_ROUNDED_RECT {
                    rect: rect_f(
                        rect.left - spread,
                        rect.top - spread * 0.7 + y_off,
                        rect.right + spread,
                        rect.bottom + spread + y_off,
                    ),
                    radiusX: radius + spread * 0.5,
                    radiusY: radius + spread * 0.5,
                };
                ctx.FillRoundedRectangle(&sr, &brush);
            }
        }
    }

    fn draw_text(
        &self,
        text: &str,
        format: &windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,
        rect: D2D_RECT_F,
        color: D2D1_COLOR_F,
    ) {
        if text.is_empty() || color.a <= 0.004 {
            return;
        }
        let ctx = &self.gfx.ctx;
        let wide = to_u16(text);
        unsafe {
            if let Ok(brush) = ctx.CreateSolidColorBrush(&color, None) {
                let brush_base: ID2D1Brush = brush.cast().unwrap();
                ctx.DrawText(
                    &wide,
                    format,
                    &rect,
                    &brush_base,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn draw_circular_avatar(&self, cx: f32, cy: f32, radius: f32, alpha: f32) {
        let ctx = &self.gfx.ctx;
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 { X: cx, Y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        let bounds = rect_f(cx - radius, cy - radius, cx + radius, cy + radius);

        unsafe {
            // Base fallback circle with centered monogram "ЕН" (fades out smoothly once photo loads)
            if let Ok(bg) = ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT_DIM, alpha), None)
            {
                ctx.FillEllipse(&ellipse, &bg);
            }
            let img_alpha = if self.gfx.avatar_bitmap.is_some() {
                self.avatar_fade * alpha
            } else {
                0.0
            };
            let monogram_alpha = (1.0 - self.avatar_fade).clamp(0.0, 1.0) * alpha;
            if self.gfx.avatar_bitmap.is_none() || monogram_alpha > 0.01 {
                let mono_a = if self.gfx.avatar_bitmap.is_some() {
                    monogram_alpha
                } else {
                    alpha
                };
                self.draw_text(
                    "ЕН",
                    if radius > 30.0 {
                        &self.gfx.formats.splash_title
                    } else {
                        &self.gfx.formats.button_small
                    },
                    bounds,
                    color_with_alpha(config::ACCENT, mono_a),
                );
            }

            // Clipped web-loaded avatar bitmap
            if let Some(ref bmp) = self.gfx.avatar_bitmap {
                if img_alpha > 0.01 {
                    if let Ok(geo) = self.gfx.d2d_factory.CreateEllipseGeometry(&ellipse) {
                        let mask: ID2D1Geometry = geo.cast().unwrap();
                        let lp = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: bounds,
                            geometricMask: ManuallyDrop::new(Some(mask)),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: img_alpha,
                            opacityBrush: ManuallyDrop::new(None),
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                        };
                        ctx.PushLayer(&lp, None::<&ID2D1Layer>);

                        let size = bmp.GetSize();
                        let src_side = size.width.min(size.height);
                        let src_rect = rect_f(
                            (size.width - src_side) * 0.5,
                            (size.height - src_side) * 0.5,
                            (size.width + src_side) * 0.5,
                            (size.height + src_side) * 0.5,
                        );
                        let bmp_base: ID2D1Bitmap = bmp.cast().unwrap();
                        ctx.DrawBitmap(
                            Some(&bmp_base),
                            Some(&bounds),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            Some(&src_rect),
                            None,
                        );

                        ctx.PopLayer();
                        ManuallyDrop::into_inner(lp.geometricMask);
                        ManuallyDrop::into_inner(lp.opacityBrush);
                    }
                }
            }

            // Crisp thin ring border around avatar
            if let Ok(ring) =
                ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT, 0.35 * alpha), None)
            {
                ctx.DrawEllipse(&ellipse, &ring, 1.2, None);
            }
        }
    }

    fn build_wavy_arc_geometry(
        &self,
        cx: f32,
        cy: f32,
        base_r: f32,
        amplitude: f32,
        lobes: f32,
        wave_phase: f32,
        start_angle: f32,
        sweep_angle: f32,
        steps: usize,
    ) -> Option<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
        unsafe {
            let geo = self.gfx.d2d_factory.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            for i in 0..=steps {
                let frac = i as f32 / steps as f32;
                let theta = start_angle + sweep_angle * frac;
                let r = base_r + amplitude * (lobes * theta + wave_phase).sin();
                let pt = Vector2 {
                    X: cx + r * theta.cos(),
                    Y: cy + r * theta.sin(),
                };
                if i == 0 {
                    sink.BeginFigure(pt, D2D1_FIGURE_BEGIN_HOLLOW);
                } else {
                    sink.AddLine(pt);
                }
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close().ok()?;
            Some(geo.into())
        }
    }

    fn draw_splash_overlay(&self, layout: &FrameLayout, ax: f32, ay: f32, ar: f32) {
        let mut splash_alpha = 1.0;
        let mut y_shift = 0.0;
        if self.phase == Phase::ExpandingToMain {
            let local_t =
                easing::clamp01(self.phase_time / (config::EXPAND_TO_MAIN_DURATION * 0.24));
            splash_alpha = 1.0 - easing::ease_out_cubic(local_t);
            y_shift = 8.0 * easing::ease_out_cubic(local_t);
        }
        if splash_alpha <= 0.01 {
            return;
        }

        let ctx = &self.gfx.ctx;
        let base_r = ar + 11.0;
        let amp = 2.6;
        let lobes = 12.0;
        let wave_phase = self.total_time * 3.8;

        // 1. Subtle wavy background track (full circle)
        if let Some(track_geo) = self.build_wavy_arc_geometry(
            ax,
            ay,
            base_r,
            amp,
            lobes,
            wave_phase,
            0.0,
            std::f32::consts::TAU,
            160,
        ) {
            unsafe {
                if let Ok(track_brush) =
                    ctx.CreateSolidColorBrush(&color_with_alpha(config::TRACK_COLOR, splash_alpha), None)
                {
                    let geo_base: ID2D1Geometry = track_geo.cast().unwrap();
                    ctx.DrawGeometry(
                        &geo_base,
                        &track_brush,
                        3.0,
                        self.gfx.round_stroke.as_ref(),
                    );
                }
            }
        }

        // 2. Active Google Play-style wavy/zigzag progress arc
        let start_angle = -std::f32::consts::FRAC_PI_2 + self.total_time * 1.4;
        let sweep_angle = (0.18 + 0.82 * self.load_progress) * std::f32::consts::TAU;
        if let Some(arc_geo) = self.build_wavy_arc_geometry(
            ax,
            ay,
            base_r,
            amp,
            lobes,
            wave_phase,
            start_angle,
            sweep_angle,
            140,
        ) {
            unsafe {
                if let Ok(accent_brush) =
                    ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT, splash_alpha), None)
                {
                    let geo_base: ID2D1Geometry = arc_geo.cast().unwrap();
                    ctx.DrawGeometry(
                        &geo_base,
                        &accent_brush,
                        3.2,
                        self.gfx.round_stroke.as_ref(),
                    );
                }
            }
        }

        // 3. Animated status text below the ring (without app title on splash)
        let card = layout.card_rect;
        let text_in = if self.phase == Phase::SplashFadeIn {
            easing::ease_out_cubic(easing::clamp01(
                (self.phase_time - 0.10) / (config::SPLASH_FADE_IN_DURATION - 0.10).max(0.01),
            ))
        } else {
            1.0
        };
        let status_e = easing::ease_out_cubic(self.splash_status_anim);
        let status_top = ay + base_r + 22.0 + y_shift;
        let status_bot = ay + base_r + 46.0 + y_shift;

        // Outgoing status slides up & fades out
        if status_e < 0.99 && !self.splash_status_prev.is_empty() {
            let out_a = (1.0 - status_e) * splash_alpha * text_in;
            let out_y = -8.0 * status_e;
            self.draw_text(
                &self.splash_status_prev,
                &self.gfx.formats.splash_status,
                rect_f(card.left + 16.0, status_top + out_y, card.right - 16.0, status_bot + out_y),
                color_with_alpha(config::TEXT_SECONDARY, out_a),
            );
        }
        // Incoming status slides up from below & fades in
        let in_a = status_e * splash_alpha * text_in;
        let in_y = 8.0 * (1.0 - status_e);
        self.draw_text(
            &self.splash_status_cur,
            &self.gfx.formats.splash_status,
            rect_f(card.left + 16.0, status_top + in_y, card.right - 16.0, status_bot + in_y),
            color_with_alpha(config::TEXT_SECONDARY, in_a),
        );
    }

    fn draw_main_content(&self, layout: &FrameLayout) {
        let card = layout.card_rect;
        let controls_alpha = easing::stagger_alpha(layout.main_reveal, 0.0, 0.24);
        self.draw_window_controls(card, controls_alpha);
        self.draw_sidebar(card, layout.main_reveal);

        let tab_e = easing::ease_out_cubic(self.tab_anim);
        if let Some(prev) = self.prev_tab {
            if tab_e < 0.99 {
                let out_alpha = 1.0 - tab_e;
                let out_y = -self.tab_dir * 16.0 * tab_e;
                match prev {
                    Tab::Converter => self.draw_converter_tab(card, layout.main_reveal, out_alpha, out_y),
                    Tab::About => self.draw_about_tab(card, layout.main_reveal, out_alpha, out_y),
                }
            }
        }
        let in_alpha = if self.prev_tab.is_some() { tab_e } else { 1.0 };
        let in_y = if self.prev_tab.is_some() {
            self.tab_dir * 18.0 * (1.0 - tab_e)
        } else {
            0.0
        };
        let in_reveal = if self.prev_tab.is_some() {
            self.tab_anim * 0.45 + 0.12
        } else {
            layout.main_reveal
        };
        match self.active_tab {
            Tab::Converter => self.draw_converter_tab(card, in_reveal, in_alpha, in_y),
            Tab::About => self.draw_about_tab(card, in_reveal, in_alpha, in_y),
        }
    }

    fn draw_window_controls(&self, card: D2D_RECT_F, alpha: f32) {
        if alpha <= 0.01 {
            return;
        }
        let ctx = &self.gfx.ctx;
        unsafe {
            // Minimize
            let mr = minimize_rect(card);
            if self.hover_min > 0.01 {
                if let Ok(bg) =
                    ctx.CreateSolidColorBrush(&config::rgba(0xFFFFFF, 0.06 * self.hover_min * alpha), None)
                {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: mr, radiusX: 6.0, radiusY: 6.0 },
                        &bg,
                    );
                }
            }
            if let Ok(icon) = ctx.CreateSolidColorBrush(
                &config::rgba(0xF4F2EF, (0.68 + 0.32 * self.hover_min) * alpha),
                None,
            ) {
                let cx = (mr.left + mr.right) * 0.5;
                let cy = (mr.top + mr.bottom) * 0.5;
                ctx.DrawLine(
                    Vector2 { X: cx - 5.5, Y: cy },
                    Vector2 { X: cx + 5.5, Y: cy },
                    &icon,
                    1.6,
                    None,
                );
            }

            // Close
            let cr = close_rect(card);
            if self.hover_close > 0.01 {
                if let Ok(bg) =
                    ctx.CreateSolidColorBrush(&config::rgba(0xE06B6B, 0.20 * self.hover_close * alpha), None)
                {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: cr, radiusX: 6.0, radiusY: 6.0 },
                        &bg,
                    );
                }
            }
            if let Ok(icon) = ctx.CreateSolidColorBrush(
                &lerp_color(config::TEXT_MUTED, config::ERROR_COLOR, self.hover_close, alpha),
                None,
            ) {
                let cx = (cr.left + cr.right) * 0.5;
                let cy = (cr.top + cr.bottom) * 0.5;
                ctx.DrawLine(
                    Vector2 { X: cx - 5.0, Y: cy - 5.0 },
                    Vector2 { X: cx + 5.0, Y: cy + 5.0 },
                    &icon,
                    1.6,
                    None,
                );
                ctx.DrawLine(
                    Vector2 { X: cx + 5.0, Y: cy - 5.0 },
                    Vector2 { X: cx - 5.0, Y: cy + 5.0 },
                    &icon,
                    1.6,
                    None,
                );
            }
        }
    }

    fn draw_sidebar(&self, card: D2D_RECT_F, reveal: f32) {
        let ctx = &self.gfx.ctx;
        let div_alpha = easing::stagger_alpha(reveal, 0.02, 0.26);
        if div_alpha > 0.01 {
            unsafe {
                if let Ok(div) =
                    ctx.CreateSolidColorBrush(&color_with_alpha(config::SIDEBAR_DIVIDER, div_alpha), None)
                {
                    let x = card.left + config::SIDEBAR_WIDTH;
                    ctx.DrawLine(
                        Vector2 { X: x, Y: card.top + 18.0 },
                        Vector2 { X: x, Y: card.bottom - 18.0 },
                        &div,
                        1.0,
                        None,
                    );
                }
            }
        }

        // Brand title beside avatar
        let brand_alpha = easing::stagger_alpha(reveal, 0.04, 0.24);
        self.draw_text(
            config::APP_TITLE,
            &self.gfx.formats.brand,
            rect_f(card.left + 70.0, card.top + 24.0, card.left + config::SIDEBAR_WIDTH - 10.0, card.top + 60.0),
            color_with_alpha(config::TEXT_PRIMARY, brand_alpha),
        );

        // Sliding active nav indicator pill + accent bar
        let ind_a = easing::stagger_alpha(reveal, 0.06, 0.24);
        if ind_a > 0.01 {
            let r0 = nav_conv_rect(card);
            let r1 = nav_about_rect(card);
            let slide_x = (1.0 - ind_a) * -8.0;
            let iy_top = easing::lerp(r0.top, r1.top, self.nav_indicator_t);
            let iy_bot = easing::lerp(r0.bottom, r1.bottom, self.nav_indicator_t);
            let ir = rect_f(r0.left + slide_x, iy_top, r0.right + slide_x, iy_bot);
            unsafe {
                if let Ok(bg) =
                    ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT_DIM, ind_a), None)
                {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: ir, radiusX: 8.0, radiusY: 8.0 },
                        &bg,
                    );
                }
                if let Ok(bar) =
                    ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT, ind_a), None)
                {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: rect_f(ir.left + 2.0, ir.top + 9.0, ir.left + 5.0, ir.bottom - 9.0),
                            radiusX: 1.5,
                            radiusY: 1.5,
                        },
                        &bar,
                    );
                }
            }
        }

        // Nav items
        let nav_items = [
            (nav_conv_rect(card), "Конвертер RAW", self.active_tab == Tab::Converter, self.hover_nav_conv, 0.06),
            (nav_about_rect(card), "О программе", self.active_tab == Tab::About, self.hover_nav_about, 0.10),
        ];
        for (nr, label, active, hover, delay) in nav_items {
            let a = easing::stagger_alpha(reveal, delay, 0.24);
            if a <= 0.01 {
                continue;
            }
            let slide_x = (1.0 - a) * -8.0;
            let r = rect_f(nr.left + slide_x, nr.top, nr.right + slide_x, nr.bottom);
            if !active && hover > 0.01 {
                unsafe {
                    if let Ok(bg) = ctx.CreateSolidColorBrush(
                        &color_with_alpha(config::CARD_FILL_HOVER, hover * a),
                        None,
                    ) {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: r, radiusX: 8.0, radiusY: 8.0 },
                            &bg,
                        );
                    }
                }
            }
            let text_col = if active {
                color_with_alpha(config::ACCENT, a)
            } else {
                lerp_color(config::TEXT_MUTED, config::TEXT_PRIMARY, hover, a)
            };
            let text_shift = if active { 2.0 } else { hover * 2.0 };
            self.draw_text(
                label,
                &self.gfx.formats.nav_link,
                rect_f(r.left + 16.0 + text_shift, r.top, r.right - 8.0, r.bottom),
                text_col,
            );
        }

        // Bottom profile & update badge
        let foot_alpha = easing::stagger_alpha(reveal, 0.14, 0.26);
        if foot_alpha > 0.01 {
            if let UpdateStatus::UpdateAvailable { ref version, .. } = self.update_status {
                let br = update_badge_rect(card);
                unsafe {
                    if let Ok(bg) =
                        ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT_DIM, foot_alpha), None)
                    {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: br, radiusX: 7.0, radiusY: 7.0 },
                            &bg,
                        );
                    }
                    if let Ok(bd) =
                        ctx.CreateSolidColorBrush(&color_with_alpha(config::ACCENT, 0.55 * foot_alpha), None)
                    {
                        ctx.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: br, radiusX: 7.0, radiusY: 7.0 },
                            &bd,
                            1.0,
                            None,
                        );
                    }
                }
                self.draw_text(
                    &format!("Обновление {version}"),
                    &self.gfx.formats.badge_text,
                    br,
                    color_with_alpha(config::ACCENT, foot_alpha),
                );
            }

            self.draw_text(
                config::PROFILE_NAME,
                &self.gfx.formats.card_title,
                rect_f(card.left + 18.0, card.bottom - 52.0, card.left + config::SIDEBAR_WIDTH - 12.0, card.bottom - 30.0),
                color_with_alpha(config::TEXT_PRIMARY, foot_alpha),
            );
            self.draw_text(
                &format!("v{}", config::APP_VERSION),
                &self.gfx.formats.small_muted,
                rect_f(card.left + 18.0, card.bottom - 32.0, card.left + config::SIDEBAR_WIDTH - 12.0, card.bottom - 14.0),
                color_with_alpha(config::TEXT_SECONDARY, foot_alpha),
            );
        }
    }

    fn draw_button(
        &self,
        rect: D2D_RECT_F,
        label: &str,
        primary: bool,
        enabled: bool,
        hover: f32,
        alpha: f32,
        small: bool,
    ) {
        let ctx = &self.gfx.ctx;
        let eff_alpha = if enabled { alpha } else { alpha * 0.45 };
        let bg_col = if primary {
            lerp_color(config::ACCENT, config::ACCENT_HOVER, if enabled { hover } else { 0.0 }, eff_alpha)
        } else {
            lerp_color(
                config::BTN_SECONDARY,
                config::BTN_SECONDARY_HOVER,
                if enabled { hover } else { 0.0 },
                eff_alpha,
            )
        };
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 8.0,
            radiusY: 8.0,
        };
        unsafe {
            if let Ok(bg) = ctx.CreateSolidColorBrush(&bg_col, None) {
                ctx.FillRoundedRectangle(&rr, &bg);
            }
            if !primary {
                if let Ok(bd) = ctx.CreateSolidColorBrush(
                    &lerp_color(config::CARD_BORDER, config::CARD_BORDER_HOVER, hover, eff_alpha),
                    None,
                ) {
                    ctx.DrawRoundedRectangle(&rr, &bd, 1.0, None);
                }
            }
        }
        let fg = if primary {
            color_with_alpha(config::ACCENT_TEXT_ON_BTN, eff_alpha)
        } else {
            color_with_alpha(config::TEXT_PRIMARY, eff_alpha)
        };
        let fmt = if small {
            &self.gfx.formats.button_small
        } else {
            &self.gfx.formats.button_text
        };
        self.draw_text(label, fmt, rect, fg);
    }

    fn draw_converter_tab(&self, card: D2D_RECT_F, reveal: f32, view_alpha: f32, view_y: f32) {
        if view_alpha <= 0.01 {
            return;
        }
        let ctx = &self.gfx.ctx;
        let left = content_left(card);
        let right = content_right(card);

        // Header
        let ha = easing::stagger_alpha(reveal, 0.04, 0.28) * view_alpha;
        if ha > 0.01 {
            let sy = (1.0 - easing::stagger_alpha(reveal, 0.04, 0.28)) * 10.0 + view_y;
            self.draw_text(
                "Конвертер RAW",
                &self.gfx.formats.page_title,
                rect_f(left, card.top + 38.0 + sy, right - 80.0, card.top + 72.0 + sy),
                color_with_alpha(config::TEXT_PRIMARY, ha),
            );
            self.draw_text(
                "Быстрая пакетная конвертация .ARW → .JPG через движок Windows",
                &self.gfx.formats.page_subtitle,
                rect_f(left, card.top + 76.0 + sy, right, card.top + 98.0 + sy),
                color_with_alpha(config::TEXT_SECONDARY, ha),
            );
        }

        // Source card (Drag & Drop zone for RAW files)
        let sa_raw = easing::stagger_alpha(reveal, 0.08, 0.26);
        let sa = sa_raw * view_alpha;
        if sa > 0.01 {
            let sy = (1.0 - sa_raw) * 12.0 + view_y;
            let mut sc = src_card_rect(card);
            sc.top += sy;
            sc.bottom += sy;
            let src_fill = lerp_color(config::CARD_FILL, config::ACCENT_DIM, self.drag_src_anim * 0.85, sa);
            let src_border = lerp_color(
                lerp_color(config::CARD_BORDER, config::ACCENT, self.drag_any_anim * 0.35, 1.0),
                config::ACCENT,
                self.drag_src_anim,
                sa,
            );
            unsafe {
                let rr = D2D1_ROUNDED_RECT { rect: sc, radiusX: config::CARD_RADIUS, radiusY: config::CARD_RADIUS };
                if let Ok(fill) = ctx.CreateSolidColorBrush(&src_fill, None) {
                    ctx.FillRoundedRectangle(&rr, &fill);
                }
                if let Ok(bd) = ctx.CreateSolidColorBrush(&src_border, None) {
                    let stroke_w = 1.1 + self.drag_src_anim * 0.9;
                    ctx.DrawRoundedRectangle(&rr, &bd, stroke_w, self.gfx.dashed_stroke.as_ref());
                }
            }
            self.draw_text(
                "1. Источник — папка с RAW (.ARW)",
                &self.gfx.formats.card_title,
                rect_f(sc.left + 16.0, sc.top + 14.0, sc.right - 140.0, sc.top + 36.0),
                color_with_alpha(config::TEXT_PRIMARY, sa),
            );
            let count_text = if self.drag_src_anim > 0.35 {
                "Отпустите сюда".to_string()
            } else {
                match &self.source_folder {
                    None => "Drag & Drop".to_string(),
                    Some(_) if self.found_files.is_empty() => "Файлы .ARW не найдены".to_string(),
                    Some(_) => format!("Найдено: {} шт.", self.found_files.len()),
                }
            };
            let count_col = if self.drag_src_anim > 0.35 {
                config::ACCENT
            } else {
                match &self.source_folder {
                    None => config::TEXT_SECONDARY,
                    Some(_) if self.found_files.is_empty() => config::WARNING_COLOR,
                    Some(_) => config::SUCCESS_COLOR,
                }
            };
            self.draw_text(
                &count_text,
                &self.gfx.formats.right_stat,
                rect_f(sc.right - 190.0, sc.top + 14.0, sc.right - 16.0, sc.top + 36.0),
                color_with_alpha(count_col, sa),
            );

            let src_display = if self.drag_src_anim > 0.35 {
                "Отпустите папку с RAW-файлами сюда...".to_string()
            } else {
                self.source_folder
                    .as_ref()
                    .map(|p| truncate_path_display(&p.to_string_lossy(), 44))
                    .unwrap_or_else(|| "Перетащите папку с .ARW сюда или нажмите «Выбрать»".to_string())
            };
            let mut pb = pick_src_btn_rect(card);
            pb.top += sy;
            pb.bottom += sy;
            self.draw_text(
                &src_display,
                &self.gfx.formats.path_text,
                rect_f(sc.left + 16.0, pb.top, pb.left - 12.0, pb.bottom),
                color_with_alpha(
                    if self.drag_src_anim > 0.35 {
                        config::ACCENT
                    } else if self.source_folder.is_some() {
                        config::TEXT_MUTED
                    } else {
                        config::TEXT_SECONDARY
                    },
                    sa,
                ),
            );
            self.draw_button(pb, "Выбрать", false, !self.converting, self.hover_pick_src, sa, true);
        }

        // Destination card (separate Drag & Drop zone for output folder)
        let da_raw = easing::stagger_alpha(reveal, 0.12, 0.26);
        let da = da_raw * view_alpha;
        if da > 0.01 {
            let sy = (1.0 - da_raw) * 12.0 + view_y;
            let mut dc = dst_card_rect(card);
            dc.top += sy;
            dc.bottom += sy;
            let dst_fill = lerp_color(config::CARD_FILL, config::ACCENT_DIM, self.drag_dst_anim * 0.85, da);
            let dst_border = lerp_color(
                lerp_color(config::CARD_BORDER, config::ACCENT, self.drag_any_anim * 0.35, 1.0),
                config::ACCENT,
                self.drag_dst_anim,
                da,
            );
            unsafe {
                let rr = D2D1_ROUNDED_RECT { rect: dc, radiusX: config::CARD_RADIUS, radiusY: config::CARD_RADIUS };
                if let Ok(fill) = ctx.CreateSolidColorBrush(&dst_fill, None) {
                    ctx.FillRoundedRectangle(&rr, &fill);
                }
                if let Ok(bd) = ctx.CreateSolidColorBrush(&dst_border, None) {
                    let stroke_w = 1.1 + self.drag_dst_anim * 0.9;
                    ctx.DrawRoundedRectangle(&rr, &bd, stroke_w, self.gfx.dashed_stroke.as_ref());
                }
            }
            self.draw_text(
                "2. Куда сохранять JPG",
                &self.gfx.formats.card_title,
                rect_f(dc.left + 16.0, dc.top + 14.0, dc.right - 160.0, dc.top + 36.0),
                color_with_alpha(config::TEXT_PRIMARY, da),
            );
            let dst_badge = if self.drag_dst_anim > 0.35 {
                "Отпустите сюда"
            } else if self.dest_folder.is_some() {
                "Выбрана папка"
            } else {
                "Drag & Drop"
            };
            let dst_badge_col = if self.drag_dst_anim > 0.35 {
                config::ACCENT
            } else if self.dest_folder.is_some() {
                config::SUCCESS_COLOR
            } else {
                config::TEXT_SECONDARY
            };
            self.draw_text(
                dst_badge,
                &self.gfx.formats.right_stat,
                rect_f(dc.right - 190.0, dc.top + 14.0, dc.right - 16.0, dc.top + 36.0),
                color_with_alpha(dst_badge_col, da),
            );
            let dst_display = if self.drag_dst_anim > 0.35 {
                "Отпустите папку для сохранения JPG сюда...".to_string()
            } else {
                self.dest_folder
                    .as_ref()
                    .map(|p| truncate_path_display(&p.to_string_lossy(), 36))
                    .unwrap_or_else(|| "Перетащите папку сюда (или JPG_Windows по умолчанию)".to_string())
            };
            let mut pb = pick_dst_btn_rect(card);
            pb.top += sy;
            pb.bottom += sy;
            let mut rb = reset_dst_btn_rect(card);
            rb.top += sy;
            rb.bottom += sy;
            let text_right = if self.dest_folder.is_some() {
                rb.left - 12.0
            } else {
                pb.left - 12.0
            };
            self.draw_text(
                &dst_display,
                &self.gfx.formats.path_text,
                rect_f(dc.left + 16.0, pb.top, text_right, pb.bottom),
                color_with_alpha(
                    if self.drag_dst_anim > 0.35 {
                        config::ACCENT
                    } else if self.dest_folder.is_some() {
                        config::TEXT_MUTED
                    } else {
                        config::TEXT_SECONDARY
                    },
                    da,
                ),
            );
            if self.dest_folder.is_some() {
                self.draw_button(rb, "Сброс", false, !self.converting, self.hover_reset_dst, da, true);
            }
            self.draw_button(pb, "Выбрать", false, !self.converting, self.hover_pick_dst, da, true);
        }

        // Actions & progress
        let aa_raw = easing::stagger_alpha(reveal, 0.16, 0.26);
        let aa = aa_raw * view_alpha;
        if aa > 0.01 {
            let sy = (1.0 - aa_raw) * 12.0 + view_y;
            let mut cb = convert_btn_rect(card);
            cb.top += sy;
            cb.bottom += sy;
            let can_convert = self.converting || !self.found_files.is_empty();
            let btn_label = if self.converting {
                "Отменить"
            } else {
                "Конвертировать"
            };
            self.draw_button(
                cb,
                btn_label,
                !self.converting,
                can_convert,
                self.hover_convert,
                aa,
                false,
            );

            if self.conv_done && self.conv_dest_used.is_some() {
                let mut ob = open_folder_btn_rect(card);
                ob.top += sy;
                ob.bottom += sy;
                self.draw_button(ob, "Открыть папку", false, true, self.hover_open_folder, aa, false);
            }

            // Progress bar
            if self.converting || self.conv_done {
                let bar_y = card.top + 402.0 + sy;
                let bar_h = 6.0;
                let track = rect_f(left, bar_y, right, bar_y + bar_h);
                let fill_w = (right - left) * self.display_progress.clamp(0.0, 1.0);
                let bar_col = if self.conv_done && self.conv_errors == 0 && !self.conv_cancelled {
                    config::SUCCESS_COLOR
                } else if self.conv_cancelled {
                    config::WARNING_COLOR
                } else {
                    config::ACCENT
                };
                unsafe {
                    if let Ok(tr) = ctx.CreateSolidColorBrush(&color_with_alpha(config::TRACK_COLOR, aa), None) {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: track, radiusX: 3.0, radiusY: 3.0 },
                            &tr,
                        );
                    }
                    if fill_w > 1.0 {
                        if let Ok(fl) = ctx.CreateSolidColorBrush(&color_with_alpha(bar_col, aa), None) {
                            ctx.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: rect_f(left, bar_y, left + fill_w, bar_y + bar_h),
                                    radiusX: 3.0,
                                    radiusY: 3.0,
                                },
                                &fl,
                            );
                        }
                    }
                }

                let status_str = if self.converting {
                    format!(
                        "Обработано {} из {} • {:.1} сек",
                        self.conv_completed, self.conv_total, self.conv_elapsed
                    )
                } else if self.conv_cancelled {
                    format!(
                        "Отменено: {} из {} за {:.1} сек",
                        self.conv_completed, self.conv_total, self.conv_elapsed
                    )
                } else {
                    let ok = self.conv_completed.saturating_sub(self.conv_errors);
                    if self.conv_errors > 0 {
                        format!(
                            "Готово: {} из {} за {:.1} сек (ошибок: {})",
                            ok, self.conv_total, self.conv_elapsed, self.conv_errors
                        )
                    } else {
                        format!(
                            "Готово! Обработано {} из {} за {:.1} сек",
                            ok, self.conv_total, self.conv_elapsed
                        )
                    }
                };
                self.draw_text(
                    &status_str,
                    &self.gfx.formats.card_subtitle,
                    rect_f(left, bar_y + 14.0, right, bar_y + 36.0),
                    color_with_alpha(
                        if self.conv_done && self.conv_errors == 0 && !self.conv_cancelled {
                            config::SUCCESS_COLOR
                        } else {
                            config::TEXT_MUTED
                        },
                        aa,
                    ),
                );
                if let Some(ref err) = self.conv_last_error {
                    self.draw_text(
                        err,
                        &self.gfx.formats.small_muted,
                        rect_f(left, bar_y + 36.0, right, bar_y + 56.0),
                        color_with_alpha(config::ERROR_COLOR, aa),
                    );
                }
            }
        }
    }

    fn draw_about_tab(&self, card: D2D_RECT_F, reveal: f32, view_alpha: f32, view_y: f32) {
        if view_alpha <= 0.01 {
            return;
        }
        let ctx = &self.gfx.ctx;
        let left = content_left(card);
        let right = content_right(card);

        let ha_raw = easing::stagger_alpha(reveal, 0.04, 0.28);
        let ha = ha_raw * view_alpha;
        let hy = (1.0 - ha_raw) * 10.0 + view_y;
        self.draw_text(
            "О программе",
            &self.gfx.formats.page_title,
            rect_f(left, card.top + 38.0 + hy, right - 80.0, card.top + 72.0 + hy),
            color_with_alpha(config::TEXT_PRIMARY, ha),
        );
        self.draw_text(
            "Информация, версия и обновления",
            &self.gfx.formats.page_subtitle,
            rect_f(left, card.top + 76.0 + hy, right, card.top + 98.0 + hy),
            color_with_alpha(config::TEXT_SECONDARY, ha),
        );

        let ca_raw = easing::stagger_alpha(reveal, 0.09, 0.26);
        let ca = ca_raw * view_alpha;
        if ca > 0.01 {
            let cy_off = (1.0 - ca_raw) * 12.0 + view_y;
            let mut ac = about_card_rect(card);
            ac.top += cy_off;
            ac.bottom += cy_off;
            let cx = (ac.left + ac.right) * 0.5;
            unsafe {
                let rr = D2D1_ROUNDED_RECT { rect: ac, radiusX: config::CARD_RADIUS, radiusY: config::CARD_RADIUS };
                if let Ok(fill) = ctx.CreateSolidColorBrush(&color_with_alpha(config::CARD_FILL, ca), None) {
                    ctx.FillRoundedRectangle(&rr, &fill);
                }
                if let Ok(bd) = ctx.CreateSolidColorBrush(&color_with_alpha(config::CARD_BORDER, ca), None) {
                    ctx.DrawRoundedRectangle(&rr, &bd, 1.0, None);
                }
            }

            self.draw_circular_avatar(cx, ac.top + 66.0, 38.0, ca);

            self.draw_text(
                &format!("{}  v{}", config::APP_TITLE, config::APP_VERSION),
                &self.gfx.formats.splash_title,
                rect_f(ac.left + 20.0, ac.top + 116.0, ac.right - 20.0, ac.top + 142.0),
                color_with_alpha(config::TEXT_PRIMARY, ca),
            );
            self.draw_text(
                config::APP_SUBTITLE,
                &self.gfx.formats.splash_status,
                rect_f(ac.left + 20.0, ac.top + 142.0, ac.right - 20.0, ac.top + 164.0),
                color_with_alpha(config::TEXT_SECONDARY, ca),
            );

            let (upd_text, upd_col) = match &self.update_status {
                UpdateStatus::Checking => ("Проверка обновлений...", config::TEXT_SECONDARY),
                UpdateStatus::UpToDate => ("Установлена последняя версия", config::SUCCESS_COLOR),
                UpdateStatus::Downloading { .. } => ("Скачивание обновления...", config::ACCENT),
                UpdateStatus::ReadyToRestart { .. } => ("Перезапуск...", config::ACCENT),
                UpdateStatus::UpdateAvailable { .. } => ("Доступно новое обновление!", config::ACCENT),
                UpdateStatus::NotConfigured => ("GitHub репозиторий ещё не подключён", config::TEXT_SECONDARY),
                UpdateStatus::Offline => ("Не удалось связаться с GitHub", config::WARNING_COLOR),
            };
            let upd_owned = match &self.update_status {
                UpdateStatus::Downloading { version, progress } => {
                    format!("Скачивание {version}... {}%", (progress * 100.0).round() as i32)
                }
                UpdateStatus::ReadyToRestart { version } => {
                    format!("Перезапуск {version}...")
                }
                UpdateStatus::UpdateAvailable { version, .. } => {
                    format!("Доступно обновление {version}")
                }
                _ => upd_text.to_string(),
            };
            self.draw_text(
                &upd_owned,
                &self.gfx.formats.splash_status,
                rect_f(ac.left + 20.0, ac.top + 178.0, ac.right - 20.0, ac.top + 202.0),
                color_with_alpha(upd_col, ca),
            );

            let check_label = match &self.update_status {
                UpdateStatus::UpdateAvailable { .. } => "Скачать обновление",
                _ => "Проверить обновления",
            };
            let mut b1 = about_check_btn_rect(card);
            b1.top += cy_off;
            b1.bottom += cy_off;
            let mut b2 = about_web_btn_rect(card);
            b2.top += cy_off;
            b2.bottom += cy_off;
            let mut b3 = about_replay_btn_rect(card);
            b3.top += cy_off;
            b3.bottom += cy_off;
            self.draw_button(b1, check_label, true, true, self.hover_about_check, ca, true);
            self.draw_button(b2, "Открыть сайт", false, true, self.hover_about_web, ca, true);
            self.draw_button(b3, "Повторить заставку", false, true, self.hover_about_replay, ca, true);
        }
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        unsafe {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState };
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };

    match msg {
        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                state.tracking_mouse = true;
            }
            state.mouse_inside = true;
            let scale = state.get_dpi() / 96.0;
            state.cursor_dip_x = get_x_lparam(lparam) / scale;
            state.cursor_dip_y = get_y_lparam(lparam) / scale;

            if state.dragging {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let dx = pt.x - state.drag_start_cursor.x;
                    let dy = pt.y - state.drag_start_cursor.y;
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        state.drag_start_window.x + dx,
                        state.drag_start_window.y + dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            } else {
                let layout = state.compute_layout();
                state.hovered = state.hit_test(state.cursor_dip_x, state.cursor_dip_y, &layout);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            state.mouse_inside = false;
            state.hovered = HitTarget::None;
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let scale = state.get_dpi() / 96.0;
            state.cursor_dip_x = get_x_lparam(lparam) / scale;
            state.cursor_dip_y = get_y_lparam(lparam) / scale;
            let layout = state.compute_layout();
            let target = state.hit_test(state.cursor_dip_x, state.cursor_dip_y, &layout);
            state.hovered = target;
            state.handle_click(target);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.dragging {
                state.dragging = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            state.dragging = false;
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == 1 {
                let hand = !matches!(state.hovered, HitTarget::None | HitTarget::DragArea);
                unsafe {
                    let cursor = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW });
                    if let Ok(c) = cursor {
                        SetCursor(Some(c));
                    }
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            if key == VK_ESCAPE.0 {
                state.begin_closing();
                return LRESULT(0);
            }
            if key == VK_F5.0 {
                state.restart_animation();
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as f32;
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            let nw = (suggested.right - suggested.left).max(1);
            let nh = (suggested.bottom - suggested.top).max(1);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    nw,
                    nh,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = state.gfx.resize(nw as u32, nh as u32, new_dpi);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[implement(IDropTarget)]
struct AppDropTarget {
    hwnd: HWND,
}

impl AppDropTarget {
    fn hit_zone(&self, pt_screen: &POINTL) -> DropZone {
        let mut pt = POINT {
            x: pt_screen.x,
            y: pt_screen.y,
        };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        let state_ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut AppState };
        if state_ptr.is_null() {
            return DropZone::None;
        }
        let state = unsafe { &*state_ptr };
        if state.phase != Phase::Ready || state.active_tab != Tab::Converter || state.converting {
            return DropZone::None;
        }
        let scale = state.get_dpi() / 96.0;
        let x = pt.x as f32 / scale;
        let y = pt.y as f32 / scale;
        let card = state.compute_layout().card_rect;
        if point_in_rect(x, y, src_card_rect(card)) {
            DropZone::Source
        } else if point_in_rect(x, y, dst_card_rect(card)) {
            DropZone::Dest
        } else {
            DropZone::None
        }
    }

    fn set_drag_state(&self, zone: DropZone, any_over: bool) {
        let state_ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut AppState };
        if !state_ptr.is_null() {
            let state = unsafe { &mut *state_ptr };
            state.drag_hover_zone = zone;
            state.drag_any_over = any_over;
        }
    }
}

impl IDropTarget_Impl for AppDropTarget_Impl {
    fn DragEnter(
        &self,
        _pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let zone = self.hit_zone(pt);
        self.set_drag_state(zone, true);
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if zone != DropZone::None {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let zone = self.hit_zone(pt);
        self.set_drag_state(zone, true);
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if zone != DropZone::None {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.set_drag_state(DropZone::None, false);
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let zone = self.hit_zone(pt);
        self.set_drag_state(DropZone::None, false);

        let mut applied = false;
        if zone != DropZone::None {
            if let Some(data_obj) = pdataobj.as_ref() {
                let fmt = FORMATETC {
                    cfFormat: CF_HDROP.0,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                unsafe {
                    if let Ok(mut medium) = data_obj.GetData(&fmt) {
                        let hdrop = HDROP(medium.u.hGlobal.0);
                        let count = DragQueryFileW(hdrop, u32::MAX, None);
                        if count > 0 {
                            let len = DragQueryFileW(hdrop, 0, None) as usize;
                            let mut buf = vec![0u16; len + 1];
                            DragQueryFileW(hdrop, 0, Some(&mut buf));
                            let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
                            let folder = if path.is_dir() {
                                Some(path)
                            } else {
                                path.parent().map(|p| p.to_path_buf())
                            };
                            if let Some(dir) = folder {
                                let state_ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut AppState;
                                if !state_ptr.is_null() {
                                    let state = &mut *state_ptr;
                                    match zone {
                                        DropZone::Source => state.set_source_folder(dir),
                                        DropZone::Dest => state.dest_folder = Some(dir),
                                        DropZone::None => {}
                                    }
                                    applied = true;
                                }
                            }
                        }
                        ReleaseStgMedium(&mut medium);
                    }
                }
            }
        }

        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if applied {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }
}

pub fn run_app() -> Result<(), String> {
    let class_name = to_wide("NovakStudioWindowClass");
    let title = to_wide(config::APP_TITLE);

    let hinstance = unsafe { GetModuleHandleW(None).map_err(|e| e.to_string())? };

    let hicon = unsafe { LoadIconW(Some(hinstance.into()), PCWSTR(1 as *const u16)).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: hinstance.into(),
        hIcon: hicon,
        hIconSm: hicon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        if RegisterClassExW(&wc) == 0 {
            return Err("Не удалось зарегистрировать класс окна".to_string());
        }
    }

    let mut work_area = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work_area as *mut _ as *mut _),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }

    let sys_dpi = unsafe { GetDpiForSystem() }.max(96) as f32;
    let scale = sys_dpi / 96.0;
    let pixel_w = (config::CANVAS_WIDTH * scale).round() as i32;
    let pixel_h = (config::CANVAS_HEIGHT * scale).round() as i32;
    let pos_x = work_area.left + ((work_area.right - work_area.left) - pixel_w) / 2;
    let pos_y = work_area.top + ((work_area.bottom - work_area.top) - pixel_h) / 2;

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            pos_x,
            pos_y,
            pixel_w,
            pixel_h,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| e.to_string())?
    };

    let drop_target: IDropTarget = AppDropTarget { hwnd }.into();
    unsafe {
        let _ = RegisterDragDrop(hwnd, &drop_target);
    }

    let real_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    let real_scale = real_dpi / 96.0;
    let real_w = (config::CANVAS_WIDTH * real_scale).round() as u32;
    let real_h = (config::CANVAS_HEIGHT * real_scale).round() as u32;

    if real_w as i32 != pixel_w || real_h as i32 != pixel_h {
        let adj_x = work_area.left + ((work_area.right - work_area.left) - real_w as i32) / 2;
        let adj_y = work_area.top + ((work_area.bottom - work_area.top) - real_h as i32) / 2;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                adj_x,
                adj_y,
                real_w as i32,
                real_h as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    let gfx = GraphicsEngine::initialize(hwnd, real_w, real_h, real_dpi)
        .map_err(|e| format!("Direct2D / DirectComposition: {e}"))?;

    let mut state = Box::new(AppState::new(hwnd, gfx));
    let state_ptr = state.as_mut() as *mut AppState;
    APP_PTR.with(|c| *c.borrow_mut() = state_ptr);

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    let mut msg = MSG::default();
    loop {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    let _ = RevokeDragDrop(hwnd);
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if state.window_shown && IsIconic(hwnd).as_bool() {
                let _ = WaitMessage();
                state.last_frame = Instant::now();
                continue;
            }
        }

        let now = Instant::now();
        let dt = (now - state.last_frame).as_secs_f32().clamp(0.0, 0.05);
        state.last_frame = now;

        state.update(dt);
        if !state.window_shown {
            std::thread::sleep(std::time::Duration::from_millis(16));
            continue;
        }
        if state.phase == Phase::Closing && state.phase_time >= config::CLOSE_DURATION {
            continue;
        }
        state.render();
    }
}
