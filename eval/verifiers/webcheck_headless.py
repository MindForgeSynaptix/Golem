"""Headless kontrola single-file webové aplikace (F2).

Implementace ve F2: Chromium přes CDP (nebo Playwright) – načíst index.html, sbírat chyby konzole,
ověřit <canvas>, změřit FPS (requestAnimationFrame 5 s), porovnat 2 screenshoty (animace).
Inspirace: ProjectHermes/shared_skills/debugging/web-app-visual-check/scripts/webcheck.py.
Do té doby skript úmyslně končí kódem 2 (= „neověřeno“, nikdy ne „prošlo“).
"""
import sys

print("webcheck_headless: zatím neimplementováno (F2) – výsledek NEOVĚŘEN")
sys.exit(2)
