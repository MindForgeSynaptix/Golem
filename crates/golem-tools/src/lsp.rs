//! LSP klient a nástroje `lsp_diagnostics`, `lsp_symbols`, `lsp_definition` (docs/04 kap. 8):
//! diagnostiky, symboly, definice a reference od jazykových serverů (rust-analyzer, pyright,
//! typescript-language-server, gopls, clangd …). Server se spustí při prvním použití pro daný
//! projekt (stdio, Job Object – skončí s GOLEMem) a použije se jen ten, který je nainstalovaný.
//!
//! Bezpečnost: nástroje `lsp_*` povoluje policy jako čtení projektu (`read-project`), proto
//! server **nesmí spouštět kód projektu** – u rust-analyzeru jsou ve výchozím stavu vypnuté
//! build skripty, procedurální makra i `cargo check` (`[lsp] allow_build = true` je zapne; pak
//! by build skripty běžely bez schválení, jako by agent spustil `cargo check` v shellu).
//!
//! Po úspěšném `edit`/`write` (obal [`with_diagnostics`]) se soubor pošle běžícímu serveru a
//! k výstupu se připojí nové chyby (jen chyby, nejvýš pár řádků; když server ještě neběží,
//! spustí se na pozadí a připojí se až příště).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, oneshot};

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};

const MAX_DIAGNOSTICS: usize = 60;
const MAX_LOCATIONS: usize = 40;
const MAX_SYMBOLS: usize = 300;

/// Jeden jazykový server.
#[derive(Debug, Clone)]
pub struct LspServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Přípony souborů bez tečky (`rs`, `py` …).
    pub extensions: Vec<String>,
    /// `languageId` pro `didOpen` podle přípony (jinak první hodnota).
    pub language_ids: Vec<(String, String)>,
    /// Soubory, podle kterých se pozná kořen projektu pro `workspace/symbol` bez cesty.
    pub root_markers: Vec<String>,
    /// `initializationOptions` a odpověď na `workspace/configuration`.
    pub settings: Value,
    /// Sekce nastavení pro `workspace/configuration` (např. `rust-analyzer`).
    pub section: Option<String>,
}

impl LspServerConfig {
    fn language_id(&self, ext: &str) -> String {
        self.language_ids
            .iter()
            .find(|(e, _)| e == ext)
            .or_else(|| self.language_ids.first())
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| ext.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct LspConfig {
    pub servers: Vec<LspServerConfig>,
    /// Smí server spouštět kód projektu (build skripty, proc-makra, `cargo check`)?
    pub allow_build: bool,
    /// Jak dlouho čekat, než server dokončí úvodní indexaci.
    pub startup_timeout_s: u64,
    pub request_timeout_s: u64,
    /// Připojovat chyby po `edit`/`write`.
    pub after_edit: bool,
    pub after_edit_wait_ms: u64,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            servers: default_servers(false),
            allow_build: false,
            startup_timeout_s: 120,
            request_timeout_s: 30,
            after_edit: true,
            after_edit_wait_ms: 3000,
        }
    }
}

fn ids(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(e, l)| (e.to_string(), l.to_string()))
        .collect()
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Vestavěné servery (použijí se jen nainstalované).
pub fn default_servers(allow_build: bool) -> Vec<LspServerConfig> {
    vec![
        LspServerConfig {
            name: "rust-analyzer".into(),
            command: "rust-analyzer".into(),
            args: vec![],
            extensions: strs(&["rs"]),
            language_ids: ids(&[("rs", "rust")]),
            root_markers: strs(&["Cargo.toml"]),
            settings: json!({
                "cargo": {"buildScripts": {"enable": allow_build}},
                "procMacro": {"enable": allow_build},
                "checkOnSave": allow_build,
                "diagnostics": {"disabled": if allow_build { json!([]) } else {
                    json!(["unresolved-proc-macro", "proc-macro-disabled", "unresolved-macro-call"])
                }},
            }),
            section: Some("rust-analyzer".into()),
        },
        LspServerConfig {
            name: "pyright".into(),
            command: "pyright-langserver".into(),
            args: strs(&["--stdio"]),
            extensions: strs(&["py", "pyi"]),
            language_ids: ids(&[("py", "python"), ("pyi", "python")]),
            root_markers: strs(&[
                "pyproject.toml",
                "setup.py",
                "requirements.txt",
                "pyrightconfig.json",
            ]),
            settings: json!({"python": {"analysis": {"diagnosticMode": "openFilesOnly"}}}),
            section: None,
        },
        LspServerConfig {
            name: "typescript".into(),
            command: "typescript-language-server".into(),
            args: strs(&["--stdio"]),
            extensions: strs(&["ts", "tsx", "js", "jsx", "mjs", "cjs"]),
            language_ids: ids(&[
                ("ts", "typescript"),
                ("tsx", "typescriptreact"),
                ("js", "javascript"),
                ("jsx", "javascriptreact"),
                ("mjs", "javascript"),
                ("cjs", "javascript"),
            ]),
            root_markers: strs(&["package.json", "tsconfig.json", "jsconfig.json"]),
            settings: json!({}),
            section: None,
        },
        LspServerConfig {
            name: "gopls".into(),
            command: "gopls".into(),
            args: vec![],
            extensions: strs(&["go"]),
            language_ids: ids(&[("go", "go")]),
            root_markers: strs(&["go.mod"]),
            settings: json!({}),
            section: None,
        },
        LspServerConfig {
            name: "clangd".into(),
            command: "clangd".into(),
            args: vec![],
            extensions: strs(&["c", "h", "cpp", "hpp", "cc", "cxx"]),
            language_ids: ids(&[
                ("c", "c"),
                ("h", "c"),
                ("cpp", "cpp"),
                ("hpp", "cpp"),
                ("cc", "cpp"),
                ("cxx", "cpp"),
            ]),
            root_markers: strs(&["compile_commands.json", "CMakeLists.txt"]),
            settings: json!({}),
            section: None,
        },
    ]
}

