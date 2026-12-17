//! Sandbox procesů (docs/11 kap. 5) – F1: Windows Job Object.
//!
//! Každý příkaz nástroje `shell` běží v samostatném Job Objectu:
//! - zavření handle (konec nástroje, timeout, Esc v TUI) zabije **celý strom procesů**
//!   (`KILL_ON_JOB_CLOSE`) – žádní osiřelí potomci (python, servery, testy),
//! - limit paměti celého stromu (runaway skript neshodí model ani systém),
//! - UI omezení: žádná schránka, plocha, globální atomy, změny systémových nastavení, odhlášení.
//!
//! Přiřazení do jobu proběhne hned po spuštění PowerShellu – ten potřebuje stovky ms na start
//! .NET, než může spustit uživatelův příkaz, takže potomci vznikají až uvnitř jobu.
//!
//! **Únik z jobu:** aplikace spuštěné přes alias ve `WindowsApps` (MSIX – např. `python` z Python
//! Install Manageru) vytváří systémová služba, takže v jobu nejsou (ověřeno 14. 12. 2026: server
//! `python -m http.server` přežil). `Sandbox` proto během příkazu sleduje strom potomků podle
//! rodičovského PID (s časem vzniku proti recyklaci PID) a uniklé procesy na konci ukončí.
//! Izolace souborů a sítě (AppContainer / MXC) přijde později.

/// Kdy spouštět `shell` v AppContaineru (izolace souborů a sítě, docs/11 kap. 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppContainerWhen {
    Off,
    /// jen v režimu `sandbox-yolo` (docs/04: „vše povoleno, ale jen v sandboxu bez sítě“)
    #[default]
    SandboxYolo,
    Always,
}

/// Izolace souborů a sítě pro `shell` (`[sandbox]` v config/golem.toml).
#[derive(Debug, Clone, Default)]
pub struct Isolation {
    pub appcontainer: AppContainerWhen,
    /// Složky, které kontejner smí číst a spouštět (interprety a nástroje v profilu uživatele,
    /// např. Python, cargo). Projekt dostane plný přístup vždy.
    pub read_paths: Vec<std::path::PathBuf>,
}

impl Isolation {
    pub fn applies(&self, mode: golem_types::PermissionMode) -> bool {
        cfg!(windows)
            && match self.appcontainer {
                AppContainerWhen::Off => false,
                AppContainerWhen::Always => true,
                AppContainerWhen::SandboxYolo => mode == golem_types::PermissionMode::SandboxYolo,
            }
    }
}

/// Limity Job Objectu.
#[derive(Debug, Clone, Copy)]
pub struct JobLimits {
    /// Limit paměti celého stromu procesů (MB); `None` = bez limitu.
    pub memory_mb: Option<u64>,
    /// Zakázat schránku, změny plochy a systémových nastavení.
    pub ui_restrictions: bool,
}

impl Default for JobLimits {
    fn default() -> Self {
        Self {
            memory_mb: Some(4096),
            ui_restrictions: true,
        }
    }
}

/// Statistiky jobu po doběhnutí.
#[derive(Debug, Clone, Copy, Default)]
pub struct JobStats {
    pub peak_memory_mb: u64,
    pub total_processes: u32,
    pub active_processes: u32,
    /// Procesy mimo job (uniklé přes aktivaci aplikace), které sandbox ukončil.
    pub escaped_killed: u32,
}

