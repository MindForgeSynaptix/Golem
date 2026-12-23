//! Média v aplikaci (docs/10): nastavení `[media]`, generování obrázků s půjčenou GPU, knihovna
//! hotových souborů a nástroj agenta `image_generate`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use golem_gpu::LeaseKind;
use golem_media::{ImageEngine, ImageMeta, ImageModel, ImageRequest};
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};
use golem_types::Risk;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GolemEnv;
use crate::gpulease::GpuClient;

/// Adresa souboru z knihovny v textu (`![popis](golem-media:2026-12/….png)`); UI ji zobrazí.
pub const MEDIA_SCHEME: &str = "golem-media:";

#[derive(Deserialize)]
struct ImageSection {
    #[serde(default = "yes")]
    enabled: bool,
    exe: PathBuf,
    default_model: String,
    #[serde(default = "ten_minutes")]
    timeout_s: u64,
    #[serde(default)]
    models: BTreeMap<String, ImageModel>,
}

fn yes() -> bool {
    true
}

fn ten_minutes() -> u64 {
    600
}

/// Generátor obrázků + půjčování GPU.
#[derive(Clone)]
pub struct Images {
    pub engine: ImageEngine,
    gpu: GpuClient,
}

/// Složka hotových médií (`[media] dir`, výchozí `<data>/media`).
pub fn media_dir(env: &GolemEnv) -> PathBuf {
    match env.get(&["media", "dir"]).and_then(|v| v.as_str()) {
        Some(d) => env.root.join(d),
        None => env.data_dir().join("media"),
    }
}

impl Images {
    /// `None` = vypnuté nebo nenastavené; chyba v konfiguraci se jen ohlásí.
    pub fn from_env(env: &GolemEnv) -> Option<Self> {
        let section = env.get(&["media", "image"])?.clone();
        let s: ImageSection = match section.try_into() {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("[media.image]: {e}");
                return None;
            }
        };
        if !s.enabled {
            return None;
        }
        let mut models = s.models;
        for m in models.values_mut() {
            for p in m.files.values_mut() {
                *p = env.root.join(&*p);
            }
        }
        Some(Self {
            engine: ImageEngine {
                exe: env.root.join(s.exe),
                models,
                default_model: s.default_model,
                out_dir: media_dir(env),
                timeout: Duration::from_secs(s.timeout_s.max(10)),
            },
            gpu: GpuClient::from_env(env).ok()?,
        })
    }

    /// Půjčí GPU, vytvoří obrázek a GPU vrátí.
    pub async fn generate(
        &self,
        req: ImageRequest,
        owner: &str,
        progress: impl Fn(u32, u32) + Send + 'static,
    ) -> anyhow::Result<ImageMeta> {
        let vram = self.engine.pick(&req)?.1.vram_mib;
        let lease = self
            .gpu
            .acquire_or_free(LeaseKind::Diffusion, vram, owner)
            .await?;
        let result = self.engine.generate(req, progress).await;
        if let Err(e) = lease.release().await {
            tracing::warn!("GPU se nepodařilo vrátit: {e}");
        }
        Ok(result?)
    }
}

/// Bezpečná cesta k souboru knihovny: jen `RRRR-MM/jméno.přípona` uvnitř složky.
pub fn media_file(dir: &Path, rel: &str) -> Option<PathBuf> {
    let (month, name) = rel.split_once('/')?;
    let safe = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !safe(month) || !safe(name) {
        return None;
    }
    let p = dir.join(month).join(name);
    p.is_file().then_some(p)
}

/// Popisy hotových souborů od nejnovějšího.
pub fn library(dir: &Path, limit: usize) -> Vec<Value> {
    let subdirs = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut months: Vec<PathBuf> = subdirs.map(|e| e.path()).filter(|p| p.is_dir()).collect();
    months.sort();
    let mut out = vec![];
    for month in months.into_iter().rev() {
        let entries = std::fs::read_dir(&month).into_iter().flatten().flatten();
        let mut metas: Vec<PathBuf> = entries
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        // jména jsou ULID, takže abecedně = časově
        metas.sort();
        for m in metas.into_iter().rev() {
            if out.len() >= limit {
                return out;
            }
            let meta = std::fs::read_to_string(&m).unwrap_or_default();
            if let Ok(v) = serde_json::from_str::<Value>(&meta)
                && v["file"]
                    .as_str()
                    .is_some_and(|f| media_file(dir, f).is_some())
            {
                out.push(v);
            }
        }
    }
    out
}

