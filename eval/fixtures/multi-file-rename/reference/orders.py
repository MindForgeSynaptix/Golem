from cart import cart_total


def order_summary(order):
    total = cart_total(order["items"])
    return f"Objednávka {order['id']}: {total} Kč"
