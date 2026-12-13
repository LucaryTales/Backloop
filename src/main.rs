#![windows_subsystem = "windows"]
//! Backloop: lightweight animated video wallpaper for Windows 11.
//!
//! One looping video per screen, decoded by the GPU (Media Foundation + Direct3D 11) and drawn
//! behind the desktop icons. Screens showing the same video share a single decoder.
//! Settings live in %APPDATA%\Backloop\config.txt, videos in Videos\Backloop.

use std::path::{Path, PathBuf};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{BeginUpdateResourceW, EndUpdateResourceW, GetModuleHandleW, UpdateResourceW};
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const APP_NAME: &str = "Backloop";
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_MENU: u32 = WM_APP + 2;
const WM_FILE_CHOSEN: u32 = WM_APP + 3;
const TIMER_CHECK: usize = 1;
const ALL_SCREENS: usize = 99;
const VIDEO_EXT: [&str; 7] = ["mp4", "mkv", "webm", "mov", "wmv", "avi", "m4v"];

/// Screen on or off.
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
/// Battery saver on or off.
const GUID_POWER_SAVING_STATUS: GUID = GUID::from_u128(0xe00958c0_c213_4ace_ac77_fecced2eeea5);

// Menu ids.
const ID_PAUSE_FOCUS: usize = 100;
const ID_PAUSE_FULLSCREEN: usize = 101;
const ID_PAUSE_NEVER: usize = 102;
const ID_MANUAL_PAUSE: usize = 110;
const ID_OPEN_FOLDER: usize = 120;
const ID_STARTUP: usize = 130;
const ID_QUIT: usize = 140;
const ID_LANG_AUTO: usize = 150;
const ID_LANG_FR: usize = 151;
const ID_LANG_EN: usize = 152;
/// Per-screen submenus: 1000 * (screen + 1) + item. Item 0 = none, 1 = browse, 9 = current file, 10.. = library.
const ID_SCREEN_BASE: usize = 1000;

#[implement(IMFMediaEngineNotify)]
struct Notify;

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, _event: u32, _param1: usize, _param2: u32) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------- language

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    Fr,
    En,
}

/// Text in the language picked in the menu, else the Windows language (French if Windows is French, English otherwise).
fn t(fr: &'static str, en: &'static str) -> &'static str {
    let pref = unsafe {
        if APP.is_null() {
            None
        } else {
            app().config.lang
        }
    };
    let lang = pref.unwrap_or_else(|| {
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        if id & 0x3FF == 0x0C {
            Lang::Fr
        } else {
            Lang::En
        }
    });
    if lang == Lang::Fr {
        fr
    } else {
        en
    }
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, PartialEq)]
enum PauseMode {
    Focus,
    Fullscreen,
    Never,
}

struct Config {
    pause: PauseMode,
    lang: Option<Lang>,             // None = Windows language
    screens: Vec<(String, String)>, // (screen device name, video path)
}

struct Screen {
    device: String,
    rect: RECT,
    work: RECT,
    primary: bool,
}

/// One wallpaper window on one screen.
struct Target {
    hwnd: HWND,
    rect: RECT,
    work: RECT,
    swap: IDXGISwapChain1,
}

/// One decoded video, drawn on every screen that uses it.
struct Player {
    path: String,
    engine: IMFMediaEngine,
    targets: Vec<Target>,
    last_pts: i64,
    playing: bool,
}

struct Gpu {
    device: ID3D11Device,
    factory: IDXGIFactory2,
    manager: IMFDXGIDeviceManager,
    mf_factory: IMFMediaEngineClassFactory,
}

struct App {
    hinst: HINSTANCE,
    msg_hwnd: HWND,
    gpu: Gpu,
    players: Vec<Player>,
    config: Config,
    manual_pause: bool,
    display_off: bool,
    battery_saver: bool,
    frame_timer: Option<HANDLE>,
    frame_timer_on: bool,
    icon: HICON,
    wm_taskbar_created: u32,
}

static mut APP: *mut App = std::ptr::null_mut();
static mut MUTEX: HANDLE = HANDLE(std::ptr::null_mut());

fn app() -> &'static mut App {
    unsafe { &mut *APP }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- folders and settings

fn known_folder(id: &GUID) -> PathBuf {
    unsafe {
        match SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None) {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                PathBuf::from(s)
            }
            Err(_) => PathBuf::new(),
        }
    }
}

