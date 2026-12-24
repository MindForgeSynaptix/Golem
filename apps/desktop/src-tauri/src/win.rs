//! Windows: jediná běžící aplikace na jednu složku Golema a jednoduché dialogy.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, IDYES, MB_ICONERROR, MB_ICONWARNING, MB_OK,
    MB_SETFOREGROUND, MB_YESNO, MessageBoxW,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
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
