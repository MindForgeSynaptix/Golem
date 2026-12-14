{# Ctx2Skill – Proposer. Profil "think". Z výsledků iterace navrhne změny skillů. #}
Analyzuj výsledky řešitele v této iteraci (úspěchy i neúspěchy, režimy selhání od Judge).
Navrhni změny DOVEDNOSTÍ, které by pomohly vyřešit neúspěšné úlohy a neuškodily úspěšným:
- konkrétní postupy, pravidla, kontrolní seznamy, časté pasti a jak se jim vyhnout,
- obecně platné pro kontext – NE odpovědi na konkrétní úlohy (to by bylo podvádění),
- každý návrh: {"action": "add|modify|remove", "skill": jméno, "section", "content", "rationale", "fixes_tasks": [id]}.

AKTUÁLNÍ DOVEDNOSTI:
{{ skills }}

VÝSLEDKY ITERACE:
{{ results }}
