# GOLEM – instrukce pro AI asistenty (přidáno 12. 12. 2026)

**Závazný návrh je blueprint v `docs/`** (vstup: `README.md`, rozhodnutí: `docs/ADR.md`,
pořadí prací: `docs/14_ROADMAPA.md`). Text pod čarou je původní poznámka („programy a struktura
do hloubky“) – slouží jako podklad. **Při rozporu platí `docs/`**: např. hlavní backend je Rust
(ADR-001), ne Python; úložiště je embedded SQLite + LanceDB (ADR-002), ne Postgres/Neo4j/Redis.

- Komunikuj česky; identifikátory v kódu anglicky.
- Ověřování: `python scripts/check_env.py`, `python scripts/validate_eval.py --check-reference`,
  `python scripts/smoke_test.py` (s běžícím modelem), `cargo check --workspace` (až bude Rust).
- Nezměnitelné jádro (`config/policy/**`, `eval/holdout/**`, `crates/golem-policy/**`,
  `crates/golem-evolve/src/gate/**`) měň jen na výslovný pokyn uživatele.
- Postup práce na kódu: `skills/golem/golem-self-dev/SKILL.md`; provoz modelu: `skills/golem/llama-cpp-ops/SKILL.md`.

---

Pokud chceš z ProjectHermes vybudovat skutečně pokročilý autonomní AI systém, doporučil bych jít výrazně dál než jen přidat chatbot, paměť, Skills a možnost spouštět příkazy.

Cílem by měl být **modulární autonomní kognitivní systém**, který dokáže:

- Myslet, plánovat a rozkládat složité problémy.
- Dlouhodobě si pamatovat znalosti, zkušenosti a vlastní chyby.
- Samostatně získávat nové schopnosti.
- Vyhodnocovat kvalitu vlastních odpovědí a rozhodnutí.
- Učit se z vykonaných úloh.
- Vytvářet a testovat vlastní kód.
- Spravovat vlastní znalostní databázi.
- Experimentovat s modely a jejich dotrénováním.
- Optimalizovat vlastní pracovní postupy.
- Pracovat autonomně bez neustálého zadávání instrukcí.

Tvoje čtyři navržené technologie jsou dobrý základ. Doplnil bych je o další systémy, které společně vytvoří poměrně komplexní architekturu.

# **1. Kognitivní architektura a inteligence**

Základ systému

| Technologie / funkce                | Co přináší                                       |
| ----------------------------------- | ------------------------------------------------ |
| RSI – Recursive Self-Improvement    | Rekurzivní zlepšování vlastních schopností       |
| NCM – Neuromorphic Cognitive Memory | Dlouhodobá asociativní paměť                     |
| Ctx2Skill                           | Automatická tvorba Skills z kontextu             |
| Trace2Skill                         | Extrakce Skills ze záznamů vykonávání úloh       |
| Hierarchical Planning               | Hierarchické plánování složitých úloh            |
| Metacognition Engine                | Přemýšlení o vlastním přemýšlení                 |
| Self-Reflection                     | Analýza vlastních rozhodnutí a chyb              |
| Cognitive Load Management           | Řízení kapacity kontextu a pozornosti            |
| Goal Management System              | Správa dlouhodobých a krátkodobých cílů          |
| World Model                         | Interní model prostředí, systémů a jejich vztahů |
| Theory of Mind                      | Modelování znalostí a záměrů ostatních agentů    |
| Multi-Step Reasoning                | Vícekrokové uvažování                            |
| Hypothesis Generation               | Samostatné vytváření hypotéz                     |
| Counterfactual Reasoning            | Vyhodnocování alternativních scénářů             |
| Causal Reasoning                    | Kauzální uvažování                               |
| Uncertainty Estimation              | Odhad nejistoty vlastních závěrů                 |
| Adaptive Reasoning                  | Přizpůsobování strategie obtížnosti úlohy        |

**Zvlášť doporučuji World Model, Metacognition Engine a Hierarchical Planning.**

Tyto tři komponenty mohou výrazně rozšířit schopnosti systému. Model nebude pouze generovat odpovědi, ale bude udržovat interní reprezentaci situace, sledovat vlastní postup a plánovat další kroky.

# **2. Pokročilá paměť**

Velmi vysoká priorita

NCM bych rozhodně zachoval, ale rozdělil bych paměť na několik specializovaných subsystémů.

