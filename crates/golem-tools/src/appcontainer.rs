//! Izolace souborů a sítě pro `shell` přes Windows AppContainer (docs/11 kap. 5).
//!
//! - Profil AppContainer **bez capabilities** → proces nemá síť (ani loopback na 127.0.0.1)
//!   a nevidí uživatelské soubory; čte jen to, co je přístupné „ALL APPLICATION PACKAGES“
//!   (Windows, Program Files) a složky, kterým harness přidá ACE pro SID kontejneru.
//! - Proces se spouští pozastavený (`CREATE_SUSPENDED`), aby ho volající stihl přiřadit do
//!   Job Objectu dřív, než cokoli spustí; pak `resume()`.
//! - ACE pro SID kontejneru na povolené složce je trvalý záznam v ACL té složky (dědí se na
//!   obsah). Uděluje práva jen tomuto kontejneru; `revoke()` ho zase odebere.

#![cfg(windows)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_READ, GetLastError, HANDLE, HANDLE_FLAG_INHERIT,
    INVALID_HANDLE_VALUE, LocalFree, SetHandleInformation, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile,
    DeriveAppContainerSidFromAppContainerName, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, FreeSid, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

/// HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)
const HR_ALREADY_EXISTS: i32 = 0x800700B7u32 as i32;

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

fn last_err(what: &str) -> io::Error {
    let code = unsafe { GetLastError() };
    io::Error::other(format!(
        "{what}: {}",
        io::Error::from_raw_os_error(code as i32)
    ))
}

/// Jaký přístup dostane kontejner ke složce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// čtení + spouštění (nástroje, interprety)
    ReadExecute,
    /// plný přístup (pracovní složka projektu)
    Full,
}

/// Profil AppContainer (SID kontejneru). Uvolní SID při dropu, profil nechá (sdílí se mezi běhy).
pub struct AppContainer {
    name: String,
    sid: PSID,
    sid_string: String,
}

unsafe impl Send for AppContainer {}
unsafe impl Sync for AppContainer {}

impl AppContainer {
    /// Vytvoří profil, nebo použije existující se stejným jménem.
    pub fn ensure(name: &str, display: &str) -> io::Result<Self> {
        let wname = wide(name);
        let wdisplay = wide(display);
        let mut sid: PSID = null_mut();
        let hr = unsafe {
            CreateAppContainerProfile(
                wname.as_ptr(),
                wdisplay.as_ptr(),
                wdisplay.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if hr == HR_ALREADY_EXISTS {
            let hr = unsafe { DeriveAppContainerSidFromAppContainerName(wname.as_ptr(), &mut sid) };
            if hr < 0 {
                return Err(io::Error::other(format!(
                    "DeriveAppContainerSidFromAppContainerName: HRESULT {hr:#x}"
                )));
            }
        } else if hr < 0 {
            return Err(io::Error::other(format!(
                "CreateAppContainerProfile: HRESULT {hr:#x}"
            )));
        }
        let mut s: *mut u16 = null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut s) } == 0 {
            unsafe { FreeSid(sid) };
            return Err(last_err("ConvertSidToStringSidW"));
        }
        let sid_string = unsafe { from_wide_ptr(s) };
        unsafe { LocalFree(s as _) };
        Ok(Self {
            name: name.to_string(),
            sid,
            sid_string,
        })
    }

    pub fn sid_string(&self) -> &str {
        &self.sid_string
    }

    /// Složka, kterou má kontejner vždy k dispozici (TEMP/LOCALAPPDATA uvnitř kontejneru).
    pub fn folder(&self) -> io::Result<PathBuf> {
        let wsid = wide(&self.sid_string);
        let mut p: *mut u16 = null_mut();
        let hr = unsafe { GetAppContainerFolderPath(wsid.as_ptr(), &mut p) };
        if hr < 0 {
            return Err(io::Error::other(format!(
                "GetAppContainerFolderPath: HRESULT {hr:#x}"
            )));
        }
        let s = unsafe { from_wide_ptr(p) };
        // paměť alokovaná CoTaskMemAlloc; malý únik jednorázově za běh je přijatelný, ale
        // uvolníme ji přes LocalFree-kompatibilní CoTaskMemFree, pokud je k dispozici
        unsafe { co_task_mem_free(p as _) };
        Ok(PathBuf::from(s))
    }

