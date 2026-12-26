# 10 – Multimodalita: hlas, vidění, obrázky, zvuky, hudba, video, computer use

Všechny GPU úlohy jdou přes **GPU arbiter** ([03 kap. 9](03_MODEL_A_INFERENCE.md)).
Výstupy (obrázky, audio, video) se ukládají do blob store a v UI se zobrazují jako přílohy.

## 1. Hlas – ovládání i konverzace

> **Stav: ✅ hotovo (F4)**, cíl latence nesplněný – `eval/reports/F4-hlas.md`. Mikrofon a přehrávání má okno
> aplikace (Web Audio, potlačení ozvěny prohlížeče), ne `cpal`. Modely běží v pomocném programu
> `golem-voice` (`tools/golem-voice`, sherpa-onnx, CPU); přesnější čeština je volitelná a běží na grafické kartě.

```
mikrofon v UI (16 kHz mono) ──/api/voice──► démon ──► golem-voice
  → Silero VAD
  → aktivace: tlačítko hovoru | zkratka (Ctrl+F9) | oslovení „Goleme, …“ poznané z přepisu
  → STT: CzechSpeech na kartě (čeština, když je stažená a je pro ni místo), jinak Parakeet TDT 0.6B v3 na CPU
  → příkaz (pevná gramatika) | konverzace (agent, profil voice)
  → odpověď se po větách mluví: Supertonic 3 (čeština i angličtina, 6 hlasů)
  ◄ skočení do řeči: řeč během přehrávání umlčí Golema a zruší generování
```

| Funkce | Popis |
|---|---|
| Hlasové příkazy | „Golem, nový projekt…“, „spusť testy“, „stop“, „přepni na kodéra“, „přečti poslední odpověď“ – deterministická gramatika pro časté příkazy (nulová latence), ostatní přes LLM s JSON schématem |
| Diktování | přepis do vstupního pole s interpunkcí |
| Hlasová konverzace | profil `voice`: reasoning off, krátké odpovědi, Markdown → mluvená forma (čísla, zkratky) |
| Potvrzení akcí hlasem | „Smím…? Řekni ano, povoluji, nebo ne.“ Dokud Golem čeká na souhlas, bere i opakování a drobný přeslech („Povoluje, povoluje“, „Poholuji“); neznámé slovo nebo ano i ne naráz souhlas není a Golem řekne, co slyšel (`golem-media/src/spoken.rs`, `consent`) |
| Hlasy person | každá persona má vlastní hlas (klon z ukázky uživatele jen se souhlasem) |
| Latence – cíl | konec řeči → první zvuk < 1,5 s (STT ~200 ms, LLM první věta ~0,8 s, TTS ~150 ms); změřeno 4,0 s (3,1–5,9) |
| Čeština a jméno | přepis z mikrofonu v češtině nepíše cizími písmeny a má napovězené „Goleme“; přeslechnuté jméno se opraví (`eval/reports/F9-hlas-prepis.md`) |
| Přesnější čeština | CzechSpeech (Whisper large-v3-turbo doladěný na češtinu) ve `whisper-server`, knihovny pro kartu si půjčí z llama.cpp; `[voice] czech`, doplněk `voice-cs`, asi 0,9 GB karty. Model je CC BY-NC 4.0, jen pro nekomerční použití, proto není součástí instalace. Bez něj, bez místa na kartě (Q4 s kontextem 128K na 8 GB) nebo po dvou chybách přepisuje Parakeet. Z kašle nebo mručení si Whisper vymýšlí slova, i „Ano.“; krátká věta proto platí, jen když ji slyší jistě, nebo když podobně slyší i Parakeet, a samotné „hmm“ či „aha“ se zahodí (`tools/golem-voice/src/noise.rs`) |
| Příprava odpovědi | model čte pokyn a jistou část přepisu už během mluvení (`golem-server/src/prepare.rs`), po konci věty jen zbytek |
| Hlášky při čekání | než model odpoví, zazní předem namluvené „Hmm.“ nebo „Jdu na to.“ (za 0,8–1,2 s); po 2,5 s ticha se Golem ozve i na krátkou větu, u čtení zadání řekne, že čte, a při dlouhé práci se ozve po 12, 25, 50 a 90 s; `[voice] fillers` = fun / plain / off, znění `[voice.phrases.<jazyk>]`, pro jeden hlas `[voice.phrases.<jazyk>-<hlas>]` (`golem-app/src/fillers.rs`) |

