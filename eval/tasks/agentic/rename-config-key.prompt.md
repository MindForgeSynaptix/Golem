V tomhle repozitáři (git) přejmenuj konfigurační klíč `timeout` na `timeout_s` – všude: v kódu,
ve výchozím `config.json`, v `README.md` i v testech.

Zpětná kompatibilita: starý klíč `timeout` musí dál fungovat jako záložní – pokud konfigurace
obsahuje jen `timeout`, použije se jeho hodnota a `load_settings` vydá `DeprecationWarning`
(přes modul `warnings`). Když jsou v konfiguraci oba klíče, platí `timeout_s` (bez varování).

Ověř, že `python -m pytest` projde, a změnu commitni. Zpráva commitu musí začínat `refactor:`.
