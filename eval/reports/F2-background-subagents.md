# F2 – subagenti na pozadí (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

- `task {agent, prompt, background: true}` (`crates/golem-agent/src/subagent.rs`): subagent se
  spustí jako úloha na pozadí (`bg-N`), nástroj vrátí hned a hlavní agent pokračuje. Běh
  subagenta je jedna funkce `run_subagent` pro oba režimy, takže platí totéž co synchronně
  (izolace context/worktree, vlastní KV slot, sdílená policy, dědění nedůvěryhodnosti, hooky).
- `crates/golem-agent/src/background.rs` – evidence úloh podle relace rodiče (běžící / doběhlé,
  čekání bez ztráty probuzení).
- Runner: na začátku každého tahu doručí výsledky doběhlých subagentů jako poznámku runtime
  (`[runtime] Subagent na pozadí … doběhl. Jeho výsledek: …`). Když chce hlavní agent skončit a
  na pozadí ještě něco běží, runner počká (nejvýš 30 min), výsledek doručí a agent pokračuje –
  žádná práce nezůstane osiřelá. Výsledek s nedůvěryhodným obsahem označí relaci rodiče.
- Audit/UI: `subagent.finished` (v relaci rodiče, `background: true`),
  `subagent.background.delivered`, `agent.waiting` (jen bus); headless i TUI je ukazují.

## Ověření

- Unit testy (`cargo test --workspace` 109/109, clippy čistý): evidence úloh (čekání, timeout,
  vyjmutí výsledků); smyčka: nástroj vrátí „běží na pozadí (úloha bg-1)“, hlavní agent pokračuje
  dřív, než subagent doběhne (pořadí `main:start → main:continues → sub:done → main:delivered`),
  runner počká, doručí výsledek a agent skončí s odpovědí, která ho využívá; eventy v auditu.
- Živě: „reviewer na pozadí zkontroluje stats.py (2 zasazené chyby), ty mezitím napiš README“.
  Časová osa z auditu:

  | čas | událost |
  |---|---|
  | 11:28:06.0 | `task` (background) → subagent reviewer start, nástroj vrátil za 5 ms |
  | 11:29:12.6 | hlavní agent zapsal README.md (subagent pořád běží) |
  | 11:29:41.5 | reviewer doběhl → výsledek hned doručen (hlavní agent čekal před koncem) |
  | 11:30:13.0 | konec: shrnutí obou chyb (`mean` − 1, `median` u sudé délky) + doporučení |

  Celkem 160 s, 0 chyb nástrojů.

## Omezení

- Úlohy na pozadí žijí v procesu: když se běh v TUI přeruší (Esc), subagent doběhne a výsledek
  se doručí v dalším tahu téže relace; po ukončení programu se ztratí (trvalé úlohy přes event
  store – F2 „background a cron úlohy“).
- Hlavní agent zatím nemá nástroj na stav/zrušení úlohy na pozadí.
