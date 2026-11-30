import unittest
from jobs.billing import apply_receipts, cents

class CashAllocation(unittest.TestCase):
    def test_one_receipt_clears_oldest_debt_first(self):
        debts=[("B","Books",4,"3.00"),("A","Books",1,"1.99")]
        payment=("wire7","Books","6.00")
        balances,credit,applied=apply_receipts(debts,[payment,payment])
        self.assertTupleEqual((balances,credit),({"B":0,"A":0},{"Books":101}))
        self.assertEqual(applied,[("wire7","A",199),("wire7","B",300)])

    def test_conflicting_receipt_is_rejected(self):
        with self.assertRaisesRegex(ValueError,"idempotency conflict"):
            apply_receipts([],[("r","A","1.00"),("r","B","1.00")])

    def test_exact_cents(self):
        self.assertEqual(cents("0.29"),29)
        for invalid in ["0.291",True,"Infinity","NaN"]:
            with self.assertRaises(ValueError):
                cents(invalid)
