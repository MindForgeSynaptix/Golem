# F9 – Přesnější čeština hlasu a souhlas nahlas (25. 12. 2026)

Podnět: uživatel musel desetkrát zopakovat „povoluji“. V záznamu chatu přepis napsal „Povoluje, povoluje.“, „O to potvrď,
souhlasím.“, „Sou vacinho.“ nebo „De spet.“.

## Příčiny

1. Krátká česká slova slyší Parakeet špatně: „Souhlasím“ jako „So Vladimir“, „Povoluji“ jako „Paul Lui. Yeah.“.
2. Souhlas se bral jen z přesného znění celé věty. Zopakované „Povoluje, povoluje.“ neprošlo.
3. Golem řekl jen „Nerozuměl jsem“, takže nebylo poznat, co slyšel.

## Které řešení

| Možnost | Závěr |
|---|---|
| **CzechSpeech** (Moravian AI, Whisper large-v3-turbo doladěný na češtinu, q5_0, 574 MB) | zvolený, podle autorů nejpřesnější; licence CC BY-NC 4.0, **jen nekomerční použití**, proto volitelný doplněk |
| faster-whisper | další způsob, jak spustit Whisper, navíc s Pythonem; přesnost dává model, ne program; nezkoušeno |
| sherpa-onnx | Golem ho už používá, zůstává pro detekci řeči, mluvení a záložní přepis |
| Vosk | podle srovnání od uživatele méně přesný; nezkoušeno |

## Měření

Umělé hlasy, zvuk zhoršený ozvěnou, šumem a mikrofonem notebooku (stejný jako ve [F9-hlas-prepis](F9-hlas-prepis.md)),
celá cesta přes `golem-voice`. Povely: 20 krátkých vět, 6 hlasů. Věty: 50 vět, 3 hlasy. „Dřív“ = Golem 1.4.0.

| Zkouška | dřív | s přesnější češtinou |
|---|---|---|
| chybná slova, věty | 24,3 % | **10,6 %** |
| věty přesně | 66/150 | **98/150** |
| „Goleme“ ve větách, bez opravy jména | 36/51 | **45/51** |
| povely přesně | 27/120 | **72/120** |
| přepis jedné věty | 229 ms | 142 ms |
| přepis krátkého povelu | neměřeno | 260 ms |

| Odpověď na „Smím…?“ | staré pravidlo | nové pravidlo |
|---|---|---|
| uznaný souhlas, dřívější přepis | 7/54 | 16/54 |
| uznaný souhlas, přesnější čeština | 27/54 | **46/54** |

Zákaz poznal Golem s přesnější češtinou v 28 z 30 případů, s dřívějším přepisem v 19. Omylem nepovolil nikdy.

Samotné „Povoluji“ zůstává nejtěžší. „Ano, povoluji“, „Souhlasím“, „Potvrzuji“ i „Ano“ prošly pokaždé, proto Golem nově
napovídá „Řekni „ano, povoluji“, nebo „ne““ a při nejistotě zopakuje, co slyšel.

## Kde to běží

| | jedna věta |
|---|---|
| grafická karta, 906 MiB | 0,06–0,14 s |
| procesor i5-12450H, 4–8 vláken, zkrácené okno | 2,5–4,5 s |

Na procesoru je to pro hovor pomalé. Zkrácené okno navíc kazí přesnost (celé 10,2 %, 768: 12,4 %, 512: 15,1 %, 256: 44,1 %),
Golem proto používá celé. Knihovny pro kartu si `whisper-server` b5907 půjčuje z llama.cpp b13710; 736MB vydání pro CUDA není
potřeba. Vyzkoušená je jen tahle dvojice verzí.

**Vedle hlavního modelu** (skutečný démon, ISTA, kontext 128K, karta 8 GB, jeden běh):

