//! Hlas Golema nad sherpa-onnx: přepis řeči, detekce řeči a mluvení na procesoru. České věty umí přesněji
//! přepsat větší model na grafické kartě (`czech.rs`).
//!
//! Mluví s démonem přes stdin/stdout rámci `[u32 délka JSON][u32 délka dat][JSON][data]` (LE),
//! zvuk je PCM s16le mono. První rámec je `init` s cestami k modelům. Konec stdin = konec programu.
//!
//! | op | co dělá |
//! |---|---|
//! | `transcribe` | přepíše celou nahrávku → `{id, text, ms}` |
//! | `listen` / `audio` / `unlisten` | proud z mikrofonu → `speech`, `partial`, `text` |
//! | `speak` | text → `{id, rate, ms}` + zvuk |
//! | `hush` | zahodí rozdělané i čekající mluvení |

mod czech;

use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use serde_json::{Value, json};
use sherpa_onnx::{
    GenerationConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig,
    OfflineTts, OfflineTtsConfig, OfflineTtsModelConfig, OfflineTtsSupertonicModelConfig,
    SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};

const RATE: i32 = 16_000;
/// Okno detektoru řeči (vzorky při 16 kHz).
const WINDOW: usize = 512;
/// Kus před rozpoznaným začátkem řeči. Detektor začátek hlásí pozdě a bez něj přepis ztrácel
/// první hlásku („Doporuč“ → „Poruč“, „Goleme“ → „Koleme“).
const PREROLL: usize = RATE as usize / 2;
/// Co z ukončeného úseku zůstane jako předstih dalšího: jen ticho, ne konec předchozího slova.
const GAP: usize = RATE as usize / 5;
/// Kratší pauza, po které už se věta zkusmo přepíše; čekání na konec tak přepis nezdrží.
const PAUSE_S: f32 = 0.25;
/// Do kolika slov se přepis z karty ověří druhým modelem: do šumu si umí vymyslet krátkou větu („Pane“, „Konec.“).
const DOUBT_WORDS: usize = 3;
/// Jak často průběžně přepisovat rozdělanou větu.
const PARTIAL_EVERY: usize = RATE as usize * 7 / 10;
/// Nejdelší JSON a zvuk v jednom rámci (ochrana před rozbitým proudem).
const MAX_JSON: usize = 1 << 20;
const MAX_DATA: usize = 64 << 20;

type Frame = (Value, Vec<u8>);

fn read_frame(r: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut head = [0u8; 8];
    match r.read_exact(&mut head) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let len =
        |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]) as usize;
    let (json_len, data_len) = (len(0), len(4));
    if json_len > MAX_JSON || data_len > MAX_DATA {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "rámec je moc velký",
        ));
    }
    let mut body = vec![0u8; json_len];
    r.read_exact(&mut body)?;
    let mut data = vec![0u8; data_len];
    r.read_exact(&mut data)?;
    let v =
        serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some((v, data)))
}

/// Zápis rámců z více vláken.
#[derive(Clone)]
struct Out(Arc<Mutex<BufWriter<io::Stdout>>>);

impl Out {
    fn send(&self, v: Value, data: &[u8]) {
        let body = v.to_string();
        let Ok(mut w) = self.0.lock() else { return };
        let ok = w
            .write_all(&(body.len() as u32).to_le_bytes())
            .and_then(|()| w.write_all(&(data.len() as u32).to_le_bytes()))
            .and_then(|()| w.write_all(body.as_bytes()))
            .and_then(|()| w.write_all(data))
            .and_then(|()| w.flush());
        if ok.is_err() {
            std::process::exit(0); // démon zavřel druhý konec
        }
    }
}

fn to_f32(pcm: &[u8]) -> Vec<f32> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

fn to_pcm(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect()
}

/// Model dává před větu asi půl vteřiny ticha a za ni ještě víc: první zvuk by přišel pozdě a mezi větami
/// by byly dlouhé pauzy. Nechá kousek ticha, ať se neusekne náběh hlásky ani dozvuk.
fn without_silence(samples: &[f32], rate: usize) -> &[f32] {
    const QUIET: f32 = 0.0012;
    let loud = |s: &f32| s.abs() > QUIET;
    let (Some(first), Some(last)) = (samples.iter().position(loud), samples.iter().rposition(loud)) else {
        return samples;
    };
    &samples[first.saturating_sub(rate / 50)..samples.len().min(last + rate / 5)]
}

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_string)
}

