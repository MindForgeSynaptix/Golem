//! Telemetrie stroje pro monitoring (docs/12 kap. 3, docs/05 „Monitoring“): GPU (VRAM, využití,
//! teplota, příkon), RAM a CPU. GPU zatím přes `nvidia-smi` (je u ovladače NVIDIA, žádná další
//! závislost ani `unsafe`); přímé NVML přijde s arbiterem ve F4. RAM/CPU přes Win32 API.

use std::time::Duration;

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GpuSample {
    pub index: u32,
    pub name: String,
    pub vram_used_mib: u64,
    pub vram_total_mib: u64,
    pub util_pct: Option<f64>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GpuProcess {
    pub pid: u32,
    pub name: String,
    pub vram_mib: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct SystemSample {
    pub ram_used_mib: u64,
    pub ram_total_mib: u64,
    /// Vytížení CPU od minulého vzorku (první vzorek = None).
    pub cpu_pct: Option<f64>,
}

const GPU_QUERY: &str = "index,name,memory.used,memory.total,utilization.gpu,temperature.gpu,power.draw";

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Řádky `nvidia-smi --query-gpu=… --format=csv,noheader,nounits`; `[N/A]` = None.
pub fn parse_gpu_csv(text: &str) -> Vec<GpuSample> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            if f.len() < 7 {
                return None;
            }
            Some(GpuSample {
                index: f[0].parse().ok()?,
                name: f[1].to_string(),
                vram_used_mib: num(f[2])? as u64,
                vram_total_mib: num(f[3])? as u64,
                util_pct: num(f[4]),
                temp_c: num(f[5]),
                power_w: num(f[6]),
            })
        })
        .collect()
}

/// Procesy na GPU (`--query-compute-apps`); na Windows WDDM bývá paměť `[N/A]`.
pub fn parse_apps_csv(text: &str) -> Vec<GpuProcess> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            if f.len() < 3 {
                return None;
            }
            let name = f[1].rsplit(['\\', '/']).next().unwrap_or(f[1]).to_string();
            Some(GpuProcess {
                pid: f[0].parse().ok()?,
                name,
                vram_mib: num(f[2]).map(|v| v as u64),
            })
        })
        .collect()
}

async fn nvidia_smi(args: &[&str]) -> Option<String> {
    let mut cmd = tokio::process::Command::new("nvidia-smi");
    cmd.args(args).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await.ok()?.ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// GPU NVIDIA; prázdné, když ovladač/`nvidia-smi` chybí.
pub async fn gpus() -> Vec<GpuSample> {
    let q = format!("--query-gpu={GPU_QUERY}");
    match nvidia_smi(&[&q, "--format=csv,noheader,nounits"]).await {
        Some(t) => parse_gpu_csv(&t),
        None => Vec::new(),
    }
}

pub async fn gpu_processes() -> Vec<GpuProcess> {
    match nvidia_smi(&["--query-compute-apps=pid,process_name,used_memory", "--format=csv,noheader,nounits"]).await {
        Some(t) => parse_apps_csv(&t),
        None => Vec::new(),
    }
}

/// Měřič RAM/CPU; CPU se počítá z rozdílu časů mezi dvěma vzorky.
#[derive(Default)]
pub struct SystemMeter {
    last: Option<(u64, u64)>,
}

impl SystemMeter {
    pub fn sample(&mut self) -> SystemSample {
        let mut s = SystemSample::default();
        if let Some((used, total)) = ram_mib() {
            s.ram_used_mib = used;
            s.ram_total_mib = total;
        }
        if let Some((idle, total)) = cpu_times() {
            if let Some((pidle, ptotal)) = self.last {
                let dt = total.saturating_sub(ptotal);
                if dt > 0 {
                    let busy = dt.saturating_sub(idle.saturating_sub(pidle));
                    s.cpu_pct = Some((busy as f64 * 100.0 / dt as f64).clamp(0.0, 100.0));
                }
            }
            self.last = Some((idle, total));
        }
        s
    }
}

/// Volné místo na disku se složkou `path` v bajtech.
#[cfg(windows)]
pub fn disk_free(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: cesta končí nulou, zapisuje se jen do `free`.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
pub fn disk_free(_: &std::path::Path) -> Option<u64> {
    None
}

/// Velikost RAM v MB.
pub fn ram_total_mib() -> Option<u64> {
    ram_mib().map(|(_, total)| total)
}

/// Logické procesory, jak je popisuje Windows.
#[cfg(windows)]
fn cpu_sets() -> Option<Vec<windows_sys::Win32::System::SystemInformation::SYSTEM_CPU_SET_INFORMATION>> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    let mut len = 0u32;
    // SAFETY: první volání jen zjistí potřebnou velikost.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut len, std::ptr::null_mut(), 0) };
    let step = std::mem::size_of::<SYSTEM_CPU_SET_INFORMATION>();
    let mut buf = vec![SYSTEM_CPU_SET_INFORMATION::default(); (len as usize).div_ceil(step)];
    // SAFETY: buffer má aspoň `len` bajtů a správné zarovnání.
    if buf.is_empty() || unsafe { GetSystemCpuSetInformation(buf.as_mut_ptr(), len, &mut len, std::ptr::null_mut(), 0) } == 0 {
        return None;
    }
    buf.truncate(len as usize / step);
    Some(buf)
}

/// Maska výkonných jader procesoru, který má dva druhy (Intel od 12. generace); jinak `None`.
#[cfg(windows)]
pub fn fast_cpus() -> Option<u64> {
    // SAFETY: systém vyplnil položky typu CpuSet (jiný typ neexistuje).
    let cpus: Vec<(u8, u8)> = cpu_sets()?.iter().map(|c| unsafe { (c.Anonymous.CpuSet.LogicalProcessorIndex, c.Anonymous.CpuSet.EfficiencyClass) }).collect();
    let best = cpus.iter().map(|c| c.1).max()?;
    if cpus.iter().all(|c| c.1 == best) {
        return None;
    }
    Some(cpus.iter().filter(|c| c.1 == best && c.0 < 64).fold(0, |m, c| m | 1 << c.0))
}

#[cfg(not(windows))]
pub fn fast_cpus() -> Option<u64> {
    None
}

/// Skutečná jádra procesoru (bez hyperthreadingu).
#[cfg(windows)]
pub fn physical_cores() -> Option<usize> {
    // SAFETY: systém vyplnil položky typu CpuSet (jiný typ neexistuje).
    let cores: std::collections::HashSet<_> = cpu_sets()?.iter().map(|c| unsafe { (c.Anonymous.CpuSet.Group, c.Anonymous.CpuSet.CoreIndex) }).collect();
    (!cores.is_empty()).then_some(cores.len())
}

#[cfg(not(windows))]
pub fn physical_cores() -> Option<usize> {
    None
}

/// Název procesoru z registru.
#[cfg(windows)]
pub fn cpu_name() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), wide("ProcessorNameString"));
    let mut buf = [0u16; 128];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: řetězce končí nulou, zapisuje se nejvýš `len` bajtů do `buf`.
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    let text = String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]);
    (r == 0).then(|| text.trim_end_matches('\0').trim().to_string()).filter(|t| !t.is_empty())
}

