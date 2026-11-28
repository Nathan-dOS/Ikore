from unittest import TestCase
from jobs.intake import appointments, assign

class CounterWindows(TestCase):
    header = "reference,counter,from,until,priority\n"

    def test_higher_priority_preempts_overlap_but_not_neighbour(self):
        rows = appointments(self.header + "A,X,08:00,08:20,1\nB,X,08:05,08:30,3\nC,X,08:30,08:40,0")
        accepted, displaced = assign(rows)
        self.assertEqual([e.reference for e in accepted["X"]], ["B", "C"])
        self.assertEqual(displaced, ["A"])

    def test_duplicate_booking_fails_even_across_counters(self):
        with self.assertRaisesRegex(ValueError, "duplicate booking A"):
            appointments(self.header + "A,X,08:10,08:20,1\nA,Y,08:10,08:15,0")

    def test_invalid_wall_time_and_overnight_window(self):
        for start, end in [("24:00","24:01"),("1:30","02:40"),("12:30","12:10"),("12:30","12:60")]:
            with self.subTest(start=start,end=end), self.assertRaises(ValueError):
                appointments(self.header + f"A,X,{start},{end},1")