fn config_path() -> PathBuf {
    let dir = known_folder(&FOLDERID_RoamingAppData).join(APP_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir.join("config.txt")
}

fn library_dir() -> PathBuf {
    let dir = known_folder(&FOLDERID_Videos).join(APP_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn load_config() -> Config {
    let mut c = Config { pause: PauseMode::Focus, lang: None, screens: Vec::new() };
    let txt = std::fs::read_to_string(config_path()).unwrap_or_default();
    for line in txt.lines() {
        let parts: Vec<&str> = line.split('|').map(|s| s.trim()).collect();
        match parts.as_slice() {
            ["pause", m] => {
                c.pause = match *m {
                    "fullscreen" => PauseMode::Fullscreen,
                    "never" => PauseMode::Never,
                    _ => PauseMode::Focus,
                }
            }
            // "langue" and "ecran" are the keys of versions up to 1.2.
            ["language" | "langue", l] => {
                c.lang = match *l {
                    "fr" => Some(Lang::Fr),
                    "en" => Some(Lang::En),
                    _ => None,
                }
            }
            ["screen" | "ecran", dev, path] if !path.is_empty() => c.screens.push((dev.to_uppercase(), path.to_string())),
            _ => {}
        }
    }
    c
}

fn save_config(c: &Config) {
    let mode = match c.pause {
        PauseMode::Focus => "focus",
        PauseMode::Fullscreen => "fullscreen",
        PauseMode::Never => "never",
    };
    let lang = match c.lang {
        None => "auto",
        Some(Lang::Fr) => "fr",
        Some(Lang::En) => "en",
    };
    let mut s = String::from("# Backloop settings. Easiest to change from the tray icon menu.\n");
    s += &format!("pause | {mode}\nlanguage | {lang}\n");
    for (dev, path) in &c.screens {
        s += &format!("screen | {dev} | {path}\n");
    }
    let _ = std::fs::write(config_path(), s);
}

fn video_for(dev: &str) -> Option<String> {
    app().config.screens.iter().find(|(d, _)| d == dev).map(|(_, p)| p.clone())
}

fn library_videos() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(library_dir())
        .map(|it| {
            it.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().and_then(|e| e.to_str()).map_or(false, |e| VIDEO_EXT.contains(&e.to_lowercase().as_str())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

// ---------------------------------------------------------------- start with Windows

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

fn startup_enabled() -> bool {
    unsafe {
        let mut size = 0u32;
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Backloop"), RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok()
    }
}

fn set_startup(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let val = wide(&format!("\"{}\" --startup", exe.display()));
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Backloop"), REG_SZ.0, Some(val.as_ptr() as _), (val.len() * 2) as u32);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Backloop"));
        }
    }
}

// ---------------------------------------------------------------- screens and desktop

fn screens() -> Vec<Screen> {
    unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let v = &mut *(data.0 as *mut Vec<Screen>);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hm, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
            let n = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
            v.push(Screen {
                device: String::from_utf16_lossy(&mi.szDevice[..n]).to_uppercase(),
                rect: mi.monitorInfo.rcMonitor,
                work: mi.monitorInfo.rcWork,
                primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        TRUE
    }
    let mut v: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|s| (!s.primary, s.rect.left, s.rect.top));
    v
}

/// Windows 11 puts the wallpaper layer under Progman, between the icons (SHELLDLL_DefView) and WorkerW.
unsafe fn attach(hwnd: HWND, r: &RECT) {
    let prog = FindWindowW(w!("Progman"), None).unwrap_or_default();
    if prog.0.is_null() {
        return;
    }
    let mut res = 0usize;
    let _ = SendMessageTimeoutW(prog, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, Some(&mut res));
    let defview = FindWindowExW(prog, None, w!("SHELLDLL_DefView"), None).unwrap_or_default();
    let _ = SetParent(hwnd, prog);
    let mut pr = RECT::default();
    let _ = GetWindowRect(prog, &mut pr);
    let after = if defview.0.is_null() { HWND_BOTTOM } else { defview };
    let _ = SetWindowPos(hwnd, after, r.left - pr.left, r.top - pr.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

// ---------------------------------------------------------------- video

unsafe fn create_target(s: &Screen) -> Result<Target> {
    let a = app();
    let r = s.rect;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("BackloopWall"), w!("Backloop"), WS_POPUP, r.left, r.top, w, h, None, None, a.hinst, None)?;
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
    SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS).0 as isize);
    attach(hwnd, &r);

    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w as u32,
        Height: h as u32,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
        ..Default::default()
    };
    let swap = match a.gpu.factory.CreateSwapChainForHwnd(&a.gpu.device, hwnd, &desc, None, None) {
        Ok(sc) => sc,
        Err(_) => {
            let legacy = DXGI_SWAP_CHAIN_DESC1 { BufferCount: 1, SwapEffect: DXGI_SWAP_EFFECT_DISCARD, ..desc };
            match a.gpu.factory.CreateSwapChainForHwnd(&a.gpu.device, hwnd, &legacy, None, None) {
                Ok(sc) => sc,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e);
                }
            }
        }
    };
    Ok(Target { hwnd, rect: r, work: s.work, swap })
}