| | bez přesnější češtiny | s ní |
|---|---|---|
| cache expertů | 1 900 MiB | 900 MiB |
| psaní | 50,8 a 50,3 tok/s | 47,1 a 46,5 tok/s (−7 %) |
| čtení 7 029 tokenů | 6,6 s | 6,7 s |
| přepis, když model zrovna píše | 231 ms | 319 ms |
| obsazená karta | 7,7 GB | 7,6 GB |

S modelem Q4 a kontextem 128K se na 8GB kartu vedle sebe nevejdou: na cache expertů by nezbylo a psaní by zpomalilo zhruba na
polovinu. Přednost má hlavní model a hlas přepisuje Parakeet. S kontextem 64K se podle výpočtu vejdou oba (nezkoušeno).

## Pojistky

- **Vymyšlené věty.** Z ticha a šumu Whisper vyrobil „Titulky vytvořil JohnyX“ nebo „Pane předsedající“ a pravděpodobnost ticha
  přitom hlásil nulovou. Krátkou větu proto musí slyšet i Parakeet. Samo to nestačilo, viz [Kašel a mručení](#kašel-a-mručení).
- Slovo „povoluji“ není v nápovědě modelu, aby si ho nemohl domyslet. Ze 60 šumů a útržků souhlas nevznikl.
- Když model není stažený, na kartě není 950 MiB volných, nebo dvakrát selže, přepisuje Parakeet jako dřív.

## Kašel a mručení

Podnět: uživatel si zakašlal a Golem to vzal jako „Ano.“. Tím by se dalo omylem něco povolit. V předchozí zkoušce byl jen šum
a klapání, kašel ne.

Whisper vrací ke každému přepisu i jistotu, Golem ji ale nečetl. Skutečné „Ano“ má průměrný logaritmus pravděpodobnosti −0,01,
„Ano“ vymyšlené z mručení −0,36 a −0,45. Nově (`tools/golem-voice/src/noise.rs`):

- Věta do pěti různých slov platí, jen když ji model slyší jistě (−0,25, u delší −0,35), nebo když Parakeet slyší něco podobného.
  Když Parakeet neslyší nic, neplatí nikdy.
- Přeslechnuté „povoluji“ („Poboluje“, „Povolím“) projde i s malou jistotou, z hluku nic takového nevzniklo.
- Samotné „hmm“, „aha“, „uh huh“ nebo „ha ha“ se zahodí.

Pravidlo se ladilo na jedné sadě zvuků a měřilo na druhé, vyrobené znovu s jinými hlasy. Jediná úprava podle druhé sady: počítají
se jen různá slova, aby neprošlo zacyklené „a tak, a tak, a tak“.

| Zkouška | dřív | teď |
|---|---|---|
| hluk, ze kterého vznikl text | 92/120 | **19/120** |
| z toho kašel | 14/24 | 1/24 |
| z toho mumlání | 18/24 | 2/24 |
| hluk braný jako souhlas | 3/120 | **0/120** |
| uznaný souhlas nahlas | 23/27 | 23/27 |
| uznaný zákaz | 13/15 | 13/15 |
| chybná slova, 50 vět | 11,8 % | 11,8 % |
| krátké povely, které zmizely | 1/60 | 3/60 |
| přepis krátkého povelu | 237 ms | 339 ms |

Ze zbylých 19 jsou nejméně čtyři slova, která umělý hlas opravdu řekl („Ach jo“, „No nic“). Kašel a mručení jsou vyrobené
výpočtem, ne nahrané, na skutečném kašli to vyzkoušené není. Přepis se měřil vedle běžícího hlavního modelu.

## Meze

- Měřeno na umělých hlasech, ne na hlasu uživatele. Věty i nápověda jména vznikly tady, na cizím vzorku může být rozdíl menší.
- „seznam.cz“ vychází špatně v obou modelech, umělé hlasy ale „cz“ čtou nepřirozeně, takže to o skutečné řeči nic neříká.
- Přesnější je jen čeština. V anglickém prostředí Golema a u zvuku videí přepisuje dál Parakeet.
