export type Panel = { left: number, top: number, width: number, height: number };

export function cut(sheet: Panel, width: number, height: number): Panel[] {
    if (![width, height, sheet.width, sheet.height].every(Number.isSafeInteger)) throw new RangeError("millimetres");
    if (width <= 0 || height <= 0 || sheet.width < width || sheet.height < height) throw new RangeError("outside sheet");
    const remainder = [];
    if (sheet.width > width) {
        remainder.push({ left: sheet.left + width, top: sheet.top, width: sheet.width - width, height });
    }
    if (sheet.height > height) {
        remainder.push({ left: sheet.left, top: sheet.top + height, width: sheet.width, height: sheet.height - height });
    }
    return remainder;
}

export function offcuts(sheet: Panel, requests: ReadonlyArray<[number, number]>): Panel[] | null {
    const available = [sheet];
    for (const [width, height] of requests) {
        const index = available.findIndex(p => width <= p.width && height <= p.height);
        if (index < 0) return null;
        const [chosen] = available.splice(index, 1);
        available.push(...cut(chosen, width, height));
    }
    return available;
}

export default function CuttingPreview(props: { leftovers: Panel[] }) {
    const surface = props.leftovers.reduce((area, panel) => area + panel.width * panel.height, 0);
    return <output>{String(surface)}</output>;
}
