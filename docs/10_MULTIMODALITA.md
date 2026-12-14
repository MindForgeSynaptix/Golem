# 10 – Multimodalita: hlas, vidění, obrázky, zvuky, hudba, video, computer use

Všechny GPU úlohy jdou přes **GPU arbiter** ([03 kap. 9](03_MODEL_A_INFERENCE.md)).
Výstupy (obrázky, audio, video) se ukládají do blob store a v UI se zobrazují jako přílohy.

## 1. Hlas – ovládání i konverzace (golem-media::voice, Rust)

```
cpal (mikrofon, 16 kHz mono)
  → Silero VAD (sherpa-onnx/ort, CPU)
  → aktivace: push-to-talk (globální zkratka, Tauri) | wake word „Golem“ (sherpa-onnx KWS) | trvalý režim
  → STT stream: Parakeet TDT 0.6B v3 (sherpa-onnx, CPU, 25 evropských jazyků vč. češtiny)
                fallback Whisper large-v3-turbo (whisper.cpp/whisper-rs, CUDA lease ~1 GB)
  → router záměru:  příkaz (gramatika/klasifikace)  |  konverzace (agent, profil voice)
  → odpověď stream → dělení na věty → TTS stream
       čeština: Piper cs_CZ (sherpa-onnx, CPU, okamžité) → Pocket TTS Czech (klon hlasu, CPU realtime)
                → XTTS-v2 (GPU, klonování; pozor na licenci CPML)
       angličtina: Kokoro-82M (CPU)
  → cpal přehrávání
  ◄ barge-in: VAD během přehrávání → stop TTS, zrušit generování, poslouchat
```

| Funkce | Popis |
|---|---|
| Hlasové příkazy | „Golem, nový projekt…“, „spusť testy“, „stop“, „přepni na kodéra“, „přečti poslední odpověď“ – deterministická gramatika pro časté příkazy (nulová latence), ostatní přes LLM s JSON schématem |
| Diktování | přepis do vstupního pole s interpunkcí |
| Hlasová konverzace | profil `voice`: reasoning off, krátké odpovědi, Markdown → mluvená forma (čísla, zkratky) |
| Potvrzení akcí hlasem | „Mám smazat 3 soubory? Řekni ano nebo ne.“ – rizikové akce vyžadují jasné „ano“ |
| Hlasy person | každá persona má vlastní hlas (klon z ukázky uživatele jen se souhlasem) |
| Latence – cíl | konec řeči → první zvuk < 1,5 s (STT ~200 ms, LLM první věta ~0,8 s, TTS ~150 ms) |

Volitelně později: plně duplexní speech-to-speech model (až bude rozumný pro češtinu a 8 GB).

## 2. Vidění

- Hlavní model Qwen4 + `mmproj-F16` (~0,9 GB VRAM): popis obrázků, screenshoty, diagramy,
  grafy, OCR-like čtení textu, kontrola UI (web-app-visual-check), snímky videa.
- Naměřeno: obrázek 512² ~8 s. Velké obrázky se zmenšují (`--image-max-tokens` podle potřeby).
- **Čtečka na CPU** (Strata `--vision cpu`, llama.cpp `--no-mmproj-offload`): ~0,9 GB VRAM zůstane
  expertům modelu, obrázek trvá déle (LocalAI: 15 s místo 8 s). Co se vyplatí víc, rozhodne F0
  benchmark; Strata pod 24 GB VRAM volí CPU sama.
- Video analýza: ffmpeg vybere klíčové snímky → vision → shrnutí s časovými značkami.

## 3. Generování obrázků (sd-server, stable-diffusion.cpp)

| Model | Kvalita / rychlost | Stav |
|---|---|---|
| SDXL Turbo q8_0 (4,2 GB) | rychlé (1–4 kroky), střední kvalita | **už staženo** v `LocalAI/imagegen/models` |
| Z-Image Turbo (GGUF Q4 + LLM text encoder) | vysoká kvalita, málo kroků | doporučený upgrade |
| FLUX.2 klein (4B, GGUF) | vysoká kvalita, dobrý text v obraze | alternativa |
| Qwen-Image-Edit / FLUX.1 Kontext | editace obrázků | těžké – s `--offload-to-cpu`, fáze 4+ |

