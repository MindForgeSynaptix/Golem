//! Video přes ffmpeg (docs/10 kap. 2 a 7): náhled snímků a zvuku pro rozbor a skládání scén
//! (obrázky, klipy, namluvení, titulky, hudba) do jednoho MP4. Běží jen na procesoru.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::MediaError;
use crate::run::Slot;

/// Povolené formáty vstupu. Bez seznamu by ffmpeg otevřel i playlist, který odkazuje na jiné
/// soubory v počítači nebo na síť.
const CLIP_FORMATS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpegts,mpeg,flv,asf,gif,wav,mp3,ogg,flac,aac";
const CLIPS: [&str; 13] = [
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "ts", "mpg", "mpeg", "3gp", "gif",
];
const SOUNDS: [&str; 7] = ["wav", "mp3", "ogg", "opus", "flac", "m4a", "aac"];
const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "webp", "bmp"];

const FPS: u32 = 30;
const FADE_S: f32 = 0.3;
/// Prodleva kolem namluveného textu.
const PAUSE_S: f32 = 0.4;
const MAX_SCENES: usize = 60;
const MAX_SECONDS: f32 = 1800.0;

fn has_ext(p: &Path, list: &[&str]) -> bool {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| list.contains(&e.as_str()))
}

pub fn is_clip(p: &Path) -> bool {
    has_ext(p, &CLIPS)
}

pub fn is_sound(p: &Path) -> bool {
    has_ext(p, &SOUNDS)
}

/// Přípona obrázku; soubor bez přípony (obrázek z chatu) se pozná podle začátku.
fn picture_ext(p: &Path) -> Option<String> {
    if p.extension().is_some() {
        return has_ext(p, &PICTURES).then(|| {
            p.extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
        });
    }
    let mut head = [0u8; 4];
    std::io::Read::read_exact(&mut std::fs::File::open(p).ok()?, &mut head).ok()?;
    match head {
        [0x89, b'P', b'N', b'G'] => Some("png".into()),
        [0xff, 0xd8, 0xff, _] => Some("jpg".into()),
        _ => None,
    }
}

fn invalid(e: impl Into<String>) -> MediaError {
    MediaError::Invalid(e.into())
}

fn engine(e: impl std::fmt::Display) -> MediaError {
    MediaError::Engine(e.to_string())
}

/// Co v souboru je.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    pub seconds: f32,
    /// Rozměry obrazu po otočení; `None` = jen zvuk.
    pub size: Option<(u32, u32)>,
    pub fps: f32,
    pub sound: bool,
}

/// Jedna scéna videa.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    /// Obrázek nebo klip; bez něj vznikne titulková karta.
    pub picture: Option<PathBuf>,
    pub caption: Option<String>,
    /// Namluvený text (WAV) a jeho délka.
    pub narration: Option<(Vec<u8>, f32)>,
    pub seconds: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct VideoRequest {
    pub title: String,
    pub scenes: Vec<Scene>,
    pub music: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
}

