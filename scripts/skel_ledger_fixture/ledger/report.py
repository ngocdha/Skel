"""Summaries and renderings of parsed ledger entries.

Every function here takes a list of `Entry` values from `ledger.parse` and
works in whole cents. Rendering never rounds: amounts are formatted with
`ledger.money.format_cents` or with the minor units of a currency below.
"""

from collections import OrderedDict

from .money import format_cents

# ISO 4217 code -> (name, symbol, minor units). Symbols are for display only.
CURRENCIES = {
    "AED": ("UAE dirham", "د.إ", 2),
    "AFN": ("Afghan afghani", "؋", 2),
    "ALL": ("Albanian lek", "L", 2),
    "AMD": ("Armenian dram", "֏", 2),
    "ARS": ("Argentine peso", "$", 2),
    "AUD": ("Australian dollar", "$", 2),
    "AZN": ("Azerbaijani manat", "₼", 2),
    "BAM": ("Bosnia and Herzegovina convertible mark", "KM", 2),
    "BDT": ("Bangladeshi taka", "৳", 2),
    "BGN": ("Bulgarian lev", "лв", 2),
    "BHD": ("Bahraini dinar", ".د.ب", 3),
    "BIF": ("Burundian franc", "FBu", 0),
    "BND": ("Brunei dollar", "$", 2),
    "BOB": ("Bolivian boliviano", "Bs.", 2),
    "BRL": ("Brazilian real", "R$", 2),
    "BWP": ("Botswana pula", "P", 2),
    "BYN": ("Belarusian ruble", "Br", 2),
    "CAD": ("Canadian dollar", "$", 2),
    "CHF": ("Swiss franc", "Fr", 2),
    "CLP": ("Chilean peso", "$", 0),
    "CNY": ("Chinese yuan", "¥", 2),
    "COP": ("Colombian peso", "$", 2),
    "CRC": ("Costa Rican colón", "₡", 2),
    "CZK": ("Czech koruna", "Kč", 2),
    "DJF": ("Djiboutian franc", "Fdj", 0),
    "DKK": ("Danish krone", "kr", 2),
    "DOP": ("Dominican peso", "$", 2),
    "DZD": ("Algerian dinar", "د.ج", 2),
    "EGP": ("Egyptian pound", "£", 2),
    "ETB": ("Ethiopian birr", "Br", 2),
    "EUR": ("Euro", "€", 2),
    "GBP": ("Pound sterling", "£", 2),
    "GEL": ("Georgian lari", "₾", 2),
    "GHS": ("Ghanaian cedi", "₵", 2),
    "GNF": ("Guinean franc", "FG", 0),
    "GTQ": ("Guatemalan quetzal", "Q", 2),
    "HKD": ("Hong Kong dollar", "$", 2),
    "HNL": ("Honduran lempira", "L", 2),
    "HUF": ("Hungarian forint", "Ft", 2),
    "IDR": ("Indonesian rupiah", "Rp", 2),
    "ILS": ("Israeli new shekel", "₪", 2),
    "INR": ("Indian rupee", "₹", 2),
    "IQD": ("Iraqi dinar", "ع.د", 3),
    "ISK": ("Icelandic króna", "kr", 0),
    "JMD": ("Jamaican dollar", "$", 2),
    "JOD": ("Jordanian dinar", "د.ا", 3),
    "JPY": ("Japanese yen", "¥", 0),
    "KES": ("Kenyan shilling", "KSh", 2),
    "KGS": ("Kyrgyzstani som", "с", 2),
    "KHR": ("Cambodian riel", "៛", 2),
    "KMF": ("Comorian franc", "CF", 0),
    "KRW": ("South Korean won", "₩", 0),
    "KWD": ("Kuwaiti dinar", "د.ك", 3),
    "KZT": ("Kazakhstani tenge", "₸", 2),
    "LAK": ("Lao kip", "₭", 2),
    "LBP": ("Lebanese pound", "ل.ل", 2),
    "LKR": ("Sri Lankan rupee", "Rs", 2),
    "LYD": ("Libyan dinar", "ل.د", 3),
    "MAD": ("Moroccan dirham", "د.م.", 2),
    "MDL": ("Moldovan leu", "L", 2),
    "MGA": ("Malagasy ariary", "Ar", 2),
    "MKD": ("Macedonian denar", "ден", 2),
    "MMK": ("Myanmar kyat", "K", 2),
    "MNT": ("Mongolian tögrög", "₮", 2),
    "MUR": ("Mauritian rupee", "₨", 2),
    "MXN": ("Mexican peso", "$", 2),
    "MYR": ("Malaysian ringgit", "RM", 2),
    "MZN": ("Mozambican metical", "MT", 2),
    "NAD": ("Namibian dollar", "$", 2),
    "NGN": ("Nigerian naira", "₦", 2),
    "NIO": ("Nicaraguan córdoba", "C$", 2),
    "NOK": ("Norwegian krone", "kr", 2),
    "NPR": ("Nepalese rupee", "₨", 2),
    "NZD": ("New Zealand dollar", "$", 2),
    "OMR": ("Omani rial", "ر.ع.", 3),
    "PAB": ("Panamanian balboa", "B/.", 2),
    "PEN": ("Peruvian sol", "S/", 2),
    "PHP": ("Philippine peso", "₱", 2),
    "PKR": ("Pakistani rupee", "₨", 2),
    "PLN": ("Polish złoty", "zł", 2),
    "PYG": ("Paraguayan guaraní", "₲", 0),
    "QAR": ("Qatari riyal", "ر.ق", 2),
    "RON": ("Romanian leu", "lei", 2),
    "RSD": ("Serbian dinar", "дин.", 2),
    "RWF": ("Rwandan franc", "FRw", 0),
    "SAR": ("Saudi riyal", "﷼", 2),
    "SEK": ("Swedish krona", "kr", 2),
    "SGD": ("Singapore dollar", "$", 2),
    "THB": ("Thai baht", "฿", 2),
    "TND": ("Tunisian dinar", "د.ت", 3),
    "TRY": ("Turkish lira", "₺", 2),
    "TWD": ("New Taiwan dollar", "$", 2),
    "TZS": ("Tanzanian shilling", "TSh", 2),
    "UAH": ("Ukrainian hryvnia", "₴", 2),
    "UGX": ("Ugandan shilling", "USh", 0),
    "USD": ("United States dollar", "$", 2),
    "UYU": ("Uruguayan peso", "$", 2),
    "UZS": ("Uzbekistani som", "сўм", 2),
    "VND": ("Vietnamese đồng", "₫", 0),
    "VUV": ("Vanuatu vatu", "VT", 0),
    "XAF": ("Central African CFA franc", "FCFA", 0),
    "XOF": ("West African CFA franc", "CFA", 0),
    "XPF": ("CFP franc", "₣", 0),
    "ZAR": ("South African rand", "R", 2),
    "ZMW": ("Zambian kwacha", "ZK", 2),
}

