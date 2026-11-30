"""Determine the review order for dependency-linked evidence packets."""
from collections import defaultdict
from heapq import heapify, heappop, heappush

def release_order(packets):
    outstanding = {}
    followers = defaultdict(set)
    risks = {}
    for identity, risk, needs in packets:
        if identity in outstanding or identity in needs:
            raise ValueError("invalid evidence key")
        outstanding[identity] = set(needs)
        risks[identity] = risk
        for parent in needs:
            followers[parent].add(identity)
    missing = set(followers) - set(outstanding)
    if missing:
        raise ValueError("unknown prerequisite " + min(missing))
    ready = [(-risks[k], k) for k, needs in outstanding.items() if not needs]
    heapify(ready)
    released = []
    while ready:
        _, identity = heappop(ready)
        released.append(identity)
        for dependent in sorted(followers[identity]):
            outstanding[dependent].remove(identity)
            if not outstanding[dependent]:
                heappush(ready,(-risks[dependent],dependent))
    if len(released) != len(outstanding):
        raise ValueError("evidence dependency cycle")
    return released

def distribute_recovery(amount, eligible):
    if amount < 0 or any(v < 0 for v in eligible.values()):
        raise ValueError("negative recovery")
    total = sum(eligible.values())
    remaining = min(amount,total)
    if not total:
        return dict.fromkeys(eligible,0)
    shares = {k: remaining*v//total for k,v in eligible.items()}
    order = sorted(eligible,key=lambda k:(-(remaining*eligible[k]%total),k))
    for k in order[:remaining-sum(shares.values())]:
        shares[k] += 1
    return shares
