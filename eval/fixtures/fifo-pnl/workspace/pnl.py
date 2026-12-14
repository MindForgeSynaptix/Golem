from dataclasses import dataclass


@dataclass
class Trade:
    side: str
    price: float
    quantity: float
    fee: float = 0.0


def calculate_pnl(trades):
    position = []
    realized_pnl = 0

    for trade in trades:

        if trade.quantity <= 0:
            continue

        if trade.side not in ("BUY", "SELL"):
            continue

        if trade.side == "BUY":
            position.append([trade.quantity, trade.price])

        elif trade.side == "SELL":

            quantity_left = trade.quantity

            while quantity_left > 0 and position:
                qty, entry_price = position[0]

                close_qty = min(qty, quantity_left)

                pnl = (trade.price - entry_price) * qty

                realized_pnl += pnl

                qty -= close_qty
                quantity_left -= close_qty

                if qty == 0:
                    position.pop(0)
                else:
                    position[0][0] = qty

        realized_pnl -= trade.fee

    open_quantity = sum(x[0] for x in position)

    if position:
        average_entry = sum(qty * price for qty, price in position) / open_quantity
    else:
        average_entry = 0

    return {
        "realized_pnl": realized_pnl,
        "open_quantity": open_quantity,
        "average_entry": average_entry,
    }


trades = [
    Trade("BUY", 100, 2, 0.20),
    Trade("BUY", 110, 1, 0.10),
    Trade("SELL", 120, 1.5, 0.15),
    Trade("SELL", 90, 2, 0.20),
    Trade("BUY", 80, 1, 0.10),
]

print(calculate_pnl(trades))
