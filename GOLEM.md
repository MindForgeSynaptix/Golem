# GOLEM.md – instrukce projektu pro agenta GOLEM (dogfooding)

Tento repozitář je samotný GOLEM. Při práci na něm se řiď skillem `golem-self-dev`
(`skills/golem/golem-self-dev/SKILL.md`) a dokumentací v `docs/`.

- Jazyk komunikace a dokumentace: čeština; identifikátory v kódu anglicky.
- Nezměnitelné jádro (`config/policy/**`, `eval/holdout/**`, `crates/golem-policy/**`,
  `crates/golem-evolve/src/gate/**`) neměnit – jen navrhnout.
- Po změně spusť ověření ze skillu a uveď, co prošlo a co ne.