Volitelně později: plně duplexní speech-to-speech model (až bude rozumný pro češtinu a 8 GB).

## 2. Vidění

- Hlavní model Qwen4 + `mmproj-F16` (~0,9 GB VRAM): popis obrázků, screenshoty, diagramy,
  grafy, OCR-like čtení textu, kontrola UI (web-app-visual-check), snímky videa.
- Naměřeno: obrázek 512² ~8 s. Velké obrázky se zmenšují (`--image-max-tokens` podle potřeby).
- **Čtečka na CPU** (Strata `--vision cpu`, llama.cpp `--no-mmproj-offload`): ~0,9 GB VRAM zůstane
  expertům modelu, obrázek trvá déle (LocalAI: 15 s místo 8 s). Co se vyplatí víc, rozhodne F0
  benchmark; Strata pod 24 GB VRAM volí CPU sama.
- **Stav: ✅** obrázky v chatu, v `read` a v knowledge base (obrázky se zmenšují na 1400 bodů).
- Video analýza ✅ `video_look`: ffmpeg vybere snímky, přidá časy a přepíše řeč (Parakeet).

## 3. Generování obrázků (stable-diffusion.cpp)

> **Stav: ✅ hotovo (F4)** – `eval/reports/F4-obrazky.md`. Místo trvale běžícího `sd-server` se pro každý
> obrázek spustí `sd-cli` (CUDA build v `model/bin/sdcpp`): po skončení nezůstane na GPU nic a pád nic nestrhne.

| Model | Kvalita / rychlost | Stav |
|---|---|---|
| FLUX.2 klein 4B Q8 | 1024² za 10–12 s, umí i úpravy předlohy | ✅ |
| Z-Image Turbo Q6 | 1024² za 22 s, přesněji drží zadání | ✅ |
| SDXL Turbo q8_0 | starší, v `LocalAI/imagegen/models` | nepoužívá se |

- Nástroj `image_generate(prompt, format, edit, seed, look, save_as)`: `edit` jsou předlohy k úpravě, `look`
  ukáže výsledek modelu ke kontrole. Příkaz `golem image`, nastavení `[media.image]`.
- Popis pro model píše agent sám a anglicky (pokyny má v popisu nástroje), zvláštní enhancer není.
- Přepnutí GPU: arbiter uloží KV relace na disk, odloží LLM a po obrázku ho vrátí (docs/03 kap. 9).
- ⬜ `image_upscale` a úprava maskou.

## 4. Zvukové efekty

> **Stav: ✅ hotovo (F4)** – `eval/reports/F4-zvuk.md`.

Stable Audio 3 Small SFX (Q8, 1,7 GB) přes `audiocpp_cli` (audio.cpp, CUDA), bez Pythonu. Efekt 6 s za 3 s.
Nástroj `sfx_generate(prompt, seconds, seed, save_as)`, příkaz `golem sfx`, nastavení `[media.audio]`.
Licence Stability AI Community: zdarma do 1 mil. USD ročních příjmů.

## 5. Hudba

> **Stav: ✅ hotovo (F4)** – `eval/reports/F4-zvuk.md`.

- **ACE-Step 1.5 Turbo** (MIT, Q8, 6,2 GB) přes stejný program. Skladba 60 s za 24 s, špička 6,6 GB VRAM.
- Nástroj `music_generate(style, lyrics, language, bpm, seconds, seed, save_as)`, příkaz `golem music`.
- České texty model zpívá (ověřeno zpětným přepisem). Zazpívá asi 0,75 slova za sekundu, délka se proto řídí
  textem a moc dlouhý text se vrátí ke zkrácení.
