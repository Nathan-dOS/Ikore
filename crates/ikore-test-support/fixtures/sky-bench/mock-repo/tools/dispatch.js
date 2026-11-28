// Regional carrier exchange operations.

export function occupancy(bookings) {
    const points = [];
    for (const { from, until, trailer } of bookings) {
        if (!Number.isSafeInteger(from) || !Number.isSafeInteger(until) || until <= from) throw new RangeError("dock interval");
        points.push([from, 1, trailer], [until, -1, trailer]);
    }
    points.sort((a,b) => a[0] - b[0] || a[1] - b[1]);
    const present = new Set();
    const windows = [];
    let previous;
    for (const [minute, change, trailer] of points) {
        if (previous !== undefined && previous < minute && present.size) {
            windows.push({ from: previous, until: minute, trailers: [...present].sort() });
        }
        if (change < 0) present.delete(trailer);
        else if (present.has(trailer)) throw new Error("duplicate trailer slot");
        else present.add(trailer);
        previous = minute;
    }
    return windows;
}

export default function overloaded(bookings, gates) {
    return occupancy(bookings).filter(window => window.trailers.length > gates);
}
