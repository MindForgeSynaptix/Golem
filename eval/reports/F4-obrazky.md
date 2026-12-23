# F4 – Obrázky, vidění a dokumenty (23. 12. 2026)

## Generování a úpravy obrázků

`image_generate` a `golem image`. Generuje `sd-cli` ze stable-diffusion.cpp (CUDA) jako jednorázový proces.
Hlavní model se odloží, po obrázku se vrátí i s rozepsaným kontextem.

| Model | Rozměr | Čas | Špička VRAM |
|---|---|---|---|
| FLUX.2 klein 4B Q8 | 1024×1024 | 10–12 s | 5,2 GB |
| FLUX.2 klein 4B Q8, úprava předlohy | 1024×1024 | 17 s | 6,2 GB |
| Z-Image Turbo Q6 | 1024×1024 | 22 s | 5,8 GB |
| Z-Image Turbo Q6 | 1536×1024 | 34,6 s | 6,2 GB |

Celá cesta v chatu (zadání, obrázek, kontrola, odpověď) trvala 90 s. **Akceptace „obrázek bez pádu hlavního
modelu“ je splněná.**

- Z-Image drží zadání přesněji, klein je rychlejší a umí úpravy.
- Zadání píše agent anglicky, český popis dopadá hůř. Český text v obrázku bývá s chybou („DOBROÚ NOC“).
- Agent si výsledek prohlédne a po druhém pokusu přestane opravovat.

## Vidění

Obrázek jde vložit do zprávy, přetáhnout nebo přečíst z projektu. Účtenku přečetl správně (254 Kč) za 17 s.
V odpovědi umí ukázat i obrázek z projektu.

## Dokumenty

PDF, Word, Excel a PowerPoint čte `read` i knowledge base. Převod dělá `golem-doc` v samostatném procesu
s časovým limitem. Skenovanou stranu PDF ukáže jako obrázek modelu, který ji přečte viděním.

## Omezení

- Zvětšení obrázku (upscale) a úprava jen vybrané části maskou hotové nejsou.
- Kvalitu jsem posuzoval na jednotkách obrázků, ne na sadě.