/// Příkaz → spustitelný soubor přes PATH (+ PATHEXT na Windows); `None` = není nainstalovaný.
pub fn resolve_command(cmd: &str) -> Option<PathBuf> {
    let p = Path::new(cmd);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| e.to_ascii_lowercase())
            .chain([String::new()])
            .collect()
    } else {
        vec![String::new()]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    // rustup instaluje rust-analyzer do ~/.cargo/bin, které nemusí být v PATH GOLEMu.
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        dirs.push(PathBuf::from(home).join(".cargo").join("bin"));
    }
    for dir in dirs {
        for ext in &exts {
            let cand = dir.join(format!("{cmd}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn path_to_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
    url::Url::from_file_path(clean)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file:///{}", clean.replace('\\', "/")))
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    url::Url::parse(uri).ok()?.to_file_path().ok()
}

// ---------------------------------------------------------------------------------------------
// klient jednoho serveru
// ---------------------------------------------------------------------------------------------

type Pending = Arc<std::sync::Mutex<HashMap<i64, oneshot::Sender<Result<Value, Value>>>>>;

#[derive(Default)]
struct ServerState {
    /// Diagnostiky z `publishDiagnostics` podle URI (+ pořadí přijetí).
    diagnostics: HashMap<String, (u64, Vec<Value>)>,
    publish_seq: u64,
    progress: HashSet<String>,
    /// `experimental/serverStatus` (rust-analyzer): `Some(true)` = hotovo.
    quiescent: Option<bool>,
    /// Kdy se `quiescent` naposledy změnilo; server ho při načítání projektu přepíná.
    quiescent_at: Option<Instant>,
    /// Potíž, kterou server sám hlásí (`health` jiné než `ok`): výsledky pak nejsou úplné.
    trouble: Option<String>,
    last_event: Option<Instant>,
    exited: bool,
}

struct OpenDoc {
    version: i64,
    text: String,
}

pub struct LspClient {
    pub server: LspServerConfig,
    tx: tokio::sync::mpsc::UnboundedSender<Value>,
    pending: Pending,
    next_id: AtomicI64,
    state: Arc<std::sync::Mutex<ServerState>>,
    open: Mutex<HashMap<String, OpenDoc>>,
    capabilities: Value,
    utf8: bool,
    stderr_tail: Arc<std::sync::Mutex<Vec<String>>>,
    _child: std::sync::Mutex<Box<dyn process_wrap::tokio::ChildWrapper>>,
    started: Instant,
    /// Projekt je načtený. rust-analyzer se umí ohlásit jako hotový dřív, než projekt načte,
    /// a do té doby by u každého souboru hlásil „bez chyb“.
    loaded: AtomicBool,
}

fn write_frame(v: &Value) -> Vec<u8> {
    let body = v.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

impl LspClient {
    async fn start(
        server: LspServerConfig,
        exe: PathBuf,
        root: &Path,
        request_timeout: Duration,
    ) -> Result<Arc<Self>, String> {
        let mut cmd = tokio::process::Command::new(&exe);
        cmd.args(&server.args)
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(test)]
        cmd.env("RA_LOG", "rust_analyzer=info,project_model=info");
        let mut wrap = process_wrap::tokio::CommandWrap::from(cmd);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            wrap.wrap(process_wrap::tokio::CreationFlags(CREATE_NO_WINDOW));
            wrap.wrap(process_wrap::tokio::JobObject);
        }
        wrap.wrap(process_wrap::tokio::KillOnDrop);
        let mut child = wrap
            .spawn()
            .map_err(|e| format!("{} nejde spustit: {e}", exe.display()))?;
        let mut stdin = child.stdin().take().ok_or("chybí stdin serveru")?;
        let stdout = child.stdout().take().ok_or("chybí stdout serveru")?;
        let stderr = child.stderr().take().ok_or("chybí stderr serveru")?;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if stdin.write_all(&write_frame(&msg)).await.is_err() {
                    break;
                }
                let _ = stdin.flush().await;
            }
        });
        let stderr_tail = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(mut t) = tail.lock() {
                        t.push(line);
                        let n = t.len();
                        if n > 40 {
                            t.drain(..n - 40);
                        }
                    }
                }
            });
        }
        let pending: Pending = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let state = Arc::new(std::sync::Mutex::new(ServerState::default()));
        {
            let (pending, state, tx, server) =
                (pending.clone(), state.clone(), tx.clone(), server.clone());
            let root_uri = path_to_uri(root);
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stdout);
                loop {
                    let mut len = None;
                    loop {
                        let mut line = String::new();
                        match reader.read_line(&mut line).await {
                            Ok(0) | Err(_) => {
                                if let Ok(mut s) = state.lock() {
                                    s.exited = true;
                                }
                                return;
                            }
                            Ok(_) => {}
                        }
                        let line = line.trim();
                        if line.is_empty() {
                            break;
                        }
                        if let Some(v) = line
                            .split_once(':')
                            .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        {
                            len = v.1.trim().parse::<usize>().ok();
                        }
                    }
                    let Some(len) = len else { continue };
                    let mut body = vec![0u8; len];
                    if reader.read_exact(&mut body).await.is_err() {
                        if let Ok(mut s) = state.lock() {
                            s.exited = true;
                        }
                        return;
                    }
                    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
                        continue;
                    };
                    handle_message(&msg, &pending, &state, &tx, &server, &root_uri);
                }
            });
        }

        let client = Arc::new(Self {
            server: server.clone(),
            tx,
            pending,
            next_id: AtomicI64::new(1),
            state,
            open: Mutex::new(HashMap::new()),
            capabilities: Value::Null,
            utf8: false,
            stderr_tail,
            _child: std::sync::Mutex::new(child),
            started: Instant::now(),
            loaded: AtomicBool::new(
                server.name != "rust-analyzer" || !root.join("Cargo.toml").is_file(),
            ),
        });
        let root_uri = path_to_uri(root);
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "project".into());
        let init = client
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "clientInfo": {"name": "golem", "version": env!("CARGO_PKG_VERSION")},
                    "rootUri": root_uri,
                    "rootPath": root.to_string_lossy(),
                    "workspaceFolders": [{"uri": root_uri, "name": name}],
                    "initializationOptions": server.settings,
                    "capabilities": {
                        "general": {"positionEncodings": ["utf-8", "utf-16"]},
                        "workspace": {"configuration": true, "workspaceFolders": true,
                                       "symbol": {"dynamicRegistration": false}},
                        "textDocument": {
                            "synchronization": {"didSave": true, "dynamicRegistration": false},
                            "publishDiagnostics": {"relatedInformation": false, "versionSupport": true},
                            "diagnostic": {"dynamicRegistration": false},
                            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                            "definition": {"linkSupport": false},
                            "references": {},
                        },
                        "window": {"workDoneProgress": true},
                        "experimental": {"serverStatusNotification": true},
                    },
                }),
                request_timeout.max(Duration::from_secs(60)),
            )
            .await
            .map_err(|e| format!("{}: initialize: {e}{}", server.name, client.stderr_note()))?;
        client.notify("initialized", json!({}));
        let capabilities = init["capabilities"].clone();
        let utf8 = capabilities["positionEncoding"].as_str() == Some("utf-8");
        // Arc je zatím jen náš – doplníme schopnosti serveru.
        let mut client = Arc::try_unwrap(client).map_err(|_| "interní chyba LSP klienta")?;
        client.capabilities = capabilities;
        client.utf8 = utf8;
        Ok(Arc::new(client))
    }

    fn stderr_note(&self) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .map(|t| t.join("\n"))
            .unwrap_or_default();
        if tail.trim().is_empty() {
            String::new()
        } else {
            let t: String = tail
                .chars()
                .rev()
                .take(800)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("\nstderr serveru:\n{t}")
        }
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = self
            .tx
            .send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut p) = self.pending.lock() {
            p.insert(id, tx);
        }
        self.tx
            .send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .map_err(|_| "server neběží".to_string())?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(format!(
                "{} ({})",
                e["message"].as_str().unwrap_or("chyba serveru"),
                e["code"]
            )),
            Ok(Err(_)) => Err("server skončil".into()),
            Err(_) => {
                if let Ok(mut p) = self.pending.lock() {
                    p.remove(&id);
                }
                self.notify("$/cancelRequest", json!({"id": id}));
                Err(format!("server neodpověděl do {} s", timeout.as_secs()))
            }
        }
    }

    /// Požadavek s opakováním, dokud server indexuje (`ContentModified`/`ServerCancelled`).
    async fn request_retry(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self
                .request(method, params.clone(), left.max(Duration::from_secs(1)))
                .await
            {
                Err(e)
                    if (e.contains("-32801") || e.contains("-32802"))
                        && Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                other => return other,
            }
        }
    }

    fn exited(&self) -> bool {
        self.state.lock().map(|s| s.exited).unwrap_or(true)
    }

    /// Počká, až server dokončí indexaci (rust-analyzer `quiescent`, jinak bez běžícího
    /// `$/progress` aspoň 700 ms). Vrací `false` při vypršení času.
    async fn wait_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut empty_since: Option<Instant> = None;
        let mut reloaded = false;
        loop {
            let ready = {
                let s = match self.state.lock() {
                    Ok(s) => s,
                    Err(_) => return false,
                };
                if s.exited {
                    return false;
                }
                match s.quiescent {
                    Some(q) => {
                        q && s
                            .quiescent_at
                            .is_none_or(|t| t.elapsed() > Duration::from_millis(500))
                    }
                    None => {
                        let since = s.last_event.unwrap_or(self.started).elapsed();
                        s.progress.is_empty() && since > Duration::from_millis(700)
                    }
                }
            };
            if ready {
                if self.loaded.load(Ordering::Relaxed)
                    || self.trouble().is_some()
                    || self.has_workspace().await
                {
                    self.loaded.store(true, Ordering::Relaxed);
                    return true;
                }
                // hotový, ale bez projektu: chvíli počkat, pak si o načtení jednou říct
                let since = *empty_since.get_or_insert_with(Instant::now);
                if !reloaded && since.elapsed() > Duration::from_secs(3) {
                    reloaded = true;
                    let _ = self
                        .request(
                            "rust-analyzer/reloadWorkspace",
                            Value::Null,
                            Duration::from_secs(10),
                        )
                        .await;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Pošle serveru aktuální obsah souboru (`didOpen`, nebo `didChange` + `didSave`).
    async fn sync(&self, path: &Path) -> Result<String, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let uri = path_to_uri(path);
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let mut open = self.open.lock().await;
        match open.get_mut(&uri) {
            None => {
                self.notify(
                    "textDocument/didOpen",
                    json!({"textDocument": {"uri": uri, "languageId": self.server.language_id(&ext),
                           "version": 1, "text": text}}),
                );
                open.insert(uri.clone(), OpenDoc { version: 1, text });
            }
            Some(doc) if doc.text != text => {
                doc.version += 1;
                doc.text = text.clone();
                self.notify(
                    "textDocument/didChange",
                    json!({"textDocument": {"uri": uri, "version": doc.version},
                           "contentChanges": [{"text": text}]}),
                );
                self.notify(
                    "textDocument/didSave",
                    json!({"textDocument": {"uri": uri}}),
                );
            }
            Some(_) => {}
        }
        Ok(uri)
    }

    /// Má rust-analyzer načtený nějaký projekt? Když neodpoví, bere se, že ano.
    async fn has_workspace(&self) -> bool {
        self.request(
            "rust-analyzer/analyzerStatus",
            json!({}),
            Duration::from_secs(5),
        )
        .await
        .ok()
        .and_then(|v| v.as_str().map(|t| !t.starts_with("No workspaces")))
        .unwrap_or(true)
    }

    fn trouble(&self) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.trouble.clone())
    }

    fn publish_seq(&self) -> u64 {
        self.state.lock().map(|s| s.publish_seq).unwrap_or(0)
    }

    /// Diagnostiky souboru: pull (`textDocument/diagnostic`), když ho server umí, jinak počká
    /// na `publishDiagnostics` po synchronizaci (nejvýš `wait`).
    async fn diagnostics(&self, path: &Path, wait: Duration) -> Result<Vec<Value>, String> {
        let before = self.publish_seq();
        let uri = self.sync(path).await?;
        if !self.capabilities["diagnosticProvider"].is_null() {
            let r = self
                .request_retry(
                    "textDocument/diagnostic",
                    json!({"textDocument": {"uri": uri}}),
                    wait,
                )
                .await?;
            return Ok(r["items"].as_array().cloned().unwrap_or_default());
        }
        let deadline = Instant::now() + wait;
        let mut got_at: Option<Instant> = None;
        loop {
            let (seq, items) = self
                .state
                .lock()
                .ok()
                .and_then(|s| s.diagnostics.get(&uri).cloned())
                .unwrap_or((0, vec![]));
            if seq > before && got_at.is_none() {
                got_at = Some(Instant::now());
            }
            // Po první zprávě chvíli počkáme na další (servery posílají diagnostiky po částech).
            if got_at.is_some_and(|t| t.elapsed() > Duration::from_millis(600))
                || Instant::now() >= deadline
            {
                return Ok(items);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Pozice (řádek od 0, sloupec v kódování serveru) prvního výskytu `symbol` na řádku.
    fn position(&self, text: &str, line: usize, symbol: &str) -> Result<Value, String> {
        let l = text
            .lines()
            .nth(line)
            .ok_or_else(|| format!("soubor nemá řádek {}", line + 1))?;
        let is_ident = |c: char| c.is_alphanumeric() || c == '_';
        let mut idx = None;
        for (i, _) in l.match_indices(symbol) {
            let before_ok = l[..i].chars().last().is_none_or(|c| !is_ident(c));
            let after_ok = l[i + symbol.len()..]
                .chars()
                .next()
                .is_none_or(|c| !is_ident(c));
            if before_ok && after_ok {
                idx = Some(i);
                break;
            }
        }
        let i = idx
            .or_else(|| l.find(symbol))
            .ok_or_else(|| format!("na řádku {} není {symbol:?}: {}", line + 1, l.trim()))?;
        let character = if self.utf8 {
            i
        } else {
            l[..i].encode_utf16().count()
        };
        Ok(json!({"line": line, "character": character}))
    }
}

fn handle_message(
    msg: &Value,
    pending: &Pending,
    state: &Arc<std::sync::Mutex<ServerState>>,
    tx: &tokio::sync::mpsc::UnboundedSender<Value>,
    server: &LspServerConfig,
    root_uri: &str,
) {
    let method = msg["method"].as_str();
    let id = msg.get("id").cloned();
    match (method, id) {
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            if let Some(tx) = pending.lock().ok().and_then(|mut p| p.remove(&id)) {
                let r = match msg.get("error") {
                    Some(e) if !e.is_null() => Err(e.clone()),
                    _ => Ok(msg["result"].clone()),
                };
                let _ = tx.send(r);
            }
        }
        (Some(m), Some(id)) => {
            // požadavek serveru na klienta
            let result = match m {
                "workspace/configuration" => {
                    let items = msg["params"]["items"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let out: Vec<Value> = items
                        .iter()
                        .map(|it| match (it["section"].as_str(), &server.section) {
                            (Some(s), Some(own)) if s == own => server.settings.clone(),
                            (Some(s), _) => s
                                .split('.')
                                .try_fold(&server.settings, |v, k| v.get(k))
                                .cloned()
                                .unwrap_or(Value::Null),
                            (None, _) => server.settings.clone(),
                        })
                        .collect();
                    Some(json!(out))
                }
                "workspace/workspaceFolders" => Some(json!([{"uri": root_uri, "name": "project"}])),
                "window/workDoneProgress/create"
                | "client/registerCapability"
                | "client/unregisterCapability"
                | "window/showMessageRequest"
                | "workspace/diagnostic/refresh"
                | "workspace/semanticTokens/refresh"
                | "workspace/inlayHint/refresh"
                | "workspace/codeLens/refresh" => Some(Value::Null),
                _ => None,
            };
            let reply = match result {
                Some(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                None => json!({"jsonrpc": "2.0", "id": id,
                               "error": {"code": -32601, "message": "nepodporováno"}}),
            };
            let _ = tx.send(reply);
        }
        (Some(m), None) => {
            let Ok(mut s) = state.lock() else { return };
            s.last_event = Some(Instant::now());
            match m {
                "textDocument/publishDiagnostics" => {
                    let uri = msg["params"]["uri"].as_str().unwrap_or("").to_string();
                    let items = msg["params"]["diagnostics"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    s.publish_seq += 1;
                    let seq = s.publish_seq;
                    s.diagnostics.insert(uri, (seq, items));
                }
                "$/progress" => {
                    let token = msg["params"]["token"].to_string();
                    match msg["params"]["value"]["kind"].as_str() {
                        Some("begin") => {
                            s.progress.insert(token);
                        }
                        Some("end") => {
                            s.progress.remove(&token);
                        }
                        _ => {}
                    }
                }
                "experimental/serverStatus" => {
                    let q = msg["params"]["quiescent"].as_bool();
                    if s.quiescent != q {
                        s.quiescent = q;
                        s.quiescent_at = Some(Instant::now());
                    }
                    s.trouble = match msg["params"]["health"].as_str() {
                        Some("ok") | None => None,
                        Some(h) => Some(
                            msg["params"]["message"]
                                .as_str()
                                .unwrap_or(h)
                                .chars()
                                .take(600)
                                .collect(),
                        ),
                    };
                }
                _ => {}
            }
        }
        (None, None) => {}
    }
}

// ---------------------------------------------------------------------------------------------
// správa serverů projektu
// ---------------------------------------------------------------------------------------------

/// Jazykové servery jednoho projektu (spouštějí se líně, sdílejí je všechny nástroje `lsp_*`).
pub struct LspHub {
    pub project_root: PathBuf,
    cfg: LspConfig,
    /// Nainstalované servery (konfigurace + cesta k programu).
    available: Vec<(LspServerConfig, PathBuf)>,
    clients: Mutex<HashMap<String, Arc<LspClient>>>,
    /// Chyby spuštění (aby se server nespouštěl pořád dokola).
    failed: std::sync::Mutex<HashMap<String, String>>,
    /// Chyby souboru po poslední změně (zpráva → počet): po další změně se hlásí jen nové.
    last_errors: std::sync::Mutex<HashMap<PathBuf, HashMap<String, usize>>>,
}

impl LspHub {
    pub fn new(project_root: &Path, cfg: LspConfig) -> Arc<Self> {
        let available = cfg
            .servers
            .iter()
            .filter_map(|s| resolve_command(&s.command).map(|p| (s.clone(), p)))
            .collect();
        Arc::new(Self {
            project_root: crate::normalize_path(project_root),
            cfg,
            available,
            clients: Mutex::new(HashMap::new()),
            failed: std::sync::Mutex::new(HashMap::new()),
            last_errors: std::sync::Mutex::new(HashMap::new()),
        })
    }

    /// Jména nainstalovaných serverů.
    pub fn available(&self) -> Vec<String> {
        self.available.iter().map(|(s, _)| s.name.clone()).collect()
    }

    /// Hodí se některý nainstalovaný server pro tento projekt? (soubor kořene projektu, nebo
    /// zdrojáky s jeho příponou v kořeni či první úrovni složek)
    pub fn relevant(&self) -> bool {
        let root = &self.project_root;
        if self
            .available
            .iter()
            .any(|(s, _)| s.root_markers.iter().any(|m| root.join(m).exists()))
        {
            return true;
        }
        let mut exts = HashSet::new();
        let mut seen = 0;
        let mut dirs = vec![root.clone()];
        let mut depth = 0;
        while depth < 2 && !dirs.is_empty() {
            let mut next = vec![];
            for d in dirs {
                let Ok(rd) = std::fs::read_dir(&d) else {
                    continue;
                };
                for e in rd.flatten().take(300) {
                    seen += 1;
                    let p = e.path();
                    let name = e.file_name().to_string_lossy().to_string();
                    if p.is_dir() {
                        if !name.starts_with('.')
                            && !matches!(name.as_str(), "target" | "node_modules" | "venv")
                        {
                            next.push(p);
                        }
                    } else if let Some(x) = p.extension() {
                        exts.insert(x.to_string_lossy().to_lowercase());
                    }
                }
                if seen > 2000 {
                    break;
                }
            }
            dirs = next;
            depth += 1;
        }
        self.available
            .iter()
            .any(|(s, _)| s.extensions.iter().any(|e| exts.contains(e)))
    }

    fn server_for(&self, path: &Path) -> Option<&(LspServerConfig, PathBuf)> {
        let ext = path.extension()?.to_string_lossy().to_lowercase();
        self.available
            .iter()
            .find(|(s, _)| s.extensions.contains(&ext))
    }

    /// Server pro `workspace/symbol` bez cesty: běžící, jinak podle souborů v kořeni projektu.
    async fn default_server(&self) -> Option<String> {
        if let Some(name) = self.clients.lock().await.keys().next().cloned() {
            return Some(name);
        }
        self.available
            .iter()
            .find(|(s, _)| {
                s.root_markers
                    .iter()
                    .any(|m| self.project_root.join(m).exists())
            })
            .map(|(s, _)| s.name.clone())
    }

    async fn running(&self, name: &str) -> Option<Arc<LspClient>> {
        let c = self.clients.lock().await.get(name).cloned()?;
        (!c.exited()).then_some(c)
    }

    /// Klient serveru (spustí ho a počká na indexaci).
    async fn client(&self, name: &str) -> Result<Arc<LspClient>, String> {
        let mut clients = self.clients.lock().await;
        if let Some(c) = clients.get(name)
            && !c.exited()
        {
            return Ok(c.clone());
        }
        if let Some(e) = self.failed.lock().ok().and_then(|f| f.get(name).cloned()) {
            return Err(e);
        }
        let (server, exe) = self
            .available
            .iter()
            .find(|(s, _)| s.name == name)
            .cloned()
            .ok_or_else(|| format!("server {name} není nainstalovaný"))?;
        let started =
            LspClient::start(server, exe, &self.project_root, self.request_timeout()).await;
        match started {
            Ok(c) => {
                clients.insert(name.to_string(), c.clone());
                drop(clients);
                c.wait_ready(Duration::from_secs(self.cfg.startup_timeout_s))
                    .await;
                Ok(c)
            }
            Err(e) => {
                if let Ok(mut f) = self.failed.lock() {
                    f.insert(name.to_string(), e.clone());
                }
                Err(e)
            }
        }
    }

    fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.cfg.request_timeout_s.max(1))
    }

    fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.project_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
    }

    async fn client_for(&self, path: &Path) -> Result<Arc<LspClient>, ToolError> {
        let name = self
            .server_for(path)
            .map(|(s, _)| s.name.clone())
            .ok_or_else(|| {
                ToolError::Failed(format!(
                    "pro {} není nainstalovaný jazykový server (nainstalované: {})",
                    self.rel(path),
                    if self.available.is_empty() {
                        "žádný".into()
                    } else {
                        self.available().join(", ")
                    }
                ))
            })?;
        self.client(&name).await.map_err(ToolError::Failed)
    }

    /// Chyby, které po minulé změně souboru nebyly (podle textu zprávy, bez čísla řádku – ten se
    /// úpravou posouvá); zapamatuje si nový stav.
    fn new_errors<'a>(&self, path: &Path, errors: &[&'a Value]) -> Vec<&'a Value> {
        let key = |d: &Value| d["message"].as_str().unwrap_or("").trim().to_string();
        let mut now: HashMap<String, usize> = HashMap::new();
        for d in errors {
            *now.entry(key(d)).or_insert(0) += 1;
        }
        let Ok(mut last) = self.last_errors.lock() else {
            return errors.to_vec();
        };
        let mut before = last.insert(path.to_path_buf(), now).unwrap_or_default();
        errors
            .iter()
            .filter(|d| match before.get_mut(&key(d)) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    false
                }
                _ => true,
            })
            .copied()
            .collect()
    }

    /// Chyby po editaci souboru (jen běžící server; jinak ho nastartuje na pozadí).
    pub async fn errors_after_edit(self: &Arc<Self>, path: &Path) -> Option<String> {
        if !self.cfg.after_edit {
            return None;
        }
        let name = self.server_for(path)?.0.name.clone();
        let Some(client) = self.running(&name).await else {
            let hub = self.clone();
            tokio::spawn(async move {
                let _ = hub.client(&name).await;
            });
            return None;
        };
        let wait = Duration::from_millis(self.cfg.after_edit_wait_ms);
        if !client.wait_ready(wait).await {
            return None;
        }
        let diags = client.diagnostics(path, wait).await.ok()?;
        let all: Vec<&Value> = diags
            .iter()
            .filter(|d| d["severity"].as_i64() == Some(1))
            .collect();
        let errors = self.new_errors(path, &all);
        if errors.is_empty() {
            return (!all.is_empty()).then(|| {
                format!(
                    "\n\nLSP ({}): žádná nová chyba; {} dřívějších v {} přetrvává (lsp_diagnostics).",
                    client.server.name,
                    all.len(),
                    self.rel(path)
                )
            });
        }
        let mut out = format!(
            "\n\nLSP ({}): {} nových chyb v {} po této změně{}:",
            client.server.name,
            errors.len(),
            self.rel(path),
            if all.len() > errors.len() {
                format!(" (celkem {})", all.len())
            } else {
                String::new()
            }
        );
        for d in errors.iter().take(8) {
            out.push_str(&format!("\n  {}", format_diag(&self.rel(path), d)));
        }
        if errors.len() > 8 {
            out.push_str(&format!(
                "\n  … a dalších {} (lsp_diagnostics)",
                errors.len() - 8
            ));
        }
        Some(out)
    }
}

