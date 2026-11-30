"""Read an appointment book from a CSV stream and allocate counter windows."""
import csv
from collections import Counter, defaultdict
from dataclasses import dataclass
from functools import wraps
from io import StringIO

@dataclass(frozen=True)
class Arrival:
    reference: str
    counter: str
    begin: int
    end: int
    priority: int

def audited(reader):
    @wraps(reader)
    def wrapped(text):
        records = reader(text)
        references = [entry.reference for entry in records]
        duplicates = [ref for ref, count in Counter(references).items() if count > 1]
        if duplicates:
            raise ValueError("duplicate booking " + duplicates[0])
        return records
    return wrapped

@audited
def appointments(text):
    def minute(value):
        hours, minutes = value.split(":")
        if len(hours) != 2 or len(minutes) != 2 or not hours.isdigit() or not minutes.isdigit():
            raise ValueError("invalid clock")
        h, m = int(hours), int(minutes)
        if h > 23 or m > 59:
            raise ValueError("outside business day")
        return h * 60 + m
    rows = csv.DictReader(StringIO(text))
    if rows.fieldnames != ["reference", "counter", "from", "until", "priority"]:
        raise ValueError("appointment header")
    result = []
    for row in rows:
        begin = minute(row["from"])
        end = minute(row["until"])
        priority = int(row["priority"])
        if not row["reference"].strip() or not row["counter"].strip():
            raise ValueError("missing reservation key")
        if end <= begin or priority not in range(4):
            raise ValueError("invalid reservation window")
        result.append(Arrival(row["reference"], row["counter"], begin, end, priority))
    return result

def assign(entries):
    calendars = defaultdict(list)
    displaced = []
    for entry in sorted(entries, key=lambda e: (-e.priority, e.end, e.reference)):
        reserved = calendars[entry.counter]
        if any(old.begin < entry.end and entry.begin < old.end for old in reserved):
            displaced.append(entry.reference)
        else:
            reserved.append(entry)
    for reserved in calendars.values():
        reserved.sort(key=lambda e: e.begin)
    return dict(calendars), displaced

def main():
    import sys
    calendars, displaced = assign(appointments(sys.stdin.read()))
    for counter in sorted(calendars):
        for slot in calendars[counter]:
            print(counter, slot.begin, slot.end, slot.reference)
    for reference in displaced:
        print("waitlist", reference)

if __name__ == "__main__":
    main()
