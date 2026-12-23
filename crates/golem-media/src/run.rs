//! Spuštění generátoru (`sd-cli`, `audiocpp_cli`) jako jednorázového procesu: po skončení nezůstane
//! na GPU nic, zrušení je zastavení procesu a pád nic nestrhne.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use crate::MediaError;

/// Místo pro nový soubor v knihovně.
pub(crate) struct Slot {
    /// `RRRR-MM/<ULID>.<přípona>`
    pub rel: String,
    pub path: PathBuf,
    /// Výchozí seed (náhodná část ULID).
    pub seed: u32,
    pub created_at: String,
}

impl Slot {
    pub fn new(dir: &Path, ext: &str) -> Result<Self, MediaError> {
        let id = ulid::Ulid::new();
        let now = chrono::Utc::now();
        let rel = format!("{}/{id}.{ext}", now.format("%Y-%m"));
        let path = dir.join(&rel);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)
                .map_err(|e| MediaError::Engine(format!("{}: {e}", d.display())))?;
        }
        Ok(Self {
            rel,
            path,
            seed: (id.random() & 0x7fff_ffff) as u32,
            created_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        })
    }

    /// Popis vedle souboru (`<jméno>.json`).
    pub fn describe(&self, meta: &impl Serialize) -> Result<(), MediaError> {
        let text = serde_json::to_string_pretty(meta).unwrap_or_default();
        std::fs::write(self.path.with_extension("json"), text)
            .map_err(|e| MediaError::Engine(e.to_string()))
    }
}

/// Spustí program a počká, až vznikne `out`. Při chybě nedodělaný soubor smaže a vrátí konec
/// výpisu. `progress` dostává (krok, celkem).
pub(crate) async fn run(
    exe: &Path,
    args: Vec<String>,
    timeout: Duration,
    out: &Path,
    progress: impl Fn(u32, u32) + Send,
) -> Result<(), MediaError> {
    let name = exe.file_stem().unwrap_or_default().to_string_lossy();
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000 | 0x0000_4000); // bez okna, nižší priorita
    let mut child = cmd
        .spawn()
        .map_err(|e| MediaError::Engine(format!("{}: {e}", exe.display())))?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let wait = async {
        let r = tokio::time::timeout(timeout, child.wait()).await;
        if r.is_err() {
            // bez zastavení by čtení výstupu čekalo dál
            let _ = child.kill().await;
        }
        r
    };
    let (status, stdout, stderr) = tokio::join!(
        wait,
        read_output(stdout, &progress),
        read_output(stderr, &progress),
    );
    let why = match status {
        Ok(Ok(s)) if s.success() && out.is_file() => return Ok(()),
        Ok(Ok(s)) => format!("{name} skončil s chybou ({s})"),
        Ok(Err(e)) => e.to_string(),
        Err(_) => format!("nedoběhlo za {} s", timeout.as_secs()),
    };
    let _ = std::fs::remove_file(out);
    let log = [stderr.as_str(), stdout.as_str()].join("\n");
    Err(MediaError::Engine(format!(
        "{why}\n{}",
        last_lines(&log, 6)
    )))
}

/// Čte výstup až do konce: hlásí průběh a vrátí posledních pár KB.
async fn read_output(
    pipe: Option<impl tokio::io::AsyncRead + Unpin>,
    progress: &(impl Fn(u32, u32) + Send),
) -> String {
    let mut tail = String::new();
    let Some(pipe) = pipe else { return tail };
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    loop {
        // sd-cli přepisuje řádek průběhu přes \r, proto po kouscích
        buf.clear();
        let n = match reader.fill_buf().await {
            Ok([]) | Err(_) => break,
            Ok(b) => b.len(),
        };
        buf.resize(n, 0);
        if reader.read_exact(&mut buf).await.is_err() {
            break;
        }
        let chunk = String::from_utf8_lossy(&buf);
        for piece in chunk.split(['\r', '\n']) {
            if let Some((a, b)) = parse_progress(piece) {
                progress(a, b);
            }
        }
        tail.push_str(&chunk);
        if tail.len() > 16_000 {
            let mut cut = tail.len() - 8_000;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }
    tail
}

/// `|====>   | 3/4 - 1.23s/it` → (3, 4).
fn parse_progress(line: &str) -> Option<(u32, u32)> {
    let rest = line.trim().strip_prefix('|')?;
    let (_, counts) = rest.split_once('|')?;
    let (done, total) = counts.trim().split_once('/')?;
    let total: String = total.chars().take_while(char::is_ascii_digit).collect();
    // načítání vah má stejný pruh a stovky kroků
    let unit = counts.contains("it");
    let (done, total) = (done.trim().parse().ok()?, total.parse().ok()?);
    (unit && total > 0 && total <= 100 && done <= total).then_some((done, total))
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('|'))
        .collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines() {
        assert_eq!(
            parse_progress("  |=====>    | 3/4 - 1.20s/it"),
            Some((3, 4))
        );
        assert_eq!(
            parse_progress("  |=====>    | 300/800 - 1.20GB/s"),
            None,
            "načítání vah"
        );
        assert_eq!(parse_progress("[INFO] 3/4"), None);
    }
}