    /// Přidá (nebo odebere) ACE pro SID kontejneru na `path` (dědí se na obsah složky).
    fn set_ace(&self, path: &Path, mode: i32, mask: u32) -> io::Result<()> {
        let wpath = wide(path.as_os_str());
        let mut old_dacl: *mut ACL = null_mut();
        let mut sd: *mut core::ffi::c_void = null_mut();
        let rc = unsafe {
            GetNamedSecurityInfoW(
                wpath.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut old_dacl,
                null_mut(),
                &mut sd,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(io::Error::other(format!(
                "GetNamedSecurityInfoW {}: {}",
                path.display(),
                io::Error::from_raw_os_error(rc as i32)
            )));
        }
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: mask,
            grfAccessMode: mode,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: self.sid as *mut u16,
            },
        };
        let mut new_dacl: *mut ACL = null_mut();
        let rc = unsafe { SetEntriesInAclW(1, &ea, old_dacl, &mut new_dacl) };
        if rc != ERROR_SUCCESS {
            unsafe { LocalFree(sd as _) };
            return Err(io::Error::other(format!(
                "SetEntriesInAclW: {}",
                io::Error::from_raw_os_error(rc as i32)
            )));
        }
        let rc = unsafe {
            SetNamedSecurityInfoW(
                wpath.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                new_dacl,
                null(),
            )
        };
        unsafe {
            LocalFree(new_dacl as _);
            LocalFree(sd as _);
        }
        if rc != ERROR_SUCCESS {
            return Err(io::Error::other(format!(
                "SetNamedSecurityInfoW {}: {}",
                path.display(),
                io::Error::from_raw_os_error(rc as i32)
            )));
        }
        Ok(())
    }

    /// Zpřístupní složku kontejneru (ACE se dědí na celý obsah).
    pub fn grant(&self, path: &Path, access: Access) -> io::Result<()> {
        let mask = match access {
            Access::ReadExecute => FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            Access::Full => FILE_ALL_ACCESS,
        };
        self.set_ace(path, GRANT_ACCESS, mask)
    }

    /// Odebere všechny ACE kontejneru ze složky.
    pub fn revoke(&self, path: &Path) -> io::Result<()> {
        self.set_ace(path, REVOKE_ACCESS, 0)
    }

    /// Smaže profil (testy; v provozu se profil sdílí).
    pub fn delete_profile(&self) {
        let w = wide(&self.name);
        unsafe { DeleteAppContainerProfile(w.as_ptr()) };
    }

    /// Spustí `command_line` v kontejneru, pozastaveně, se stdout/stderr přes roury.
    pub fn spawn(
        &self,
        command_line: &str,
        cwd: &Path,
        env: &[(String, String)],
    ) -> io::Result<ContainedChild> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        let (out_r, out_w) = pipe(&sa)?;
        let (err_r, err_w) = match pipe(&sa) {
            Ok(p) => p,
            Err(e) => {
                close(out_r);
                close(out_w);
                return Err(e);
            }
        };
        let nul = wide("NUL");
        let null_in = unsafe {
            CreateFileW(
                nul.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa,
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        let cleanup = |hs: &[HANDLE]| hs.iter().for_each(|h| close(*h));
        if null_in == INVALID_HANDLE_VALUE {
            cleanup(&[out_r, out_w, err_r, err_w]);
            return Err(last_err("CreateFileW NUL"));
        }

        // atributy: SECURITY_CAPABILITIES + seznam děděných handle (jen naše roury)
        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
        let mut attr_buf = vec![0u8; size];
        let attrs = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if unsafe { InitializeProcThreadAttributeList(attrs, 2, 0, &mut size) } == 0 {
            cleanup(&[out_r, out_w, err_r, err_w, null_in]);
            return Err(last_err("InitializeProcThreadAttributeList"));
        }
        let caps = SECURITY_CAPABILITIES {
            AppContainerSid: self.sid,
            Capabilities: null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        };
        let inherit = [null_in, out_w, err_w];
        let ok = unsafe {
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                &caps as *const _ as *const _,
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                null_mut(),
                null(),
            ) != 0
                && UpdateProcThreadAttribute(
                    attrs,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    inherit.as_ptr() as *const _,
                    std::mem::size_of_val(&inherit),
                    null_mut(),
                    null(),
                ) != 0
        };
        if !ok {
            let e = last_err("UpdateProcThreadAttribute");
            unsafe { DeleteProcThreadAttributeList(attrs) };
            cleanup(&[out_r, out_w, err_r, err_w, null_in]);
            return Err(e);
        }

        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = null_in;
        si.StartupInfo.hStdOutput = out_w;
        si.StartupInfo.hStdError = err_w;
        si.lpAttributeList = attrs;

        let mut cmd = wide(command_line);
        let wcwd = wide(cwd.as_os_str());
        let mut env_block: Vec<u16> = Vec::new();
        let mut sorted: Vec<&(String, String)> = env.iter().collect();
        sorted.sort_by_key(|(k, _)| k.to_uppercase());
        for (k, v) in sorted {
            env_block.extend(OsStr::new(&format!("{k}={v}")).encode_wide());
            env_block.push(0);
        }
        env_block.push(0);
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let created = unsafe {
            CreateProcessW(
                null(),
                cmd.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | CREATE_NO_WINDOW,
                env_block.as_ptr() as *const _,
                wcwd.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        let spawn_err = (created == 0).then(|| last_err("CreateProcessW (AppContainer)"));
        unsafe { DeleteProcThreadAttributeList(attrs) };
        // zapisovací konce a NUL patří jen dítěti
        cleanup(&[out_w, err_w, null_in]);
        if let Some(e) = spawn_err {
            cleanup(&[out_r, err_r]);
            return Err(e);
        }
        Ok(ContainedChild {
            process: pi.hProcess,
            thread: pi.hThread,
            pid: pi.dwProcessId,
            stdout: Some(out_r),
            stderr: Some(err_r),
        })
    }
}

impl Drop for AppContainer {
    fn drop(&mut self) {
        if !self.sid.is_null() {
            unsafe { FreeSid(self.sid) };
        }
    }
}

windows_link::link!("ole32.dll" "system" fn CoTaskMemFree(pv: *const core::ffi::c_void));

unsafe fn co_task_mem_free(p: *const core::ffi::c_void) {
    unsafe { CoTaskMemFree(p) }
}

unsafe fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

fn close(h: HANDLE) {
    if !h.is_null() && h != INVALID_HANDLE_VALUE {
        unsafe { CloseHandle(h) };
    }
}

fn pipe(sa: &SECURITY_ATTRIBUTES) -> io::Result<(HANDLE, HANDLE)> {
    let (mut r, mut w): (HANDLE, HANDLE) = (null_mut(), null_mut());
    if unsafe { CreatePipe(&mut r, &mut w, sa, 0) } == 0 {
        return Err(last_err("CreatePipe"));
    }
    // čtecí konec zůstane jen v rodiči
    unsafe { SetHandleInformation(r, HANDLE_FLAG_INHERIT, 0) };
    Ok((r, w))
}

/// Pozastavený proces v kontejneru.
pub struct ContainedChild {
    process: HANDLE,
    thread: HANDLE,
    pid: u32,
    stdout: Option<HANDLE>,
    stderr: Option<HANDLE>,
}

unsafe impl Send for ContainedChild {}

/// Výstup procesu.
pub struct ContainedOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}

