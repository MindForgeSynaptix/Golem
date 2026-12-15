import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

ITEMS = [{"price": 10, "qty": 2}, {"price": 5, "qty": 1}]


def test_new_name_works():
    from cart import cart_total
    assert cart_total(ITEMS) == 25


def test_callers_updated():
    import orders
    import report
    assert orders.order_summary({"id": 7, "items": ITEMS}) == "Objednávka 7: 25 Kč"
    assert report.daily_revenue([{"items": ITEMS}, {"items": ITEMS}]) == 50


def test_old_name_gone():
    for f in ["cart.py", "orders.py", "report.py"]:
        assert "calc_total" not in (ROOT / f).read_text(encoding="utf-8"), f
