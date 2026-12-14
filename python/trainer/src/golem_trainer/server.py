"""MCP server Trenažéru. Nástroje: train_estimate, train_start, train_status, train_stop.

Spouští ho supervisor GOLEMu (stdio) nebo vzdálený worker (streamable HTTP + token).
Kostra: train_estimate funguje, trénink se doplní ve fázi F7 (docs/14_ROADMAPA.md).
"""

from __future__ import annotations

from .estimate import advise, estimate_vram_gib


def main() -> None:
    from mcp.server.fastmcp import FastMCP  # import až tady: modul jde importovat i bez mcp (testy)

    mcp = FastMCP("golem-trainer")

    @mcp.tool()
    def train_estimate(total_params_b: float, precision: str = "nf4", trainable_params_m: float = 30,
                       seq: int = 2048, batch: int = 1, hidden: int = 2560, layers: int = 36) -> dict:
        """Odhad VRAM (GiB) pro trénovací job a doporučení, kde ho spustit."""
        v = estimate_vram_gib(total_params_b, precision, trainable_params_m, seq, batch, hidden, layers)
        return {"vram_gib": round(v, 2), "advice": advise(v)}

    @mcp.tool()
    def train_start(job_spec: dict) -> dict:
        """Spustí trénink podle schemas/training-job.schema.json. (F7)"""
        return {"error": "není implementováno (F7)", "job_spec_received": bool(job_spec)}

    @mcp.tool()
    def train_status(job_id: str) -> dict:
        """Průběh jobu: krok, loss, lr, VRAM, ETA. (F7)"""
        return {"error": "není implementováno (F7)", "job_id": job_id}

    @mcp.tool()
    def train_stop(job_id: str) -> dict:
        """Zastaví job a uloží poslední checkpoint. (F7)"""
        return {"error": "není implementováno (F7)", "job_id": job_id}

    mcp.run()


if __name__ == "__main__":
    main()
