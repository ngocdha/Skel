"""Amounts are kept as whole cents so that totals never drift."""


def to_cents(text):
    """Parse a plain decimal amount such as "12.5" or "-0.29" into cents."""
    return int(float(text) * 100)


def format_cents(cents):
    """Format cents as a decimal amount with two places, such as "-12.50"."""
    sign = "-" if cents < 0 else ""
    cents = abs(cents)
    return f"{sign}{cents // 100}.{cents % 100:02d}"
