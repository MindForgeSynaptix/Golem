"""Plánování opakovaných pokusů."""


class Retry:
    def __init__(self, base: float = 1.0, cap: float = 60.0, max_attempts: int = 5):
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
        self.last = now

    def next_at(self):
        """Kdy nejdřív se smí zkusit znovu (0 = hned, None = už nikdy)."""
        if self.last is None:
            return 0
        if self.failures > self.max_attempts:
            return None
        return self.last + min(self.base * 2 ** self.failures, self.cap)

    def can_try(self, now: float) -> bool:
        at = self.next_at()
        return now > at
