# 09 – Trenažér (Universal Model Training & Fine-Tuning Studio)

Samostatný modul s vlastním UI („Studio“), ne funkce schovaná v chatu.
Dva režimy: **manuální** (uživatel nastavuje vše) a **autonomní** (agent `trainer` plánuje,
spouští, vyhodnocuje a připravuje nasazení).

## 1. Architektura

```
UI Studio / agent trainer
   │  (job spec JSON – schemas/training-job.schema.json)
   ▼
golem-trainer (Rust)  ── fronta jobů, VRAM odhad, GPU lease, registry modelů, experiment tracking (SQLite)
   │  MCP (stdio lokálně / HTTP+token vzdáleně)
   ▼
python/trainer worker ── Unsloth · TRL · PEFT · Optuna · datasets · llama.cpp convert/quantize
   │
   ├─ lokálně: RTX 4060 8 GB (malé modely)
   └─ vzdáleně: cloud GPU (RunPod / Vast.ai / Modal / vlastní PC) – stejný worker, artefakty zpět
```

Události jobu (`train.progress`: krok, loss, lr, grad norm, tok/s, VRAM, ETA) jdou event busem
do UI (živé grafy) a do experiment trackingu.

**Čím se trénuje:** worker `python/trainer` nad Transformers, PEFT, TRL a bitsandbytes (ADR-019). Složka jobu je
soběstačná, takže stejný job půjde spustit i na jiném stroji; pro Qwen4 na pronajaté GPU s Linuxem je první volbou
Unsloth. Unsloth Studio (AGPL-3.0) by šlo připojit jen jako samostatnou aplikaci přes její MCP, zatím se nepoužívá.

## 2. Realita hardwaru (důležité)

| Cíl | Kde | Metoda | Paměť (zdroj: Unsloth 12/2026) |
|---|---|---|---|
| Malý model ≤ 4B (Qwen3.5 0.8B–4B, Gemma, Llama…) | **lokálně** | QLoRA / LoRA, DPO, GRPO (krátké sekvence) | 4–8 GB VRAM |
| Qwen4-35B-A3B, LoRA jen attention | cloud ≥ 24 GB; lokálně jen experiment s offloadem na SSD | Unsloth GGUF/NF4 | Colab T4: UD-IQ1_S attention LoRA 12,4 GB; Q4_K_XL s `offload_layers="auto"` ~100 s/krok |
| Qwen4-35B-A3B, LoRA včetně expertů | cloud 48–96 GB | NF4 experts-only | 42 GB (NF4), 44 GB (GGUF Q4_K_XL), 57 GB (FP8), 84 GB (BF16) |
| Sloučení LoRA do 16bit modelu | cloud / disk | merge + requantize | ~70 GB disku |

Závěr: **lokálně trénujeme malé modely** (specialisté: router, klasifikátor, embedding
fine-tune, malý kodér), **Qwen4 dotrénováváme na pronajaté GPU** a do GOLEMu se vrací jako
GGUF LoRA adaptér nebo nově kvantizovaný GGUF.

Pozor: LoRA adaptér na tomto HW **zpomalí generování zhruba na polovinu** (hierophant:
22–26 → 11–13 tok/s), protože upravuje i experty na CPU. Pro trvalé nasazení je lepší LoRA
sloučit do vah a znovu kvantizovat (na cloudu), adaptér nechat pro specializované profily.

## 3. Podporované metody

| Kategorie | Metody | Knihovna |
|---|---|---|
| Supervised | SFT, full fine-tuning (malé modely), continued pretraining | TRL, Unsloth |
| PEFT | LoRA, QLoRA, DoRA, adapter training, attention-only / experts LoRA (MoE) | PEFT, Unsloth |
| Preference | DPO, ORPO, KTO, SimPO | TRL |
| RL | GRPO (ověřitelné odměny: testy, matematika, formát), PPO, RLAIF (judge jako odměna) | TRL / Unsloth |
| Komprese | kvantizace (llama-quantize + imatrix), QAT, pruning, distilace (učitel → student) | llama.cpp, TRL |
| Kombinace | model merging (TIES, DARE, SLERP), adapter merger | mergekit |
| Prořezání MoE | **REAP** – odstranění málo používaných expertů před exportem (`FastLanguageModel.reap_prune`) | Unsloth |
| Draft modely | **přetrénování MTP vrstvy po fine-tunu** (jinak EAGLE-3), DFlash2 | Unsloth (`drafter`) |
| Rozhodovací modely | malé „System One“ hlavy z LM pro rychlá rozhodnutí (router, klasifikace) | Unsloth (decision recipe) |
| Export | GGUF (`save_pretrained_gguf`), GGUF LoRA (`save_method="lora"`), safetensors, FP8, NVFP4 | Unsloth, llama.cpp |

