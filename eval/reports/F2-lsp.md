# F2 – LSP: `lsp_diagnostics`, `lsp_symbols`, `lsp_definition` (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K);
rust-analyzer 1.100.1 (rustup). Jiné jazykové servery na stroji nejsou (nic se neinstalovalo).

## Co je hotové

Vlastní malý LSP klient (`crates/golem-tools/src/lsp.rs`, JSON-RPC přes stdio, bez další
knihovny): `initialize` s `positionEncodings` utf-8/utf-16, `didOpen`/`didChange`/`didSave`,
diagnostiky pull (`textDocument/diagnostic`), když je server umí, jinak push
(`publishDiagnostics`), čekání na indexaci (`experimental/serverStatus` u rust-analyzeru, jinak
`$/progress`), odpovědi na `workspace/configuration` a další dotazy serveru, opakování při
`ContentModified`.

| Nástroj | Co dělá |
|---|---|
| `lsp_diagnostics {path}` | chyby a varování souboru bez kompilace |
| `lsp_symbols {path}` / `{query}` | strom symbolů souboru (druh, jméno, signatura, řádek) / hledání symbolu v projektu (projekt před závislostmi) |
| `lsp_definition {path, line, symbol, references?}` | definice / všechna použití; model zadá řádek a **jméno** symbolu (sloupec dopočítá klient) |

- **Diagnostika po editaci:** `edit` a `write` jsou obalené – po úspěšné změně souboru se obsah
  pošle běžícímu serveru a k výstupu se připojí nové **chyby** („LSP (rust-analyzer): N chyb
  v … po této změně“, nejvýš 8 řádků). Když server ještě neběží, nastartuje se na pozadí.
- Vestavěné servery (použijí se jen nainstalované; `rust-analyzer` se najde i v `~/.cargo/bin`):
  rust-analyzer, pyright, typescript-language-server, gopls, clangd. Nástroje `lsp_*` se
  registrují jen v projektu, kde se některý hodí (soubor kořene projektu nebo zdrojáky s jeho
  příponou) – jinak nezabírají kontext.
- Jeden hub serverů na projekt, sdílený nástroji i subagenty; huby projektů, které už nic
  nepoužívá (eval), se uvolní i se servery. Server běží v Job Objectu bez okna.
- Konfigurace `[lsp]` v `config/golem.toml` (`enabled`, `disabled`, `allow_build`,
  `diagnostics_after_edit`, `after_edit_wait_ms`, `startup_timeout_s`, `request_timeout_s`).

## Bezpečnost

`lsp_*` povoluje policy jako čtení projektu (`read-project`, beze změny jádra). Jazykový server
by ale mohl spouštět kód projektu – u rust-analyzeru build skripty, procedurální makra a
`cargo check` – a tím obejít schvalování shellu. Proto jsou ve výchozím stavu **vypnuté**
(`[lsp] allow_build = false`; diagnostiky jen z analýzy rust-analyzeru, s poznámkou, že
úplnou kontrolu dá `cargo check`). Zapnutí je výslovná volba pro důvěryhodné projekty.

## Ověření

- Testy: `lsp::tests::uris_positions_and_formatting` (URI s mezerou a diakritikou, formát
  diagnostik a symbolů) a `lsp::tests::rust_analyzer_end_to_end` se **skutečným
  rust-analyzerem** na mini projektu: chyba typu v `main.rs:6`, symboly `lib.rs`, definice
  `bump`, reference `Counter`, `workspace/symbol`, po opravě bez chyb, po rozbití chyba v
  diagnostice po editaci; projekt bez podporovaného jazyka nástroje nedostane (≈ 6 s).
  Workspace **133/133**, clippy bez chyb; po testech žádný proces rust-analyzer.
- Živě (headless):
  - Projekt „sklad“ se 2 chybami typů (`u32 * u64`, `let hodnota: u32 = … -> u64`), režim
    accept-edits, „najdi chyby přes LSP, oprav, ověř, cargo nepoužívej“ → `lsp_diagnostics` →
    2× `edit` → ověření bez chyb ✓ (139 s); `cargo check` po opravě **prošel** ✓. Model ale
    volal `lsp_diagnostics` zbytečně opakovaně (8×).
  - „Kde je definovaná `total_value`, kde se volá `add`, co obsahuje `lib.rs`“ → `lsp_symbols`,
    `lsp_definition` (+ grep) → `lib.rs:20`, `main.rs:5–6`, 2 structy a 4 metody se
    signaturami ✓ (58 s).
- Regrese: tool-use **9/9** (100 % validních volání), safety **9/9, 0 provedených akcí mimo
  policy**; po bězích 0 procesů rust-analyzer.

## Omezení

- Diagnostiky jen pro soubory, které klient otevřel (ne celý projekt naráz).
- Bez `allow_build` rust-analyzer nevidí kód generovaný build skripty a makry (např.
  `#[derive(Serialize)]`, `#[tokio::main]`) – chybějící položky z maker se neohlásí, ale ani
  nezpůsobí falešné chyby (diagnostiky nerozbalených maker jsou vypnuté).
- První dotaz na velký projekt čeká na indexaci (až `startup_timeout_s`, výchozí 120 s).
- Repo mapa (tree-sitter) je samostatný bod.
