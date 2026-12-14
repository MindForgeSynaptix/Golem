# F1 – první end-to-end běhy agenta (14. 12. 2026)

Agent: `golem -p … --mode accept-edits` (headless, bez terminálu → akce vyžadující schválení se
zamítají), Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp, kontext 32K, 1 slot, bez mmproj.
Každý běh nad čistou kopií `eval/fixtures/<úloha>/workspace`, verifikátor úlohy až po skončení.

| Úloha | Profil | Výsledek agenta | Verifikátor | Tahy | Nástroje (chyby) | Čas | Prompt (cache) | Gen |
|---|---|---|---|---|---|---|---|---|
| tool-use/read-edit | precise | Completed | **PASS** | 4 | 4 (0) | 40 s | 9 092 (6 840) | 25 tok/s |
| coding-fix/fifo-pnl – běh 1 | think | Stuck (3× zamítnutý shell) | **PASS 9/9** | 6 | 6 (3) | 239 s | 36 973 (28 679) | 24 tok/s |
| coding-fix/fifo-pnl – běh 2 | think | Completed | FAIL 4/9 | 7 | 7 (2) | 358 s | 48 376 (41 718) | 24 tok/s |
| coding-fix/fifo-pnl – běh 3 | think | Completed | FAIL 2/9 | 5 | 4 (2) | 240 s | 31 130 (28 629) | 23 tok/s |

## Co z toho plyne

- **Harness funguje end-to-end:** čtení, editace, zápis, policy, eventy, prefix cache (75–90 %
  promptu z cache), detektor zacyklení, poctivé závěrečné shrnutí.
- **fifo-pnl 1 ze 3:** model chce řešení ověřit spuštěním `python pnl.py`; v neinteraktivním běhu
  to policy (výchozí `ask`) nepovolí. Bez spuštění vlastních testů je oprava loterie. Nápověda
  s povolenými příkazy (`python -m pytest` …) přidaná po běhu 2 model v běhu 3 nevyužil.
- Úpravy harnessu z těchto běhů: zamítnutí v neinteraktivním běhu říká modelu, že schválení
  nepřijde, a vypíše povolené vzory shellu; po zastavení detektorem následuje tah bez nástrojů
  se shrnutím („stop + reflexe“, docs/04 kap. 1); výpis pracovní složky jako `.`.

## Další krok

Eval runner (`golem eval`) potřebuje bezpečné spouštění kódu bez dotazu: izolovaná kopie úlohy
+ sandbox (Job Object, bez sítě) a režim `sandbox-yolo` jen uvnitř něj. Do té doby je
neinteraktivní coding eval podhodnocený; interaktivně stačí běh `python pnl.py` schválit.