## 4. Manuální režim

Průvodce v UI (každé pole má vysvětlení a doporučení podle HW):

- základní model (z registry nebo HF), formát (HF safetensors / GGUF trénink),
- dataset (z Dataset Builderu nebo soubor/HF), šablona chatu,
- metoda, LoRA rank/alpha/dropout, cílové moduly (attention / MLP / experti / vision),
- epochy / kroky, learning rate, scheduler, warmup, batch size, gradient accumulation,
  optimizer (AdamW 8bit, …), precision (BF16 / FP16 / FP8), gradient checkpointing,
- délka sekvence, packing, seed,
- GPU a VRAM limit, místo běhu (lokálně / vzdálený worker),
- výstupní formát (adaptér, GGUF LoRA, sloučený GGUF + kvantizace),
- **VRAM estimátor** před startem (parametry × přesnost + aktivace × seq × batch + optimizer
  stav; kalibrováno naměřenými běhy) → varování „nevejde se, zkus …“.

Presety: `qlora-small-local` (≤ 4B na 4060), `grpo-small-local`, `qwen4-attn-lora-cloud`,
`qwen4-experts-lora-cloud`, `dpo-from-feedback`.

## 5. Autonomní režim (agent `trainer`)

1. Analyzuje základní model (architektura, velikost, licence, šablona).
2. Zkontroluje dataset (formát, délky, duplicity, kvalita, kontaminace eval holdoutem).
3. Navrhne metodu (SFT vs DPO vs GRPO podle dat a cíle).
4. Odhadne RAM/VRAM, vybere místo běhu (lokál/cloud) a **rozpočet** (čas, cena).
5. Vybere hyperparametry (presety + Optuna; malé „pilot“ běhy na 1–5 % dat – poučení
   z Blenderu: nejdřív změřit rychlost na malém vzorku).
6. Spustí experiment (GPU lease, checkpointy, early stopping).
7. Sleduje průběh (loss křivky, divergence, NaN, přetížení teploty GPU → pauza).
8. Vyhodnotí (perplexita na vlastních datech, golem-bench, lm-eval podmnožiny, regresní sada).
9. Upraví parametry dalšího běhu (Optuna, max N běhů).
10. Vybere nejlepší checkpoint (Pareto: kvalita × rychlost inference × velikost).
11. Benchmarkuje vůči současnému modelu (stejné úlohy, stejné profily).
12. Připraví nasazení: export GGUF/LoRA → **přetrénuje MTP drafter** (bez toho po fine-tunu klesne
    přijetí návrhů a spekulativní zrychlení zmizí) → registry → **shadow A/B v routeru** → návrh ke
    schválení člověkem (R6 v RSI) → promote nebo automatický rollback.

Doplňky převzaté z Unsloth Studia (princip, ne kód):

- **Early stopping s nejlepším bodem**: stop, když eval loss přestane klesat; ponechat váhy
  nejlepšího vyhodnocení, ne posledního kroku.
- **Více LoRA naráz**: několik specialistů (každý vlastní dataset, rank, LR, seed) na jednom základu
  v jednom běhu – levnější než sekvenčně.
- **Resume a provenance**: každý job jde obnovit z checkpointu; u výsledku je zapsaný původ
  (základ, kvantizace, dataset hash, verze knihoven).
- **Trénink vytlačí inferenci**: před alokací GPU se LLM uvolní přes GPU arbiter (docs/03 kap. 9).
- **REAP pro náš HW**: doménově prořezaný Qwen4 (např. jen experti pro kód a češtinu) zmenší páteř –
  na 16 GB RAM to může znamenat víc rychlosti než jakákoli kvantizace. Vždy porovnat na golem-bench
  i mimo doménu (ISTA „Coder“ s polovinou expertů je slabší mimo kód).

## 6. Data (Dataset Builder)

| Zdroj | Na co |
|---|---|
| Úspěšné trajektorie z event store (s voláními nástrojů) | SFT agentního chování ve formátu šablony modelu |
| Páry „lepší/horší“ z judge, RSI srovnání a 👍/👎 | DPO / ORPO / KTO |
| Ověřitelné úlohy (testy, matematika, Ctx2Skill úlohy s rubrikou) | GRPO odměny |
| Syntetická data (lokální model `think-deep`, volitelně cloud učitel) | distilace, doplnění mezer |
| Importy (HF datasety, soubory) | obecné schopnosti |
| **Data Recipes**: PDF, CSV, DOCX, GitHub repozitáře → generované páry otázka/odpověď (princip Unsloth Studia / NVIDIA Data Designer) | doménové znalosti z dokumentů |
| Uložené relace → „trace“ ve formátu, jak je chat přehraje modelu (princip `session_to_trace`) | SFT agentního chování, Trace2Skill |