/// Jméno, na které Golem slyší, s váhou nápovědy. Vyšší už si jméno vymýšlela („Volám kvůli…“ → „Golem…“).
const HOTWORDS: &str = "Goleme :4.5\ngoleme :4.5\nGolem :1.5\ngolem :1.5\n";
/// Písmena, která může mít česky mluvená věta (i s cizími slovy bez diakritiky).
const CZECH: &str = "aábcčdďeéěfghiíjklmnňoópqrřsštťuúůvwxyýzž";
/// Výstupy za slovníkem: délky kroku modelu TDT.
const DURATIONS: usize = 5;

/// Může být kousek slova z české věty? Řídicí značky a interpunkce projdou, polské spřežky ne („Dobrze“).
/// Samotné „rz“ zůstává, model z něj skládá „mrzí“.
fn czech_token(t: &str) -> bool {
    let low = t.to_lowercase();
    t.starts_with('<')
        || low == "rz"
        || low.chars().filter(|c| c.is_alphabetic()).all(|c| CZECH.contains(c))
            && !["rz", "cz", "sz"].iter().any(|p| low.contains(p))
}

/// Model si jazyk krátké věty tipuje sám a „Řekni“ pak vyšlo azbukou. Ve výstupní vrstvě se proto srazí
/// kousky slov s cizími písmeny; velikost souboru ani rychlost se nemění.
fn czech_joiner(joiner: &[u8], tokens: &str) -> Option<Vec<u8>> {
    // „Ř 123“: číslo řádku je pořadí ve výstupu
    let tokens: Vec<&str> = tokens
        .lines()
        .filter_map(|l| l.rsplit_once(' ').map(|(t, _)| t))
        .collect();
    let bytes = (tokens.len() + DURATIONS) * 4;
    // pole `raw_data` (ONNX TensorProto č. 9) o velikosti posunů výstupní vrstvy
    let mut head = vec![0x4a];
    let mut n = bytes;
    while n >= 128 {
        head.push((n % 128) as u8 | 128);
        n /= 128;
    }
    head.push(n as u8);
    let mut found = joiner
        .windows(head.len())
        .enumerate()
        .filter(|(i, w)| *w == head && i + head.len() + bytes <= joiner.len())
        .map(|(i, _)| i + head.len())
        .filter(|&at| {
            joiner[at..at + bytes].as_chunks::<4>().0.iter().all(|b| f32::from_le_bytes(*b).abs() < 1000.0)
        });
    let at = found.next()?;
    if found.next().is_some() {
        return None; // jiný model, než čekáme
    }
    let mut out = joiner.to_vec();
    for (i, _) in tokens.iter().enumerate().filter(|(_, t)| !czech_token(t)) {
        let b = &mut out[at + i * 4..at + i * 4 + 4];
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) - 50.0;
        b.copy_from_slice(&v.to_le_bytes());
    }
    Some(out)
}

/// Uloží soubor, jen když se liší, a vrátí jeho cestu.
fn keep(dir: &str, name: &str, data: &[u8]) -> io::Result<String> {
    let path = format!("{dir}/{name}");
    if std::fs::read(&path).ok().as_deref() != Some(data) {
        std::fs::create_dir_all(dir)?;
        std::fs::write(&path, data)?;
    }
    Ok(path)
}

