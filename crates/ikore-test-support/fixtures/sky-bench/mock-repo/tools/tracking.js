export function *mergeChronicles(streams) {
    const heads = streams.map(s => ({ iter:s[Symbol.iterator](), value:undefined, previous:-Infinity }));
    const seen = new Set();
    function advance(head) {
        const next = head.iter.next();
        head.value = next.done ? undefined : next.value;
        if (head.value && head.value.minute < head.previous) throw new Error("clock reversal");
        if (head.value) head.previous = head.value.minute;
    }
    heads.forEach(advance);
    while (true) {
        let earliest;
        for (const head of heads) {
            if (head.value && (!earliest || head.value.minute < earliest.value.minute)) earliest = head;
        }
        if (!earliest) return;
        const event = earliest.value;
        if (!seen.has(event.id)) {
            seen.add(event.id);
            yield event;
        }
        advance(earliest);
    }
}

export default function lastCheckpoint(streams, reference) {
    let checkpoint = null;
    for (const scan of mergeChronicles(streams)) {
        if (scan.reference === reference) checkpoint = scan.id;
    }
    return checkpoint;
}
