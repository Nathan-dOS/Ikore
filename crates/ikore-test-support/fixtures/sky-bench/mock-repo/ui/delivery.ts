export interface Stop { id: string, opens: number, closes: number, service: number }
export interface Visit { id: string, arrival: number, finished: number }

export function itinerary(stops: Stop[], minutes: number[][], start: number): Visit[] | null {
    if (minutes.length !== stops.length + 1 || minutes.some(r => r.length !== minutes.length)) throw new Error("travel matrix");
    if (minutes.some(r => r.some(t => !Number.isSafeInteger(t) || t < 0))) throw new Error("negative or fractional travel");
    const pending = new Set(stops.map((_, i) => i));
    const visits: Visit[] = [];
    let current = 0;
    let clock = start;
    while (pending.size) {
        let best: { index: number, arrival: number, slack: number } | null = null;
        for (const index of pending) {
            const stop = stops[index];
            const arrival = Math.max(stop.opens, clock + minutes[current][index+1]);
            const slack = stop.closes - arrival - stop.service;
            if (slack < 0) continue;
            if (!best || slack < best.slack || (slack === best.slack && index < best.index)) {
                best = { index, arrival, slack };
            }
        }
        if (!best) return null;
        const chosen = stops[best.index];
        clock = best.arrival + chosen.service;
        visits.push({ id:chosen.id, arrival:best.arrival, finished:clock });
        current = best.index + 1;
        pending.delete(best.index);
    }
    return visits;
}
