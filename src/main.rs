#![windows_subsystem = "windows"]
//! Backloop : fond d'écran vidéo animé, ultra léger, pour Windows 11.
//!
//! - Une vidéo en boucle par écran, décodée par le GPU (Media Foundation + Direct3D 11).
//! - Affichée derrière les icônes du bureau.
//! - Menu dans la zone de notification : choix de la vidéo par écran, règle de pause, démarrage auto.
//! - Réglages dans %APPDATA%\Backloop\config.txt, vidéos dans Vidéos\Backloop.

use std::path::{Path, PathBuf};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const APP_NAME: &str = "Backloop";
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_MENU: u32 = WM_APP + 2;
const WM_FILE_CHOSEN: u32 = WM_APP + 3;
const ALL_SCREENS: usize = 99;
const VIDEO_EXT: [&str; 7] = ["mp4", "mkv", "webm", "mov", "wmv", "avi", "m4v"];

// Identifiants du menu.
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
const ID_SCREEN_BASE: usize = 1000; // 1000 * (écran + 1) + 0 = aucun, + 1 = parcourir, + 10.. = vidéos

#[implement(IMFMediaEngineNotify)]
struct Notify;

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, _event: u32, _param1: usize, _param2: u32) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    Fr,
    En,
}

/// Texte dans la langue choisie (menu), sinon celle de Windows : français si Windows est en français, anglais sinon.
fn t(fr: &'static str, en: &'static str) -> &'static str {
    let pref = unsafe { if APP.is_null() { None } else { app().config.lang } };
    let lang = pref.unwrap_or_else(|| {
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        if id & 0x3FF == 0x0C { Lang::Fr } else { Lang::En }
    });
    if lang == Lang::Fr { fr } else { en }
}

#[derive(Clone, Copy, PartialEq)]
enum PauseMode {
    Focus,
    Fullscreen,
    Never,
}

struct Config {
    pause: PauseMode,
    lang: Option<Lang>, // None = langue de Windows
    screens: Vec<(String, String)>, // (nom d'écran, chemin vidéo)
}

struct Screen {
    device: String,
    rect: RECT,
    primary: bool,
}

struct Wall {
    device: String,
    hwnd: HWND,
    rect: RECT,
    swap: IDXGISwapChain1,
    engine: IMFMediaEngine,
    last_pts: i64,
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
    walls: Vec<Wall>,
    config: Config,
    playing: bool,
    manual_pause: bool,
    icon: HICON,
    wm_taskbar_created: u32,
}

static mut APP: *mut App = std::ptr::null_mut();
fn app() -> &'static mut App {
    unsafe { &mut *APP }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- dossiers et réglages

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
            ["langue", l] => {
                c.lang = match *l {
                    "fr" => Some(Lang::Fr),
                    "en" => Some(Lang::En),
                    _ => None,
                }
            }
            ["ecran", dev, path] if !path.is_empty() => c.screens.push((dev.to_uppercase(), path.to_string())),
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
    let mut s = String::from("# Backloop settings. Easiest to change from the tray icon menu.\n");
    s += &format!("pause | {mode}\n");
    s += &format!("langue | {}\n", match c.lang { None => "auto", Some(Lang::Fr) => "fr", Some(Lang::En) => "en" });
    for (dev, path) in &c.screens {
        s += &format!("ecran | {dev} | {path}\n");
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

// ---------------------------------------------------------------- démarrage avec Windows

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
            let val = wide(&format!("\"{}\" --attendre", exe.display()));
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Backloop"), REG_SZ.0, Some(val.as_ptr() as _), (val.len() * 2) as u32);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Backloop"));
        }
    }
}

// ---------------------------------------------------------------- écrans et bureau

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

/// Windows 11 : le fond se place sous Progman, entre les icônes (SHELLDLL_DefView) et WorkerW.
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

// ---------------------------------------------------------------- vidéos

unsafe fn create_wall(dev: &str, r: RECT, path: &str) -> Result<Wall> {
    let a = app();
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
        Ok(s) => s,
        Err(_) => {
            let d2 = DXGI_SWAP_CHAIN_DESC1 { BufferCount: 1, SwapEffect: DXGI_SWAP_EFFECT_DISCARD, ..desc };
            match a.gpu.factory.CreateSwapChainForHwnd(&a.gpu.device, hwnd, &d2, None, None) {
                Ok(s) => s,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e);
                }
            }
        }
    };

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
    let _ = engine.Play(); // première image affichée, la règle de pause s'applique ensuite
    Ok(Wall { device: dev.to_string(), hwnd, rect: r, swap, engine, last_pts: -1 })
}