/// Přepis. `mic` = řeč uživatele: zná jméno Golema a v češtině nepíše cizími písmeny. Bez něj je to
/// nahrávka v libovolném jazyce (zvuk videa).
fn recognizer(cfg: &Value, mic: bool) -> Result<OfflineRecognizer, String> {
    let dir = text(cfg, "stt").ok_or("chybí cesta k modelu přepisu")?;
    let f = |n: &str| Some(format!("{dir}/{n}"));
    let mut c = OfflineRecognizerConfig::default();
    let mut joiner = f("joiner.int8.onnx");
    if let Some(cache) = text(cfg, "cache").filter(|_| mic) {
        if cfg["language"] == "cs" {
            let made = std::fs::read(format!("{dir}/joiner.int8.onnx"))
                .ok()
                .zip(std::fs::read_to_string(format!("{dir}/tokens.txt")).ok())
                .and_then(|(j, t)| czech_joiner(&j, &t))
                .and_then(|j| keep(&cache, "joiner-cs.onnx", &j).ok());
            match made {
                Some(p) => joiner = Some(p),
                None => eprintln!("přepis běží bez úpravy pro češtinu"),
            }
        }
        match keep(&cache, "hotwords.txt", HOTWORDS.as_bytes()) {
            Ok(p) => {
                c.decoding_method = Some("modified_beam_search".into());
                c.hotwords_file = Some(p);
                c.hotwords_score = 3.0;
                c.model_config.modeling_unit = Some("bpe".into());
                c.model_config.bpe_vocab = f("bpe.vocab");
            }
            Err(e) => eprintln!("přepis běží bez nápovědy jména: {e}"),
        }
    }
    c.model_config.transducer = OfflineTransducerModelConfig {
        encoder: f("encoder.int8.onnx"),
        decoder: f("decoder.int8.onnx"),
        joiner,
    };
    c.model_config.tokens = f("tokens.txt");
    c.model_config.model_type = Some("nemo_transducer".into());
    c.model_config.num_threads = cfg["threads"].as_i64().unwrap_or(3) as i32;
    OfflineRecognizer::create(&c).ok_or("model přepisu nejde načíst".into())
}

/// Uši: přepis a detekce řeči (jedno vlákno, aby se přepisy nepraly o jádra).
struct Ears {
    stt: OfflineRecognizer,
    czech: Option<czech::Czech>,
    /// Přepis nahrávek ve všech jazycích; načte se, až je potřeba.
    files: Option<OfflineRecognizer>,
    cfg: Value,
    vad: VadModelConfig,
    /// Ticho po hotové větě; po větě bez tečky se čeká dvakrát tak dlouho.
    silence: usize,
    streams: HashMap<u64, Stream>,
    out: Out,
}

struct Stream {
    vad: VoiceActivityDetector,
    /// Zbytek kratší než jedno okno.
    rest: Vec<f32>,
    /// Posledních pár set ms ticha, za řeči celá rozdělaná věta.
    recent: Vec<f32>,
    speaking: bool,
    since_partial: usize,
    /// Přepsaný kus, který ještě může pokračovat.
    held: Option<Held>,
}

struct Held {
    samples: Vec<f32>,
    text: String,
    ms: u64,
    /// Ticho od konce řeči ve vzorcích.
    quiet: usize,
}

