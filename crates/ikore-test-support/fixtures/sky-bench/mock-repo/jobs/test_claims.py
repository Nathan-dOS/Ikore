from unittest import TestCase
from jobs.claims import release_order, distribute_recovery

class EvidenceTests(TestCase):
    def test_dependency_precedes_even_urgent_child(self):
        packets=[("photo",2,[]),("form",1,[]),("award",9,["photo","form"]),("audit",3,["photo"])]
        self.assertSequenceEqual(release_order(packets),["photo","audit","form","award"])

    def test_remainder_uses_lexical_ties_and_respects_caps(self):
        eligible={"B":2,"A":2,"C":1}
        self.assertEqual(distribute_recovery(4,eligible),{"A":2,"B":1,"C":1})
        self.assertEqual(distribute_recovery(99,eligible),eligible)

    def test_circular_and_missing_dependencies_are_distinguished(self):
        with self.assertRaisesRegex(ValueError,"cycle"):
            release_order([("left",1,["right"]),("right",1,["left"])])
        with self.assertRaisesRegex(ValueError,"unknown prerequisite"):
            release_order([("report",1,["missing"])])