- ⬜ úpravy hotové písně (repaint, extend).

## 6. Řeč jako výstup (TTS nástroj)

✅ `tts_speak(text, voice, lang, speed)` → nahrávka v knihovně médií (audioknihy, narace, dabing videí).

## 7. Video

- Skládání ✅ `video_make`: scény (obrázek, klip, titulková karta), titulky, namluvené věty, hudba, která se pod
  řečí ztiší. ffmpeg, jen CPU, nastavení `[media.video]` – `eval/reports/F4-video.md`.
- Generování (fáze 8): Wan 2.x přes stable-diffusion.cpp – na 8 GB pomalé (minuty na sekundy videa).

## 8. Computer use (ovládání GUI)

> **Stav: ✅ hotovo (F4)** – `eval/reports/F4-ovladani-pocitace.md`. Jen Windows.

```
screen_apps  – okna, povolení programu pro relaci, spuštění z nabídky Start
screen_look  – prvky okna z Windows UI Automation: [e10] tlačítko „Uložit“ (na přání i snímek pro vidění)
→ akce: screen_click(ref | x, y), screen_type, screen_key, screen_scroll, screen_drag(body)
→ ověření: nástroj sám vrátí, co se v okně změnilo
```

Pracuje v samostatném programu `golem-screen` (crate `uiautomation` a `windows-sys`; `xcap` ani `enigo` nejsou
potřeba), zaseknuté okno tak nezastaví démona. Souřadnice jsou 0–1000 podle okna, nezávisí na rozlišení.

Bezpečnost: každá relace začíná výběrem povolených aplikací a akce se ptají; terminály, prohlížeče, správci
hesel, nastavení systému a Golem sám jsou zakázané; v prohlížeči jen přes CDP (`browser_*`) s vlastním
profilem; do pole na heslo se nepíše. Viz [11_BEZPECNOST.md](11_BEZPECNOST.md).

## 8a. Kreativní aplikace přes MCP

| Aplikace | Integrace | Poznámka |
|---|---|---|
| **Blender 5.1+** | oficiální Blender MCP (Blender Lab, `projects.blender.org/lab/blender_mcp`, GPL-3.0), most na `127.0.0.1:9876` | scény, modely, Python v Blenderu; nástroje spouští Python → policy `ask`. Poučení z `poznámky`: před novým během ukončit starý, změřit rychlost na malém vzorku |
| Blender bez okna | ✅ dovednost `skills/golem/blender-headless` (skript + `blender -b`) | funguje i s 4.2, která je nainstalovaná; oficiální MCP čeká na Blender 5.1+ |
| Godot / Unity / Unreal | MCP servery komunit (Unsloth Studio je integruje) | F8, podle potřeby |

Most bez autentizace nechat jen na loopbacku.

## 9. Dokumenty

> **Stav: ✅ hotovo (F4)** – `eval/reports/F4-obrazky.md`.

PDF (pdfium), DOCX, XLSX, PPTX a další čte `read` i knowledge base jako Markdown. Převádí program `golem-doc`
(Rust, bez Pythonu) v odděleném procesu s časovým limitem. Skeny: `read` se stranou (`page`) ukáže stranu
modelu jako obrázek. Při přidání do knowledge base přečte strany bez textu hlavní model (`golem-app::scan`,
profil `scan`, nejvýš `[kb] scan_pages` najednou). Přepis se ukládá po stranách do `data/cache/scan`, takže
přerušené čtení naváže a nezměněný soubor se nečte znovu; s odebráním dokumentu se smaže. Zkouška na třístránkovém
českém skenu (vyrobený, se šumem a pootočený): bez chyby, i tabulka a prázdná strana, asi 20 s na stranu.