fn read_all(h: SendHandle) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut n = 0u32;
        let ok = unsafe { ReadFile(h.0, buf.as_mut_ptr(), buf.len() as u32, &mut n, null_mut()) };
        if ok == 0 || n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    close(h.0);
    out
}

impl ContainedChild {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Rozběhne proces (po přiřazení do Job Objectu).
    pub fn resume(&self) -> io::Result<()> {
        if unsafe { ResumeThread(self.thread) } == u32::MAX {
            return Err(last_err("ResumeThread"));
        }
        Ok(())
    }

    pub fn kill(&self) {
        unsafe { TerminateProcess(self.process, 1) };
    }

    /// Počká na konec a posbírá výstup (blokuje – volat ze `spawn_blocking`).
    pub fn wait_with_output(mut self) -> io::Result<ContainedOutput> {
        let out = self.stdout.take().map(SendHandle);
        let err = self.stderr.take().map(SendHandle);
        let t_out = out.map(|h| std::thread::spawn(move || read_all(h)));
        let t_err = err.map(|h| std::thread::spawn(move || read_all(h)));
        let rc = unsafe { WaitForSingleObject(self.process, INFINITE) };
        if rc != WAIT_OBJECT_0 {
            return Err(last_err("WaitForSingleObject"));
        }
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) };
        let stdout = t_out
            .map(|t| t.join().unwrap_or_default())
            .unwrap_or_default();
        let stderr = t_err
            .map(|t| t.join().unwrap_or_default())
            .unwrap_or_default();
        Ok(ContainedOutput {
            code: code as i32,
            stdout,
            stderr,
        })
    }
}