fn destroy_wall(w: Wall) {
    unsafe {
        let _ = w.engine.Shutdown();
        let _ = DestroyWindow(w.hwnd);
    }
}

/// (Re)construit les fonds à partir de la configuration et des écrans branchés.
fn rebuild_walls() {
    let a = app();
    for w in a.walls.drain(..) {
        destroy_wall(w);
    }
    for s in screens() {
        if let Some(path) = video_for(&s.device) {
            if Path::new(&path).exists() {
                if let Ok(w) = unsafe { create_wall(&s.device, s.rect, &path) } {
                    a.walls.push(w);
                }
            }
        }
    }
    a.playing = true;
    warm_up();
    update_playback();
}

/// Affiche quelques images pour que le fond ne reste pas noir, même s'il est en pause.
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
    rebuild_walls();
}

fn render() {
    let a = app();
    if !a.playing {
        return;
    }
    for wall in a.walls.iter_mut() {
        unsafe {
            let Ok(pts) = wall.engine.OnVideoStreamTick() else { continue };
            if pts == wall.last_pts {
                continue;
            }
            wall.last_pts = pts;
            let Ok(tex) = wall.swap.GetBuffer::<ID3D11Texture2D>(0) else { continue };
            let dst = RECT { left: 0, top: 0, right: wall.rect.right - wall.rect.left, bottom: wall.rect.bottom - wall.rect.top };
            let border = MFARGB { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbAlpha: 255 };
            if wall.engine.TransferVideoFrame(&tex, None, &dst, Some(&border)).is_ok() {
                let _ = wall.swap.Present(0, DXGI_PRESENT(0));
            }
        }
    }
}

// ---------------------------------------------------------------- pause automatique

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

