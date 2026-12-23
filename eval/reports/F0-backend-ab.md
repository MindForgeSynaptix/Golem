# F0 – A/B backend: llama.cpp vs Strata (14. 12. 2026)

Plán: [docs/17 kap. 5](../../docs/17_STRATA_A_UNSLOTH.md#5-rozhodovací-benchmark-f0). Měřicí skript:
`scripts/ab_bench.py` (stejná sada pro oba backendy, streaming, čas měřený na klientovi). Surová data: `ab/*.json`.

## Výsledek: **výchozím backendem zůstává llama.cpp**

Na testovacím notebooku (RTX 4060 Laptop 8 GB, 16 GB RAM) je Strata v agentní práci **zhruba 2× pomalejší
v prvním tokenu navazujícího tahu** a výrazně pomalejší ve čtení dlouhého promptu. Rychlejší je jen
v prvním tokenu krátkého dotazu. Důvod je paměť: Strata pinuje do RAM jen ~6,4 GB, takže **40–47 %
expertů a celá PLE tabulka zůstávají na disku**. Její výhoda (adaptivní cache expertů) se projeví až
s víc RAM.

## Podmínky

| | A: llama.cpp | B: Strata |
|---|---|---|
| Verze | b13141 (CUDA 12.4) | Terminal 0.1.80 (vydání 0.2.31), engine `strata-q4-lite` 0.1.79 (CUDA 13) |
| Model | Qwen4-35B-A3B UD-Q2_K_XL (16,2 GB + PLE 11,5 GB) + mmproj | Qwen4-35B-A3B Compact v3 (15,3 GB + PLE-Q4 11,5 GB) + MTP sidecar |
| Kontext, sloty | 32 768, `--parallel 1` | 32K, `--parallel 1` |
| KV | q8_0 | int8 |
| Volná RAM před startem | A1 9,2 GB · A2 9,6 GB | B1 neznámá (start ze stahovacího okna) · B2/B3 10,4 GB |
| Pořadí | A1 → B1 → A2 → B2 → B3, týž večer |

Rozložení Straty podle logu enginu (B2): 2 341 expertů ve VRAM (2,62 GB, 18–23 %), 7 899 v pinned RAM,
**4 054 expertů (39,6 %) se čte ze souboru na disku**, PLE tabulka zůstává na disku („10.7 GiB needs more
than the 6.3 GiB of the RAM budget left“). V B1 bylo na disku 47,2 % expertů.

Syntetické prompty mají víc tokenů, než napovídá jméno případu: „4K“ ≈ 6,3K, „16K“ ≈ 25,4K tokenů.

## Výsledky

| běh | chat gen tok/s | chat TTFT s | „4K“ TTFT s | prefill tok/s | „16K“ TTFT s | prefill tok/s | agent TTFT s (med.) | agent gen tok/s | agent 5 tahů s | tool call |
|---|---|---|---|---|---|---|---|---|---|---|
| A1 llama.cpp | 14,2 | 3,5 | 14,8 | 435 | 33,1 | 771 | 4,4 | 21,3 | 28,4 | ano |
| A2 llama.cpp | 14,6 | 3,1 | 17,5 | 359 | 32,0 | 798 | 4,5 | 23,5 | 29,4 | ano |
| B1 Strata | 17,7 | 0,7 | 49,6 | 128 | 201,8 | 126 | 25,5 | 16,0 | 132,1 | ano |
| B2 Strata | 16,9 | 0,6 | 16,4 | 391 | 58,8 | 432 | 8,2 | 21,4 | 47,3 | ano |
| B3 Strata | 16,8 | 0,6 | 16,5 | 384 | 57,8 | 438 | 8,6 | 20,5 | 48,7 | ano |

**Ustálený stav (A1/A2 vs B2/B3):**

| Metrika | llama.cpp | Strata | Kdo vede |
|---|---|---|---|
| Agentní tah – první token (~2,9K nových tokenů) | **4,4–4,5 s** | 8,2–8,6 s | llama.cpp ~1,9× |
| Agentní relace 5 tahů celkem | **28–29 s** | 47–49 s | llama.cpp ~1,7× |
| Prefill ~25K tokenů | **771–798 tok/s** | 432–438 tok/s | llama.cpp ~1,8× |
| Prefill ~6K tokenů | 359–435 tok/s | 384–391 tok/s | remíza |
| Generování v agentním tahu | **21–24 tok/s** | 20–21 tok/s | mírně llama.cpp |
| Generování 200 tokenů chatu | 14–15 tok/s | **17 tok/s** | Strata |
| První token krátkého dotazu | 3,1–3,5 s | **0,6–0,7 s** | Strata ~5× |

## Funkční testy (`smoke_test.py`)

| Test | llama.cpp | Strata |
|---|---|---|
| chat, přemýšlení, tool call, tool výsledek → odpověď, JSON schéma | ✅ | ✅ (JSON prošel, i když Strata gramatiku nevynucuje) |
| Vision | ✅ | ⏭ Compact v3 obrázky zatím neumí |
| Znovupoužití prefixu, když se změní **konec téže zprávy** | ✅ (přepočítáno 1 028 z 4 843) | ❌ (přepočítáno 4 843 z 4 843) |
| Znovupoužití prefixu při **připojení zprávy** (agentní relace) | ✅ | ✅ (přepočítá se jen nová zpráva) |

## Závěry pro GOLEM

1. `[inference] backend = "llama.cpp"` zůstává. Strata zůstává nainstalovaná jako druhý backend
   (`--backend strata`) – kód i konfigurace na ni jsou připravené.
2. **Opakovat A/B, když** přibude RAM (32 GB → experti i PLE tabulka v paměti, což je přesně scénář, pro
   který je Strata stavěná), nebo když Strata vydá build pro malou RAM.
3. Silná stránka Straty – okamžitý první token krátkých dotazů (0,6 s) – se hodí pro **hlas a rychlý chat**.
   Na 16 GB RAM ale nejde držet oba modely v paměti zároveň.
4. Pro context engine platí na obou backendech totéž: kontext jen **připojovat**, ne měnit konec poslední
   zprávy (Strata pak přepočítá celý prompt).
5. B1 (studený start hned po stažení) byl 3–6× horší než B2/B3: **první běh po startu nikdy neměřit**
   a do 16 GB RAM nic dalšího nespouštět.

## Druhé kolo s 32 GB RAM (23. 12. 2026)

Počítač má nově 32 GB RAM. Strata teď drží v paměti všechny experty i celou PLE tabulku a z disku nečte nic.
Každý engine se po startu nejdřív zahřál, pak dva měřené běhy (A3, A4 a B4, B5), stejné soubory i volby jako výše.

| Metrika | llama.cpp | Strata |
|---|---|---|
| Agentní tah, první token | **3,7 s** | 6,4 s |
| Agentní relace, 5 tahů | **21 s** | 36 s |
| Čtení ~25K tokenů | **894 tok/s** | 564 tok/s |
| Čtení ~6K tokenů | **870 tok/s** | 505 tok/s |
| Generování v agentním tahu | 25 tok/s | 25 tok/s |
| Generování 200 tokenů chatu | **26 tok/s** | 15 tok/s |

**Výchozí zůstává llama.cpp.** Strata se s pamětí zrychlila asi o čtvrtinu, ale llama.cpp taky a náskok si udržel.
Compact v3 navíc neumí obrázky. Další opakování má smysl až s grafikou nad 8 GB.

## Opakování

```powershell
python scripts\start_llm.py --detach --ctx 32768 --parallel 1
python scripts\ab_bench.py --label A3-llamacpp-q2 --out eval\reports\ab\A3-llamacpp-q2.json
python scripts\start_llm.py --stop
strata launch --family qwen4-35b-a3b --model Compact --data-dir %USERPROFILE%\Strata\models --context 32k --parallel 1 --vision off --tune skip --access local --port 7701 --yes --no-tui
python scripts\ab_bench.py --label B4-strata-compact --out eval\reports\ab\B4-strata-compact.json
strata launch --stop
python scripts\ab_bench.py --summary eval\reports\ab
```