- Binárka: `LocalAI/imagegen/bin/sd-server.exe` (Vulkan build); doporučeno doplnit CUDA build.
- Nástroje: `image_generate(prompt, negative, size, steps, seed, model)`,
  `image_edit(image, instrukce, maska?)`, `image_upscale`, `image_variations`.
- Prompt enhancer: LLM (profil `fast`) přepíše český popis na optimální prompt pro model.
- Úspora VRAM: `--offload-to-cpu`, `--backend te=cpu` (text encoder na CPU), `--params-backend`.
- Přepnutí GPU z chatu na obrázek: s backendem Strata GPU arbiter jen zmenší expert cache
  (`POST /v1/vram`) a chat běží dál; s llama.cpp uloží KV relace na disk a LLM uspí (docs/03 kap. 9).

## 4. Zvukové efekty

| Model | Poznámka |
|---|---|
| Stable Audio Open Small (341M) | rychlý, krátké klipy, běží i na slabém HW |
| Stable Audio Open 1.0 | 44,1 kHz stereo do 47 s, ~6–8 GB VRAM |
| (sledovat) Stable Audio 3 small/medium, Woosh (Sony), MOSS-SoundEffect | Woosh distilled chce ~12 GB |

Licence: Stability AI Community License – ověřit podmínky před komerčním použitím.
Nástroj `sfx_generate(prompt, duration, seed)` → WAV/OGG blob.

## 5. Hudba

- **ACE-Step 1.5** (MIT, leden 2026; XL varianty duben 2026). Pro 4–8 GB VRAM model 2B turbo.
- Nástroj `music_generate(style/tags, lyrics?, duration, bpm?, key?, seed)`; podpora
  českých textů ověřit (vícejazyčné texty model podporuje, kvalita češtiny = test).
- Workflow „píseň“: LLM napíše text a strukturu (sloka/refrén) → ACE-Step → náhled → úpravy
  (repaint/extend části, pokud verze podporuje).
- Alternativa pro real-time: Magenta RT (800M) – sledovat.

## 6. Řeč jako výstup (TTS nástroj)

`tts_speak(text, voice, lang, speed)` → audio blob (pro audioknihy, narace, dabing videí).

## 7. Video (volitelně, fáze 8)

- Generování: Wan 2.x přes stable-diffusion.cpp – na 8 GB pomalé (minuty na sekundy videa).
- Skládání: ffmpeg (je nainstalovaný) – obrázky + hudba + TTS → video (slideshow, titulky).

## 8. Computer use (ovládání GUI)

```
screen_capture (xcap) → Qwen4 vision: „co je na obrazovce, kde je tlačítko X“
   + Windows UI Automation strom (uiautomation) – přesné prvky, názvy, stav (spolehlivější než pixely)
→ akce: click(element|x,y), type(text), key(combo), scroll, drag (enigo)
→ ověření: nový screenshot
```

Bezpečnost: computer use je samostatná úroveň oprávnění, každá relace začíná výběrem povolených
aplikací; v prohlížeči jen přes CDP (`browser_*`) s vlastním profilem; žádné zadávání hesel ani
platebních údajů; potvrzení nevratných akcí. Viz [11_BEZPECNOST.md](11_BEZPECNOST.md).

## 8a. Kreativní aplikace přes MCP

| Aplikace | Integrace | Poznámka |
|---|---|---|
| **Blender 5.1+** | oficiální Blender MCP (Blender Lab, `projects.blender.org/lab/blender_mcp`, GPL-3.0), most na `127.0.0.1:9876` | scény, modely, Python v Blenderu; nástroje spouští Python → policy `ask`. Poučení z `poznámky`: před novým během ukončit starý, změřit rychlost na malém vzorku |
| Godot / Unity / Unreal | MCP servery komunit (Unsloth Studio je integruje) | F8, podle potřeby |

Most bez autentizace nechat jen na loopbacku.

## 9. Dokumenty

PDF (text přes pdfium; skeny přes vision/OCR), DOCX/XLSX/PPTX (Python worker `doc`),
obrázky tabulek → strukturovaná data (vision + JSON schéma).
