//! Okna, snímky a vstup přes Win32. Všechno `unsafe` tohoto programu je tady.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, MONITOR_DEFAULTTONEAREST,
    MonitorFromWindow, ReleaseDC, SelectObject,
};
use windows_sys::Win32::Storage::Xps::{PW_CLIENTONLY, PrintWindow};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

/// Vykreslit i obsah kreslený přes GPU (nezdokumentovaný název, hodnota je v MSDN).
const PW_RENDERFULLCONTENT: u32 = 2;

pub fn per_monitor_dpi() {
    // SAFETY: jen nastaví vlastnost vlastního procesu.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

#[derive(Debug, Clone)]
pub struct Window {
    pub hwnd: isize,
    pub pid: u32,
    pub app: String,
    pub title: String,
    pub minimized: bool,
    pub active: bool,
}

fn title_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: délka odpovídá bufferu; funkce vrací počet zapsaných znaků.
    let n = unsafe { wm::GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid_of(hwnd: isize) -> u32 {
    let mut pid = 0;
    // SAFETY: zapisuje jen do `pid`; neplatné okno vrátí 0.
    unsafe { wm::GetWindowThreadProcessId(hwnd as HWND, &mut pid) };
    pid
}

/// Jméno programu bez přípony, malými písmeny (`notepad`); prázdné, když ho Windows neřekne.
pub fn app_of(pid: u32) -> String {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: handle se kontroluje a zavírá; `len` je velikost bufferu.
    let ok = unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return String::new();
        }
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(p);
        ok
    };
    if ok == 0 {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Okno, které uživatel vidí na hlavním panelu nebo jako dialog.
fn shown(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: čtení atributů okna do proměnných správné velikosti.
    unsafe {
        if wm::IsWindowVisible(hwnd) == 0 {
            return false;
        }
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        let style = wm::GetWindowLongPtrW(hwnd, wm::GWL_EXSTYLE) as u32;
        // bubliny a našeptávače fokus nepřijímají, jejich obsah je ve stromu hlavního okna
        cloaked == 0 && style & (wm::WS_EX_TOOLWINDOW | wm::WS_EX_NOACTIVATE) == 0
    }
}

pub fn windows() -> Vec<Window> {
    unsafe extern "system" fn add(hwnd: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` je ukazatel na Vec předaný níže, platný po celou dobu výčtu.
        unsafe { (*(list as *mut Vec<HWND>)).push(hwnd) };
        1
    }
    let mut all: Vec<HWND> = vec![];
    // SAFETY: výčet je synchronní, `all` ho přežije.
    let front = unsafe {
        wm::EnumWindows(Some(add), (&raw mut all) as LPARAM);
        wm::GetForegroundWindow()
    };
    let mut out = vec![];
    for hwnd in all.into_iter().filter(|h| shown(*h)) {
        let mut title = title_of(hwnd);
        if title.trim().is_empty() {
            // okna bez názvu bývají pomocná; to, které je vpředu, ale člověk vidí
            if hwnd != front {
                continue;
            }
            title = "(bez názvu)".into();
        }
        let pid = pid_of(hwnd as isize);
        out.push(Window {
            hwnd: hwnd as isize,
            pid,
            app: host_app(hwnd, pid),
            title,
            // SAFETY: jen dotaz na stav okna.
            minimized: unsafe { wm::IsIconic(hwnd) } != 0,
            active: hwnd == front,
        });
    }
    out
}

/// Aplikace z obchodu běží v okně hostitele `ApplicationFrameHost`; skutečný program je v potomkovi.
fn host_app(hwnd: HWND, pid: u32) -> String {
    let app = app_of(pid);
    if app != "applicationframehost" {
        return app;
    }
    unsafe extern "system" fn other(child: HWND, found: LPARAM) -> i32 {
        // SAFETY: `found` ukazuje na dvojici předanou níže.
        let (host, inner) = unsafe { &mut *(found as *mut (u32, u32)) };
        let pid = pid_of(child as isize);
        if pid != 0 && pid != *host {
            *inner = pid;
            return 0;
        }
        1
    }
    let mut pids = (pid, 0u32);
    // SAFETY: výčet je synchronní.
    unsafe { wm::EnumChildWindows(hwnd, Some(other), (&raw mut pids) as LPARAM) };
    if pids.1 == 0 { app } else { app_of(pids.1) }
}

pub fn exists(hwnd: isize) -> bool {
    // SAFETY: funkce přijme i neplatný handle.
    unsafe { wm::IsWindow(hwnd as HWND) != 0 }
}

/// Obdélník okna na obrazovce bez neviditelného okraje (x, y, šířka, výška).
pub fn bounds(hwnd: isize) -> Result<(i32, i32, i32, i32)> {
    let mut r: RECT = unsafe { zeroed() };
    // SAFETY: zapisuje do `r` správné velikosti.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd as HWND,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        ) == 0
            || wm::GetWindowRect(hwnd as HWND, &mut r) != 0
    };
    ensure!(
        ok && r.right > r.left && r.bottom > r.top,
        "okno nemá na obrazovce plochu"
    );
    Ok((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

pub fn restore(hwnd: isize) {
    // SAFETY: jen změna stavu okna.
    unsafe {
        if wm::IsIconic(hwnd as HWND) != 0 {
            wm::ShowWindow(hwnd as HWND, wm::SW_RESTORE);
            std::thread::sleep(std::time::Duration::from_millis(350));
        }
    }
}

/// Patří okno vpředu stejnému programu? (Stačí pro klávesy: jdou tam, kde je v programu kurzor.)
fn in_front(hwnd: isize) -> bool {
    // SAFETY: jen dotaz.
    let front = unsafe { wm::GetForegroundWindow() } as isize;
    front == hwnd || (front != 0 && pid_of(front) == pid_of(hwnd))
}

/// Je vpředu přímo tohle okno, nebo dialog, který otevřelo?
fn on_top(hwnd: isize) -> bool {
    // SAFETY: jen dotazy.
    let owner = unsafe { wm::GetAncestor(wm::GetForegroundWindow(), wm::GA_ROOTOWNER) };
    owner as isize == hwnd
}

/// Dá okno dopředu. Klávesy a myš se posílají jen tehdy, když se to povedlo.
pub fn focus(hwnd: isize) -> Result<()> {
    restore(hwnd);
    // Fokus sám okno nezvedne nad ostatní. Krátké „vždy navrchu“ ano a hned se zase vrátí.
    // SAFETY: jen změna pořadí oken.
    unsafe {
        let keep = wm::SWP_NOMOVE | wm::SWP_NOSIZE | wm::SWP_NOACTIVATE;
        let pinned =
            wm::GetWindowLongPtrW(hwnd as HWND, wm::GWL_EXSTYLE) as u32 & wm::WS_EX_TOPMOST != 0;
        if !pinned {
            wm::SetWindowPos(hwnd as HWND, wm::HWND_TOPMOST, 0, 0, 0, 0, keep);
            wm::SetWindowPos(hwnd as HWND, wm::HWND_NOTOPMOST, 0, 0, 0, 0, keep);
        }
    }
    for attempt in 0..4 {
        if on_top(hwnd) {
            return Ok(());
        }
        // SAFETY: Windows pustí dopředu jen proces, který dostal poslední vstup; proto prázdný pohyb
        // myši a napojení na vlákna okna vpředu i cílového okna (po volání se zase odpojí).
        unsafe {
            if attempt > 0 {
                let _ = send(&[mouse_input(0, 0)]);
            }
            let me = GetCurrentThreadId();
            let threads = [wm::GetForegroundWindow(), hwnd as HWND]
                .map(|w| wm::GetWindowThreadProcessId(w, std::ptr::null_mut()))
                .map(|t| {
                    (attempt > 0 && t != 0 && t != me && AttachThreadInput(me, t, 1) != 0)
                        .then_some(t)
                });
            wm::BringWindowToTop(hwnd as HWND);
            wm::SetForegroundWindow(hwnd as HWND);
            for t in threads.into_iter().flatten() {
                AttachThreadInput(me, t, 0);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    ensure!(
        !in_front(hwnd),
        "okno zůstává za jiným oknem stejného programu, vypiš okna znovu"
    );
    bail!(
        "okno se nepodařilo dát dopředu (zamčená obrazovka, nebo je vpředu program s právy správce)"
    )
}

/// Program, který neumí měřítko displeje, se kreslí menší a Windows ho na obrazovce roztáhnou.
/// Vrací, jakou část velikosti okna kresba zabere (1 = celou).
fn drawn_scale(hwnd: isize) -> f64 {
    let (mut dx, mut dy) = (0, 0);
    // SAFETY: jen dotazy; zapisuje do dvou čísel.
    let window = unsafe {
        let m = MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        GetDpiForWindow(hwnd as HWND)
    };
    if window == 0 || dx == 0 {
        1.0
    } else {
        (f64::from(window) / f64::from(dx)).min(1.0)
    }
}

pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Snímek jednoho okna: kreslí ho samo, takže cizí okna přes něj na snímku nejsou.
pub fn picture(hwnd: isize) -> Result<Picture> {
    restore(hwnd);
    let mut outer: RECT = unsafe { zeroed() };
    // SAFETY: zapisuje do `outer`.
    ensure!(
        unsafe { wm::GetWindowRect(hwnd as HWND, &mut outer) } != 0,
        "okno už neexistuje"
    );
    let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
    ensure!(
        (1..=16384).contains(&w) && (1..=16384).contains(&h),
        "okno má nečekanou velikost {w} × {h}"
    );
    let mut data = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: všechny objekty GDI se uvolní i po chybě; `data` má velikost podle hlavičky.
    let ok = unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bitmap);
        let drawn = PrintWindow(hwnd as HWND, dc, PW_RENDERFULLCONTENT) != 0
            || PrintWindow(hwnd as HWND, dc, PW_CLIENTONLY) != 0;
        SelectObject(dc, old);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            data.as_mut_ptr().cast::<c_void>(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
        drawn && lines == h
    };
    ensure!(ok, "okno se nepodařilo vyfotit");
    // oříznout neviditelný okraj, aby souřadnice na snímku odpovídaly viditelnému oknu
    let (x, y, cw, ch) = bounds(hwnd)?;
    let (dx, dy) = (
        (x - outer.left).clamp(0, w - 1),
        (y - outer.top).clamp(0, h - 1),
    );
    let k = drawn_scale(hwnd);
    let drawn = |v: i32| (f64::from(v) * k).round() as i32;
    let (dx, dy) = (drawn(dx), drawn(dy));
    let (cw, ch) = (drawn(cw).clamp(1, w - dx), drawn(ch).clamp(1, h - dy));
    let mut rgb = Vec::with_capacity(cw as usize * ch as usize * 3);
    for row in dy..dy + ch {
        let start = (row as usize * w as usize + dx as usize) * 4;
        for px in data[start..start + cw as usize * 4].as_chunks::<4>().0 {
            rgb.extend([px[2], px[1], px[0]]);
        }
    }
    Ok(Picture {
        width: cw as u32,
        height: ch as u32,
        rgb,
    })
}

/// Zmáčkne klasické tlačítko zprávou, na kterou se nečeká: když tlačítko otevře dialog, UI Automation
/// by jinak stála, dokud se dialog nezavře.
pub fn push_button(hwnd: isize) -> bool {
    let mut class = [0u16; 64];
    // SAFETY: délka odpovídá bufferu; zpráva nenese žádné ukazatele.
    unsafe {
        let n =
            wm::GetClassNameW(hwnd as HWND, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&class[..n])
            .to_lowercase()
            .contains("button")
            && wm::PostMessageW(hwnd as HWND, wm::BM_CLICK, 0, 0) != 0
    }
}

// ---- vstup ------------------------------------------------------------------------------------

fn key_input(vk: u16, scan: u16, flags: u32) -> kb::INPUT {
    kb::INPUT {
        r#type: kb::INPUT_KEYBOARD,
        Anonymous: kb::INPUT_0 {
            ki: kb::KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse_input(flags: u32, data: i32) -> kb::INPUT {
    kb::INPUT {
        r#type: kb::INPUT_MOUSE,
        Anonymous: kb::INPUT_0 {
            mi: kb::MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[kb::INPUT]) -> Result<()> {
    // SAFETY: ukazatel a počet patří k jednomu poli, velikost je velikost prvku.
    let n = unsafe {
        kb::SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<kb::INPUT>() as i32,
        )
    };
    ensure!(
        n as usize == inputs.len(),
        "Windows vstup nepřijaly (program běží s právy správce?)"
    );
    Ok(())
}

fn pause(ms: u64) {
    std::thread::sleep(std::time::Duration::from_millis(ms));
}

/// Napíše text do okna, které je vpředu. Okno se hlídá průběžně: když uživatel přepne jinam, psaní skončí.
pub fn type_text(hwnd: isize, text: &str) -> Result<()> {
    let chars: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    for (i, part) in chars.chunks(16).enumerate() {
        ensure!(
            in_front(hwnd),
            "okno přestalo být vpředu, napsáno jen prvních {} znaků",
            i * 16
        );
        let mut inputs = vec![];
        for c in part {
            let key = match c {
                '\n' => Some(kb::VK_RETURN),
                '\t' => Some(kb::VK_TAB),
                _ => None,
            };
            if let Some(vk) = key {
                inputs.extend([key_input(vk, 0, 0), key_input(vk, 0, kb::KEYEVENTF_KEYUP)]);
                continue;
            }
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                inputs.push(key_input(0, *u, kb::KEYEVENTF_UNICODE));
                inputs.push(key_input(
                    0,
                    *u,
                    kb::KEYEVENTF_UNICODE | kb::KEYEVENTF_KEYUP,
                ));
            }
        }
        send(&inputs)?;
        pause(12);
    }
    Ok(())
}

/// Zkratka ze seznamu kláves; modifikátory se vždy pustí.
pub fn press(hwnd: isize, keys: &[u16]) -> Result<()> {
    ensure!(in_front(hwnd), "okno není vpředu");
    let mut inputs: Vec<_> = keys
        .iter()
        .map(|k| key_input(*k, 0, extended(*k)))
        .collect();
    inputs.extend(
        keys.iter()
            .rev()
            .map(|k| key_input(*k, 0, extended(*k) | kb::KEYEVENTF_KEYUP)),
    );
    send(&inputs)
}

fn extended(vk: u16) -> u32 {
    let ext = [
        kb::VK_LEFT,
        kb::VK_RIGHT,
        kb::VK_UP,
        kb::VK_DOWN,
        kb::VK_HOME,
        kb::VK_END,
        kb::VK_PRIOR,
        kb::VK_NEXT,
        kb::VK_INSERT,
        kb::VK_DELETE,
    ];
    if ext.contains(&vk) {
        kb::KEYEVENTF_EXTENDEDKEY
    } else {
        0
    }
}

/// Bod smí patřit jen oknu stejného programu, jinak by klik dopadl jinam.
fn check_point(hwnd: isize, x: i32, y: i32) -> Result<()> {
    // SAFETY: jen dotaz.
    let there =
        unsafe { wm::GetAncestor(wm::WindowFromPoint(POINT { x, y }), wm::GA_ROOT) } as isize;
    let owner = pid_of(there);
    ensure!(
        there == hwnd || owner == pid_of(hwnd),
        "to místo zakrývá okno programu {}",
        app_of(owner)
    );
    Ok(())
}

/// Skutečný pohyb myši. `SetCursorPos` kurzor jen přenese a novější programy (WinUI) ho během tažení nevidí.
fn move_mouse(x: i32, y: i32) -> Result<()> {
    // SAFETY: jen dotazy na rozměry plochy přes všechny monitory.
    let [left, top, w, h] = [
        wm::SM_XVIRTUALSCREEN,
        wm::SM_YVIRTUALSCREEN,
        wm::SM_CXVIRTUALSCREEN,
        wm::SM_CYVIRTUALSCREEN,
    ]
    .map(|m| unsafe { wm::GetSystemMetrics(m) });
    ensure!(w > 1 && h > 1, "obrazovka není k dispozici");
    let mut input = mouse_input(
        kb::MOUSEEVENTF_MOVE | kb::MOUSEEVENTF_ABSOLUTE | kb::MOUSEEVENTF_VIRTUALDESK,
        0,
    );
    // plocha je 0–65535; půl bodu navíc míří do středu bodu, ne na jeho hranu
    let unit = |v: i32, size: i32| ((i64::from(v) * 2 + 1) * 32768 / i64::from(size)) as i32;
    input.Anonymous.mi.dx = unit(x - left, w);
    input.Anonymous.mi.dy = unit(y - top, h);
    send(&[input])
}

fn move_to(x: i32, y: i32) -> Result<()> {
    move_mouse(x, y)?;
    pause(40);
    Ok(())
}

pub fn click(hwnd: isize, x: i32, y: i32, right: bool, double: bool) -> Result<()> {
    focus(hwnd)?;
    check_point(hwnd, x, y)?;
    move_to(x, y)?;
    let (down, up) = if right {
        (kb::MOUSEEVENTF_RIGHTDOWN, kb::MOUSEEVENTF_RIGHTUP)
    } else {
        (kb::MOUSEEVENTF_LEFTDOWN, kb::MOUSEEVENTF_LEFTUP)
    };
    for _ in 0..if double { 2 } else { 1 } {
        send(&[mouse_input(down, 0), mouse_input(up, 0)])?;
        pause(60);
    }
    Ok(())
}

/// Táhne levým tlačítkem přes všechny body jedním tahem.
pub fn drag(hwnd: isize, points: &[(i32, i32)]) -> Result<()> {
    ensure!(points.len() > 1, "tah potřebuje aspoň dva body");
    focus(hwnd)?;
    for (x, y) in points {
        check_point(hwnd, *x, *y)?;
    }
    move_to(points[0].0, points[0].1)?;
    send(&[mouse_input(kb::MOUSEEVENTF_LEFTDOWN, 0)])?;
    let moved = points.windows(2).try_for_each(|p| {
        let ((x0, y0), (x1, y1)) = (p[0], p[1]);
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()) / 25).clamp(4, 30);
        (1..=steps).try_for_each(|i| {
            move_mouse(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps)?;
            pause(12);
            Ok(())
        })
    });
    pause(40);
    // tlačítko se pustí vždycky
    send(&[mouse_input(kb::MOUSEEVENTF_LEFTUP, 0)])?;
    moved
}

/// Kolečko: kladné = dolů, po „zubech“.
pub fn wheel(hwnd: isize, x: i32, y: i32, notches: i32) -> Result<()> {
    focus(hwnd)?;
    check_point(hwnd, x, y)?;
    move_to(x, y)?;
    for _ in 0..notches.abs().min(50) {
        send(&[mouse_input(kb::MOUSEEVENTF_WHEEL, -120 * notches.signum())])?;
        pause(15);
    }
    Ok(())
}

// ---- zápis klávesové zkratky --------------------------------------------------------------------

/// `ctrl+shift+s` → klávesy. Zkratky, které opouštějí okno (Win, Alt+Tab, Ctrl+Esc…), neprojdou.
pub fn parse_keys(combo: &str) -> Result<Vec<u16>> {
    let mut keys = vec![];
    let parts: Vec<String> = combo.split('+').map(|p| p.trim().to_lowercase()).collect();
    for (i, p) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let vk = match p.as_str() {
            "ctrl" | "control" => kb::VK_CONTROL,
            "alt" => kb::VK_MENU,
            "shift" => kb::VK_SHIFT,
            "win" | "super" | "meta" | "cmd" => bail!("klávesa Windows není povolená"),
            _ if !last => bail!("neznámý modifikátor {p} (ctrl, alt, shift)"),
            "enter" | "return" => kb::VK_RETURN,
            "tab" => kb::VK_TAB,
            "esc" | "escape" => kb::VK_ESCAPE,
            "space" => kb::VK_SPACE,
            "backspace" => kb::VK_BACK,
            "delete" | "del" => kb::VK_DELETE,
            "insert" => kb::VK_INSERT,
            "home" => kb::VK_HOME,
            "end" => kb::VK_END,
            "pageup" | "pgup" => kb::VK_PRIOR,
            "pagedown" | "pgdn" => kb::VK_NEXT,
            "left" => kb::VK_LEFT,
            "right" => kb::VK_RIGHT,
            "up" => kb::VK_UP,
            "down" => kb::VK_DOWN,
            "plus" => kb::VK_OEM_PLUS,
            "minus" | "-" => kb::VK_OEM_MINUS,
            f if f.starts_with('f')
                && f[1..].parse::<u16>().is_ok_and(|n| (1..=12).contains(&n)) =>
            {
                kb::VK_F1 + f[1..].parse::<u16>().unwrap_or(1) - 1
            }
            c if c.len() == 1 && c.as_bytes()[0].is_ascii_alphanumeric() => {
                u16::from(c.as_bytes()[0].to_ascii_uppercase())
            }
            _ => bail!("neznámá klávesa {p}"),
        };
        keys.push(vk);
    }
    let last = *keys.last().context("chybí klávesa")?;
    ensure!(
        ![kb::VK_CONTROL, kb::VK_MENU, kb::VK_SHIFT].contains(&last),
        "chybí klávesa k modifikátoru"
    );
    let (alt, ctrl) = (keys.contains(&kb::VK_MENU), keys.contains(&kb::VK_CONTROL));
    ensure!(
        !(alt && [kb::VK_TAB, kb::VK_ESCAPE].contains(&last))
            && !(ctrl && last == kb::VK_ESCAPE)
            && !(ctrl && alt && last == kb::VK_DELETE),
        "tahle zkratka patří Windows, ne oknu"
    );
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        assert_eq!(
            parse_keys("Ctrl+Shift+S").unwrap(),
            [kb::VK_CONTROL, kb::VK_SHIFT, u16::from(b'S')]
        );
        assert_eq!(parse_keys("f12").unwrap(), [kb::VK_F12]);
        for bad in [
            "win+r",
            "alt+tab",
            "ctrl+esc",
            "ctrl+shift+esc",
            "ctrl+alt+del",
            "ctrl",
            "x+y",
            "f13",
            "",
        ] {
            assert!(parse_keys(bad).is_err(), "{bad}");
        }
    }
}