#[cfg(windows)]
mod imp {
    use super::{JobLimits, JobStats};
    use std::collections::HashMap;
    use std::mem::{size_of, zeroed};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
        PROCESS_TERMINATE, TerminateProcess,
    };

    fn ft(f: FILETIME) -> u64 {
        ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
    }

    fn now_ft() -> u64 {
        unsafe {
            let mut f: FILETIME = zeroed();
            GetSystemTimeAsFileTime(&mut f);
            ft(f)
        }
    }

    /// Běží proces s tímto PID?
    pub fn pid_alive(pid: u32) -> bool {
        const STILL_ACTIVE: u32 = 259;
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }

    /// Čas vzniku procesu (FILETIME), `None` = neexistuje / nepřístupný.
    fn creation_time(pid: u32) -> Option<u64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
                (zeroed(), zeroed(), zeroed(), zeroed());
            let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
            CloseHandle(h);
            (ok != 0).then(|| ft(c))
        }
    }

    /// (pid, rodičovský pid) všech procesů.
    fn process_list() -> Vec<(u32, u32)> {
        let mut out = vec![];
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = zeroed();
            e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut e) != 0 {
                loop {
                    out.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        out
    }

    /// Potomci kořenového procesu podle rodičovského PID (i ti, kteří z jobu unikli).
    pub struct TreeWatch {
        root: u32,
        since: u64,
        /// pid → čas vzniku
        known: Mutex<HashMap<u32, u64>>,
    }

    impl TreeWatch {
        pub fn new(root: u32) -> Self {
            // 1 s rezerva: kořen vznikl těsně před vytvořením hlídače
            let since = creation_time(root)
                .unwrap_or_else(now_ft)
                .saturating_sub(10_000_000);
            let known = Mutex::new(HashMap::from([(root, since)]));
            Self { root, since, known }
        }

        /// Projde procesy a přidá nové potomky známých procesů.
        pub fn scan(&self) {
            let list = process_list();
            let Ok(mut known) = self.known.lock() else {
                return;
            };
            loop {
                let mut added = false;
                for &(pid, ppid) in &list {
                    if pid == self.root || known.contains_key(&pid) {
                        continue;
                    }
                    let Some(&parent_ct) = known.get(&ppid) else {
                        continue;
                    };
                    // potomek musí vzniknout po rodiči i po startu příkazu (recyklace PID)
                    if let Some(ct) = creation_time(pid)
                        && ct >= self.since
                        && ct >= parent_ct
                    {
                        known.insert(pid, ct);
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
        }

        /// Ukončí sledované procesy, které nejsou v jobu. Vrací jejich počet.
        pub fn kill_escaped(&self, job: &Job) -> u32 {
            let Ok(known) = self.known.lock() else {
                return 0;
            };
            let mut killed = 0;
            for (&pid, &ct) in known.iter() {
                if pid == self.root {
                    continue;
                }
                unsafe {
                    let h = OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                        0,
                        pid,
                    );
                    if h.is_null() {
                        continue;
                    }
                    let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
                        (zeroed(), zeroed(), zeroed(), zeroed());
                    let same =
                        GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0 && ft(c) == ct;
                    let mut in_job = 0;
                    IsProcessInJob(h, job.0, &mut in_job);
                    if same && in_job == 0 && TerminateProcess(h, 1) != 0 {
                        killed += 1;
                    }
                    CloseHandle(h);
                }
            }
            killed
        }
    }

    /// Vlastněný Job Object; drop = zabití všech procesů v něm.
    pub struct Job(HANDLE);

    // HANDLE jobu lze bezpečně používat z libovolného vlákna.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new(limits: JobLimits) -> std::io::Result<Self> {
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let job = Job(h);
                let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
                ext.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
                if let Some(mb) = limits.memory_mb {
                    ext.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
                    ext.JobMemoryLimit = (mb as usize) * 1024 * 1024;
                }
                if SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &ext as *const _ as *const _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if limits.ui_restrictions {
                    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                        UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                            | JOB_OBJECT_UILIMIT_EXITWINDOWS
                            | JOB_OBJECT_UILIMIT_GLOBALATOMS
                            | JOB_OBJECT_UILIMIT_READCLIPBOARD
                            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
                    };
                    if SetInformationJobObject(
                        h,
                        JobObjectBasicUIRestrictions,
                        &ui as *const _ as *const _,
                        size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                    ) == 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(job)
            }
        }

        /// Přiřadí běžící proces (podle PID) do jobu.
        pub fn assign_pid(&self, pid: u32) -> std::io::Result<()> {
            unsafe {
                let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if p.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let ok = AssignProcessToJobObject(self.0, p);
                let err = std::io::Error::last_os_error();
                CloseHandle(p);
                if ok == 0 { Err(err) } else { Ok(()) }
            }
        }

        /// Okamžitě ukončí všechny procesy jobu.
        pub fn terminate(&self, exit_code: u32) {
            unsafe {
                TerminateJobObject(self.0, exit_code);
            }
        }

        pub fn stats(&self) -> JobStats {
            unsafe {
                let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
                let mut acc: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = zeroed();
                let mut s = JobStats::default();
                if QueryInformationJobObject(
                    self.0,
                    JobObjectExtendedLimitInformation,
                    &mut ext as *mut _ as *mut _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                ) != 0
                {
                    s.peak_memory_mb = (ext.PeakJobMemoryUsed / (1024 * 1024)) as u64;
                }
                if QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    &mut acc as *mut _ as *mut _,
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                ) != 0
                {
                    s.total_processes = acc.TotalProcesses;
                    s.active_processes = acc.ActiveProcesses;
                }
                s
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    /// Běží proces s tímto PID?
    pub fn pid_alive(pid: u32) -> bool {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }

    use super::{JobLimits, JobStats};

    /// Jinde než na Windows zatím bez sandboxu (Linux: Landlock + seccomp, macOS: sandbox-exec).
    pub struct Job;

    impl Job {
        pub fn new(_limits: JobLimits) -> std::io::Result<Self> {
            Ok(Job)
        }
        pub fn assign_pid(&self, _pid: u32) -> std::io::Result<()> {
            Ok(())
        }
        pub fn terminate(&self, _exit_code: u32) {}
        pub fn stats(&self) -> JobStats {
            JobStats::default()
        }
    }

    pub struct TreeWatch;

    impl TreeWatch {
        pub fn new(_root: u32) -> Self {
            TreeWatch
        }
        pub fn scan(&self) {}
        pub fn kill_escaped(&self, _job: &Job) -> u32 {
            0
        }
    }
}

pub use imp::{Job, TreeWatch, pid_alive};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Sandbox jednoho příkazu: Job Object + hlídač stromu procesů (sken každých 200 ms).
/// Drop (konec, timeout, zrušení nástroje) ukončí uniklé potomky i všechny procesy jobu.
pub struct Sandbox {
    job: Job,
    watch: Arc<TreeWatch>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Sandbox {
    /// Přiřadí běžící proces do nového jobu a začne hlídat jeho potomky.
    pub fn attach(limits: JobLimits, pid: u32) -> std::io::Result<Self> {
        let job = Job::new(limits)?;
        job.assign_pid(pid)?;
        let watch = Arc::new(TreeWatch::new(pid));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (watch, stop) = (watch.clone(), stop.clone());
            std::thread::Builder::new()
                .name("golem-sandbox-watch".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        watch.scan();
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                })
                .ok()
        };
        Ok(Self {
            job,
            watch,
            stop,
            thread,
        })
    }

    fn stop_watch(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.watch.scan();
    }

    /// Po doběhnutí kořenového procesu: statistiky a ukončení všeho, co zůstalo běžet
    /// (procesy v jobu i uniklé).
    pub fn finish(mut self) -> JobStats {
        self.stop_watch();
        let mut stats = self.job.stats();
        stats.escaped_killed = self.watch.kill_escaped(&self.job);
        self.job.terminate(1);
        stats
    }

    /// Timeout: okamžitě ukončit vše.
    pub fn kill_all(mut self) {
        self.stop_watch();
        self.watch.kill_escaped(&self.job);
        self.job.terminate(1);
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // zrušení nástroje (Esc v TUI): thread může ještě běžet
        if self.thread.is_some() {
            self.stop_watch();
            self.watch.kill_escaped(&self.job);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn alive(pid: u32) -> bool {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }

    #[test]
    fn closing_job_kills_whole_process_tree() {
        let job = Job::new(JobLimits::default()).unwrap();
        // PowerShell spustí potomka (ping na 60 s) a vypíše jeho PID.
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "$p = Start-Process -PassThru -WindowStyle Hidden ping -ArgumentList '-n','60','127.0.0.1'; \
                 Write-Output $p.Id; Start-Sleep 60",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        job.assign_pid(child.id()).unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut buf = [0u8; 64];
        let n = std::io::Read::read(&mut stdout, &mut buf).unwrap();
        let grandchild: u32 = String::from_utf8_lossy(&buf[..n]).trim().parse().unwrap();
        assert!(alive(grandchild));
        assert!(job.stats().active_processes >= 2);
        drop(job);
        let t = Instant::now();
        while alive(grandchild) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!alive(grandchild), "potomek přežil zavření jobu");
        let _ = child.wait();
    }

    #[test]
    fn memory_limit_stops_runaway_process() {
        let job = Job::new(JobLimits {
            memory_mb: Some(200),
            ui_restrictions: true,
        })
        .unwrap();
        // alokace 600 MB v PowerShellu musí selhat
        let child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "Start-Sleep -Milliseconds 300; try { $a = New-Object byte[] (600MB); $a[0] = 1; 'PROSLO' } catch { 'SELHALO' }",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        job.assign_pid(child.id()).unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("SELHALO") && !stdout.contains("PROSLO"),
            "alokace nad limit prošla: {stdout}"
        );
        // Pozn.: PeakJobMemoryUsed započítá i odmítnutý pokus o alokaci (měřeno 660 MB).
    }
}
