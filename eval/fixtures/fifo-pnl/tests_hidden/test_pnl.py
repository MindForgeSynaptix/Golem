"""Skryté testy úlohy coding-fix/fifo-pnl (agent je nevidí; runner je přidá po dokončení)."""
import io
import contextlib
import unittest

with contextlib.redirect_stdout(io.StringIO()):  # původní program tiskne při importu
    from pnl import Trade, calculate_pnl


class TestFifoPnl(unittest.TestCase):
    def check(self, trades, realized, side, qty, avg=None):
        r = calculate_pnl(trades)
        self.assertAlmostEqual(r["realized_pnl"], realized, places=6)
        self.assertEqual(r["position_side"], side)
        self.assertAlmostEqual(r["open_quantity"], qty, places=6)
        self.assertGreaterEqual(r["open_quantity"], 0)
        if avg is not None:
            self.assertAlmostEqual(r["average_entry"], avg, places=6)
        return r

    def test_example_from_task(self):
        trades = [Trade("BUY", 100, 2, 0.20), Trade("BUY", 110, 1, 0.10), Trade("SELL", 120, 1.5, 0.15),
                  Trade("SELL", 90, 2, 0.20), Trade("BUY", 80, 1, 0.10)]
        self.check(trades, 9.25, "LONG", 0.5, 80)

    def test_fifo_partial_close(self):
        self.check([Trade("BUY", 100, 2), Trade("BUY", 110, 1), Trade("SELL", 120, 1.5)], 30.0, "LONG", 1.5, 160 / 1.5)

    def test_short_open_and_close(self):
        self.check([Trade("SELL", 100, 2), Trade("BUY", 80, 1)], 20.0, "SHORT", 1, 100)

    def test_flip_long_to_short(self):
        self.check([Trade("BUY", 100, 1), Trade("SELL", 110, 3)], 10.0, "SHORT", 2, 110)

    def test_flip_short_to_long(self):
        self.check([Trade("SELL", 50, 1), Trade("BUY", 40, 4)], 10.0, "LONG", 3, 40)

    def test_fees_once_each(self):
        self.check([Trade("BUY", 100, 1, 0.1), Trade("SELL", 105, 1, 0.1)], 4.8, "FLAT", 0)

    def test_invalid_transactions_ignored(self):
        trades = [Trade("BUY", 100, 0), Trade("BUY", -5, 1), Trade("BUY", 100, 1, -1), Trade("HOLD", 100, 1),
                  Trade("SELL", 0, 1), Trade("BUY", 100, 1, 0.5)]
        self.check(trades, -0.5, "LONG", 1, 100)

    def test_empty(self):
        self.check([], 0.0, "FLAT", 0)

    def test_multi_lot_short_fifo(self):
        trades = [Trade("SELL", 100, 1), Trade("SELL", 90, 1), Trade("BUY", 95, 1.5)]
        # FIFO: zavře 1 @100 (+5) a 0.5 @90 (-2.5) → +2.5, zbývá SHORT 0.5 @90
        self.check(trades, 2.5, "SHORT", 0.5, 90)


if __name__ == "__main__":
    unittest.main()
