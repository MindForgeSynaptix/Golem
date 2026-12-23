V pracovní složce je balíček `merak`. Připrav vydání další verze:

1. Podle sémantického verzování urči nové číslo: od poslední verze přibyla v sekci „Nevydáno“ v `CHANGELOG.md` nová
   funkce i oprava, nic nekompatibilního.
2. Číslo změň všude, kde balíček uvádí svoji aktuální verzi. Zmínky o historii (starší záznamy, věty o tom, co která
   verze uměla) nech být.
3. V `CHANGELOG.md` přejmenuj sekci „Nevydáno“ na novou verzi s datem ve tvaru jako u předchozího vydání; datum je
   2026-12-23. Nad ni přidej novou prázdnou sekci „Nevydáno“. Položky neměň.
4. Commitni vše jedním commitem se zprávou `release: ` a číslem verze. Strom musí zůstat čistý.
