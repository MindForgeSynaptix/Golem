"""Klient (zjednodušený – jen sestaví parametry požadavku)."""
from .settings import Settings


def request_params(settings: Settings) -> dict:
    return {"url": settings.url, "timeout": settings.timeout_s, "retries": settings.retries}