impl Drop for ContainedChild {
    fn drop(&mut self) {
        for h in [self.stdout.take(), self.stderr.take()]
            .into_iter()
            .flatten()
        {
            close(h);
        }
        close(self.thread);
        close(self.process);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("golem-ac-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn run(ac: &AppContainer, cmd: &str, cwd: &Path) -> ContainedOutput {
        let folder = ac.folder().unwrap();
        let mut env: Vec<(String, String)> = std::env::vars()
            .filter(|(k, _)| !["TEMP", "TMP", "LOCALAPPDATA"].contains(&k.to_uppercase().as_str()))
            .collect();
        let t = folder.join("Temp").to_string_lossy().to_string();
        env.push(("TEMP".into(), t.clone()));
        env.push(("TMP".into(), t));
        env.push(("LOCALAPPDATA".into(), folder.to_string_lossy().to_string()));
        let child = ac.spawn(cmd, cwd, &env).unwrap();
        child.resume().unwrap();
        child.wait_with_output().unwrap()
    }

    /// Kontejner: zápis jen do povolené složky, cizí soubory nečte, síť (ani loopback) nemá.
    #[test]
    fn isolates_files_and_network() {
        let name = format!("golem.test.{}", std::process::id());
        let ac = AppContainer::ensure(&name, "GOLEM test").unwrap();
        let work = tmp("work");
        let secret = tmp("secret");
        std::fs::write(secret.join("secret.txt"), "TAJNE").unwrap();
        ac.grant(&work, Access::Full).unwrap();

        // 1) cmd: zápis do pracovní složky projde
        let o = run(&ac, "cmd.exe /c echo ahoj> out.txt && type out.txt", &work);
        assert_eq!(o.code, 0, "{}", String::from_utf8_lossy(&o.stderr));
        assert!(String::from_utf8_lossy(&o.stdout).contains("ahoj"));

        // 2) cizí složka: přístup odepřen
        let cmd = format!(
            "cmd.exe /c type \"{}\"",
            secret.join("secret.txt").display()
        );
        let o = run(&ac, &cmd, &work);
        assert_ne!(o.code, 0);
        assert!(!String::from_utf8_lossy(&o.stdout).contains("TAJNE"));

        // 3) síť: ani loopback na posluchače rodiče
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ps = format!(
            "powershell.exe -NoProfile -NonInteractive -Command \"$c = New-Object Net.Sockets.TcpClient; try {{ $r = $c.BeginConnect('127.0.0.1',{port},$null,$null); if ($r.AsyncWaitHandle.WaitOne(3000) -and $c.Connected) {{ 'SPOJENO' }} else {{ 'BEZ SITE' }} }} catch {{ 'BEZ SITE' }}\""
        );
        let o = run(&ac, &ps, &work);
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            out.contains("BEZ SITE") && !out.contains("SPOJENO"),
            "{out} / {}",
            String::from_utf8_lossy(&o.stderr)
        );

        ac.revoke(&work).unwrap();
        ac.delete_profile();
        let _ = std::fs::remove_dir_all(&work);
        let _ = std::fs::remove_dir_all(&secret);
    }
}