/// Smaže soubor knihovny i jeho popis.
pub fn remove(dir: &Path, rel: &str) -> anyhow::Result<()> {
    let p = media_file(dir, rel).context("soubor v knihovně není")?;
    std::fs::remove_file(&p)?;
    let _ = std::fs::remove_file(p.with_extension("json"));
    Ok(())
}

/// Nástroj agenta. Bez pravidla v policy se ptá (výchozí `ask`).
pub struct ImageTool {
    spec: ToolSpec,
    images: Arc<Images>,
    /// Pokusy s kontrolou za sebou (relace, počet, kdy naposled).
    tries: std::sync::Mutex<Tries>,
}

/// Agent by jinak drobnou vadu v nápisu opravoval donekonečna a pokaždé vyměnil model na GPU.
#[derive(Default)]
struct Tries {
    session: Option<golem_types::SessionId>,
    count: u32,
    last: Option<std::time::Instant>,
}

/// Kolikrát po sobě smí agent výsledek zkontrolovat a zkusit znovu.
const MAX_TRIES: u32 = 2;

impl Tries {
    /// Kolikátý pokus za sebou tohle je; delší pauza znamená nové zadání.
    fn next(&mut self, session: Option<&golem_types::SessionId>) -> u32 {
        let again = self.session.as_ref() == session
            && self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(120));
        self.count = if again { self.count + 1 } else { 1 };
        self.session = session.cloned();
        self.count
    }
}

impl ImageTool {
    pub fn new(images: Arc<Images>, vision: bool) -> Self {
        let edit = images.engine.models.values().any(|m| m.edit);
        let mut props = json!({
            "prompt": {"type": "string", "description": "co má na obrázku být: anglicky, konkrétně (námět, prostředí, styl, světlo, záběr); text do obrázku v uvozovkách přesně tak, jak má být (o háčcích a pravopisu nic nepiš, generátor by je přidal)"},
            "format": {"enum": ["square", "landscape", "portrait"], "description": "výchozí square (1024×1024)"},
            "seed": {"type": "integer", "description": "stejný seed a prompt = stejný obrázek"},
            "save_as": {"type": "string", "description": "uložit kopii do projektu (cesta .png)"}
        });
        if edit {
            props["edit"] = json!({"type": "array", "items": {"type": "string"}, "maxItems": 3,
                "description": "úprava: předlohy (soubor projektu, golem-media:… nebo adresa b3:… obrázku z chatu); prompt pak říká, co změnit a co nechat"});
        }
        if vision {
            props["look"] = json!({"type": "boolean", "description": "ukáže výsledek i tobě ke kontrole (nápis, počet věcí). Oprav nejvýš jednou, pak ukaž nejlepší pokus a napiš, co na něm nesedí"});
        }
        Self {
            spec: ToolSpec {
                name: "image_generate".into(),
                description: "Vytvoří obrázek podle popisu, nebo upraví předlohu. Trvá desítky \
                              sekund. Obrázek pak uživateli ukaž řádkem ![popis](golem-media:…) \
                              z výsledku."
                    .into(),
                input_schema: json!({"type": "object", "properties": props, "required": ["prompt"]}),
                risk: Risk::Low,
                read_only: false,
                taints_context: false,
                core: true,
                timeout_s: 1800,
                gpu_lease: Some("diffusion".into()),
            },
            images,
            tries: Default::default(),
        }
    }
}

#[derive(Deserialize)]
struct ImageArgs {
    prompt: String,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    seed: Option<u32>,
    #[serde(default)]
    save_as: Option<String>,
    #[serde(default)]
    edit: Vec<String>,
    #[serde(default)]
    look: bool,
}

/// Rozměry pro slovní formát.
pub fn dimensions(format: Option<&str>) -> Option<(u32, u32)> {
    match format.unwrap_or("square") {
        "square" => Some((1024, 1024)),
        "landscape" => Some((1216, 832)),
        "portrait" => Some((832, 1216)),
        _ => None,
    }
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
}

