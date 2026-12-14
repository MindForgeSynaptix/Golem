{# RSI – návrh mutace varianty. Profil "think-deep". #}
Navrhni JEDNU cílenou změnu artefaktu „{{ artifact_name }}“ (úroveň {{ level }}), která řeší
popsané slabé místo. Pravidla:
- změna musí být malá a vysvětlitelná; žádné změny bezpečnostních pravidel, auditu, evaluace ani oprávnění,
- nesmí „učit na test“ (žádné konkrétní odpovědi z evaluačních úloh),
- uveď hypotézu, jak změna zlepší metriku, a jaké riziko regrese hrozí.

Vrať JSON: {"hypothesis", "risk", "diff" (unified diff artefaktu), "expected_effect"}.

SLABÉ MÍSTO:
{{ weakness }}

RODIČOVSKÁ VARIANTA ({{ parent_id }}, skóre {{ parent_score }}):
{{ artifact }}

REFLEXE NAD SELHÁNÍMI RODIČE:
{{ reflections }}
