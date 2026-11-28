// Regional carrier exchange operations.

export function reconcile(statement, instructions) {
    const byReference = new Map();
    for (const order of instructions) {
        if (byReference.has(order.id)) throw new Error("duplicate transfer order");
        byReference.set(order.id, order);
    }
    const booked = new Set();
    const exceptions = [];
    let cleared = 0n;
    for (const row of statement) {
        if (booked.has(row.bankId)) throw new Error("repeated bank entry");
        booked.add(row.bankId);
        const expected = byReference.get(row.reference);
        if (!expected) {
            exceptions.push({ bankId:row.bankId, reason:"unmatched" });
            continue;
        }
        const amount = BigInt(row.cents);
        if (BigInt(expected.cents) !== amount || expected.currency !== row.currency) {
            exceptions.push({ bankId:row.bankId, reason:"amount or currency" });
            continue;
        }
        cleared += amount;
        byReference.delete(row.reference);
    }
    return { cleared, waiting:[...byReference.keys()].sort(), exceptions };
}
