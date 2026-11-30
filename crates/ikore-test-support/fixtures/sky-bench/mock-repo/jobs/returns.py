"""Match serialised goods against a sale and previously accepted returns."""
from collections import Counter, defaultdict
from dataclasses import dataclass

@dataclass(frozen=True)
class Article:
    sku: str
    serial: str | None

def allocate(invoice, requests, previously=()):
    serials = {}
    fungible = Counter()
    for item in invoice:
        if item.serial is None:
            fungible[item.sku] += 1
        elif item.serial in serials:
            raise ValueError("serial sold twice")
        else:
            serials[item.serial] = item.sku
    def consume(item):
        if item.serial is not None:
            if serials.get(item.serial) != item.sku:
                return False
            del serials[item.serial]
        else:
            if fungible[item.sku] < 1:
                return False
            fungible[item.sku] -= 1
        return True
    for old in previously:
        if not consume(old):
            raise ValueError("return history exceeds sale")
    accepted, excluded = [], []
    for request in requests:
        (accepted if consume(request) else excluded).append(request)
    return accepted, excluded

def consolidate(authorisations):
    destinations = defaultdict(list)
    ownership = {}
    for warehouse, token, articles in authorisations:
        signature = (warehouse, tuple(articles))
        if token in ownership:
            if ownership[token] != signature:
                raise ValueError("authorization changed during replay")
            continue
        ownership[token] = signature
        destinations[warehouse].extend(signature[1])
    return dict(destinations)