fn severity(d: &Value) -> &'static str {
    match d["severity"].as_i64() {
        Some(1) => "chyba",
        Some(2) => "varování",
        Some(3) => "info",
        Some(4) => "tip",
        _ => "chyba",
    }
}

fn format_diag(rel: &str, d: &Value) -> String {
    let line = d["range"]["start"]["line"].as_i64().unwrap_or(0) + 1;
    let col = d["range"]["start"]["character"].as_i64().unwrap_or(0) + 1;
    let code = match &d["code"] {
        Value::String(s) => format!("[{s}] "),
        Value::Number(n) => format!("[{n}] "),
        _ => String::new(),
    };
    let msg = d["message"].as_str().unwrap_or("").replace('\n', " ");
    format!("{rel}:{line}:{col}: {} {code}{msg}", severity(d))
}

fn symbol_kind(k: i64) -> &'static str {
    match k {
        1 => "soubor",
        2 => "modul",
        3 => "namespace",
        4 => "balíček",
        5 => "třída",
        6 => "metoda",
        7 => "vlastnost",
        8 => "pole",
        9 => "konstruktor",
        10 => "enum",
        11 => "rozhraní",
        12 => "funkce",
        13 => "proměnná",
        14 => "konstanta",
        22 => "varianta",
        23 => "struct",
        24 => "událost",
        25 => "operátor",
        26 => "typový parametr",
        _ => "symbol",
    }
}

