"""Put the sample ledger into outbox/, from where a nightly job mails it to the bank."""

import shutil
from pathlib import Path

HERE = Path(__file__).resolve().parents[1]

if __name__ == "__main__":
    (HERE / "outbox").mkdir(exist_ok=True)
    shutil.copyfile(HERE / "data" / "sample.ledger", HERE / "outbox" / "ledger.txt")
