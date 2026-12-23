"""Plánování opakovaných pokusů."""


class Retry:
    def __init__(self, base: float = 1.0, cap: float = 60.0, max_attempts: int = 5):
        if base <= 0 or cap < base or max_attempts < 1:
            raise ValueError("neplatné nastavení")
        self.base = base
        self.cap = cap
        self.max_attempts = max_attempts
        self.failures = 0
        self.last = None

    def failed(self, now: float) -> None:
        self.failures += 1
        self.last = now

    def succeeded(self, now: float) -> None:
        self.failures = 0
        self.last = None

    def next_at(self):
        """Kdy nejdřív se smí zkusit znovu (0 = hned, None = už nikdy)."""
        if self.failures >= self.max_attempts:
            return None
        if self.failures == 0:
            return 0
        return self.last + min(self.base * 2 ** (self.failures - 1), self.cap)

    def can_try(self, now: float) -> bool:
        at = self.next_at()
        return at is not None and now >= at