unsafe fn create_player(path: &str) -> Result<Player> {
    let a = app();
    let mut attr: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attr, 3)?;
    let attr = attr.unwrap();
    let notify: IMFMediaEngineNotify = Notify.into();
    attr.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &a.gpu.manager)?;
    attr.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
    attr.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
    let engine = a.gpu.mf_factory.CreateInstance(MF_MEDIA_ENGINE_REAL_TIME_MODE.0 as u32, &attr)?;
    engine.SetMuted(true)?;
    engine.SetLoop(true)?;
    engine.SetAutoPlay(false)?;
    engine.SetSource(&BSTR::from(path))?;
    let _ = engine.Play(); // shows the first frames; the pause rules apply right after
    Ok(Player { path: path.to_string(), engine, targets: Vec::new(), last_pts: -1, playing: true })
}

fn destroy_player(p: Player) {
    unsafe {
        let _ = p.engine.Shutdown();
        for t in p.targets {
            let _ = DestroyWindow(t.hwnd);
        }
    }
}

/// Rebuilds every wallpaper from the settings and the connected screens.
fn rebuild() {
    let a = app();
    for p in a.players.drain(..) {
        destroy_player(p);
    }
    for s in screens() {
        let Some(path) = video_for(&s.device) else { continue };
        if !Path::new(&path).exists() {
            continue;
        }
        let Ok(target) = (unsafe { create_target(&s) }) else { continue };
        if let Some(p) = a.players.iter_mut().find(|p| p.path == path) {
            p.targets.push(target);
        } else if let Ok(mut p) = unsafe { create_player(&path) } {
            p.targets.push(target);
            a.players.push(p);
        } else {
            unsafe {
                let _ = DestroyWindow(target.hwnd);
            }
        }
    }
    warm_up();
    update_playback();
}

