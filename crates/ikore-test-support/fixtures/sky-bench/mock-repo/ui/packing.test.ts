import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { cut, offcuts } from "./packing.tsx";
describe("cutting table", () => {
    const sheet = { left: 0, top: 0, width: 100, height: 80 };
    it("keeps offcuts on opposite sides of the first cut", () => {
        assert.deepEqual(cut(sheet, 60, 40), [
            { left: 60, top: 0, width: 40, height: 40 },
            { left: 0, top: 40, width: 100, height: 40 }
        ]);
    });
    it("runs out of contiguous material even when total area would suffice", () => {
        assert.equal(offcuts(sheet, [[60, 40], [50, 50]]), null);
    });
    it("rejects a fractional blade setting", () => {
        assert.throws(() => cut(sheet, 10.25, 20), RangeError);
    });
});