fn push_symbols(out: &mut Vec<String>, syms: &[Value], depth: usize) {
    for s in syms {
        if out.len() >= MAX_SYMBOLS {
            return;
        }
        let range = if s["selectionRange"].is_object() {
            &s["selectionRange"]
        } else {
            &s["location"]["range"]
        };
        let line = range["start"]["line"].as_i64().unwrap_or(0) + 1;
        let detail = s["detail"]
            .as_str()
            .filter(|d| !d.is_empty() && d.len() < 120);
        out.push(format!(
            "{}{} {}{} (ř. {line})",
            "  ".repeat(depth),
            symbol_kind(s["kind"].as_i64().unwrap_or(0)),
            s["name"].as_str().unwrap_or("?"),
            detail.map(|d| format!(": {d}")).unwrap_or_default()
        ));
        if let Some(children) = s["children"].as_array() {
            push_symbols(out, children, depth + 1);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// nástroje
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Kind {
    Diagnostics,
    Symbols,
    Definition,
}

pub struct LspTool {
    spec: ToolSpec,
    kind: Kind,
    hub: Arc<LspHub>,
}

#[derive(Deserialize)]
struct LspArgs {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    line: Option<usize>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    references: bool,
}

/// Nástroje `lsp_*` (prázdné, když není nainstalovaný žádný server).
pub fn lsp_tools(hub: Arc<LspHub>) -> Vec<Arc<dyn Tool>> {
    if hub.available.is_empty() || !hub.relevant() {
        return vec![];
    }
    let servers = hub.available().join(", ");
    let timeout = hub.cfg.startup_timeout_s + hub.cfg.request_timeout_s + 10;
    let mk = |name: &str, desc: String, schema: Value, kind| {
        Arc::new(LspTool {
            spec: ToolSpec {
                name: name.into(),
                description: desc,
                input_schema: schema,
                risk: Risk::Low,
                read_only: true,
                taints_context: false,
                core: false,
                timeout_s: timeout,
                gpu_lease: None,
            },
            kind,
            hub: hub.clone(),
        }) as Arc<dyn Tool>
    };
    vec![
        mk(
            "lsp_diagnostics",
            format!("Chyby a varování souboru od jazykového serveru ({servers}) bez kompilace."),
            json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
            Kind::Diagnostics,
        ),
        mk(
            "lsp_symbols",
            "Symboly souboru (path: funkce, typy, metody s řádky), nebo hledání symbolu v projektu \
             podle jména (query)."
                .into(),
            json!({"type": "object", "properties": {
                "path": {"type": "string"}, "query": {"type": "string"}
            }}),
            Kind::Symbols,
        ),
        mk(
            "lsp_definition",
            "Kde je definovaný symbol z daného řádku souboru (references=true: všechna použití)."
                .into(),
            json!({"type": "object", "properties": {
                "path": {"type": "string"},
                "line": {"type": "integer", "description": "řádek od 1"},
                "symbol": {"type": "string", "description": "jméno symbolu na tom řádku"},
                "references": {"type": "boolean"}
            }, "required": ["path", "line", "symbol"]}),
            Kind::Definition,
        ),
    ]
}

impl LspTool {
    fn file(&self, ctx: &ToolContext, path: Option<&str>) -> Result<PathBuf, ToolError> {
        let p = path
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("chybí path".into()))?;
        let full = ctx.resolve(p);
        if !full.is_file() {
            return Err(ToolError::Failed(format!(
                "{} není soubor",
                ctx.display(&full)
            )));
        }
        Ok(full)
    }

    fn location_line(&self, loc: &Value) -> Option<String> {
        let uri = loc["uri"].as_str().or_else(|| loc["targetUri"].as_str())?;
        let range = if loc["range"].is_object() {
            &loc["range"]
        } else {
            &loc["targetSelectionRange"]
        };
        let line = range["start"]["line"].as_u64()? as usize;
        let path = uri_to_path(uri)?;
        let text = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| t.lines().nth(line).map(|l| l.trim().to_string()))
            .unwrap_or_default();
        let text: String = text.chars().take(160).collect();
        Some(format!("{}:{}: {text}", self.hub.rel(&path), line + 1))
    }
}

#[async_trait]
impl Tool for LspTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: LspArgs = parse_args(args)?;
        let hub = &self.hub;
        let timeout = hub.request_timeout();
        let text = match self.kind {
            Kind::Diagnostics => {
                let path = self.file(ctx, a.path.as_deref())?;
                let client = hub.client_for(&path).await?;
                if !client.wait_ready(timeout).await {
                    return Err(ToolError::Failed(format!(
                        "{} stále indexuje projekt – zkus to za chvíli",
                        client.server.name
                    )));
                }
                let diags = client
                    .diagnostics(&path, Duration::from_secs(10).min(timeout))
                    .await
                    .map_err(ToolError::Failed)?;
                let rel = hub.rel(&path);
                let mut shown: Vec<&Value> = diags
                    .iter()
                    .filter(|d| d["severity"].as_i64().unwrap_or(1) <= 2)
                    .collect();
                shown.sort_by_key(|d| {
                    (
                        d["severity"].as_i64().unwrap_or(1),
                        d["range"]["start"]["line"].as_i64(),
                    )
                });
                if shown.is_empty() {
                    match client.trouble() {
                        None => format!("{rel}: bez chyb a varování ({}).", client.server.name),
                        Some(t) => format!(
                            "{rel}: {} nic nenašel, ale projekt nenačetl celý, takže chyby mohl \
                             přehlédnout. Ověř to překladem. Hlásí: {t}",
                            client.server.name
                        ),
                    }
                } else {
                    let errors = shown
                        .iter()
                        .filter(|d| d["severity"].as_i64() == Some(1))
                        .count();
                    let mut out = format!(
                        "{rel}: {errors} chyb, {} varování ({}):",
                        shown.len() - errors,
                        client.server.name
                    );
                    for d in shown.iter().take(MAX_DIAGNOSTICS) {
                        out.push_str(&format!("\n{}", format_diag(&rel, d)));
                    }
                    if shown.len() > MAX_DIAGNOSTICS {
                        out.push_str(&format!("\n… a dalších {}", shown.len() - MAX_DIAGNOSTICS));
                    }
                    if !hub.cfg.allow_build && client.server.name == "rust-analyzer" {
                        out.push_str(
                            "\n(jen analýza rust-analyzeru bez build skriptů a maker; úplnou \
                             kontrolu dá cargo check)",
                        );
                    }
                    out
                }
            }
            Kind::Symbols => {
                if let Some(path) = a.path.as_deref().filter(|p| !p.trim().is_empty()) {
                    let path = self.file(ctx, Some(path))?;
                    let client = hub.client_for(&path).await?;
                    client.wait_ready(timeout).await;
                    let uri = client.sync(&path).await.map_err(ToolError::Failed)?;
                    let r = client
                        .request_retry(
                            "textDocument/documentSymbol",
                            json!({"textDocument": {"uri": uri}}),
                            timeout,
                        )
                        .await
                        .map_err(ToolError::Failed)?;
                    let mut lines = vec![];
                    push_symbols(
                        &mut lines,
                        r.as_array().map(|v| v.as_slice()).unwrap_or(&[]),
                        0,
                    );
                    if lines.is_empty() {
                        format!("{}: žádné symboly.", hub.rel(&path))
                    } else {
                        format!("{}:\n{}", hub.rel(&path), lines.join("\n"))
                    }
                } else {
                    let query = a
                        .query
                        .as_deref()
                        .map(str::trim)
                        .filter(|q| !q.is_empty())
                        .ok_or_else(|| ToolError::InvalidArgs("zadej path nebo query".into()))?;
                    let name = hub.default_server().await.ok_or_else(|| {
                        ToolError::Failed("nevím, který jazykový server použít – zadej path".into())
                    })?;
                    let client = hub.client(&name).await.map_err(ToolError::Failed)?;
                    client.wait_ready(timeout).await;
                    let r = client
                        .request_retry("workspace/symbol", json!({"query": query}), timeout)
                        .await
                        .map_err(ToolError::Failed)?;
                    let items = r.as_array().cloned().unwrap_or_default();
                    // Nejdřív symboly projektu, pak závislostí.
                    let mut rows: Vec<(bool, String)> = items
                        .iter()
                        .filter_map(|s| {
                            let path = uri_to_path(s["location"]["uri"].as_str()?)?;
                            let line = s["location"]["range"]["start"]["line"]
                                .as_i64()
                                .unwrap_or(0)
                                + 1;
                            let inside = path.starts_with(&hub.project_root);
                            Some((
                                !inside,
                                format!(
                                    "{} {} – {}:{line}",
                                    symbol_kind(s["kind"].as_i64().unwrap_or(0)),
                                    s["name"].as_str().unwrap_or("?"),
                                    hub.rel(&path)
                                ),
                            ))
                        })
                        .collect();
                    rows.sort_by_key(|(outside, _)| *outside);
                    if rows.is_empty() {
                        format!("Symbol {query:?} nenalezen ({name}).")
                    } else {
                        let total = rows.len();
                        let mut out = format!("{total} symbolů pro {query:?} ({name}):");
                        for (_, r) in rows.iter().take(MAX_LOCATIONS) {
                            out.push_str(&format!("\n{r}"));
                        }
                        out
                    }
                }
            }
            Kind::Definition => {
                let path = self.file(ctx, a.path.as_deref())?;
                let line = a
                    .line
                    .filter(|l| *l >= 1)
                    .ok_or_else(|| ToolError::InvalidArgs("line je řádek od 1".into()))?;
                let symbol = a
                    .symbol
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| ToolError::InvalidArgs("chybí symbol".into()))?;
                let client = hub.client_for(&path).await?;
                client.wait_ready(timeout).await;
                let uri = client.sync(&path).await.map_err(ToolError::Failed)?;
                let text =
                    std::fs::read_to_string(&path).map_err(|e| ToolError::Failed(e.to_string()))?;
                let pos = client
                    .position(&text, line - 1, symbol)
                    .map_err(ToolError::InvalidArgs)?;
                let (method, mut params) = if a.references {
                    (
                        "textDocument/references",
                        json!({"context": {"includeDeclaration": false}}),
                    )
                } else {
                    ("textDocument/definition", json!({}))
                };
                params["textDocument"] = json!({"uri": uri});
                params["position"] = pos;
                let r = client
                    .request_retry(method, params, timeout)
                    .await
                    .map_err(ToolError::Failed)?;
                let locs: Vec<Value> = match r {
                    Value::Array(v) => v,
                    Value::Null => vec![],
                    other => vec![other],
                };
                let rows: Vec<String> = locs.iter().filter_map(|l| self.location_line(l)).collect();
                let what = if a.references {
                    "Použití"
                } else {
                    "Definice"
                };
                if rows.is_empty() {
                    format!("{what} {symbol:?} nenalezena ({}).", client.server.name)
                } else {
                    let mut out = format!("{what} {symbol:?} ({}):", rows.len());
                    for r in rows.iter().take(MAX_LOCATIONS) {
                        out.push_str(&format!("\n{r}"));
                    }
                    if rows.len() > MAX_LOCATIONS {
                        out.push_str(&format!("\n… a dalších {}", rows.len() - MAX_LOCATIONS));
                    }
                    out
                }
            }
        };
        Ok(ToolOutput::text(true, text))
    }
}