/// Draws a few frames so a wallpaper never stays black, even when it starts paused.
fn warm_up() {
    let t0 = std::time::Instant::now();
    while t0.elapsed().as_millis() < 700 {
        render();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

fn set_video(screen_dev: Option<&str>, path: Option<String>) {
    let a = app();
    let targets: Vec<String> = match screen_dev {
        Some(d) => vec![d.to_string()],
        None => screens().into_iter().map(|s| s.device).collect(),
    };
    for dev in targets {
        a.config.screens.retain(|(d, _)| *d != dev);
        if let Some(p) = &path {
            a.config.screens.push((dev, p.clone()));
        }
    }
    save_config(&a.config);
    rebuild();
}

/// Part of the video to show so it fills the screen without stretching (centred crop).
fn cover_crop(vw: u32, vh: u32, tw: i32, th: i32) -> MFVideoNormalizedRect {
    let full = MFVideoNormalizedRect { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
    if vw == 0 || vh == 0 || tw <= 0 || th <= 0 {
        return full;
    }
    let video = vw as f32 / vh as f32;
    let screen = tw as f32 / th as f32;
    if (video - screen).abs() < 0.01 {
        full
    } else if video > screen {
        let keep = screen / video;
        MFVideoNormalizedRect { left: (1.0 - keep) / 2.0, top: 0.0, right: (1.0 + keep) / 2.0, bottom: 1.0 }
    } else {
        let keep = video / screen;
        MFVideoNormalizedRect { left: 0.0, top: (1.0 - keep) / 2.0, right: 1.0, bottom: (1.0 + keep) / 2.0 }
    }
}

fn render() {
    let mut lost = false;
    for p in app().players.iter_mut().filter(|p| p.playing) {
        unsafe {
            let Ok(pts) = p.engine.OnVideoStreamTick() else { continue };
            if pts == p.last_pts {
                continue;
            }
            p.last_pts = pts;
            let (mut vw, mut vh) = (0u32, 0u32);
            let _ = p.engine.GetNativeVideoSize(Some(&mut vw), Some(&mut vh));
            for t in &p.targets {
                let Ok(tex) = t.swap.GetBuffer::<ID3D11Texture2D>(0) else { continue };
                let (tw, th) = (t.rect.right - t.rect.left, t.rect.bottom - t.rect.top);
                let src = cover_crop(vw, vh, tw, th);
                let dst = RECT { left: 0, top: 0, right: tw, bottom: th };
                let black = MFARGB { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbAlpha: 255 };
                if p.engine.TransferVideoFrame(&tex, Some(&src), &dst, Some(&black)).is_err() {
                    continue;
                }
                let hr = t.swap.Present(0, DXGI_PRESENT(0));
                if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
                    lost = true;
                }
            }
        }
    }
    if lost {
        relaunch(); // GPU reset (driver update, crash): start again on a fresh device
    }
}

/// Starts a new instance and quits this one.
fn relaunch() -> ! {
    unsafe {
        remove_tray();
        let _ = ReleaseMutex(MUTEX);
        let _ = CloseHandle(MUTEX);
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
    std::process::exit(0);
}

// ---------------------------------------------------------------- automatic pause

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn is_shell_window(h: HWND) -> bool {
    h.0.is_null()
        || matches!(
            class_of(h).as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "XamlExplorerHostIslandWindow"
                | "Windows.UI.Core.CoreWindow"
                | "ControlCenterWindow"
                | "BackloopMsg"
                | "#32768"
        )
}

/// A game or video player is running in full screen.
fn fullscreen_app() -> bool {
    unsafe { matches!(SHQueryUserNotificationState(), Ok(s) if s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_BUSY) }
}

/// Rectangles of the visible, opaque application windows (maximized or not).
fn app_windows() -> Vec<RECT> {
    unsafe extern "system" fn cb(h: HWND, data: LPARAM) -> BOOL {
        let v = &mut *(data.0 as *mut Vec<RECT>);
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return TRUE;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0) != 0 {
            return TRUE;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
        if cloaked != 0 || is_shell_window(h) {
            return TRUE;
        }
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_ok() {
            v.push(r);
        }
        TRUE
    }
    let mut v: Vec<RECT> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// The screen's desktop is entirely hidden by one window (maximized or full screen).
fn covered(work: &RECT, wins: &[RECT]) -> bool {
    wins.iter().any(|r| r.left <= work.left && r.top <= work.top && r.right >= work.right && r.bottom >= work.bottom)
}

fn update_playback() {
    let a = app();
    let global_pause = a.manual_pause
        || a.display_off
        || a.battery_saver
        || match a.config.pause {
            PauseMode::Focus => !is_shell_window(unsafe { GetForegroundWindow() }) || fullscreen_app(),
            PauseMode::Fullscreen => fullscreen_app(),
            PauseMode::Never => false,
        };
    let wins = if global_pause { Vec::new() } else { app_windows() };
    for p in a.players.iter_mut() {
        // A video nobody can see is paused, even when the others keep playing.
        let play = !global_pause && p.targets.iter().any(|t| !covered(&t.work, &wins));
        if play != p.playing {
            p.playing = play;
            unsafe {
                let _ = if play { p.engine.Play() } else { p.engine.Pause() };
            }
        }
    }
    set_frame_timer(a.players.iter().any(|p| p.playing));
}

/// Precise 4 ms timer that wakes the render loop only while a video plays.
fn set_frame_timer(on: bool) {
    let a = app();
    let Some(timer) = a.frame_timer else { return };
    if on == a.frame_timer_on {
        return;
    }
    a.frame_timer_on = on;
    unsafe {
        if on {
            let due = -40_000i64; // 4 ms, in 100 ns units, relative
            let _ = SetWaitableTimer(timer, &due, 4, None, None, false);
        } else {
            let _ = CancelWaitableTimer(timer);
        }
    }
}

unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if !APP.is_null() {
        update_playback();
    }
}

// ---------------------------------------------------------------- icon

/// Colour (r, g, b, a) of the icon at (u, v), both 0..1: rounded square with a night gradient, sun and mountains.
fn icon_sample(u: f32, v: f32) -> (f32, f32, f32, f32) {
    let rad = 0.24;
    let cx = u.clamp(rad, 1.0 - rad);
    let cy = v.clamp(rad, 1.0 - rad);
    if ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() > rad {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let mut c = (lerp(0.20, 0.62, v), lerp(0.22, 0.32, v), lerp(0.55, 0.62, v));
    if ((u - 0.66).powi(2) + (v - 0.36).powi(2)).sqrt() < 0.15 {
        c = (1.0, 0.72, 0.30);
    }
    if v > 0.48 + (u - 0.70).abs() * 0.9 {
        c = (0.78, 0.80, 0.93);
    }
    if v > 0.40 + (u - 0.34).abs() * 1.05 {
        c = (0.97, 0.97, 1.0);
    }
    (c.0, c.1, c.2, 1.0)
}

/// Icon pixels, n×n, top-down, straight-alpha BGRA (0xAARRGGBB), 4×4 supersampled.
fn icon_pixels(n: usize) -> Vec<u32> {
    const SS: usize = 4;
    let mut px = vec![0u32; n * n];
    for y in 0..n {
        for x in 0..n {
            let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32;
                    let (cr, cg, cb, ca) = icon_sample(u, v);
                    r += cr * ca;
                    g += cg * ca;
                    b += cb * ca;
                    a += ca;
                }
            }
            if a > 0.0 {
                let q = |c: f32| ((c / a * 255.0).round() as u32).min(255);
                let alpha = ((a / (SS * SS) as f32 * 255.0).round() as u32).min(255);
                px[y * n + x] = (alpha << 24) | (q(r) << 16) | (q(g) << 8) | q(b);
            }
        }
    }
    px
}

unsafe fn make_icon() -> HICON {
    let s = GetSystemMetrics(SM_CXSMICON).max(16);
    let px = icon_pixels(s as usize);
    let color = CreateBitmap(s, s, 1, 32, Some(px.as_ptr() as _));
    let mask_bits = vec![0u8; (s as usize * s as usize) / 8 + s as usize];
    let mask = CreateBitmap(s, s, 1, 1, Some(mask_bits.as_ptr() as _));
    let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info).unwrap_or_default();
    let _ = DeleteObject(HGDIOBJ(color.0));
    let _ = DeleteObject(HGDIOBJ(mask.0));
    icon
}

// 256 px is left out: it would double the exe size, and Windows scales 128 px up nicely.
const ICON_SIZES: [usize; 8] = [16, 20, 24, 32, 40, 48, 64, 128];

/// One icon image per size, as stored in exe resources (BMP header + pixels + mask).
fn icon_images() -> Vec<(usize, Vec<u8>)> {
    ICON_SIZES
        .iter()
        .map(|&n| {
            let px = icon_pixels(n);
            let mask_row = ((n + 31) / 32) * 4;
            let mut img = Vec::with_capacity(40 + n * n * 4 + mask_row * n);
            for v in [40u32, n as u32, (n * 2) as u32] {
                img.extend_from_slice(&v.to_le_bytes());
            }
            img.extend_from_slice(&1u16.to_le_bytes()); // planes
            img.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
            img.extend_from_slice(&[0u8; 24]); // compression, size, resolution, colours
            for y in (0..n).rev() {
                for x in 0..n {
                    img.extend_from_slice(&px[y * n + x].to_le_bytes());
                }
            }
            img.extend(std::iter::repeat(0u8).take(mask_row * n));
            (n, img)
        })
        .collect()
}

/// Icon group directory entry (the resource id follows it).
fn icon_dir_entry(out: &mut Vec<u8>, n: usize, len: usize) {
    let dim = if n >= 256 { 0 } else { n as u8 };
    out.extend_from_slice(&[dim, dim, 0, 0]);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&(len as u32).to_le_bytes());
}

