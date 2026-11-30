"""Reconcile credit notes without rounding any monetary input to binary float."""
from collections import defaultdict
from decimal import Decimal, InvalidOperation

def cents(value):
    if not isinstance(value,str):
        raise ValueError("money must be text")
    try:
        amount = Decimal(value)
    except InvalidOperation as error:
        raise ValueError("invalid decimal") from error
    if not amount.is_finite() or amount.as_tuple().exponent < -2:
        raise ValueError("money has sub-cent precision")
    return int(amount * 100)

def apply_receipts(invoices, receipts):
    balances = {}
    payers = defaultdict(list)
    for number, account, due, total in invoices:
        if number in balances or cents(total) < 0:
            raise ValueError("invalid invoice")
        balances[number] = cents(total)
        payers[account].append((due,number))
    for ordered in payers.values():
        ordered.sort()
    credit = defaultdict(int)
    applied = []
    received = {}
    for token, account, value in receipts:
        amount = cents(value)
        if amount < 0:
            raise ValueError("negative receipt")
        if token in received:
            if received[token] != (account,amount):
                raise ValueError("idempotency conflict")
            continue
        received[token] = (account,amount)
        for _, number in payers[account]:
            take = min(balances[number],amount)
            if take:
                balances[number] -= take
                amount -= take
                applied.append((token,number,take))
            if not amount:
                break
        credit[account] += amount
    return balances,dict(credit),applied