| Technologie / funkce     | Účel                                         |
| ------------------------ | -------------------------------------------- |
| NCM                      | Dlouhodobá kognitivní paměť                  |
| Episodic Memory          | Paměť konkrétních událostí a zkušeností      |
| Semantic Memory          | Obecné znalosti a fakta                      |
| Procedural Memory        | Paměť postupů a dovedností                   |
| Working Memory           | Krátkodobá pracovní paměť                    |
| Associative Memory       | Asociativní vyhledávání                      |
| Temporal Memory          | Časové vztahy a historie                     |
| Graph Memory             | Propojené znalosti a vztahy                  |
| Vector Memory            | Sémantické vyhledávání                       |
| Knowledge Consolidation  | Konsolidace a slučování vzpomínek            |
| Memory Decay             | Řízené zastarávání méně důležitých informací |
| Memory Replay            | Opakované zpracování minulých zkušeností     |
| Memory Retrieval Ranking | Hodnocení relevance vzpomínek                |
| Contradiction Detection  | Detekce rozporných informací                 |
| Memory Provenance        | Evidence původu a spolehlivosti informací    |
| Context Reconstruction   | Rekonstrukce kontextu minulých událostí      |

[Did I Just Accidentally Build a Memory Management System for Claude Code?](https://images.openai.com/static-rsc-4/nG7awwGkH4S72M7qg3OXx8BHqTbuJxjPhrExc-F6ePTAHYCP7hgAWrDCWsbJpe2vuFMF6DaJ2K4v9HqvPuwoAJl13armfoThjwDmlh-EcIxcdk841iST9mmM3ioIOw-qlRrfErt1f8pxX7WEyooJrgOERmVV_wqPxPlLTDO5SeQ?purpose=inline)

[blog.mphomphego.co.za](https://blog.mphomphego.co.za/blog/2026/03/21/Did-I-Just-Accidentally-Build-a-Memory-Management-System-for-Claude-Code.html?utm_source=chatgpt.com)

Důležitá věc: nepoužíval bych pouze jednu vektorovou databázi. Kombinoval bych:

- Relační databázi pro strukturovaná data.
- Grafovou databázi pro vztahy mezi znalostmi.
- Vektorovou databázi pro sémantické vyhledávání.
- Časovou databázi nebo časové indexy pro historii.
- Souborové úložiště pro dokumenty, kód a multimodální data.

Takový systém umožní například zjistit nejen *co* se AI naučila, ale také *kdy, proč, z jakého zdroje a na základě jaké zkušenosti*.

# **3. Autonomní učení a sebezlepšování**

Klíčová součást

Tady bych vytvořil samostatný subsystém nazvaný například **Autonomous Learning & Evolution Engine**.

Jeho úkolem bude neustále hledat příležitosti ke zlepšení systému.

| Technologie / funkce        | Účel                                             |
| --------------------------- | ------------------------------------------------ |
| RSI Engine                  | Rekurzivní sebezlepšování                        |
| Self-Training               | Trénování na vlastních výstupech                 |
| Self-Play                   | Vzájemné učení agentů                            |
| Curriculum Learning         | Postupné zvyšování obtížnosti úloh               |
| Active Learning             | Výběr nejpřínosnějších dat k učení               |
| Continual Learning          | Průběžné učení bez ztráty starých znalostí       |
| Experience Replay           | Opakované využívání předchozích zkušeností       |
| Automated Data Curation     | Automatické čištění a výběr trénovacích dat      |
| Synthetic Data Generation   | Generování syntetických trénovacích dat          |
| Knowledge Distillation      | Přenos znalostí mezi modely                      |
| Automated Skill Discovery   | Objevování nových dovedností                     |
| Skill Evolution             | Vylepšování existujících dovedností              |
| Strategy Optimization       | Optimalizace strategií řešení úloh               |
| Hyperparameter Optimization | Optimalizace parametrů trénování                 |
| Neural Architecture Search  | Automatické hledání architektur neuronových sítí |
| Ablation Testing            | Zjišťování přínosu jednotlivých komponent        |
| Regression Testing          | Kontrola, zda se systém nezhoršil                |
| Meta-Learning               | Učení, jak se efektivněji učit                   |

[The Art of Agent Autonomy: A 5-Level Framework | Digixr Insights | Digixr Insights](https://images.openai.com/static-rsc-4/10qaUuSx-bToy9pO8V33BgAAYv30ptUa7pd9EJxLAgDsO-v8J6BfGddrJl1L2xl4t_eFAcU_V2_wWPULuNA_ywQ-rapX1QvI6UWUxN8WkG-_j16FNWnkqjFBPG-dB9JXF-m-sRV_cwtJE4HH6sF5AbQgHMxMbUKderHeaQNNJU8?purpose=inline)

[digixrtech.com](https://www.digixrtech.com/insights/the-art-of-agent-autonomy?utm_source=chatgpt.com)

### **Jak by RSI měl fungovat**

Doporučuji následující cyklus:

1. Analýza vlastních výkonů.
2. Identifikace slabých míst.
3. Návrh vylepšení.
4. Vytvoření experimentální verze.
5. Automatické testování.
6. Benchmarkování proti původní verzi.
7. Vyhodnocení přínosu.
8. Nasazení úspěšného vylepšení.
9. Zaznamenání zkušenosti do NCM.

Důležitá architektonická zásada: RSI by měl mít možnost navrhovat a testovat změny, ale změny produkčního systému, oprávnění a bezpečnostních pravidel musí procházet nezávislou kontrolou. Jinak může systém optimalizovat vlastní metriky na úkor skutečné kvality.

# **4. Manuální a autonomní AI Trainer**

Tohle bych implementoval jako samostatnou aplikaci nebo modul, nikoliv jako funkci schovanou uvnitř chatovacího rozhraní.

Nazval bych ho **Universal Model Training & Fine-Tuning Studio**.

[Weights and Biases raises $135m to build a developer-first MLOps platform | by Lukas Biewald | Medium](https://images.openai.com/static-rsc-4/Lg4EWsohv-m25RiaL8Kin0Kp5d0vk-1vOh6xilSJYiGTquu2NDY6qIVEI3a4EJH8A5HZrL0A-64Yi7N9abS4azyDICd8gR8egucnZqtwjoPWYofg1ODW4OCTPcS3vJpGcT5iUzFK1d6ERWUdPWLGAyKhY0Z9MjNUaZrAVFa3VNA?purpose=inline)

[medium.com](https://medium.com/%40l2k/weights-and-biases-raises-135m-to-build-a-developer-first-mlops-platform-9fac4856b5f4?utm_source=chatgpt.com)

### **Podporované trénovací technologie**

| Technologie                 | Účel                                            |
| --------------------------- | ----------------------------------------------- |
| Full Fine-Tuning            | Kompletní dotrénování modelu                    |
| LoRA                        | Efektivní parametrické dotrénování              |
| QLoRA                       | Dotrénování kvantizovaného modelu               |
| DoRA                        | Alternativní parametricky efektivní fine-tuning |
| SFT                         | Supervised Fine-Tuning                          |
| DPO                         | Direct Preference Optimization                  |
| ORPO                        | Odds Ratio Preference Optimization              |
| GRPO                        | Group Relative Policy Optimization              |
| PPO                         | Proximal Policy Optimization                    |
| RLHF                        | Reinforcement Learning from Human Feedback      |
| RLAIF                       | Reinforcement Learning from AI Feedback         |
| Continued Pretraining       | Pokračování předtrénování                       |
| Knowledge Distillation      | Destilace znalostí                              |
| Quantization                | Kvantizace modelu                               |
| Quantization-Aware Training | Trénování s ohledem na kvantizaci               |
| Pruning                     | Odstraňování nepotřebných parametrů             |
| Model Merging               | Kombinování modelů                              |
| Adapter Training            | Trénování adaptérů                              |

### **Manuální režim**

Uživatel nastavuje:

- Výběr základního modelu.
- Dataset.
- Trénovací metodu.
- Počet epoch.
- Learning rate.
- Batch size.
- Gradient accumulation.
- Optimizer.
- Scheduler.
- Precision (BF16, FP16, FP8).
- LoRA rank a alpha.
- GPU a VRAM limit.
- Výstupní formát.

### **Autonomní režim**

AI sama:

1. Analyzuje základní model.
2. Zkontroluje dataset.
3. Navrhne trénovací metodu.
4. Odhadne spotřebu RAM a VRAM.
5. Vybere hyperparametry.
6. Spustí experiment.
7. Sleduje průběh.
8. Vyhodnotí výsledky.
9. Upraví parametry dalšího experimentu.
10. Vybere nejlepší checkpoint.
11. Provede benchmarky.
12. Připraví model k nasazení.

### **Další pokročilé funkce Traineru**

- Dataset Builder
- Dataset Deduplication
- Dataset Quality Scoring
- Synthetic Dataset Generator
- Training Data Validator
- Training Pipeline Orchestrator
- Experiment Tracking
- Checkpoint Manager
- Hyperparameter Sweeps
- GPU Resource Scheduler
- VRAM Estimator
- Training Profiler
- Loss Curve Analyzer
- Evaluation Harness
- Model Benchmarking
- Model Registry
- Model Versioning
- GGUF Exporter
- GGUF Quantization Pipeline
- Adapter Merger
- Training Reproducibility
- Automatic Rollback

**Důležitá poznámka k tvému hardwaru:** Protože pracuješ s RTX 4060 a llama.cpp, oddělil bych inference od trénování. GGUF bych používal primárně pro inferenci, zatímco trénovací pipeline by pracovala s kompatibilními modely ve formátu Hugging Face, například Safetensors. LoRA adaptéry by se následně podle potřeby slučovaly a exportovaly do GGUF. Náročnější trénování by mohlo běžet na externím GPU workeru.

# **5. Multi-Agent Intelligence System**

Místo jednoho univerzálního agenta bych vybudoval koordinovanou síť specializovaných agentů.

[AI Agent Swarms for Developers: Multi-Agent Workflow Data | PanDev Metrics](https://images.openai.com/static-rsc-4/nHOqNfDXJsuPxRDiRDQlgrCjqYmUnEY6a1pNWESefnhaumXkVo9tLJY8zhXdCdD3GmWvvsFHTShnN8STWEEA_l_dqHHMyIrcF1LfQPqetEMIiZoa_He4ur2EgQ8jZil5CShL-6MEZRxD0aqOpiLpZWL_sRomBM4v4UzAvbDEQfs?purpose=inline)

[pandev-metrics.com](https://pandev-metrics.com/docs/blog/ai-agent-swarms-developers?utm_source=chatgpt.com)

| Agent / funkce       | Úkol                        |
| -------------------- | --------------------------- |
| Supervisor Agent     | Řídí celý systém            |
| Planner Agent        | Plánuje postupy             |
| Research Agent       | Vyhledává informace         |
| Coding Agent         | Programuje                  |
| Debugging Agent      | Hledá chyby                 |
| Testing Agent        | Testuje kód                 |
| Security Agent       | Bezpečnostní audit          |
| Reviewer Agent       | Kontroluje výsledky         |
| Learning Agent       | Zpracovává zkušenosti       |
| Memory Agent         | Spravuje paměť              |
| Training Agent       | Řídí trénování              |
| Optimization Agent   | Optimalizuje postupy        |
| Documentation Agent  | Vytváří dokumentaci         |
| Tool Discovery Agent | Objevuje nové nástroje      |
| Debate Agents        | Konfrontují rozdílná řešení |
| Recovery Agent       | Obnovuje neúspěšné procesy  |

Doplnil bych:

- Dynamic Agent Creation
- Agent Delegation
- Agent-to-Agent Communication
- Multi-Agent Debate
- Consensus Mechanism
- Agent Performance Scoring
- Agent Lifecycle Management
- Agent Memory Isolation
- Parallel Task Execution
- Agent Collaboration Graph

Zajímavá možnost: Supervisor může automaticky vytvořit nového specializovaného agenta, pokud zjistí, že současná sestava nedokáže efektivně vyřešit konkrétní problém.

# **6. Autonomní práce s počítačem a nástroji**

Tohle je důležité pro skutečnou autonomii.

| Technologie / funkce    | Účel                            |
| ----------------------- | ------------------------------- |
| Tool Calling            | Volání externích nástrojů       |
| Function Calling        | Spouštění funkcí                |
| Computer Use            | Ovládání grafického rozhraní    |
| Browser Automation      | Automatizace prohlížeče         |
| Terminal Automation     | Samostatná práce v terminálu    |
| Filesystem Intelligence | Práce se soubory                |
| Code Execution Sandbox  | Bezpečné spouštění kódu         |
| API Integration         | Integrace externích služeb      |
| MCP Integration         | Protokol pro připojení nástrojů |
| Tool Discovery          | Objevování dostupných nástrojů  |
| Workflow Automation     | Automatizace pracovních postupů |
| Task Scheduling         | Plánování úloh                  |
| Long-Running Tasks      | Dlouhodobé úlohy                |
| Failure Recovery        | Obnova po chybách               |
| State Persistence       | Zachování stavu úlohy           |
| Checkpointing           | Ukládání průběžného stavu       |

Doporučil bych také **Autonomous Project Builder**: agent dostane zadání, vytvoří architekturu, připraví projekt, napíše kód, sestaví ho, spustí testy, opravuje chyby a vytvoří výslednou aplikaci.

# **7. Bezpečnost, kontrola a spolehlivost**

Kritická infrastruktura

Čím autonomnější systém bude, tím důležitější bude kontrola jeho činnosti.

| Technologie / funkce         | Účel                               |
| ---------------------------- | ---------------------------------- |
| AI Sandbox                   | Izolované prostředí pro agenty     |
| Permission Manager           | Řízení oprávnění                   |
| Capability-Based Security    | Oprávnění podle schopností         |
| Zero-Trust Architecture      | Ověřování každého přístupu         |
| Code Security Scanner        | Kontrola generovaného kódu         |
| Dependency Scanner           | Kontrola závislostí                |
| Prompt Injection Defense     | Ochrana proti škodlivým instrukcím |
| Secrets Manager              | Bezpečné uchovávání klíčů          |
| Audit Logging                | Záznam všech činností              |
| Immutable Logs               | Neměnné auditní záznamy            |
| Policy Engine                | Pravidla chování systému           |
| Human Approval Gate          | Schvalování rizikových operací     |
| Automatic Rollback           | Návrat k předchozí verzi           |
| Model Integrity Verification | Kontrola integrity modelů          |
| Supply Chain Security        | Kontrola původu komponent          |
| Resource Quotas              | Limity výpočetních prostředků      |
| Watchdog System              | Detekce zamrznutí a selhání        |
| Disaster Recovery            | Obnova systému                     |

Zvlášť důležité je oddělit:

- Paměť agenta.
- Jeho Skills.
- Zdrojový kód systému.
- Modelové váhy.
- Bezpečnostní pravidla.

Agent může navrhovat změny ve všech těchto oblastech, ale nesmí mít automaticky právo odstranit vlastní ochranné mechanismy.

# **8. Znalostní databáze a výzkumný systém**

Vzhledem k tomu, že chceš budovat rozsáhlou znalostní databázi neuronových sítí a AI, vytvořil bych samostatný **AI Knowledge Intelligence Engine**.

[Developing a GraphRAG Research Chatbot with Neo4j · Peter Mangoro](https://images.openai.com/static-rsc-4/WwC7VhVyp6QiIejKjdVLHFA4Ed7GglVVcEJhv1ozI26k6VSI_7U_Fjc1lDj-0PIATmOGwzCS4Pc-rRIOQC_alvhdh_hg6LL91j93tQ_mhtRBcmZEqoquJMH-neARoXLzYrWFdieVNiDAwlTn0EMGRvJ4ZWR2UuG0hL78sL_KYfI?purpose=inline)

[petermangoro.com](https://petermangoro.com/blog/developing-a-graphrag-research-chatbot-with-neo4j?utm_source=chatgpt.com)

| Technologie / funkce         | Účel                                            |
| ---------------------------- | ----------------------------------------------- |
| Advanced RAG                 | Pokročilé vyhledávání znalostí                  |
| GraphRAG                     | Vyhledávání přes znalostní graf                 |
| Hybrid Search                | Kombinace sémantického a klasického vyhledávání |
| Reranking                    | Přesnější řazení výsledků                       |
| Query Expansion              | Rozšiřování vyhledávacích dotazů                |
| Multi-Hop Retrieval          | Vyhledávání přes více souvislostí               |
| Knowledge Graph Construction | Automatická tvorba znalostních grafů            |
| Entity Resolution            | Rozpoznávání stejných entit                     |
| Automatic Fact Extraction    | Extrakce faktů                                  |
| Fact Verification            | Ověřování faktů                                 |
| Source Reliability Scoring   | Hodnocení důvěryhodnosti zdrojů                 |
| Citation Tracking            | Evidence citací                                 |
| Knowledge Versioning         | Historie změn znalostí                          |
| Research Agent               | Autonomní výzkum                                |
| Literature Review            | Analýza odborné literatury                      |
| Paper Summarization          | Shrnutí vědeckých prací                         |
| Knowledge Gap Detection      | Hledání chybějících znalostí                    |
| Contradiction Resolution     | Řešení rozporů                                  |
| Automatic Knowledge Updating | Aktualizace databáze                            |

Zajímavou funkcí by bylo **Knowledge Gap Detection**: systém zjistí, že například zná architekturu Transformerů, ale nemá dostatečné znalosti o KV Cache, FlashAttention nebo Grouped-Query Attention. Sám vytvoří výzkumné úlohy a doplní chybějící informace.

# **9. Pokročilé modelové a multimodální technologie**

Tato vrstva rozšiřuje schopnosti samotných modelů.

| Technologie / funkce       | Účel                            |
| -------------------------- | ------------------------------- |
| Mixture of Experts (MoE)   | Specializované expertní podsítě |
| Model Routing              | Výběr vhodného modelu           |
| Dynamic Model Selection    | Dynamický výběr podle úlohy     |
| Speculative Decoding       | Zrychlení generování            |
| Continuous Batching        | Efektivnější obsluha požadavků  |
| KV Cache Optimization      | Optimalizace kontextové paměti  |
| Context Compression        | Komprese kontextu               |
| Long Context Processing    | Zpracování dlouhého kontextu    |
| Multimodal Reasoning       | Uvažování napříč modalitami     |
| Vision Processing          | Analýza obrázků                 |
| Audio Understanding        | Porozumění zvuku                |
| Speech Generation          | Generování řeči                 |
| Video Understanding        | Analýza videa                   |
| OCR Engine                 | Rozpoznávání textu              |
| Spatial Reasoning          | Prostorové uvažování            |
| Neural Architecture Search | Automatické hledání architektur |
| Model Ensemble             | Kombinování výstupů modelů      |
| Adaptive Inference         | Přizpůsobení inference úloze    |

Doporučil bych také vlastní **Model Router**, který bude vybírat model podle typu úlohy, náročnosti, dostupné VRAM a požadované přesnosti.

Například:

- Jednoduchá klasifikace → malý rychlý model.
- Programování → specializovaný coding model.
- Komplexní výzkum → nejsilnější dostupný model.
- Analýza obrázků → multimodální model.
- Kontrola kódu → nezávislý reviewer model.

# **10. Monitoring, diagnostika a optimalizace**

Systém musí vědět, jak dobře funguje a kolik prostředků spotřebovává.

| Technologie / funkce        | Účel                       |
| --------------------------- | -------------------------- |
| System Monitoring           | Monitorování systému       |
| GPU Monitoring              | Sledování GPU              |
| VRAM Monitoring             | Sledování VRAM             |
| RAM Monitoring              | Sledování RAM              |
| CPU Monitoring              | Sledování procesoru        |
| Token Usage Tracking        | Sledování tokenů           |
| Inference Benchmarking      | Měření rychlosti inference |
| Latency Tracking            | Měření latence             |
| Agent Performance Analytics | Analýza agentů             |
| Skill Success Tracking      | Úspěšnost Skills           |
| Model Quality Evaluation    | Hodnocení kvality modelů   |
| Cost Optimization           | Optimalizace nákladů       |
| Bottleneck Detection        | Hledání úzkých míst        |
| Automatic Diagnostics       | Automatická diagnostika    |
| Resource Scheduling         | Plánování zdrojů           |
| Experiment Dashboard        | Přehled experimentů        |

# **11. Jak bych to celé architektonicky propojil**

Nedoporučuji vytvořit jednu obrovskou aplikaci, ve které bude všechno propojené přímo se vším.

Vytvořil bych modulární systém s centrálním orchestrátorem a samostatnými subsystémy.

[Anatomy of an agentic AI system: a reference architecture for builders · AI Skill Certs](https://images.openai.com/static-rsc-4/S17_63ygtiM_aH5bsPB--WltnTsBVCdmm4fEl9qi9RYfwqVaCeiif-WeWmyM5nHelsNItphKQ2873uoKG9JbJKJpnHcB3WbdGmIhVjr_iYWKlNXw_Q9YXj6Vc_ICdLPLmvHcxj6vyJ2T2z4uOEVKtGMuayP0cfc4LQWEq8pepJE?purpose=inline)

[aiskillcerts.com](https://aiskillcerts.com/blog/agentic-ai-reference-architecture?utm_source=chatgpt.com)

Přibližná struktura:

```
PROJECT HERMES
│
├── 01. CORE SYSTEM
│   ├── Cognitive Engine
│   ├── Reasoning Engine
│   ├── Planning Engine
│   ├── Metacognition Engine
│   └── World Model
│
├── 02. MEMORY SYSTEM
│   ├── NCM
│   ├── Episodic Memory
│   ├── Semantic Memory
│   ├── Procedural Memory
│   ├── Knowledge Graph
│   └── Memory Consolidation
│
├── 03. LEARNING SYSTEM
│   ├── RSI Engine
│   ├── Ctx2Skill
│   ├── Trace2Skill
│   ├── Self-Training
│   ├── Continual Learning
│   └── Meta-Learning
│
├── 04. TRAINING STUDIO
│   ├── Manual Trainer
│   ├── Autonomous Trainer
│   ├── Fine-Tuning
│   ├── Reinforcement Learning
│   ├── Dataset Manager
│   └── Model Evaluator
│
├── 05. MULTI-AGENT SYSTEM
│   ├── Supervisor
│   ├── Planner
│   ├── Researcher
│   ├── Coder
│   ├── Reviewer
│   ├── Tester
│   └── Security Agent
│
├── 06. TOOL SYSTEM
│   ├── Terminal
│   ├── Browser
│   ├── Computer Use
│   ├── MCP
│   ├── API Integrations
│   └── Code Sandbox
│
├── 07. KNOWLEDGE SYSTEM
│   ├── Advanced RAG
│   ├── GraphRAG
│   ├── Research Engine
│   ├── Fact Verification
│   └── Knowledge Base
│
├── 08. MODEL SYSTEM
│   ├── llama.cpp
│   ├── Model Router
│   ├── Model Registry
│   ├── Model Manager
│   └── Multimodal Engine
│
├── 09. SECURITY SYSTEM
│   ├── Permission Manager
│   ├── Policy Engine
│   ├── Audit Logs
│   ├── Integrity Checker
│   └── Rollback
│
└── 10. MONITORING SYSTEM
    ├── Performance Monitor
    ├── GPU / CPU / RAM
    ├── Benchmark Engine
    ├── Diagnostics
    └── Analytics
```

# **12. Doporučený technologický stack**

Pro tvůj projekt bych volil následující technologie:

| Oblast                   | Technologie                          |
| ------------------------ | ------------------------------------ |
| Hlavní backend           | Python                               |
| Výkonné systémové moduly | Rust                                 |
| AI inference             | llama.cpp                            |
| Modely                   | GGUF, Safetensors                    |
| Deep Learning            | PyTorch                              |
| Fine-tuning              | Hugging Face Transformers, PEFT, TRL |
| Reinforcement Learning   | VERL                                 |
| Databáze                 | PostgreSQL                           |
| Vektorová databáze       | Qdrant                               |
| Grafová databáze         | Neo4j                                |
| Cache                    | Redis                                |
| Workflow orchestrace     | Temporal                             |
| Agent komunikace         | MCP, vlastní event bus               |
| Monitoring               | Prometheus + Grafana                 |
| Experiment tracking      | MLflow                               |
| API                      | FastAPI                              |
| Frontend                 | React + TypeScript                   |
| Izolace procesů          | Docker                               |
| Testování                | pytest                               |

Python bych použil pro AI, trénování a experimentování. Rust pro výkonné systémové komponenty, správu paměti, bezpečnost, paralelní procesy a optimalizaci.

To dobře odpovídá tvému dosavadnímu stacku s llama.cpp a lokálními modely.&#x20;

# **13. Co bych implementoval jako první?**

Všechny výše uvedené funkce bych neimplementoval současně. Některé jsou základní infrastruktura, jiné jsou až pokročilé výzkumné projekty.

Moje pořadí:

## **Implementační roadmapa**

**Fáze 1 – Základní inteligence**

Nejvyšší priorita

Core, paměť, plánování a vykonávání úloh.

- Cognitive Engine
- NCM / Memory Architecture
- Hierarchical Planning
- Multi-Agent Orchestrator
- Tool Calling + MCP
- Advanced RAG
- Persistent Task State

**Fáze 2 – Učení a dovednosti**

Systém se začíná učit ze svých zkušeností.

- Ctx2Skill
- Trace2Skill
- Skill Evolution
- Self-Reflection
- Experience Replay
- Automated Evaluation
- Knowledge Consolidation

**Fáze 3 – Autonomie**

Samostatné řešení komplexních úloh.

- RSI Engine
- Autonomous Research
- Autonomous Coding
- World Model
- Metacognition
- Self-Play
- Autonomous Goal Management

**Fáze 4 – Trénování modelů**

Vlastní vývoj, dotrénování a optimalizace modelů.

- Manual Trainer
- Autonomous Trainer
- LoRA / QLoRA
- SFT / DPO / GRPO
- Dataset Builder
- Hyperparameter Optimization
- Model Benchmarking
- GGUF Export Pipeline

**Fáze 5 – Pokročilý výzkum**

Experimentální technologie a pokročilá optimalizace.

- Continual Learning
- Meta-Learning
- Neural Architecture Search
- Model Distillation
- Adaptive Model Routing
- Advanced RSI
- Automated Architecture Optimization

# **14. Ještě pět technologií, které bych nepřehlédl**

Tyto technologie mohou být pro dlouhodobý vývoj mimořádně zajímavé:

1. **Active Inference** – rozhodování a jednání na základě predikcí a minimalizace překvapení.
2. **Predictive Processing** – průběžné předvídání budoucích stavů prostředí.
3. **Neuro-Symbolic AI** – kombinace neuronových sítí a symbolického uvažování.
4. **Liquid Neural Networks** – dynamické neuronové sítě schopné přizpůsobovat své chování měnícím se vstupům.
5. **Test-Time Training (TTT)** – adaptace modelu během inference nebo při řešení úloh.

Pozor: nejde o hotové funkce, které stačí zapnout. Jsou to odlišné výzkumné směry s různou úrovní praktické vyspělosti.

# **15. Moje nejdůležitější doporučení**

Vybudoval bych ProjectHermes jako systém se třemi oddělenými úrovněmi inteligence:

Level 1

**Operational Intelligence**

Běžné uvažování, plánování, paměť, práce s nástroji, agenti a řešení úloh.

Level 2

**Learning Intelligence**

Získávání znalostí, tvorba Skills, analýza zkušeností, zlepšování strategií a učení z chyb.

Level 3

**Evolution Intelligence**

RSI, automatické experimentování, optimalizace architektury, trénování modelů a vývoj nových schopností.

Každá úroveň by měla vlastní paměť, evaluaci a oprávnění. Vyšší úroveň může navrhovat změny nižší úrovně, ale jejich nasazení podléhá testům a kontrole.

**Jedna zásadní poznámka k NCM:** Neuromorphic Cognitive Memory není jednotně definovaný standardní produkt nebo zavedená architektura. Doporučuji ji chápat jako vlastní výzkumnou architekturu kombinující epizodickou paměť, asociativní vybavování, konsolidaci, časové vztahy a dynamické posilování důležitých vzpomínek.

## **Co bych chtěl rozhodnout před samotným programováním**

Potřebujeme určit, jak ambiciózní má být výsledná architektura.

**1. Rozsah projektu**

Maximální – kompletní autonomní AI ekosystém

Pokročilý – výkonný osobní AI systém

Výzkumný – experimentální kognitivní architektura

**2. Úroveň autonomie**

Vysoká – autonomní výzkum, učení a vývoj

Řízená – schvalování důležitých změn

Maximální – automatizované experimentování a nasazování s technickými pojistkami

**3. Trénování modelů**

Manuální + autonomní Trainer

Pouze manuální Trainer

Primárně autonomní Trainer

**4. Provozní prostředí**

Lokální – vlastní počítače a llama.cpp

Hybridní – lokální + cloudové GPU

Distribuované – více počítačů a GPU workerů

Navrhnout kompletní architekturu ProjectHermes

Mým cílem by bylo vytvořit systém, který se nejen dokáže učit a pracovat samostatně, ale také měřitelně zlepšuje své schopnosti v průběhu času, aniž by ztrácel dříve získané znalosti a funkčnost.
