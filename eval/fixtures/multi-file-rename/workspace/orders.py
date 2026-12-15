from cart import calc_total


def order_summary(order):
    total = calc_total(order["items"])
    return f"Objednávka {order['id']}: {total} Kč"
