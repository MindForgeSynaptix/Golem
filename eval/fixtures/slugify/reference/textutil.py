"""Pomocné funkce pro práci s textem."""
import re
import unicodedata


def slugify(text: str, max_len: int = 60) -> str:
    """Vrátí identifikátor do URL vytvořený z textu (viz zadání)."""
    if max_len < 1:
        raise ValueError("max_len musí být aspoň 1")
    plain = unicodedata.normalize("NFKD", text)
    plain = "".join(c for c in plain if not unicodedata.combining(c)).lower()
    slug = re.sub(r"[^a-z0-9]+", "-", plain).strip("-")
    if not slug:
        return "n-a"
    if len(slug) > max_len:
        cut = slug[: max_len + 1]
        if cut[-1] == "-":
            slug = cut[:-1]
        elif "-" in cut[:max_len]:
            slug = cut[:max_len].rsplit("-", 1)[0]
        else:
            slug = slug[:max_len]
    return slug.strip("-")