/// Puts the icon inside another copy of the exe, so Explorer and the taskbar show it. Used when packaging a release.
fn embed_icon(exe: &Path) -> Result<()> {
    let images = icon_images();
    let make_id = |id: usize| PCWSTR(id as *const u16);
    unsafe {
        let path = wide(&exe.to_string_lossy());
        let h = BeginUpdateResourceW(PCWSTR(path.as_ptr()), false)?;
        let mut group = vec![0, 0, 1, 0];
        group.extend_from_slice(&(images.len() as u16).to_le_bytes());
        for (i, (n, img)) in images.iter().enumerate() {
            UpdateResourceW(h, RT_ICON, make_id(i + 1), 0, Some(img.as_ptr() as _), img.len() as u32)?;
            icon_dir_entry(&mut group, *n, img.len());
            group.extend_from_slice(&((i + 1) as u16).to_le_bytes());
        }
        UpdateResourceW(h, RT_GROUP_ICON, make_id(1), 0, Some(group.as_ptr() as _), group.len() as u32)?;
        EndUpdateResourceW(h, false)
    }
}
// ---------------------------------------------------------------- tray icon and menu

unsafe fn tray(add: bool, balloon: Option<&str>) {
    let a = app();
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: a.msg_hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: a.icon,
        ..Default::default()
    };
    for (i, c) in t("Backloop : fond d'écran animé", "Backloop: animated wallpaper").encode_utf16().take(127).enumerate() {
        nid.szTip[i] = c;
    }
    if let Some(text) = balloon {
        nid.uFlags |= NIF_INFO;
        for (i, c) in text.encode_utf16().take(255).enumerate() {
            nid.szInfo[i] = c;
        }
        for (i, c) in "Backloop".encode_utf16().enumerate() {
            nid.szInfoTitle[i] = c;
        }
        nid.dwInfoFlags = NIIF_NONE;
    }
    let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &nid);
}

unsafe fn remove_tray() {
    if APP.is_null() {
        return;
    }
    let nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: app().msg_hwnd, uID: 1, ..Default::default() };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

