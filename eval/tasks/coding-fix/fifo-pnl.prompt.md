Máš následující Python program pro jednoduché zpracování obchodních transakcí.

Program má:

* načíst seznam obchodů,
* spočítat realizovaný PnL metodou FIFO,
* započítat poplatky,
* ignorovat neplatné transakce,
* vrátit otevřenou pozici,
* fungovat pro LONG i SHORT obchody.

Současná implementace obsahuje několik logických chyb.

```python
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
```

## Zadání

Oprav a přepracuj program tak, aby splňoval následující požadavky.

### 1. FIFO

Pozice musí být uzavírána metodou FIFO.

Pokud máme například:

```text
BUY 2 @ 100
BUY 1 @ 110
SELL 1.5 @ 120
```

SELL musí uzavřít:

```text
1.5 kusu z BUY @ 100
```

Nikoli celých 2 kusy.

### 2. LONG i SHORT

Program musí podporovat obě situace.

Například:

```text
SELL 2 @ 100
BUY 1 @ 80
```

znamená otevření SHORT pozice 2 kusy a následné uzavření 1 kusu se ziskem:

```text
(100 - 80) × 1 = 20
```

Pokud obchod překročí velikost existující pozice, musí:

1. nejprve uzavřít stávající pozici,
2. zbývající množství otevřít jako opačnou pozici.

Například:

```text
BUY 1 @ 100
SELL 3 @ 110
```

má znamenat:

```text
uzavření LONG 1
+
otevření SHORT 2 @ 110
```

### 3. Poplatky

Každý obchod má parametr:

```python
fee
```

Poplatek musí být odečten od realizovaného výsledku přesně jednou.

### 4. Validace

Ignoruj transakci, pokud:

```text
quantity <= 0
price <= 0
fee < 0
```

nebo pokud `side` není:

```text
BUY
SELL
```

Program nesmí kvůli takové transakci spadnout.

### 5. Výstup

Funkce musí vracet:

```python
{
    "realized_pnl": ...,
    "position_side": "LONG" | "SHORT" | "FLAT",
    "open_quantity": ...,
    "average_entry": ...
}
```

`open_quantity` musí být vždy kladné číslo nebo 0.

### 6. Přesnost

Nepoužívej externí knihovny.

Můžeš použít pouze Python standard library.

Pro tento benchmark používej obyčejné `float`; nepřeváděj řešení na `Decimal`.

### 7. Testy

Napiš alespoň 6 automatických testů pomocí:

```python
assert
```

Testy musí minimálně pokrývat:

1. jednoduchý LONG profit,
2. jednoduchý SHORT profit,
3. částečné FIFO uzavření,
4. otočení LONG → SHORT,
5. otočení SHORT → LONG,
6. neplatnou transakci.

Přidej také test původního seznamu:

```python
trades = [
    Trade("BUY", 100, 2, 0.20),
    Trade("BUY", 110, 1, 0.10),
    Trade("SELL", 120, 1.5, 0.15),
    Trade("SELL", 90, 2, 0.20),
    Trade("BUY", 80, 1, 0.10),
]
```

### 8. Omezení řešení

Neměň datovou třídu:

```python
@dataclass
class Trade:
    side: str
    price: float
    quantity: float
    fee: float = 0.0
```

Funkce se stále musí jmenovat:

```python
calculate_pnl
```

Nepoužívej pandas, numpy ani jiné externí knihovny.

## Požadovaný výstup

Odpověď musí obsahovat přesně tyto části:

### 1. Nalezené chyby

Stručně popiš chyby původní implementace.

### 2. Opravený program

Uveď kompletní spustitelný Python kód.

### 3. Testy

Uveď testovací kód s alespoň 6 `assert` testy.

### 4. Výsledek původního seznamu

Uveď přesně:

```text
realized_pnl =
position_side =
open_quantity =
average_entry =
```

### 5. Složitost

Uveď časovou a paměťovou složitost řešení.

Nevypisuj dlouhou teorii. Prioritou je správnost, robustnost a čitelný produkční kód.
