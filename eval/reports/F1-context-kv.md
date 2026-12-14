# F1 – kontext: pokračování relace s KV slotem a komprese historie (14. 12. 2026)

Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp, 2 sloty, bez mmproj, ~9 GB volné RAM, profil `fast`.

## Pokračování relace (`golem -p … --resume <id>`)

1. Relace A načetla tři zdrojové soubory → kontext ~18 000 tokenů; po běhu uložen KV slot.
2. Jiná relace mezitím použila slot 0 (cache relace A z GPU/RAM zmizela).
3. `--resume` relace A:

| Krok | Výsledek |
|---|---|
| Uložení KV slotu (~18K tokenů) | 1,6–2,1 s |
| Obnova KV slotu | **0,7 s** |
| První tah po obnově | 18 019 z 18 359 tokenů promptu z cache (98 %), odpověď za **5 s** |
| Bez obnovy (odhad z prefillu ~475 tok/s) | ~38 s jen přepočet historie |

Kritérium F1 „KV restore < 10 s pro 40K“: změřeno 0,7 s pro 18K; 40K ještě změřit.

## Komprese (okno serveru 16 384 tokenů, práh 75 %)

Úloha: postupně přečíst tři soubory a odpovědět na otázky ke všem.

| Krok | Výsledek |
|---|---|
| Spuštění komprese | při odhadu 12 401 tokenů, nahrazeny 2 zprávy (obsah `fs.rs`) |
| Shrnutí (profil `fast`, pomocný slot 1) | 1 136–1 238 znaků za 19–22 s |
| Další tah | prompt 7 305 tokenů místo ~12 400 |
| Celý přepis | `data/sessions/<relace>-compaction-1.json`, souhrn na něj odkazuje |
| Výsledek úlohy | správně, údaje o `fs.rs` agent použil ze souhrnu |

Oprava po prvním běhu: shrnutí dostává i zadání relace (zůstává v historii beze změny) –
bez něj model v souhrnu napsal „zbývá: čekat na další instrukce“, s ním správně vyjmenoval
zbývající kroky.