/// Obrázek z chatu podle (zkrácené) adresy blobu. Jiné bloby než obrázky nevydá.
pub fn chat_image(blobs: &Path, hex: &str) -> Option<PathBuf> {
    if !(12..=64).contains(&hex.len()) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let dir = blobs.join(&hex[..2]).join(&hex[2..4]);
    let path = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with(hex))?
        .path();
    golem_tools::fs::image_mime(&std::fs::read(&path).ok()?).map(|_| path)
}

/// Předloha: soubor knihovny, obrázek z chatu, nebo obrázek uvnitř projektu.
pub(crate) fn reference(ctx: &ToolContext, dir: &Path, r: &str) -> anyhow::Result<PathBuf> {
    if let Some(rel) = r.strip_prefix(MEDIA_SCHEME) {
        return media_file(dir, rel).with_context(|| format!("{r} v knihovně není"));
    }
    if let Some(hex) = r.strip_prefix("b3:") {
        return ctx
            .vision
            .as_ref()
            .and_then(|b| chat_image(b, hex))
            .with_context(|| format!("obrázek {r} v chatu není"));
    }
    let p = ctx.resolve(r);
    if !p.starts_with(&ctx.project_root) || !is_image(&p) {
        bail!("předloha musí být obrázek png/jpg v projektu: {r}");
    }
    Ok(p)
}

#[async_trait]
impl Tool for ImageTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: ImageArgs = parse_args(args)?;
        if a.prompt.chars().filter(|c| c.is_alphabetic()).count() < 3 {
            return Err(ToolError::InvalidArgs(
                "prompt musí popsat, co má na obrázku být nebo co změnit".into(),
            ));
        }
        let (width, height) = dimensions(a.format.as_deref())
            .ok_or_else(|| ToolError::InvalidArgs("format: square, landscape, portrait".into()))?;
        let dir = self.images.engine.out_dir.clone();
        let invalid = |e: anyhow::Error| ToolError::InvalidArgs(e.to_string());
        let refs = a
            .edit
            .iter()
            .take(3)
            .map(|r| reference(ctx, &dir, r))
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(invalid)?;
        // cíl v projektu ověřit dřív, než se začne počítat
        let copy_to = match &a.save_as {
            None => None,
            Some(s) => {
                let p = ctx.resolve(s);
                let png = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
                if !p.starts_with(&ctx.project_root) || !png {
                    return Err(ToolError::InvalidArgs(
                        "save_as musí být cesta .png v projektu".into(),
                    ));
                }
                Some(p)
            }
        };
        let req = ImageRequest {
            prompt: a.prompt,
            width,
            height,
            seed: a.seed,
            refs,
            ..Default::default()
        };
        let m = self
            .images
            .generate(req, "agent", |_, _| {})
            .await
            .map_err(|e| ToolError::Failed(format!("{e:#}")))?;
        let mut text = format!(
            "Obrázek je hotový: ![{}]({MEDIA_SCHEME}{})\n{}×{}, model {}, seed {}, {:.0} s",
            alt(&m.prompt),
            m.file,
            m.width,
            m.height,
            m.model,
            m.seed,
            m.elapsed_s
        );
        if let Some(p) = copy_to {
            ctx.before_modify(&p)?;
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| ToolError::Failed(e.to_string()))?;
            }
            std::fs::copy(dir.join(&m.file), &p).map_err(|e| ToolError::Failed(e.to_string()))?;
            text.push_str(&format!("\nKopie v projektu: {}", ctx.display(&p)));
        }
        let tries = self.tries.lock().map(|mut t| {
            let n = t.next(ctx.session_id.as_ref());
            t.last = Some(std::time::Instant::now());
            n
        });
        let tries = tries.unwrap_or(1);
        if !a.look && ctx.vision.is_some() {
            text.push_str("\nVýsledek jsi neviděl (chybělo look), netvrď, co na něm přesně je.");
        }
        if a.look && tries >= MAX_TRIES {
            text.push_str(&format!(
                "\nTo je {tries}. pokus za sebou. Dál už neopravuj: ukaž uživateli nejlepší z nich a napiš, co na něm nesedí."
            ));
        }
        let mut out = ToolOutput::text(true, text);
        if let Some(root) = ctx.vision.as_ref().filter(|_| a.look && tries <= MAX_TRIES) {
            let png =
                std::fs::read(dir.join(&m.file)).map_err(|e| ToolError::Failed(e.to_string()))?;
            let blob = golem_tools::checkpoint::put_blob(root, &png)
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            out.content.push(golem_types::ContentPart::Image {
                blob,
                mime: "image/png".into(),
            });
        }
        Ok(out)
    }
}