impl Ears {
    fn new(cfg: &Value, out: Out) -> Result<Self, String> {
        let stt = recognizer(cfg, true)?;
        let vad = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: text(cfg, "vad"),
                threshold: 0.4, // potlačení ozvěny ztiší uživatele, když mluví přes Golema
                min_silence_duration: PAUSE_S,
                min_speech_duration: 0.12,
                window_size: WINDOW as i32,
                max_speech_duration: 28.0,
            },
            sample_rate: RATE,
            num_threads: 1,
            ..Default::default()
        };
        let silence = (cfg["silence_s"].as_f64().unwrap_or(0.5) * f64::from(RATE)) as usize;
        Ok(Self {
            stt,
            czech: czech::Czech::start(cfg),
            files: None,
            cfg: cfg.clone(),
            vad,
            silence,
            streams: HashMap::new(),
            out,
        })
    }

    fn decode(&self, samples: &[f32]) -> String {
        let cpu = || Self::decode_with(&self.stt, samples);
        match self.czech.as_ref().and_then(|c| c.decode(samples)) {
            None => cpu(),
            // model na procesoru slyší krátká slova špatně, ale ze šumu nevyrobí nic
            Some(t) if t.split(' ').count() <= DOUBT_WORDS && cpu().is_empty() => String::new(),
            Some(t) => t,
        }
    }

    fn decode_with(stt: &OfflineRecognizer, samples: &[f32]) -> String {
        let s = stt.create_stream();
        s.accept_waveform(RATE, samples);
        stt.decode(&s);
        s.get_result()
            .map(|r| r.text.trim().to_string())
            .unwrap_or_default()
    }

    fn handle(&mut self, v: &Value, data: &[u8]) {
        let id = v["id"].as_u64().unwrap_or(0);
        match v["op"].as_str().unwrap_or_default() {
            "transcribe" => {
                let t = Instant::now();
                if self.files.is_none() {
                    self.files = recognizer(&self.cfg, false).ok();
                }
                let text = Self::decode_with(self.files.as_ref().unwrap_or(&self.stt), &to_f32(data));
                self.out.send(
                    json!({"id": id, "text": text, "ms": t.elapsed().as_millis() as u64}),
                    &[],
                );
            }
            "listen" => match VoiceActivityDetector::create(&self.vad, 40.0) {
                Some(vad) => {
                    self.streams.insert(
                        id,
                        Stream {
                            vad,
                            rest: vec![],
                            recent: vec![],
                            speaking: false,
                            since_partial: 0,
                            held: None,
                        },
                    );
                    self.out.send(json!({"id": id, "event": "listening"}), &[]);
                }
                None => self.out.send(
                    json!({"id": id, "event": "error", "error": "detektor řeči nejde načíst"}),
                    &[],
                ),
            },
            "audio" => {
                if let Some(mut s) = self.streams.remove(&id) {
                    self.audio(id, &mut s, &to_f32(data));
                    self.streams.insert(id, s);
                }
            }
            "unlisten" => {
                if let Some(mut s) = self.streams.remove(&id) {
                    // co je rozdělané, ještě přepsat (puštěné tlačítko uprostřed slova)
                    if v["discard"].as_bool() != Some(true) {
                        s.vad.flush();
                        self.finished(id, &mut s);
                        self.emit(id, &mut s);
                    }
                    self.out.send(json!({"id": id, "event": "closed"}), &[]);
                }
            }
            _ => {}
        }
    }

    fn audio(&self, id: u64, s: &mut Stream, samples: &[f32]) {
        s.rest.extend_from_slice(samples);
        let whole = s.rest.len() / WINDOW * WINDOW;
        for w in s.rest[..whole].chunks_exact(WINDOW) {
            s.vad.accept_waveform(w);
        }
        s.recent.extend_from_slice(&s.rest[..whole]);
        s.rest.drain(..whole);
        let now = s.vad.detected();
        if now && !s.speaking {
            s.speaking = true;
            s.since_partial = 0;
            // pokračování po krátké pauze není nový začátek
            if s.held.is_none() {
                self.out.send(json!({"id": id, "event": "speech"}), &[]);
            }
        }
        self.finished(id, s);
        if s.speaking && now {
            s.since_partial += whole;
            if s.since_partial >= PARTIAL_EVERY {
                s.since_partial = 0;
                let mut text = self.decode(&s.recent);
                if let Some(h) = &s.held {
                    text = format!("{} {text}", h.text);
                }
                if !text.trim().is_empty() {
                    self.out.send(
                        json!({"id": id, "event": "partial", "text": text.trim()}),
                        &[],
                    );
                }
            }
            return;
        }
        if s.recent.len() > PREROLL {
            s.recent.drain(..s.recent.len() - PREROLL);
        }
        if let Some(h) = &mut s.held {
            h.quiet += whole;
            let done = h.text.ends_with(['.', '?', '!', '…']);
            if h.quiet >= if done { self.silence } else { self.silence * 2 } {
                self.emit(id, s);
            }
        }
    }

    /// Úseky, po kterých je pauza: přepsat hned, odeslat až po dost dlouhém tichu.
    fn finished(&self, id: u64, s: &mut Stream) {
        while !s.vad.is_empty() {
            if let Some(seg) = s.vad.front() {
                let t = Instant::now();
                let mut samples = s.held.take().map(|h| h.samples).unwrap_or_default();
                // `recent` je tentýž úsek i s předstihem
                let whole = s.recent.len() >= seg.samples().len();
                samples.extend_from_slice(if whole { &s.recent } else { seg.samples() });
                let text = self.decode(&samples);
                let long = samples.len() > RATE as usize * 25;
                s.held = Some(Held {
                    samples,
                    text,
                    ms: t.elapsed().as_millis() as u64,
                    quiet: (PAUSE_S * RATE as f32) as usize,
                });
                if long {
                    self.emit(id, s);
                }
            }
            s.vad.pop();
            s.speaking = false;
            s.since_partial = 0;
            let keep = s.recent.len().saturating_sub(GAP);
            s.recent.drain(..keep);
        }
    }

    fn emit(&self, id: u64, s: &mut Stream) {
        if let Some(h) = s.held.take() {
            let audio_s = h.samples.len() as f32 / RATE as f32;
            self.out.send(
                json!({"id": id, "event": "text", "text": h.text, "ms": h.ms, "audio_s": audio_s}),
                &[],
            );
        }
    }
}