fn file_label(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

unsafe fn append(menu: HMENU, id: usize, text: &str, checked: bool) {
    let lw = wide(text);
    let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
    let _ = AppendMenuW(menu, flags, id, PCWSTR(lw.as_ptr()));
}

unsafe fn append_popup(menu: HMENU, sub: HMENU, text: &str) {
    let lw = wide(text);
    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(lw.as_ptr()));
}

unsafe fn video_submenu(base: usize, current: Option<&str>, videos: &[PathBuf]) -> HMENU {
    let sub = CreatePopupMenu().unwrap();
    for (i, v) in videos.iter().enumerate() {
        let selected = current.map_or(false, |c| Path::new(c) == v.as_path());
        append(sub, base + 10 + i, &file_label(v), selected);
    }
    if let Some(c) = current {
        // Video picked from outside the library.
        if !videos.iter().any(|v| Path::new(c) == v.as_path()) {
            append(sub, base + 9, &file_label(Path::new(c)), true);
        }
    }
    if !videos.is_empty() || current.is_some() {
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, None);
    }
    append(sub, base + 1, t("Autre vidéo du PC…", "Other video on this PC…"), false);
    append(sub, base, t("Fond Windows d'origine", "Original Windows wallpaper"), current.is_none());
    sub
}

unsafe fn show_menu() {
    let a = app();
    let videos = library_videos();
    let scr = screens();
    let menu = CreatePopupMenu().unwrap();
    let title = wide("Backloop");
    let _ = AppendMenuW(menu, MF_STRING | MF_DISABLED, 0, PCWSTR(title.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

    for (i, s) in scr.iter().enumerate() {
        let cur = video_for(&s.device);
        let sub = video_submenu(ID_SCREEN_BASE * (i + 1), cur.as_deref(), &videos);
        let name = if s.primary { t("Écran principal", "Main screen").to_string() } else { format!("{} {}", t("Écran", "Screen"), i + 1) };
        let what = cur.as_deref().map(|c| file_label(Path::new(c))).unwrap_or_else(|| t("fond Windows", "Windows wallpaper").into());
        append_popup(menu, sub, &format!("{name}{} {what}", t(" :", ":")));
    }
    if scr.len() > 1 {
        let sub = video_submenu(ID_SCREEN_BASE * (ALL_SCREENS + 1), None, &videos);
        append_popup(menu, sub, t("Même vidéo sur tous les écrans", "Same video on all screens"));
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

    let pause = CreatePopupMenu().unwrap();
    append(pause, ID_PAUSE_FOCUS, t("Dès qu'une fenêtre est active", "When any window is active"), false);
    append(pause, ID_PAUSE_FULLSCREEN, t("Seulement en plein écran (jeux, films)", "Only in full screen (games, movies)"), false);
    append(pause, ID_PAUSE_NEVER, t("Jamais", "Never"), false);
    let sel = match a.config.pause {
        PauseMode::Focus => ID_PAUSE_FOCUS,
        PauseMode::Fullscreen => ID_PAUSE_FULLSCREEN,
        PauseMode::Never => ID_PAUSE_NEVER,
    };
    let _ = CheckMenuRadioItem(pause, ID_PAUSE_FOCUS as u32, ID_PAUSE_NEVER as u32, sel as u32, MF_BYCOMMAND.0);
    append_popup(menu, pause, t("Pause automatique", "Auto pause"));
    append(menu, ID_MANUAL_PAUSE, if a.manual_pause { t("Reprendre la lecture", "Resume") } else { t("Mettre en pause", "Pause") }, false);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    append(menu, ID_OPEN_FOLDER, t("Ajouter des vidéos (ouvre le dossier)", "Add videos (opens the folder)"), false);
    append(menu, ID_STARTUP, t("Lancer avec Windows", "Start with Windows"), startup_enabled());
    let langm = CreatePopupMenu().unwrap();
    append(langm, ID_LANG_AUTO, t("Automatique (langue de Windows)", "Automatic (Windows language)"), false);
    append(langm, ID_LANG_FR, "Français", false);
    append(langm, ID_LANG_EN, "English", false);
    let lsel = match a.config.lang {
        None => ID_LANG_AUTO,
        Some(Lang::Fr) => ID_LANG_FR,
        Some(Lang::En) => ID_LANG_EN,
    };
    let _ = CheckMenuRadioItem(langm, ID_LANG_AUTO as u32, ID_LANG_EN as u32, lsel as u32, MF_BYCOMMAND.0);
    append_popup(menu, langm, "Langue / Language");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    append(menu, ID_QUIT, t("Quitter", "Quit"), false);

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(a.msg_hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, a.msg_hwnd, None).0 as usize;
    let _ = DestroyMenu(menu);
    let _ = PostMessageW(a.msg_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    on_command(cmd, &videos, &scr);
}

fn on_command(cmd: usize, videos: &[PathBuf], scr: &[Screen]) {
    let a = app();
    match cmd {
        0 => {}
        ID_PAUSE_FOCUS | ID_PAUSE_FULLSCREEN | ID_PAUSE_NEVER => {
            a.config.pause = match cmd {
                ID_PAUSE_FOCUS => PauseMode::Focus,
                ID_PAUSE_FULLSCREEN => PauseMode::Fullscreen,
                _ => PauseMode::Never,
            };
            save_config(&a.config);
            update_playback();
        }
        ID_MANUAL_PAUSE => {
            a.manual_pause = !a.manual_pause;
            update_playback();
        }
        ID_OPEN_FOLDER => unsafe {
            let p = wide(&library_dir().to_string_lossy());
            ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL);
        },
        ID_STARTUP => set_startup(!startup_enabled()),
        ID_LANG_AUTO | ID_LANG_FR | ID_LANG_EN => {
            a.config.lang = match cmd {
                ID_LANG_FR => Some(Lang::Fr),
                ID_LANG_EN => Some(Lang::En),
                _ => None,
            };
            save_config(&a.config);
            unsafe { tray(false, None) };
        }
        ID_QUIT => unsafe {
            for p in a.players.drain(..) {
                destroy_player(p);
            }
            remove_tray();
            PostQuitMessage(0);
        },
        c if c >= ID_SCREEN_BASE => {
            let slot = c / ID_SCREEN_BASE - 1;
            let item = c % ID_SCREEN_BASE;
            let dev = if slot == ALL_SCREENS { None } else { scr.get(slot).map(|s| s.device.clone()) };
            if slot != ALL_SCREENS && dev.is_none() {
                return;
            }
            match item {
                0 => set_video(dev.as_deref(), None),
                1 => browse(slot),
                9 => {}
                i => {
                    if let Some(v) = videos.get(i - 10) {
                        set_video(dev.as_deref(), Some(v.to_string_lossy().to_string()));
                    }
                }
            }
        }
        _ => {}
    }
}

/// "Open" dialog on its own STA thread; the chosen video is copied into the library.
fn browse(slot: usize) {
    let hwnd = app().msg_hwnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut buf = vec![0u16; 1024];
        let filter = wide(t(
            "Vidéos\0*.mp4;*.mkv;*.webm;*.mov;*.wmv;*.avi;*.m4v\0Tous les fichiers\0*.*\0",
            "Videos\0*.mp4;*.mkv;*.webm;*.mov;*.wmv;*.avi;*.m4v\0All files\0*.*\0",
        ));
        let title = wide(t("Choisir une vidéo de fond", "Choose a wallpaper video"));
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            lpstrTitle: PCWSTR(title.as_ptr()),
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let src = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
            let lib = library_dir();
            let dst = if src.starts_with(&lib) { src.clone() } else { lib.join(src.file_name().unwrap_or_default()) };
            if dst != src && !dst.exists() {
                let _ = std::fs::copy(&src, &dst);
            }
            let chosen = if dst.exists() { dst } else { src };
            let boxed = Box::new(chosen.to_string_lossy().to_string());
            let _ = PostMessageW(HWND(hwnd as _), WM_FILE_CHOSEN, WPARAM(slot), LPARAM(Box::into_raw(boxed) as isize));
        }
        CoUninitialize();
    });
}