DEFAULT_CURRENCY = "USD"
ACCOUNT_SEPARATOR = ":"


def currency(code):
    """Return (name, symbol, minor units) for an ISO code, or raise KeyError."""
    try:
        return CURRENCIES[code.upper()]
    except KeyError:
        raise KeyError(f"unknown currency {code!r}") from None


def format_minor(amount, code=DEFAULT_CURRENCY, symbol=False):
    """Format an amount in the currency's minor units, such as 1999 -> 19.99.

    Currencies with no minor units print whole numbers and those with three
    print three places. With `symbol`, the currency symbol comes first.
    """
    _, sign_symbol, places = currency(code)
    sign = "-" if amount < 0 else ""
    amount = abs(amount)
    if places == 0:
        text = f"{amount}"
    else:
        scale = 10**places
        text = f"{amount // scale}.{amount % scale:0{places}d}"
    if symbol:
        return f"{sign}{sign_symbol}{text}"
    return f"{sign}{text}"


def group_digits(text, separator=","):
    """Insert thousands separators into a formatted amount such as "-1234.50"."""
    sign = ""
    if text.startswith("-"):
        sign, text = "-", text[1:]
    whole, dot, fraction = text.partition(".")
    groups = []
    while len(whole) > 3:
        groups.insert(0, whole[-3:])
        whole = whole[:-3]
    groups.insert(0, whole)
    return sign + separator.join(groups) + dot + fraction


def account_parts(account):
    """Split "Expenses:Food:Groceries" into its parts, ignoring empty ones."""
    return [part for part in account.split(ACCOUNT_SEPARATOR) if part]


def account_parents(account):
    """Return the account and each of its parents, deepest last.

    "Expenses:Food:Groceries" gives "Expenses", "Expenses:Food" and
    "Expenses:Food:Groceries".
    """
    parts = account_parts(account)
    return [ACCOUNT_SEPARATOR.join(parts[: i + 1]) for i in range(len(parts))]


def account_totals(entries):
    """Total cents per account, in the order accounts first appear."""
    totals = OrderedDict()
    for entry in entries:
        totals[entry.account] = totals.get(entry.account, 0) + entry.cents
    return totals


def rollup(entries):
    """Total cents per account including every parent account.

    A parent's total is the sum of its own entries and all of its children.
    The result is sorted by account name, so parents precede children.
    """
    totals = {}
    for entry in entries:
        for name in account_parents(entry.account):
            totals[name] = totals.get(name, 0) + entry.cents
    return OrderedDict(sorted(totals.items()))


def top_accounts(entries, count=5, debits=True):
    """The `count` accounts with the largest debits (or credits), largest first.

    Ties are broken by account name so the order is stable.
    """
    totals = account_totals(entries)
    chosen = [(name, cents) for name, cents in totals.items() if (cents < 0) == debits]
    chosen.sort(key=lambda item: (-abs(item[1]), item[0]))
    return chosen[:count]


def running_balance(entries):
    """Yield (entry, balance) pairs, with the balance after each entry.

    Entries are taken in date order. Entries on the same date keep their
    order in the input.
    """
    balance = 0
    for entry in sorted(entries, key=lambda e: e.date):
        balance += entry.cents
        yield entry, balance