/// Ústa: jeden model, hlasy podle čísla mluvčího.
struct Mouth {
    tts: OfflineTts,
    out: Out,
    hushed: Arc<AtomicU64>,
}

impl Mouth {
    fn new(cfg: &Value, out: Out, hushed: Arc<AtomicU64>) -> Result<Self, String> {
        let dir = text(cfg, "tts").ok_or("chybí cesta k modelu řeči")?;
        let f = |n: &str| Some(format!("{dir}/{n}"));
        let supertonic = OfflineTtsSupertonicModelConfig {
            duration_predictor: f("duration_predictor.int8.onnx"),
            text_encoder: f("text_encoder.int8.onnx"),
            vector_estimator: f("vector_estimator.int8.onnx"),
            vocoder: f("vocoder.int8.onnx"),
            tts_json: f("tts.json"),
            unicode_indexer: f("unicode_indexer.bin"),
            voice_style: f("voice.bin"),
        };
        let model = OfflineTtsModelConfig {
            supertonic,
            num_threads: cfg["threads"].as_i64().unwrap_or(3) as i32,
            ..Default::default()
        };
        let tts = OfflineTts::create(&OfflineTtsConfig {
            model,
            max_num_sentences: 1,
            ..Default::default()
        })
        .ok_or("model řeči nejde načíst")?;
        Ok(Self { tts, out, hushed })
    }

    fn speak(&self, v: &Value, seq: u64) {
        let id = v["id"].as_u64().unwrap_or(0);
        let stop = {
            let h = self.hushed.clone();
            move || h.load(Ordering::SeqCst) >= seq
        };
        if stop() {
            self.out.send(json!({"id": id, "stopped": true}), &[]);
            return;
        }
        let cfg = GenerationConfig {
            sid: v["sid"].as_i64().unwrap_or(0) as i32,
            speed: v["speed"].as_f64().unwrap_or(1.0) as f32,
            num_steps: v["steps"].as_i64().unwrap_or(5) as i32,
            extra: Some(HashMap::from([(
                "lang".to_string(),
                json!(v["lang"].as_str().unwrap_or("cs")),
            )])),
            ..Default::default()
        };
        // CString uvnitř knihovny nesnese nulový znak
        let said = v["text"].as_str().unwrap_or_default().replace('\0', " ");
        let t = Instant::now();
        let check = stop.clone();
        let audio =
            self.tts
                .generate_with_config(&said, &cfg, Some(move |_: &[f32], _: f32| !check()));
        match audio {
            _ if stop() => self.out.send(json!({"id": id, "stopped": true}), &[]),
            Some(a) if !a.samples().is_empty() => self.out.send(
                json!({"id": id, "rate": a.sample_rate(), "ms": t.elapsed().as_millis() as u64}),
                &to_pcm(without_silence(a.samples(), a.sample_rate() as usize)),
            ),
            _ => self
                .out
                .send(json!({"id": id, "error": "z textu nevznikl zvuk"}), &[]),
        }
    }
}