#[cfg(not(windows))]
pub fn cpu_name() -> Option<String> {
    None
}

/// Volná RAM v MB.
pub fn ram_free_mib() -> Option<u64> {
    ram_mib().map(|(used, total)| total - used)
}

#[cfg(windows)]
fn ram_mib() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: platná struktura s nastaveným dwLength, funkce jen zapisuje do ní.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return None;
    }
    let mib = 1024 * 1024;
    Some(((m.ullTotalPhys - m.ullAvailPhys) / mib, m.ullTotalPhys / mib))
}

/// (idle, kernel + user) v jednotkách 100 ns; kernel čas obsahuje i idle.
#[cfg(windows)]
fn cpu_times() -> Option<(u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut idle, mut kernel, mut user) = (z, z, z);
    // SAFETY: tři platné ukazatele na FILETIME, funkce do nich jen zapisuje.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let v = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    Some((v(idle), v(kernel) + v(user)))
}

#[cfg(not(windows))]
fn ram_mib() -> Option<(u64, u64)> {
    None
}

#[cfg(not(windows))]
fn cpu_times() -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi() {
        let g = parse_gpu_csv("0, NVIDIA GeForce RTX 4060 Laptop GPU, 6512, 8188, 97, 71.5, [N/A]\n\nbad line\n");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].name, "NVIDIA GeForce RTX 4060 Laptop GPU");
        assert_eq!((g[0].vram_used_mib, g[0].vram_total_mib), (6512, 8188));
        assert_eq!(g[0].util_pct, Some(97.0));
        assert_eq!(g[0].temp_c, Some(71.5));
        assert_eq!(g[0].power_w, None);
        let p = parse_apps_csv("12340, C:\\llama\\llama-server.exe, [N/A]\n77, python.exe, 900\n");
        assert_eq!(p[0], GpuProcess { pid: 12340, name: "llama-server.exe".into(), vram_mib: None });
        assert_eq!(p[1].vram_mib, Some(900));
    }

    #[cfg(windows)]
    #[test]
    fn system_meter_reads_ram_and_cpu() {
        let mut m = SystemMeter::default();
        let a = m.sample();
        assert!(a.ram_total_mib > 1024 && a.ram_used_mib <= a.ram_total_mib);
        assert_eq!(a.cpu_pct, None);
        std::thread::sleep(Duration::from_millis(200));
        let b = m.sample();
        assert!(b.cpu_pct.is_some_and(|c| (0.0..=100.0).contains(&c)));
    }
}
