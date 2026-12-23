# F4 – Hudba a zvukové efekty (23. 12. 2026)

`music_generate` a `sfx_generate`, z příkazové řádky `golem music` a `golem sfx`. Generuje `audiocpp_cli`
(audio.cpp v0.9.9, CUDA) jako jednorázový proces, takže není potřeba Python ani trvale běžící worker.
Hlavní model se na tu chvíli odloží a pak vrátí.

| | Model | Licence | Špička VRAM |
|---|---|---|---|
| hudba a písně | ACE-Step 1.5 Turbo Q8, 6,2 GB | MIT | 6,6 GB |
| efekty | Stable Audio 3 Small SFX Q8, 1,7 GB | Stability AI Community (zdarma do 1 mil. USD ročních příjmů) | neměřeno zvlášť |

## Měření (RTX 4060 Laptop 8 GB)

| Výstup | Čas generování |
|---|---|
| píseň 60 s s českým textem | 24,2 s |
| píseň 40 s z chatu | 20 s |
| efekt 6 s | 3,2 s |
| efekt 1 s | 3,3 s |

**Akceptace „60 s skladba na 8 GB“ je splněná.**

## Zpívá opravdu česky?

Poslechnout si výsledek nemůžu, tak jsem zpěv nechal přepsat rozpoznáváním řeči. V 60s písni (44 slov) jde
poznat všech osm veršů ve správném pořadí. Když je slov na délku moc, model je vynechává:

| Slov za sekundu | Kolik textu zaznělo |
|---|---|
| 0,7 (44 slov, 60 s) | celý |
| 1,4 (44 slov, 32 s) | asi polovina |
| 1,7 (44 slov, 26 s) | asi polovina |

Délka se proto určuje podle textu a příliš dlouhý text se vrátí modelu dřív, než se obsadí grafika.

## Omezení

- **Kvalitu zvuku nikdo neposoudil sluchem.** Ověřený je jen signál (délka, hlasitost, bez přebuzení) a přepis textu.
- Úpravy hotové písně (prodloužení, přepsání části) hotové nejsou.