fn run() -> Result<(), String> {
    let mut input = BufReader::new(io::stdin());
    let out = Out(Arc::new(Mutex::new(BufWriter::new(io::stdout()))));
    let Some((init, _)) = read_frame(&mut input).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let t = Instant::now();
    // oba modely naráz: načtení trvá jen jako to delší
    let (ears_tx, ears_rx) = mpsc::channel::<Frame>();
    let (mouth_tx, mouth_rx) = mpsc::channel::<(Value, u64)>();
    let hushed = Arc::new(AtomicU64::new(0));
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let ears = {
        let (init, out, ready) = (init.clone(), out.clone(), ready_tx.clone());
        std::thread::spawn(move || match Ears::new(&init, out) {
            Ok(mut e) => {
                let _ = ready.send(Ok(()));
                for (v, data) in ears_rx {
                    e.handle(&v, &data);
                }
            }
            Err(e) => {
                let _ = ready.send(Err(e));
            }
        })
    };
    let mouth = {
        let (init, out, hushed) = (init, out.clone(), hushed.clone());
        std::thread::spawn(move || match Mouth::new(&init, out, hushed) {
            Ok(m) => {
                let _ = ready_tx.send(Ok(()));
                for (v, seq) in mouth_rx {
                    m.speak(&v, seq);
                }
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        })
    };
    for _ in 0..2 {
        ready_rx
            .recv()
            .map_err(|_| "načítání modelů spadlo".to_string())??;
    }
    out.send(
        json!({"event": "ready", "ms": t.elapsed().as_millis() as u64}),
        &[],
    );

    let mut seq = 0u64;
    while let Some((v, data)) = read_frame(&mut input).map_err(|e| e.to_string())? {
        match v["op"].as_str().unwrap_or_default() {
            "speak" => {
                seq += 1;
                let _ = mouth_tx.send((v, seq));
            }
            "hush" => hushed.store(seq, Ordering::SeqCst),
            _ => {
                let _ = ears_tx.send((v, data));
            }
        }
    }
    drop((ears_tx, mouth_tx));
    let _ = (ears.join(), mouth.join());
    Ok(())
}

/// Windows program bez okna samy přesouvají do úsporného režimu; přepis pak trval 2–5 s místo 0,7 s.
#[cfg(windows)]
fn full_speed() {
    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control: u32,
        state: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn SetProcessInformation(process: *mut std::ffi::c_void, class: i32, info: *const PowerThrottling, size: u32) -> i32;
    }
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const EXECUTION_SPEED: u32 = 1;
    let off = PowerThrottling { version: 1, control: EXECUTION_SPEED, state: 0 };
    // SAFETY: struktura odpovídá PROCESS_POWER_THROTTLING_STATE a volání si ji jen přečte
    let ok = unsafe {
        SetProcessInformation(GetCurrentProcess(), PROCESS_POWER_THROTTLING, &off, size_of::<PowerThrottling>() as u32)
    };
    if ok == 0 {
        eprintln!("úsporný režim nejde vypnout: {}", io::Error::last_os_error());
    }
}

#[cfg(not(windows))]
fn full_speed() {}

fn main() {
    full_speed();
    if let Err(e) = run() {
        Out(Arc::new(Mutex::new(BufWriter::new(io::stdout()))))
            .send(json!({"event": "failed", "error": e}), &[]);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_letters_are_pushed_down() {
        assert!(czech_token("▁Řek") && czech_token("rz") && czech_token("<blk>") && czech_token("▁web") && czech_token("?"));
        assert!(!czech_token("rze") && !czech_token("▁п") && !czech_token("▁ł") && !czech_token("Œ"));
        let tokens = "a 0\n▁п 1\nř 2\n";
        let mut file = vec![7, 7, 0x4a, 32];
        file.extend((0..8).flat_map(|i| (i as f32).to_le_bytes()));
        file.push(9);
        let out = czech_joiner(&file, tokens).unwrap();
        let v = |i: usize| f32::from_le_bytes(out[4 + i * 4..8 + i * 4].try_into().unwrap());
        assert_eq!((v(0), v(1), v(2), v(7)), (0.0, -49.0, 2.0, 7.0));
        assert_eq!(out.len(), file.len());
        assert!(czech_joiner(&[1, 2, 3], tokens).is_none(), "jiný model se nechá být");
    }

    #[test]
    fn silence_around_speech_is_cut() {
        let mut s = vec![0.0; 500];
        s.extend([0.5; 100]);
        s.extend(vec![0.0; 700]);
        let cut = without_silence(&s, 1000);
        assert_eq!(cut.len(), 20 + 100 + 199);
        assert_eq!(cut[20], 0.5);
        assert_eq!(without_silence(&[0.0; 30], 1000).len(), 30, "samé ticho nechá být");
        assert_eq!(without_silence(&[0.5; 30], 1000).len(), 30);
    }
}