def date_range(entries):
    """Return the first and last dates, or (None, None) with no entries."""
    if not entries:
        return None, None
    dates = sorted(entry.date for entry in entries)
    return dates[0], dates[-1]


def year_totals(entries):
    """Total cents per year, keyed by "YYYY", in year order."""
    totals = {}
    for entry in entries:
        year = entry.date[:4]
        totals[year] = totals.get(year, 0) + entry.cents
    return OrderedDict(sorted(totals.items()))


def column_widths(rows):
    """Widest cell in each column of a list of equal-length rows."""
    widths = []
    for row in rows:
        for index, cell in enumerate(row):
            if index == len(widths):
                widths.append(0)
            widths[index] = max(widths[index], len(cell))
    return widths


def render_table(header, rows, align=None):
    """Render rows as a plain text table with a rule under the header.

    `align` is a string with one of "l" or "r" per column. Columns are
    left-aligned by default.
    """
    rows = [list(map(str, row)) for row in rows]
    header = list(map(str, header))
    widths = column_widths([header, *rows])
    align = align or "l" * len(header)

    def line(cells):
        out = []
        for cell, width, how in zip(cells, widths, align):
            out.append(cell.rjust(width) if how == "r" else cell.ljust(width))
        return "  ".join(out).rstrip()

    rule = "  ".join("-" * width for width in widths)
    return "\n".join([line(header), rule, *(line(row) for row in rows)])


def render_markdown(header, rows, align=None):
    """Render rows as a Markdown table. `align` works as in `render_table`."""
    align = align or "l" * len(header)
    marks = {"l": ":---", "r": "---:"}
    lines = [
        "| " + " | ".join(map(str, header)) + " |",
        "| " + " | ".join(marks[how] for how in align) + " |",
    ]
    for row in rows:
        cells = [str(cell).replace("|", "\\|") for cell in row]
        lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines)


def render_csv(header, rows):
    """Render rows as CSV text with a header line, quoting where needed."""

    def quote(cell):
        cell = str(cell)
        if any(ch in cell for ch in ',"\n'):
            return '"' + cell.replace('"', '""') + '"'
        return cell

    return "\n".join(",".join(quote(cell) for cell in row) for row in [header, *rows])


def account_table(entries, grouped=False):
    """A text table of account totals, largest debit first."""
    totals = account_totals(entries)
    rows = sorted(totals.items(), key=lambda item: (item[1], item[0]))
    rendered = []
    for name, cents in rows:
        amount = format_cents(cents)
        rendered.append((name, group_digits(amount) if grouped else amount))
    return render_table(("Account", "Total"), rendered, align="lr")


def rollup_table(entries):
    """A text table of the rollup, children indented under their parents."""
    rows = []
    for name, cents in rollup(entries).items():
        depth = len(account_parts(name)) - 1
        label = "  " * depth + account_parts(name)[-1]
        rows.append((label, format_cents(cents)))
    return render_table(("Account", "Total"), rows, align="lr")


def balance_table(entries):
    """A text table of each entry with the running balance after it."""
    rows = [
        (entry.date, entry.account, format_cents(entry.cents), format_cents(balance))
        for entry, balance in running_balance(entries)
    ]
    return render_table(("Date", "Account", "Amount", "Balance"), rows, align="llrr")


def month_name(month):
    """English name of a "YYYY-MM" month, such as "2026-03" -> "March 2026"."""
    names = (
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    )
    year, number = month.split("-")
    return f"{names[int(number) - 1]} {year}"


def months_between(first, last):
    """Every "YYYY-MM" month from `first` to `last` inclusive."""
    year, month = map(int, first.split("-"))
    end = tuple(map(int, last.split("-")))
    months = []
    while (year, month) <= end:
        months.append(f"{year:04d}-{month:02d}")
        month += 1
        if month == 13:
            year, month = year + 1, 1
    return months


def monthly_totals(entries):
    """Total cents per calendar month, keyed by "YYYY-MM", in month order.

    Months with no entries are left out.
    """
    totals = {}
    for entry in entries:
        month = entry.date[:6]
        totals[month] = totals.get(month, 0) + entry.cents
    return OrderedDict(sorted(totals.items()))


def monthly_table(entries, fill=False):
    """A text table of monthly totals.

    With `fill`, months with no entries between the first and last appear
    with a zero total.
    """
    totals = monthly_totals(entries)
    if fill and totals:
        months = list(totals)
        totals = OrderedDict(
            (month, totals.get(month, 0))
            for month in months_between(months[0], months[-1])
        )
    rows = [(month_name(month), format_cents(cents)) for month, cents in totals.items()]
    return render_table(("Month", "Total"), rows, align="lr")


def summary(entries):
    """The text printed by `ledger summary`: months, then accounts, then the net total."""
    first, last = date_range(entries)
    net = sum(entry.cents for entry in entries)
    parts = [
        f"Entries: {len(entries)}",
        f"From {first} to {last}" if first else "No entries",
        "",
        monthly_table(entries),
        "",
        account_table(entries),
        "",
        f"Net: {format_cents(net)}",
    ]
    return "\n".join(parts)
