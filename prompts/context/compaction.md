{# Komprese historie. Profil "fast" (bez přemýšlení), cíl {{ target_tokens }} tokenů.
   Lekce z Hermesu: komprese s přemýšlením trvala 7–16 minut – proto bez něj a s pevným cílem. #}
Shrň dosavadní průběh relace tak, aby na něj šlo plynule navázat. Piš česky, heslovitě,
maximálně {{ target_tokens | default(2000) }} tokenů. Zachovej přesně:

## Cíl
Co uživatel chce (jeho slovy, včetně omezení a preferencí).

## Stav
- Hotovo (s ověřením / bez ověření)
- Rozpracováno
- Zbývá (seznam úkolů)

## Rozhodnutí
Důležitá rozhodnutí a proč (1 řádek každé).

## Soubory a příkazy
Přesné cesty souborů, které se měnily nebo jsou důležité; klíčové příkazy a jejich výsledek.

## Chyby a poučení
Co nefungovalo a proč, aby se to neopakovalo.

## Otevřené otázky
Na co čekáme od uživatele.

Nevymýšlej nic, co v historii není. Nevkládej celé výpisy kódu ani logů – jen odkazy a závěry.