/// Popis hotového videa (`<jméno>.json` vedle souboru).
#[derive(Debug, Clone, Serialize)]
pub struct VideoMeta {
    pub file: String,
    pub kind: &'static str,
    pub prompt: String,
    pub model: &'static str,
    pub width: u32,
    pub height: u32,
    pub seconds: f32,
    pub scenes: usize,
    pub elapsed_s: f32,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct VideoEngine {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Písmo titulků (TTF).
    pub font: PathBuf,
    pub out_dir: PathBuf,
    pub timeout: Duration,
}

/// Pracovní složka jednoho videa; zmizí s hodnotou. Jména souborů v ní jsou bezpečná, takže se
/// do filtrů nedostanou cesty ani text uživatele (ffmpeg má vlastní uvozovky a dvojtečky).
struct Work(PathBuf);

impl Work {
    fn new(font: &Path) -> Result<Self, MediaError> {
        let dir = std::env::temp_dir().join(format!("golem-video-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).map_err(engine)?;
        let w = Self(dir);
        std::fs::copy(font, w.0.join("font.ttf"))
            .map_err(|e| engine(format!("písmo {}: {e}", font.display())))?;
        Ok(w)
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) -> Result<(), MediaError> {
        std::fs::write(self.0.join(name), data).map_err(engine)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

/// Cizí soubor jako vstup: jen místní, jen povolené formáty.
fn clip_input(p: &Path) -> Vec<String> {
    let mut a = args(&[
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        CLIP_FORMATS,
        "-i",
    ]);
    a.push(format!("file:{}", p.display()));
    a
}

/// Zalomení titulku na řádky.
fn wrap(text: &str, width: usize) -> String {
    let mut lines: Vec<String> = vec![];
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// `83.4` → `1:23`.
pub fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0) as u32;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

impl VideoEngine {
    pub fn available(&self) -> bool {
        self.ffmpeg.is_file() && self.ffprobe.is_file() && self.font.is_file()
    }

    async fn run(&self, exe: &Path, args: Vec<String>, cwd: &Path) -> Result<Vec<u8>, MediaError> {
        let mut c = tokio::process::Command::new(exe);
        c.args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        c.creation_flags(0x0800_0000 | 0x0000_4000); // bez okna, nižší priorita
        let out = tokio::time::timeout(self.timeout, c.output())
            .await
            .map_err(|_| engine(format!("nedoběhlo za {} s", self.timeout.as_secs())))?
            .map_err(|e| engine(format!("{}: {e}", exe.display())))?;
        if !out.status.success() {
            let log = String::from_utf8_lossy(&out.stderr);
            let lines: Vec<_> = log.lines().filter(|l| !l.trim().is_empty()).collect();
            return Err(engine(lines[lines.len().saturating_sub(4)..].join("\n")));
        }
        Ok(out.stdout)
    }

    async fn ffmpeg(&self, mut a: Vec<String>, cwd: &Path) -> Result<Vec<u8>, MediaError> {
        a.splice(
            0..0,
            args(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]),
        );
        self.run(&self.ffmpeg, a, cwd).await
    }

    pub async fn probe(&self, file: &Path) -> Result<Probe, MediaError> {
        let mut a = args(&["-v", "error", "-show_entries"]);
        a.push("format=duration:stream=codec_type,width,height,avg_frame_rate,duration:stream_disposition=attached_pic:stream_side_data=rotation".into());
        a.extend(args(&["-of", "json"]));
        a.extend(clip_input(file));
        let out = self.run(&self.ffprobe, a, &std::env::temp_dir()).await?;
        parse_probe(&serde_json::from_slice(&out).map_err(engine)?)
            .ok_or_else(|| invalid("soubor nemá obraz ani zvuk"))
    }

    /// Snímky v daných časech na jednom obrázku (JPG), po řádcích zleva; každý má v rohu čas.
    pub async fn sheet(
        &self,
        file: &Path,
        size: (u32, u32),
        times: &[f32],
        columns: usize,
    ) -> Result<Vec<u8>, MediaError> {
        let work = Work::new(&self.font)?;
        let (w, h) = cell(size, columns);
        let mut a = vec![];
        let mut graph = String::new();
        for (i, t) in times.iter().enumerate() {
            a.extend(["-ss".to_string(), format!("{t:.2}")]);
            a.extend(clip_input(file));
            work.write(&format!("t{i}.txt"), clock(*t))?;
            graph.push_str(&format!(
                "[{i}:v:0]trim=end_frame=1,scale={w}:{h},setsar=1,format=yuv420p,drawtext=fontfile=font.ttf:textfile=t{i}.txt:\
                 expansion=none:fontsize={}:fontcolor=white:box=1:boxcolor=black@0.65:boxborderw=6:x=8:y=8[c{i}];",
                (h / 11).clamp(16, 30)
            ));
        }
        let layout: Vec<_> = (0..times.len())
            .map(|i| format!("{}_{}", i % columns * w as usize, i / columns * h as usize))
            .collect();
        let inputs: String = (0..times.len()).map(|i| format!("[c{i}]")).collect();
        match times.len() {
            0 => return Err(invalid("chybí časy snímků")),
            1 => graph.push_str("[c0]null"),
            n => graph.push_str(&format!(
                "{inputs}xstack=inputs={n}:layout={}:fill=black",
                layout.join("|")
            )),
        }
        graph.push_str("[out]");
        a.extend(["-filter_complex".into(), graph]);
        a.extend(args(&[
            "-map",
            "[out]",
            "-frames:v",
            "1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "3",
            "-f",
            "image2pipe",
            "-",
        ]));
        let jpg = self.ffmpeg(a, &work.0).await?;
        if jpg.is_empty() {
            return Err(engine("z videa se nepodařilo vzít snímky"));
        }
        Ok(jpg)
    }

    /// Zvuk pro přepis řeči: 16 kHz mono, 16 bitů.
    pub async fn speech_pcm(
        &self,
        file: &Path,
        from: f32,
        seconds: f32,
    ) -> Result<Vec<u8>, MediaError> {
        let mut a = vec![
            "-ss".to_string(),
            format!("{from:.2}"),
            "-t".into(),
            format!("{seconds:.2}"),
        ];
        a.extend(clip_input(file));
        a.extend(args(&[
            "-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-",
        ]));
        self.ffmpeg(a, &std::env::temp_dir()).await
    }

    /// Složí scény do MP4 v knihovně.
    pub async fn make(&self, req: VideoRequest) -> Result<VideoMeta, MediaError> {
        if req.scenes.is_empty() || req.scenes.len() > MAX_SCENES {
            return Err(invalid(format!("video potřebuje 1 až {MAX_SCENES} scén")));
        }
        let started = Instant::now();
        let work = Work::new(&self.font)?;
        let (mut total, mut speech) = (0.0, false);
        let mut list = String::new();
        for (i, s) in req.scenes.iter().enumerate() {
            let (seconds, sound) = self
                .scene(&work, i, s, (req.width, req.height), MAX_SECONDS - total)
                .await
                .map_err(|e| match e {
                    MediaError::Invalid(e) => invalid(format!("scéna {}: {e}", i + 1)),
                    MediaError::Engine(e) => engine(format!("scéna {}: {e}", i + 1)),
                })?;
            total += seconds;
            speech |= sound;
            list.push_str(&format!("file scena{i}.mkv\n"));
        }
        work.write("scenes.txt", list)?;
        let slot = Slot::new(&self.out_dir, "mp4")?;
        let mut a = args(&["-f", "concat", "-i", "scenes.txt"]);
        if let Some(m) = &req.music {
            a.extend(args(&["-stream_loop", "-1"]));
            a.extend(clip_input(m));
            let fade = (total - 2.0).max(0.0);
            let music = format!(
                "[1:a:0]aformat=sample_rates=48000:channel_layouts=stereo,atrim=duration={total:.2},afade=t=in:d=0.5,afade=t=out:st={fade:.2}:d=2"
            );
            // pod řečí se hudba ztiší sama
            let graph = match speech {
                true => format!(
                    "{music},volume=0.45[m];[0:a]asplit[a][key];[m][key]sidechaincompress=threshold=0.015:ratio=10:attack=80:release=700[d];[a][d]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95[out]"
                ),
                false => format!(
                    "{music}[m];[0:a][m]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95[out]"
                ),
            };
            a.extend(["-filter_complex".into(), graph]);
            a.extend(args(&["-map", "0:v:0", "-map", "[out]"]));
        }
        a.extend(args(&[
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
        ]));
        a.push(format!("file:{}", slot.path.display()));
        if let Err(e) = self.ffmpeg(a, &work.0).await {
            let _ = std::fs::remove_file(&slot.path);
            return Err(e);
        }
        let meta = VideoMeta {
            file: slot.rel.clone(),
            kind: "video",
            prompt: req.title,
            model: "ffmpeg",
            width: req.width,
            height: req.height,
            seconds: total,
            scenes: req.scenes.len(),
            elapsed_s: started.elapsed().as_secs_f32(),
            created_at: slot.created_at.clone(),
        };
        slot.describe(&meta)?;
        Ok(meta)
    }

    /// Jedna scéna jako `scena<i>.mkv`. Vrátí délku a jestli v ní zní řeč nebo zvuk klipu.
    async fn scene(
        &self,
        work: &Work,
        i: usize,
        s: &Scene,
        (w, h): (u32, u32),
        left: f32,
    ) -> Result<(f32, bool), MediaError> {
        let clip = match &s.picture {
            Some(p) if is_clip(p) => Some(self.probe(p).await?),
            _ => None,
        };
        if clip.as_ref().is_some_and(|c| c.size.is_none()) {
            return Err(invalid("klip nemá obraz"));
        }
        let natural = clip.as_ref().map_or(4.0, |c| c.seconds);
        let spoken = s
            .narration
            .as_ref()
            .map_or(0.0, |(_, len)| len + 2.0 * PAUSE_S);
        let seconds = s
            .seconds
            .unwrap_or(if spoken > 0.0 && clip.is_none() {
                spoken
            } else {
                natural
            })
            .max(spoken)
            .max(0.5);
        if seconds > left {
            return Err(invalid(format!(
                "video by bylo delší než {} minut",
                MAX_SECONDS / 60.0
            )));
        }

        // obraz: celý se vejde, okraje vyplní jeho rozmazaná kopie
        let fill = format!(
            "split[a][b];[a]scale={}:{}:force_original_aspect_ratio=increase,crop={0}:{1},boxblur=6:2,scale={w}:{h},eq=brightness=-0.12[bg];\
             [b]scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos[fg];[bg][fg]overlay=(W-w)/2:(H-h)/2",
            w / 16 * 2,
            h / 16 * 2
        );
        let still = format!(
            "loop=loop=-1:size=1:start=0,setpts=N/{FPS}/TB,fps={FPS},trim=duration={seconds:.3}"
        );
        let mut a = vec![];
        let mut picture = match (&s.picture, &clip) {
            (Some(p), Some(_)) => {
                a.extend(clip_input(p));
                format!(
                    "[0:v:0]{fill},fps={FPS},tpad=stop_mode=clone:stop_duration={seconds:.3},trim=duration={seconds:.3},setpts=PTS-STARTPTS"
                )
            }
            (Some(p), None) => {
                let ext = picture_ext(p)
                    .ok_or_else(|| invalid(format!("{} není obrázek ani video", p.display())))?;
                let name = format!("obraz{i}.{ext}");
                std::fs::copy(p, work.0.join(&name))
                    .map_err(|e| invalid(format!("{}: {e}", p.display())))?;
                a.extend(["-i".into(), name]);
                format!("[0:v:0]{fill},{still}")
            }
            (None, _) => {
                a.extend(args(&["-f", "lavfi", "-i"]));
                a.push(format!("color=c=0x1b1a18:s={w}x{h}:r={FPS}:d=1"));
                format!("[0:v:0]trim=end_frame=1,{still}")
            }
        };
        picture.push_str(",setsar=1");
        if let Some(text) = s
            .caption
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            let card = s.picture.is_none();
            let size = w.min(h) / if card { 12 } else { 21 };
            let columns = (f64::from(w) * 0.86 / (f64::from(size) * 0.52)) as usize;
            work.write(&format!("titulek{i}.txt"), wrap(text, columns))?;
            let place = match card {
                true => "y=(h-text_h)/2".to_string(),
                false => format!(
                    "y=h-text_h-{}:box=1:boxcolor=black@0.6:boxborderw={}",
                    h / 14,
                    size / 2
                ),
            };
            picture.push_str(&format!(
                ",drawtext=fontfile=font.ttf:textfile=titulek{i}.txt:expansion=none:fontsize={size}:fontcolor=white:\
                 line_spacing={}:text_align=C:x=(w-text_w)/2:{place}",
                size / 4
            ));
        }
        // první snímek videa je i jeho náhled, tam by zatmívačka nechala černou
        if i > 0 {
            picture.push_str(&format!(",fade=t=in:st=0:d={FADE_S}"));
        }
        picture.push_str(&format!(
            ",fade=t=out:st={:.3}:d={FADE_S},format=yuv420p[v]",
            seconds - FADE_S
        ));

        // zvuk: namluvení, jinak vlastní zvuk klipu, jinak ticho
        let own = clip.as_ref().is_some_and(|c| c.sound);
        let sound = match &s.narration {
            Some((wav, _)) => {
                work.write(&format!("rec{i}.wav"), wav)?;
                a.extend(["-i".into(), format!("rec{i}.wav")]);
                let ms = (PAUSE_S * 1000.0) as u32;
                let voice = format!(
                    "[1:a:0]aformat=sample_rates=48000:channel_layouts=stereo,adelay={ms}|{ms}"
                );
                match own {
                    true => format!(
                        "{voice}[r];[0:a:0]aformat=sample_rates=48000:channel_layouts=stereo,volume=0.2[o];[r][o]amix=inputs=2:duration=longest:normalize=0"
                    ),
                    false => voice,
                }
            }
            None if own => "[0:a:0]aformat=sample_rates=48000:channel_layouts=stereo".into(),
            None => "anullsrc=r=48000:cl=stereo".into(),
        };
        let graph = format!("{picture};{sound},apad,atrim=duration={seconds:.3}[a]");
        a.extend(["-filter_complex".into(), graph]);
        a.extend(args(&[
            "-map",
            "[v]",
            "-map",
            "[a]",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "19",
            "-g",
            "60",
            "-c:a",
            "pcm_s16le",
        ]));
        a.push(format!("scena{i}.mkv"));
        self.ffmpeg(a, &work.0).await?;
        Ok((seconds, own || s.narration.is_some()))
    }
}

/// Velikost jednoho snímku v přehledu: celek má na šířku nejvýš ~1350 bodů, rozměry jsou sudé.
fn cell((w, h): (u32, u32), columns: usize) -> (u32, u32) {
    let width = (1350 / columns.max(1) as u32).min(w.max(2));
    let height = (width * h.max(1) / w.max(1)).clamp(2, 900);
    (width / 2 * 2, height / 2 * 2)
}

fn parse_probe(v: &Value) -> Option<Probe> {
    let seconds = |v: &Value| v["duration"].as_str().and_then(|d| d.parse::<f32>().ok());
    let streams = v["streams"].as_array()?;
    // obal alba v MP3 není video
    let picture = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
    let sound = streams.iter().any(|s| s["codec_type"] == "audio");
    if picture.is_none() && !sound {
        return None;
    }
    let turned = picture
        .and_then(|p| p["side_data_list"].as_array())
        .into_iter()
        .flatten()
        .any(|d| {
            d["rotation"]
                .as_i64()
                .is_some_and(|r| r.rem_euclid(180) == 90)
        });
    let size = picture.map(|p| {
        let n = |k: &str| p[k].as_u64().unwrap_or(0) as u32;
        if turned {
            (n("height"), n("width"))
        } else {
            (n("width"), n("height"))
        }
    });
    let fps = picture
        .and_then(|p| p["avg_frame_rate"].as_str()?.split_once('/'))
        .and_then(|(a, b)| Some(a.parse::<f32>().ok()? / b.parse::<f32>().ok()?))
        .filter(|f| f.is_finite())
        .unwrap_or(0.0);
    Some(Probe {
        // obraz bývá kratší než zvuk; za jeho koncem už snímky nejsou
        seconds: picture
            .and_then(seconds)
            .or_else(|| seconds(&v["format"]))
            .unwrap_or(0.0),
        size,
        fps,
        sound,
    })
}

/// Úseky řeči pro přepis (nejvýš 25 s) jako (začátek v s, data). Řeže se v nejtišším místě, aby
/// se nerozpůlilo slovo; tiché úseky se vynechají.
pub fn speech_parts(pcm: &[u8]) -> Vec<(f32, &[u8])> {
    const RATE: usize = 32_000; // bajtů za sekundu
    const STEP: usize = RATE / 5;
    let power = |d: &[u8]| {
        let sum: f64 = d
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f64::from(i16::from_le_bytes(*b)).powi(2))
            .sum();
        (sum / (d.len() / 2).max(1) as f64).sqrt()
    };
    let mut out = vec![];
    let mut at = 0;
    while at < pcm.len() {
        let rest = &pcm[at..];
        let len = match rest.len() > 25 * RATE {
            false => rest.len(),
            true => (12 * RATE..25 * RATE)
                .step_by(STEP)
                .min_by(|a, b| power(&rest[*a..a + STEP]).total_cmp(&power(&rest[*b..b + STEP])))
                .map_or(25 * RATE, |c| c + STEP / 2),
        };
        let part = &rest[..len];
        if len > RATE / 4 && part.chunks(STEP).any(|c| power(c) > 150.0) {
            out.push((at as f32 / RATE as f32, part));
        }
        at += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_reads_rotation_and_skips_cover_art() {
        let phone = json!({"streams": [
            {"codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "30000/1001", "duration": "9.5",
             "side_data_list": [{"rotation": -90}]},
            {"codec_type": "audio"}], "format": {"duration": "10.0"}});
        let p = parse_probe(&phone).unwrap();
        assert_eq!(
            (p.size, p.sound, p.seconds),
            (Some((1080, 1920)), true, 9.5)
        );
        assert!((p.fps - 29.97).abs() < 0.01);
        let song = json!({"streams": [{"codec_type": "audio"},
            {"codec_type": "video", "width": 500, "height": 500, "disposition": {"attached_pic": 1}}], "format": {"duration": "61"}});
        assert_eq!(parse_probe(&song).unwrap().size, None);
        assert!(parse_probe(&json!({"streams": []})).is_none());
    }

    #[test]
    fn captions_wrap_and_times_read_well() {
        assert_eq!(
            wrap("Dobré ráno, pane správce\nNazdar", 12),
            "Dobré ráno,\npane správce\nNazdar"
        );
        assert_eq!(
            (clock(83.4).as_str(), clock(3725.0).as_str()),
            ("1:23", "1:02:05")
        );
        assert_eq!(cell((1920, 1080), 3), (450, 252));
    }

    #[test]
    fn speech_is_cut_in_silence() {
        let tone = |s: usize| {
            (0..s * 16_000)
                .flat_map(|i| ((i % 40 * 200) as i16).to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let mut pcm = tone(18);
        pcm.extend(vec![0; 32_000]);
        pcm.extend(tone(12));
        let parts = speech_parts(&pcm);
        assert_eq!(parts.len(), 2);
        assert!((18.0..19.0).contains(&parts[1].0), "{}", parts[1].0);
        assert!(speech_parts(&vec![0; 640_000]).is_empty());
    }
}
