//! Dokumenty (PDF, Word, Excel, PowerPoint) jako Markdown. Převádí pomocný program `golem-doc`
//! v samostatném procesu: cizí soubor nesmí shodit ani zdržet démona.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Co `golem-doc` napíše místo textu strany, která žádný nemá.
pub const NO_TEXT: &str = "(bez textu – nejspíš sken nebo obrázek)";

const TIMEOUT: Duration = Duration::from_secs(60);
/// Text dokumentu nejvýš 20 MB.
const MAX_TEXT: u64 = 20 << 20;

#[derive(Debug, Clone)]
pub struct DocReader {
    pub exe: PathBuf,
    pub pdfium: PathBuf,
}

/// Dokument podle přípony.
pub fn is_document(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    [
        "pdf", "docx", "docm", "pptx", "pptm", "xlsx", "xlsm", "xlsb", "xls", "ods",
    ]
    .contains(&ext.as_str())
}

pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

impl DocReader {
    /// Program leží vedle běžícího `golem` / `golem-daemon`.
    pub fn beside_exe(pdfium: PathBuf) -> Option<Self> {
        let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let exe = dir.join(if cfg!(windows) {
            "golem-doc.exe"
        } else {
            "golem-doc"
        });
        exe.is_file().then_some(Self { exe, pdfium })
    }

    fn command(&self, file: &Path) -> Command {
        let mut c = Command::new(&self.exe);
        c.arg(file).arg("--pdfium").arg(&self.pdfium);
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // bez okna konzole
        c
    }

    fn run(mut c: Command) -> Result<String, String> {
        let mut child = c
            .spawn()
            .map_err(|e| format!("čtečka dokumentů se nespustila: {e}"))?;
        let read = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = vec![];
                if let Some(r) = r {
                    let _ = r.take(MAX_TEXT).read_to_end(&mut buf);
                }
                // na limitu se roura zavře a čtečka skončí chybou zápisu; text do limitu platí
                (
                    String::from_utf8_lossy(&buf).into_owned(),
                    buf.len() as u64 >= MAX_TEXT,
                )
            })
        };
        let out = read(child.stdout.take().map(|s| Box::new(s) as _));
        let err = read(child.stderr.take().map(|s| Box::new(s) as _));
        let end = Instant::now() + TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "čtení dokumentu trvalo déle než {} s",
                        TIMEOUT.as_secs()
                    ));
                }
            }
        };
        let ((out, full), (err, _)) = (
            out.join().unwrap_or_default(),
            err.join().unwrap_or_default(),
        );
        match status.success() || full {
            true => Ok(out),
            false if err.trim().is_empty() => {
                Err("dokument se nepodařilo přečíst (poškozený soubor?)".into())
            }
            false => Err(err.trim().to_string()),
        }
    }

    /// Celý dokument jako Markdown (blokuje; z async kódu volat přes `spawn_blocking`).
    pub fn text(&self, file: &Path) -> Result<String, String> {
        Self::run(self.command(file))
    }

    /// Strana PDF jako PNG a její popis.
    pub fn page(&self, file: &Path, number: u32) -> Result<(String, Vec<u8>), String> {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let png = std::env::temp_dir().join(format!("golem-strana-{}-{n}.png", std::process::id()));
        let mut c = self.command(file);
        c.arg("--page")
            .arg(number.to_string())
            .arg("--out")
            .arg(&png);
        let about = Self::run(c);
        let data = std::fs::read(&png);
        let _ = std::fs::remove_file(&png);
        Ok((about?, data.map_err(|e| e.to_string())?))
    }

    /// Dokument stažený z webu.
    pub fn text_of_bytes(&self, bytes: &[u8], ext: &str) -> Result<String, String> {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file =
            std::env::temp_dir().join(format!("golem-dokument-{}-{n}.{ext}", std::process::id()));
        std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
        let text = self.text(&file);
        let _ = std::fs::remove_file(&file);
        text
    }
}
