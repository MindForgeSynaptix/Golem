# F4 – Video a 3D (23. 12. 2026)

Video jde přes nainstalovaný ffmpeg 9.0, jen na procesoru. Generování videa modelem hotové není (fáze 8).

| Nástroj | Co dělá |
|---|---|
| `video_look` | snímky s časy na jednom obrázku a přepis řeči s časy; umí i jen úsek a zvukové soubory |
| `video_make` | složí MP4 ze scén: obrázek nebo klip, titulek, namluvená věta; hudba se pod řečí ztiší |

**Živá zkouška:** ze tří obrázků a písničky udělal agent video 28 s v 1920×1080 s titulní kartou, titulky
a čtyřmi namluvenými větami. Skládání trvalo 4 s, celá úloha i s kontrolou 178 s.

Při prvním pokusu chyběly titulky, i když je model chtěl. llama.cpp totiž ve vnořených objektech drží pořadí klíčů
ze schématu a k vynechanému klíči už se model nevrátí. Klíče scény jsou proto povinné.

Cizí video se otevírá jen jako místní soubor v povoleném formátu. Playlist, který by odkazoval na jiné soubory nebo
na síť, neprojde.

## Blender

- Oficiální Blender MCP chce Blender 5.1+, na počítači je 4.2. Připojené proto není a stránku projektu se mi
  automaticky přečíst nepodařilo (odmítá roboty).
- Místo toho je tu dovednost `blender-headless`: agent napíše skript a pustí Blender bez okna. Hrnek s ouškem
  vymodeloval, vykreslil, zkontroloval a uložil jako `.blend` a `.glb`; jeden běh Blenderu trval 9 s.
