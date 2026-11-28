import unittest
from jobs.returns import Article, allocate, consolidate

class SerialRecovery(unittest.TestCase):
    def test_serial_is_not_interchangeable_with_generic_stock(self):
        sold = [Article("lamp","A42"),Article("pin",None)]
        order = [Article("lamp",None),sold[1],sold[0]]
        valid, rejected = allocate(sold,order,previously=[sold[1]])
        self.assertListEqual(valid,[sold[0]])
        self.assertListEqual(rejected,order[:2])

    def test_duplicate_authorisation_is_idempotent(self):
        item = Article("crate","001")
        message = ("West","case-25",[item])
        self.assertDictEqual(consolidate([message,message]),{"West":[item]})
        with self.assertRaisesRegex(ValueError,"changed during replay"):
            consolidate([message,("East","case-25",[item])])