Pipeline: **redakce secrets/PII** → formátová validace → deduplikace (MinHash) → skóre kvality
(judge) → **dekontaminace vůči eval holdoutu** (kritické pro poctivost RSI) → split
train/val → verze datasetu (BLAKE3 hash, datasheet).

## 7. Registry a sledování experimentů

- `models` (základní, adaptéry, sloučené; hash, licence, původ, metriky, stav: kandidát /
  aktivní / archiv), `training_jobs`, `training_metrics`, `datasets`, `evaluations`.
- Integrita: SHA-256/BLAKE3 + `model_security_scanner.py` (z LocalAI) na každý nový GGUF.
- Reprodukovatelnost: job spec + verze knihoven (`uv.lock`) + seed + hash datasetu.
- Volitelně export do MLflow (lokální file store) – UI Studia pokrývá základ.

## 8. Vzdálený GPU worker

- Stejný `python/trainer` balíček; spuštění přes SSH (skript `remote_bootstrap.sh`) nebo jako
  HTTP MCP server s tokenem.
- Data jdou na worker jen s výslovným souhlasem (soukromí), šifrovaný přenos, smazání po jobu.
- Artefakty (adaptér/GGUF) zpět přes rsync/HTTP, ověření hashe, registrace.
- Cenový limit a automatické vypnutí instance po dokončení / při nečinnosti.

## 9. Co je naprogramované (F7, 23. 12. 2026)

Lokální větev: malý specialista od dat po schválený model.

```
config/trainer/<jméno>.toml           popis: základní model, zadání, kategorie, [hyper]
golem train data <jméno>              hlavní model napíše příklady, zkontrolují se a vyčistí
golem train run <jméno>               odhad VRAM → volba metody a dávky → GPU lease → trénink → GGUF
golem train eval <jméno> [--with-main]   proti původnímu modelu na ručně psané sadě
golem train approve | archive | resume | stop
```

V aplikaci je to obrazovka **Trénink**. Kód: `golem-app/src/train.rs` (joby, registr, měření),
`golem-trainer` (odhad VRAM a plán), `python/trainer` (trénink a převod), `golem-server/src/train.rs`.

- **Data:** každá dávka má jiný styl a téma (`[topics]`). Zprávy se píšou po řádcích, ne do JSON, a model po
  sobě opraví pravopis; v jednom stylu jsou překlepy schválně, ten se neopravuje. Vyřadí se útržky, kopie,
  příklady podobné měřicí sadě a ty, které model při slepé kontrole zařadil jinam nebo označil za vadné.
  Texty s hesly nebo klíči neprojdou.
- **Měření:** původní i dotrénovaný model dostanou stejné zadání, kvantizaci a gramatiku, která
  dovolí jen názvy kategorií. Rozdíl má párový 95% interval; bez dolní meze nad nulou chce schválení
  potvrdit podruhé.
- **Trénink:** LoRA nebo QLoRA (podle VRAM), nejlepší checkpoint podle loss na odložených datech,
  early stopping, navázání po přerušení. GPU se vrací hlavnímu modelu hned po posledním kroku.
- **Schválený model zatím nic neřídí.** Zapojení do routeru je samostatný krok.

Neuděláno: DPO přes `golem train` (worker ho umí, ověřeno na miniaturním modelu; chybí preferenční data), GRPO, Optuna, multi-LoRA, drafter,
REAP, vzdálený worker a Qwen4 na cloudu (potřebuje pronajatou GPU a účet).

## 10. Implementační kroky (F7), původní plán

0. (Rychlá cesta, volitelně) vyzkoušet trénink v Unsloth Desktop/Studio ručně – UI, presety a
   časy pro testovací notebook poslouží jako reference pro náš Studio UI a VRAM estimátor.
1. Job spec schéma + Rust orchestrátor + fronta + registry.
2. Python worker: SFT/QLoRA malého modelu lokálně end-to-end (dataset → trénink → GGUF → llama-server `--lora`).
3. UI Studio (průvodce, živé grafy, porovnání běhů).
4. Dataset Builder z event store + dekontaminace.
5. DPO a GRPO, Optuna, autonomní agent.
6. Vzdálený worker + Qwen4 attention LoRA na cloudu, shadow A/B, schvalovací flow.