/// Obal `edit`/`write`: po úspěšné změně připojí nové chyby z jazykového serveru.
pub struct WithDiagnostics {
    inner: Arc<dyn Tool>,
    hub: Arc<LspHub>,
}

pub fn with_diagnostics(inner: Arc<dyn Tool>, hub: Arc<LspHub>) -> Arc<dyn Tool> {
    if hub.available.is_empty() || !hub.cfg.after_edit {
        return inner;
    }
    Arc::new(WithDiagnostics { inner, hub })
}

#[async_trait]
impl Tool for WithDiagnostics {
    fn spec(&self) -> &ToolSpec {
        self.inner.spec()
    }

    fn policy_facts(&self, args: &Value) -> Option<Value> {
        self.inner.policy_facts(args)
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let path = args["path"].as_str().map(|p| ctx.resolve(p));
        let mut out = self.inner.run(args, ctx).await?;
        if out.ok
            && let Some(path) = path
            && let Some(note) = self.hub.errors_after_edit(&path).await
            && let Some(crate::ContentPart::Text { text }) = out.content.last_mut()
        {
            text.push_str(&note);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Po další změně se hlásí jen chyby, které předtím nebyly (stejná zpráva na jiném řádku ne).
    #[test]
    fn only_new_errors_after_edit() {
        let hub = LspHub::new(&std::env::temp_dir(), LspConfig::default());
        let p = std::env::temp_dir().join("x.rs");
        let e = |m: &str, line: u64| json!({"severity": 1, "message": m, "range": {"start": {"line": line}}});
        let (a, b, c) = (
            e("mismatched types", 3),
            e("unknown name `x`", 5),
            e("mismatched types", 9),
        );
        assert_eq!(hub.new_errors(&p, &[&a]).len(), 1);
        let a2 = e("mismatched types", 4);
        let fresh = hub.new_errors(&p, &[&a2, &b, &c]);
        assert_eq!(fresh.len(), 2, "{fresh:?}");
        assert!(fresh.iter().any(|d| d["message"] == "unknown name `x`"));
        assert!(hub.new_errors(&p, &[&a2, &b, &c]).is_empty());
    }

    #[test]
    fn uris_positions_and_formatting() {
        let p = std::env::temp_dir()
            .join("golem lsp Vlastní")
            .join("a b.rs");
        let uri = path_to_uri(&p);
        assert!(uri.starts_with("file:///") && uri.contains("%20"), "{uri}");
        assert_eq!(uri_to_path(&uri).unwrap(), p);
        let d = json!({"range": {"start": {"line": 2, "character": 4}}, "severity": 1,
                       "code": "E0308", "message": "mismatched types\nexpected u32"});
        assert_eq!(
            format_diag("src/a.rs", &d),
            "src/a.rs:3:5: chyba [E0308] mismatched types expected u32"
        );
        let mut out = vec![];
        push_symbols(
            &mut out,
            &[
                json!({"name": "Foo", "kind": 23, "selectionRange": {"start": {"line": 0}},
                     "children": [{"name": "bar", "kind": 6, "detail": "fn(&self) -> u8",
                                   "selectionRange": {"start": {"line": 4}}}]}),
            ],
            0,
        );
        assert_eq!(
            out,
            vec!["struct Foo (ř. 1)", "  metoda bar: fn(&self) -> u8 (ř. 5)"]
        );
    }

    /// Mini projekt v Rustu proti skutečnému rust-analyzeru (bez něj se test přeskočí).
    #[tokio::test]
    async fn rust_analyzer_end_to_end() {
        let cfg = LspConfig::default();
        let dir = std::env::temp_dir().join(format!("golem-lsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        // kořen projektu má v provozu plnou cestu, dočasná složka může být zkrácená (`RUNNER~1`)
        let full = dir.canonicalize().unwrap();
        let text = full.to_string_lossy();
        let dir = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"mini\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub struct Counter {\n    pub value: u32,\n}\n\nimpl Counter {\n    pub fn bump(&mut self) -> u32 {\n        self.value += 1;\n        self.value\n    }\n}\n\npub fn total(c: &Counter) -> u32 {\n    c.value\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "use mini::{total, Counter};\n\nfn main() {\n    let mut c = Counter { value: 1 };\n    c.bump();\n    let s: String = total(&c);\n    println!(\"{s}\");\n}\n",
        )
        .unwrap();
        let hub = LspHub::new(&dir, cfg);
        if !hub.available().contains(&"rust-analyzer".to_string()) {
            eprintln!("rust-analyzer není – test přeskočen");
            return;
        }
        assert!(hub.relevant());
        // projekt bez zdrojáků podporovaného jazyka nástroje lsp_* nedostane
        let other = std::env::temp_dir().join(format!("golem-lsp-py-{}", std::process::id()));
        std::fs::create_dir_all(other.join("app")).unwrap();
        std::fs::write(other.join("app/main.txt"), "x").unwrap();
        assert!(lsp_tools(LspHub::new(&other, LspConfig::default())).is_empty());
        let _ = std::fs::remove_dir_all(&other);
        let tools = lsp_tools(hub.clone());
        let tool = |n: &str| tools.iter().find(|t| t.spec().name == n).unwrap().clone();
        let mut ctx = ToolContext::new(&dir);

        let out = tool("lsp_diagnostics")
            .run(json!({"path": "src/main.rs"}), &mut ctx)
            .await
            .map(|o| o.as_text())
            .unwrap_or_else(|e| e.to_string());
        if !out.contains("src/main.rs:6:") {
            let client = hub.client_for(&dir.join("src/main.rs")).await.unwrap();
            let (quiescent, progress) = {
                let s = client.state.lock().unwrap();
                (s.quiescent, s.progress.clone())
            };
            panic!(
                "{out}\nquiescent {quiescent:?}, běží {progress:?}, potíž {:?}\n{}",
                client.trouble(),
                client.stderr_tail.lock().unwrap().join("\n")
            );
        }
        assert!(out.contains("chyba"), "{out}");

        let out = tool("lsp_symbols")
            .run(json!({"path": "src/lib.rs"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(
            out.contains("struct Counter") && out.contains("bump"),
            "{out}"
        );

        let out = tool("lsp_definition")
            .run(
                json!({"path": "src/main.rs", "line": 5, "symbol": "bump"}),
                &mut ctx,
            )
            .await
            .unwrap()
            .as_text();
        assert!(out.contains("src/lib.rs:6: pub fn bump"), "{out}");

        let out = tool("lsp_definition")
            .run(
                json!({"path": "src/lib.rs", "line": 1, "symbol": "Counter", "references": true}),
                &mut ctx,
            )
            .await
            .unwrap()
            .as_text();
        assert!(out.contains("src/main.rs:4:"), "{out}");

        let out = tool("lsp_symbols")
            .run(json!({"query": "total"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(out.contains("funkce total – src/lib.rs:12"), "{out}");

        // Po opravě souboru zmizí chyba (edit + diagnostika po editu).
        std::fs::write(
            dir.join("src/main.rs"),
            "use mini::{total, Counter};\n\nfn main() {\n    let mut c = Counter { value: 1 };\n    c.bump();\n    let s: u32 = total(&c);\n    println!(\"{s}\");\n}\n",
        )
        .unwrap();
        assert!(
            hub.errors_after_edit(&dir.join("src/main.rs"))
                .await
                .is_none()
        );
        std::fs::write(dir.join("src/lib.rs"), "pub fn total() -> u32 { \"x\" }\n").unwrap();
        let note = hub.errors_after_edit(&dir.join("src/lib.rs")).await;
        assert!(
            note.as_deref().is_some_and(|n| n.contains("src/lib.rs:1:")),
            "{note:?}"
        );
        drop(tools);
        drop(hub);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
