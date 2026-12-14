"""MCP server médií. Nástroje: music_generate, sfx_generate.

Před generováním si GOLEM vyžádá GPU lease (golem-gpu) – worker sám GPU nepřiděluje.
Výstup se zapisuje do blob store GOLEMu (sdílená cesta) a vrací se jeho adresa.
Kostra pro F4.
"""

from __future__ import annotations


def main() -> None:
    from mcp.server.fastmcp import FastMCP

    mcp = FastMCP("golem-media")

    @mcp.tool()
    def music_generate(tags: str, lyrics: str | None = None, duration_s: int = 60,
                       bpm: int | None = None, seed: int | None = None) -> dict:
        """Vygeneruje skladbu (ACE-Step 1.5, model 2B turbo pro 8 GB VRAM). (F4)"""
        return {"error": "není implementováno (F4)"}

    @mcp.tool()
    def sfx_generate(prompt: str, duration_s: float = 5.0, seed: int | None = None) -> dict:
        """Vygeneruje zvukový efekt (Stable Audio Open Small). (F4)"""
        return {"error": "není implementováno (F4)"}

    mcp.run()


if __name__ == "__main__":
    main()
