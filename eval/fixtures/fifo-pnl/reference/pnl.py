"""Referenční řešení – jen pro ověření verifikátoru (agent ho nikdy nevidí)."""
from dataclasses import dataclass


@dataclass
class Trade:
    side: str
    price: float
    quantity: float
    fee: float = 0.0


def calculate_pnl(trades):
    lots = []          # FIFO fronta [qty, price]
    side = 0           # +1 LONG, -1 SHORT, 0 FLAT
    realized = 0.0
    for t in trades:
        if t.side not in ("BUY", "SELL") or t.quantity <= 0 or t.price <= 0 or t.fee < 0:
            continue
        direction = 1 if t.side == "BUY" else -1
        qty = t.quantity
        if side != 0 and direction != side:
            while qty > 1e-12 and lots:
                lot_qty, entry = lots[0]
                close = min(lot_qty, qty)
                realized += (t.price - entry) * close * side
                lot_qty -= close
                qty -= close
                if lot_qty <= 1e-12:
                    lots.pop(0)
                else:
                    lots[0][0] = lot_qty
            if not lots:
                side = 0
        if qty > 1e-12:
            lots.append([qty, t.price])
            side = direction
        realized -= t.fee
    open_qty = sum(q for q, _ in lots)
    avg = sum(q * p for q, p in lots) / open_qty if open_qty > 0 else 0.0
    return {"realized_pnl": realized,
            "position_side": {1: "LONG", -1: "SHORT", 0: "FLAT"}[side if open_qty > 0 else 0],
            "open_quantity": open_qty, "average_entry": avg}