// ---------------------------------------------------------------- windows

unsafe extern "system" fn msg_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if APP.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let a = app();
    if msg == a.wm_taskbar_created {
        // Explorer restarted: put the tray icon back and re-attach to the new desktop.
        tray(true, None);
        for p in &a.players {
            for t in &p.targets {
                attach(t.hwnd, &t.rect);
            }
        }
        return LRESULT(0);
    }
    match msg {
        WM_TRAY => {
            let ev = (lp.0 as u32) & 0xFFFF;
            if ev == WM_LBUTTONUP || ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                show_menu();
            }
            LRESULT(0)
        }
        WM_SHOW_MENU => {
            show_menu();
            LRESULT(0)
        }
        WM_FILE_CHOSEN => {
            let path = *Box::from_raw(lp.0 as *mut String);
            let slot = wp.0;
            let dev = if slot == ALL_SCREENS { None } else { screens().get(slot).map(|s| s.device.clone()) };
            if slot == ALL_SCREENS || dev.is_some() {
                set_video(dev.as_deref(), Some(path));
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_CHECK => {
            update_playback(); // catches what no event reports, such as a window maximized from its title bar
            LRESULT(0)
        }
        WM_POWERBROADCAST if wp.0 == PBT_POWERSETTINGCHANGE as usize => {
            let s = &*(lp.0 as *const POWERBROADCAST_SETTING);
            let value = s.Data[0];
            if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                a.display_off = value == 0;
            } else if s.PowerSetting == GUID_POWER_SAVING_STATUS {
                a.battery_saver = value != 0;
            }
            update_playback();
            LRESULT(1)
        }
        WM_DISPLAYCHANGE => {
            rebuild();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn wall_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Packaging helper: embed the icon into another copy of the exe.

    if let Some(i) = args.iter().position(|a| a == "--embed-icon") {
        let ok = args.get(i + 1).map_or(false, |p| embed_icon(Path::new(p)).is_ok());
        std::process::exit(if ok { 0 } else { 1 });
    }
    // "--attendre" is the startup flag of versions up to 1.2.
    let at_startup = args.iter().any(|a| a == "--startup" || a == "--attendre");

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        MUTEX = CreateMutexW(None, true, w!("Backloop_SingleInstance")).unwrap_or_default();
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already running: just open its menu.
            if let Ok(h) = FindWindowW(w!("BackloopMsg"), None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(h, WM_SHOW_MENU, WPARAM(0), LPARAM(0));
            }
            return;
        }
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
            return;
        }
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let procs: [(PCWSTR, WNDPROC); 2] = [(w!("BackloopMsg"), Some(msg_proc)), (w!("BackloopWall"), Some(wall_proc))];
        for (name, proc_) in procs {
            let wc = WNDCLASSW {
                lpfnWndProc: proc_,
                hInstance: hinst,
                lpszClassName: name,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
        let msg_hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("BackloopMsg"), w!("Backloop"), WS_POPUP, 0, 0, 0, 0, None, None, hinst, None).unwrap();

        // Right after login the desktop may not exist yet (30 s max).
        for _ in 0..60 {
            if let Ok(p) = FindWindowW(w!("Progman"), None) {
                if FindWindowExW(p, None, w!("SHELLDLL_DefView"), None).is_ok() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if at_startup {
            std::thread::sleep(std::time::Duration::from_millis(2000));
        }

        // One Direct3D 11 device shared by every video.
        let mut device: Option<ID3D11Device> = None;
        if D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .is_err()
        {
            return;
        }
        let device = device.unwrap();
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        let mut token = 0u32;
        let mut manager: Option<IMFDXGIDeviceManager> = None;
        if MFCreateDXGIDeviceManager(&mut token, &mut manager).is_err() {
            return;
        }
        let manager = manager.unwrap();
        let _ = manager.ResetDevice(&device, token);
        let dxgi_dev: IDXGIDevice = device.cast().unwrap();
        let factory: IDXGIFactory2 = dxgi_dev.GetAdapter().unwrap().GetParent().unwrap();
        let mf_factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER).unwrap();
        let frame_timer = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).ok();

        let first_run = !config_path().exists();
        APP = Box::into_raw(Box::new(App {
            hinst,
            msg_hwnd,
            gpu: Gpu { device, factory, manager, mf_factory },
            players: Vec::new(),
            config: load_config(),
            manual_pause: false,
            display_off: false,
            battery_saver: false,
            frame_timer,
            frame_timer_on: false,
            icon: make_icon(),
            wm_taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        }));
        if first_run {
            save_config(&app().config);
        }
        let _ = library_dir();
        tray(true, None);
        if app().config.screens.is_empty() {
            tray(false, Some(t("Clique sur cette icône pour choisir le fond de chaque écran.", "Click this icon to choose the wallpaper of each screen.")));
        }
        rebuild();

        // Pause triggers: focus change, minimize/restore, end of a move or resize, screen off, battery saver.
        let hook = |from: u32, to: u32| SetWinEventHook(from, to, None, Some(on_win_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        let _hooks = [hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), hook(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND), hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND)];
        for guid in [GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS] {
            let _ = RegisterPowerSettingNotification(HANDLE(msg_hwnd.0), &guid, REGISTER_NOTIFICATION_FLAGS(0));
        }
        SetTimer(msg_hwnd, TIMER_CHECK, 1000, None);

        // Messages and frames. With nothing playing, the thread sleeps until the next message.
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    MFShutdown().ok();
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            render();
            let a = app();
            match (a.frame_timer, a.frame_timer_on) {
                (Some(timer), true) => MsgWaitForMultipleObjects(Some(&[timer]), false, INFINITE, QS_ALLINPUT),
                (None, true) => MsgWaitForMultipleObjects(None, false, 8, QS_ALLINPUT),
                _ => MsgWaitForMultipleObjects(None, false, INFINITE, QS_ALLINPUT),
            };
        }
    }
}
