{# NCM – vztah nové vzpomínky k podobným starším (podobnost od RELATION_BAND_LOW). Profil "precise",
   výstup vynucen schématem {"items": [{"id", "reason", "relation"}], "merged"}. Zdůvodnění jde
   před verdiktem: bez něj Q2 model částečnou změnu (nové místo, stejný čas) hlásil jako "different".
   merged = aktuální znění po změně, aby s neplatnou hodnotou nezmizelo i to, co dál platí. #}
Asistent si chce uložit novou vzpomínku. Porovnej ji s každou starší vzpomínkou níže a rozhodni,
jestli starší pořád platí. Nová je novější a má pravdu.

Nová: {{ new }}
Vznikla z této zprávy uživatele: {{ situation }}

Starší:
{{ olds }}

Ke každé starší (podle id) napiš do reason jednou krátkou větou, co o téže věci říká stará a co nová,
a pak zvol relation:
- "contradicts" – aspoň jeden údaj ze starší už po nové neplatí: jiná hodnota, jiné místo, jiný
  nástroj, jiný postup nebo zrušené pravidlo pro tutéž věc. Platí to i tehdy, když se změnila jen část
  („schůzka v úterý v Brně“ → „schůzka je teď v Praze“).
- "duplicate" – říkají totéž a nová nepřidává žádný nový údaj.
- "different" – můžou platit obě: jiná věc, doplňující údaj („ulož to i na server“), výjimka pro
  jediný případ (obecné pravidlo platí dál), nebo stejný příznak s jinou příčinou
  („zase to spadlo, tentokrát kvůli disku“ starší příčinu neruší).

Do merged napiš aktuální znění pro ty starší, které jsou "contradicts": nový údaj a k němu všechno
ze starší, co novou zprávou nezaniklo (čas, místo, další hodnoty, důvod). Jen to, co je v nové nebo starší
vzpomínce, 1–3 věty, bez zmínky o tom, co už neplatí. Když žádná "contradicts" není, dej do merged
prázdný text.
