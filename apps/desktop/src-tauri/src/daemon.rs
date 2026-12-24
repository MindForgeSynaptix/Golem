//! Démon Golema: spuštění na pozadí a vypnutí i s modely.

use std::fs::File;
use std::net::{TcpStream, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Program z `target/release`: ve složce Golema, jinak ve složce, ze které běží tahle aplikace.
fn program(home: &Path, name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    std::iter::once(home)
        .chain(exe.iter().flat_map(|e| e.ancestors().skip(1)))
        .flat_map(|d| [d.join("target/release").join(name), d.join(name)])
        .find(|p| p.is_file())
}

pub fn running(addr: &str) -> bool {
    addr.to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .is_some_and(|a| TcpStream::connect_timeout(&a, Duration::from_millis(400)).is_ok())
}

/// Spustí démona, když neběží. Chyba = proč hned skončil.
pub fn ensure(home: &Path, addr: &str) -> Result<(), String> {
    if running(addr) {
        return Ok(());
    }
    let exe = program(home, "golem-daemon.exe")
        .ok_or_else(|| crate::missing("golem-daemon.exe"))?;
    let logs = home.join("data").join("logs");
    let err = logs.join("golem-daemon.err.log");
    let file = |p: &Path| File::create(p).map_err(|e| format!("{}: {e}", p.display()));
    std::fs::create_dir_all(&logs).map_err(|e| format!("{}: {e}", logs.display()))?;
    let mut child = Command::new(&exe)
        .env("GOLEM_HOME", home)
        .current_dir(home)
        .stdin(std::process::Stdio::null())
        .stdout(file(&logs.join("golem-daemon.log"))?)
        .stderr(file(&err)?)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    // obsazený port nebo vadné nastavení se ukáže hned; modely se načítají dál na pozadí
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) && !running(addr) {
        if let Ok(Some(_)) = child.try_wait() {
            // předběhl ho démon, který se právě restartoval z nastavení
            if running(addr) {
                return Ok(());
            }
            return Err(std::fs::read_to_string(&err).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub enum Stopped {
    Done,
    /// Agent právě pracuje.
    Busy,
}

/// Vypne démona i s modely (`golem stop`) a počká, až skončí.
pub fn stop(home: &Path, addr: &str, force: bool) -> Result<Stopped, String> {
    if !running(addr) {
        return Ok(Stopped::Done);
    }
    let exe = program(home, "golem.exe").ok_or_else(|| crate::missing("golem.exe"))?;
    let out = Command::new(&exe)
        .arg("stop")
        .args(force.then_some("--force"))
        .env("GOLEM_HOME", home)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    match out.status.code() {
        Some(0) => Ok(Stopped::Done),
        Some(3) => Ok(Stopped::Busy),
        _ => Err([out.stdout, out.stderr]
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .join("\n")),
    }
}