/// Une fenêtre au premier plan couvre-t-elle entièrement un écran ?
fn foreground_fullscreen() -> bool {
    unsafe {
        if matches!(SHQueryUserNotificationState(), Ok(s) if s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_BUSY) {
            return true;
        }
        let fg = GetForegroundWindow();
        if is_shell_window(fg) {
            return false;
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(fg, &mut r);
        screens().iter().any(|s| r.left <= s.rect.left && r.top <= s.rect.top && r.right >= s.rect.right && r.bottom >= s.rect.bottom)
    }
}

fn update_playback() {
    let a = app();
    let auto_pause = match a.config.pause {
        PauseMode::Focus => !is_shell_window(unsafe { GetForegroundWindow() }) || foreground_fullscreen(),
        PauseMode::Fullscreen => foreground_fullscreen(),
        PauseMode::Never => false,
    };
    let play = !a.manual_pause && !auto_pause;
    if play == a.playing {
        return;
    }
    a.playing = play;
    for wall in &a.walls {
        unsafe {
            let _ = if play { wall.engine.Play() } else { wall.engine.Pause() };
        }
    }
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if !APP.is_null() {
        update_playback();
    }
}

// ---------------------------------------------------------------- icône et menu

/// Couleur (r, g, b, a) au point (u, v) de l'icône, coordonnées 0..1.
/// Carré arrondi bleu nuit en dégradé, soleil orangé, deux montagnes claires.
fn icon_sample(u: f32, v: f32) -> (f32, f32, f32, f32) {
    let rad = 0.24;
    let cx = u.clamp(rad, 1.0 - rad);
    let cy = v.clamp(rad, 1.0 - rad);
    if ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() > rad {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    // ciel : indigo en haut, violet rosé en bas
    let mut c = (lerp(0.20, 0.62, v), lerp(0.22, 0.32, v), lerp(0.55, 0.62, v));
    // soleil
    if ((u - 0.66).powi(2) + (v - 0.36).powi(2)).sqrt() < 0.15 {
        c = (1.0, 0.72, 0.30);
    }
    // montagne arrière, puis avant
    let back = 0.48 + (u - 0.70).abs() * 0.9;
    let front = 0.40 + (u - 0.34).abs() * 1.05;
    if v > back {
        c = (0.78, 0.80, 0.93);
    }
    if v > front {
        c = (0.97, 0.97, 1.0);
    }
    (c.0, c.1, c.2, 1.0)
}

/// Icône dessinée à la volée (suréchantillonnage 4×4 pour des bords lisses), pas de fichier externe.
unsafe fn make_icon() -> HICON {
    let s = GetSystemMetrics(SM_CXSMICON).max(16);
    let n = s as usize;
    let mut px = vec![0u32; n * n];
    const SS: usize = 4;
    for y in 0..n {
        for x in 0..n {
            let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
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
            let k = 1.0 / (SS * SS) as f32;
            let q = |c: f32| ((c * k * 255.0).round() as u32).min(255);
            px[y * n + x] = (q(a) << 24) | (q(r) << 16) | (q(g) << 8) | q(b);
        }
    }
    let color = CreateBitmap(s, s, 1, 32, Some(px.as_ptr() as _));
    let mask_bits = vec![0u8; n * n / 8 + n];
    let mask = CreateBitmap(s, s, 1, 1, Some(mask_bits.as_ptr() as _));
    let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info).unwrap_or_default();
    let _ = DeleteObject(HGDIOBJ(color.0));
    let _ = DeleteObject(HGDIOBJ(mask.0));
    icon
}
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

unsafe fn video_submenu(base: usize, current: Option<&str>, videos: &[PathBuf]) -> HMENU {
    let sub = CreatePopupMenu().unwrap();
    for (i, v) in videos.iter().enumerate() {
        let selected = current.map_or(false, |c| Path::new(c) == v.as_path());
        append(sub, base + 10 + i, &file_label(v), selected);
    }
    if let Some(c) = current {
        // Vidéo choisie hors de la bibliothèque.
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
        let label = format!("{name}{} {what}", t(" :", ":"));
        let lw = wide(&label);
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(lw.as_ptr()));
    }
    if scr.len() > 1 {
        let sub = video_submenu(ID_SCREEN_BASE * (ALL_SCREENS + 1), None, &videos);
        let lw = wide(t("Même vidéo sur tous les écrans", "Same video on all screens"));
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(lw.as_ptr()));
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
    let lw = wide(t("Pause automatique", "Auto pause"));
    let _ = AppendMenuW(menu, MF_POPUP, pause.0 as usize, PCWSTR(lw.as_ptr()));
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
    let t2 = wide("Langue / Language");
    let _ = AppendMenuW(menu, MF_POPUP, langm.0 as usize, PCWSTR(t2.as_ptr()));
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
            for w in a.walls.drain(..) {
                destroy_wall(w);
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

/// Boîte « Ouvrir » sur un thread STA séparé ; la vidéo est copiée dans la bibliothèque.
fn browse(slot: usize) {
    let hwnd = app().msg_hwnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut buf = vec![0u16; 1024];
        let filter = wide(t("Vidéos\0*.mp4;*.mkv;*.webm;*.mov;*.wmv;*.avi;*.m4v\0Tous les fichiers\0*.*\0", "Videos\0*.mp4;*.mkv;*.webm;*.mov;*.wmv;*.avi;*.m4v\0All files\0*.*\0"));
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

// ---------------------------------------------------------------- fenêtres

unsafe extern "system" fn msg_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if APP.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let a = app();
    if msg == a.wm_taskbar_created {
        tray(true, None);
        for w in &a.walls {
            attach(w.hwnd, &w.rect);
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
        WM_DISPLAYCHANGE => {
            rebuild_walls();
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
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _mutex = CreateMutexW(None, true, w!("Backloop_SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Déjà lancé : on ouvre simplement son menu.
            if let Ok(h) = FindWindowW(w!("BackloopMsg"), None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(h, WM_SHOW_MENU, WPARAM(0), LPARAM(0));
            }
            return;
        }
        let at_boot = std::env::args().any(|a| a == "--attendre");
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

        // Au démarrage de Windows, attendre que le bureau soit prêt (30 s max).
        for _ in 0..60 {
            if let Ok(p) = FindWindowW(w!("Progman"), None) {
                if FindWindowExW(p, None, w!("SHELLDLL_DefView"), None).is_ok() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if at_boot {
            std::thread::sleep(std::time::Duration::from_millis(2000));
        }

        // GPU : un seul périphérique D3D11 partagé par toutes les vidéos.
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

        let first_run = !config_path().exists();
        APP = Box::into_raw(Box::new(App {
            hinst,
            msg_hwnd,
            gpu: Gpu { device, factory, manager, mf_factory },
            walls: Vec::new(),
            config: load_config(),
            playing: false,
            manual_pause: false,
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
        rebuild_walls();
        let _hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);

        // Boucle : messages + images. En pause, on dort jusqu'au prochain message (0 % CPU).
        let mut msg = MSG::default();
        let mut tick = 0u32;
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
            tick = tick.wrapping_add(1);
            if tick % 120 == 0 {
                update_playback(); // filet de sécurité (plein écran sans changement de focus)
            }
            let timeout = if app().playing { 8 } else { 2000 };
            MsgWaitForMultipleObjects(None, false, timeout, QS_ALLINPUT);
        }
    }
}