/// Krátký popis bez znaků, které by rozbily Markdown odkaz.
pub(crate) fn alt(prompt: &str) -> String {
    let s: String = prompt
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | '(' | ')' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .take(80)
        .collect();
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_are_counted_per_task() {
        let (a, b) = (golem_types::SessionId::new(), golem_types::SessionId::new());
        let mut t = Tries::default();
        assert_eq!(t.next(Some(&a)), 1);
        t.last = Some(std::time::Instant::now());
        assert_eq!(t.next(Some(&a)), 2);
        assert_eq!(t.next(Some(&b)), 1, "jiná relace");
        t.last = None;
        assert_eq!(t.next(Some(&b)), 1, "po pauze");
    }

    #[test]
    fn chat_images_by_short_address() {
        let dir = std::env::temp_dir().join(format!("golem-chat-{}", ulid::Ulid::new()));
        let mut ctx = ToolContext::new(&dir);
        let put = |d: &[u8]| golem_tools::checkpoint::put_blob(&dir, d).unwrap();
        let (png, secret) = (put(b"\x89PNG\r\n\x1a\nx"), put(b"heslo"));
        assert!(
            reference(&ctx, &dir, &png[..19]).is_err(),
            "model bez vidění"
        );
        ctx.vision = Some(dir.clone());
        assert!(reference(&ctx, &dir, &png[..19]).is_ok());
        assert!(reference(&ctx, &dir, &secret).is_err(), "jen obrázky");
        assert!(reference(&ctx, &dir, "b3:../../x").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn library_paths_stay_inside() {
        let dir = std::env::temp_dir().join(format!("golem-media-{}", ulid::Ulid::new()));
        let month = dir.join("2026-12");
        std::fs::create_dir_all(&month).unwrap();
        for n in ["A", "B"] {
            std::fs::write(month.join(format!("{n}.png")), "x").unwrap();
            let meta = json!({"file": format!("2026-12/{n}.png"), "prompt": n});
            std::fs::write(month.join(format!("{n}.json")), meta.to_string()).unwrap();
        }
        std::fs::write(dir.join("tajne.txt"), "x").unwrap();
        assert!(media_file(&dir, "2026-12/A.png").is_some());
        for bad in [
            "tajne.txt",
            "../tajne.txt",
            "2026-12/../tajne.txt",
            "2026-12\\..\\x",
            "/x",
            "C:/x",
            "2026-12/..",
        ] {
            assert!(media_file(&dir, bad).is_none(), "{bad}");
        }
        let names = |v: Vec<Value>| -> Vec<String> {
            v.iter()
                .map(|m| m["prompt"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(library(&dir, 10)), ["B", "A"]);
        assert_eq!(names(library(&dir, 1)), ["B"]);
        remove(&dir, "2026-12/B.png").unwrap();
        assert_eq!(names(library(&dir, 10)), ["A"]);
        assert!(remove(&dir, "../tajne.txt").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn references_only_from_project_or_library() {
        let ctx = ToolContext::new(std::env::temp_dir().join("projekt"));
        let dir = std::env::temp_dir();
        assert!(reference(&ctx, &dir, "a/b.png").is_ok());
        for bad in ["../x.png", "a.txt", "golem-media:../x.png", "C:/x.png"] {
            assert!(reference(&ctx, &dir, bad).is_err(), "{bad}");
        }
        assert_eq!(alt("a [b](c)\nd"), "a  b  c  d");
        assert_eq!(dimensions(None), Some((1024, 1024)));
        assert_eq!(dimensions(Some("jiny")), None);
    }

    /// Config v repu se dá načíst a každý model má soubory z manifestu stahování.
    #[test]
    fn repo_config_matches_downloads() {
        let env = GolemEnv::load().unwrap();
        let img = Images::from_env(&env).expect("[media.image]");
        let manifest = std::fs::read_to_string(env.root.join("config/downloads.toml")).unwrap();
        assert!(img.engine.models.contains_key(&img.engine.default_model));
        for (name, m) in &img.engine.models {
            for f in m.files.values() {
                let rel = f.strip_prefix(&env.root).unwrap().to_string_lossy();
                assert!(manifest.contains(&rel.replace('\\', "/")), "{name}: {rel}");
            }
        }
    }
}
