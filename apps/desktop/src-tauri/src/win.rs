//! Windows: jediná běžící aplikace na jednu složku Golema a jednoduché dialogy.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::Shell::{
    ASSOCF_IS_PROTOCOL, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, IDYES, MB_ICONERROR, MB_ICONWARNING, MB_OK,
    MB_SETFOREGROUND, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Umí nějaký nainstalovaný program odkazy `scheme:`?
fn handles(scheme: &str) -> bool {
    let scheme = wide(scheme);
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    // SAFETY: jméno končí nulou, `len` je délka vyrovnávací paměti ve znacích
    let r = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_FRIENDLYAPPNAME,
            scheme.as_ptr(),
            null(),
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    r == 0
}

/// Jen webová adresa nebo odkaz do Telegramu, bez znaků, které by programu podstrčily další
/// parametr. Souborů a jiných programů se odkaz z okna nedotkne.
fn allowed(url: &str) -> bool {
    ["https://", "http://", "tg://resolve?"].iter().any(|s| url.starts_with(s))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace() || "\"\\<>`".contains(c))
}

/// Otevře `app` v jeho programu, když je nainstalovaný, jinak `url` ve výchozím prohlížeči.
pub fn open_link(url: &str, app: Option<&str>) -> Result<(), String> {
    let app = app.filter(|a| allowed(a) && a.split(':').next().is_some_and(handles));
    let target = app.unwrap_or(url);
    if !allowed(target) {
        return Err(format!("odkaz nejde otevřít: {target}"));
    }
    let (verb, target) = (wide("open"), wide(target));
    // SAFETY: oba texty končí nulou; ostatní parametry smí být prázdné
    let r = unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), null(), null(), SW_SHOWNORMAL)
    };
    if r as isize > 32 { Ok(()) } else { Err(format!("Windows odkaz neotevřely ({})", r as isize)) }
}

/// Co chce další spuštění programu po tom, které už běží.
#[derive(Clone, Copy, PartialEq)]
pub enum Signal {
    Show,
    Quit,
}

pub struct Instance([isize; 2]);

impl Instance {
    /// První spuštění vrátí `Some`. Další jen předá prvnímu `signal` a vrátí `None`.
    pub fn first(home: &Path, signal: Signal) -> Option<Self> {
        let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
        let mut h = DefaultHasher::new();
        home.to_string_lossy().to_lowercase().hash(&mut h);
        let id = h.finish();
        let mut existed = false;
        let events = ["show", "quit"].map(|what| {
            let name = wide(&format!("Local\\Golem-{id:016x}-{what}"));
            // SAFETY: jméno končí nulou; událost žije do konce procesu
            unsafe {
                let e = CreateEventW(null(), 0, 0, name.as_ptr());
                existed |= GetLastError() == ERROR_ALREADY_EXISTS;
                e as isize
            }
        });
        if existed {
            // SAFETY: platné události z předchozího kroku
            unsafe {
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(events[(signal == Signal::Quit) as usize] as HANDLE);
            }
            return None;
        }
        Some(Self(events))
    }

    /// Čeká na další spuštění programu.
    pub fn wait(&self) -> Option<Signal> {
        let handles = self.0.map(|e| e as HANDLE);
        // SAFETY: dvě platné události
        let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        match r.checked_sub(WAIT_OBJECT_0) {
            Some(0) => Some(Signal::Show),
            Some(1) => Some(Signal::Quit),
            _ => None,
        }
    }
}

fn message(text: &str, flags: u32) -> i32 {
    let (text, title) = (wide(text), wide("Golem"));
    // SAFETY: oba texty končí nulou
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            flags | MB_SETFOREGROUND,
        )
    }
}

pub fn error(text: &str) {
    message(text, MB_OK | MB_ICONERROR);
}

pub fn confirm(text: &str) -> bool {
    message(text, MB_YESNO | MB_ICONWARNING) == IDYES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_telegram_links_open() {
        assert!(allowed("https://t.me/x_bot?start=ABC234"));
        assert!(allowed("tg://resolve?domain=x_bot&start=ABC234"));
        for bad in ["file:///C:/a.exe", "C:\\a.exe", "tg://proxy?server=x", "https://a.cz/\" -x", "https://a.cz/a b", "ms-settings:", ""] {
            assert!(!allowed(bad), "{bad}");
        }
        assert!(open_link("calc.exe", None).is_err());
        assert!(open_link("calc.exe", Some("calc.exe")).is_err());
    }

    #[test]
    fn installed_programs_are_recognised() {
        assert!(handles("https"));
        assert!(!handles("golem-nic-takoveho"));
        println!("Telegram v počítači: {}", handles("tg"));
    }
}
