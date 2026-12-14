# Ctx2Skill – referenční běh (validace Rust portu, docs/08 kap. 2)

Oficiální implementace (MIT): https://github.com/S1s-Z/Ctx2Skill (paper arXiv 2604.27660).
Potřebuje Python a OpenAI-kompatibilní API → použijeme náš llama-server.

```powershell
git clone https://github.com/S1s-Z/Ctx2Skill python\ctx2skill_ref\upstream
cd python\ctx2skill_ref\upstream
uv venv --python 3.12; uv pip install -r requirements.txt
$env:OPENAI_BASE_URL = "http://127.0.0.1:7701/v1"
$env:OPENAI_API_KEY  = "local"
# model = "golem-main"; postupovat podle README upstreamu
```

Před klonováním si projdi kód (cizí repozitář). Výsledky (skóre po iteracích) porovnej s Rust
portem na stejném kontextu – cílem je shoda v rámci rozptylu.
