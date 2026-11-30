import { describe, it } from "node:test";
import assert from "node:assert/strict";
import lastCheckpoint, { mergeChronicles } from "./tracking.js";
describe("radio replay", () => {
    const a = { minute:1, id:"A", reference:"box" };
    const b = { minute:2, id:"B", reference:"box" };
    it("merges handhelds and drops previously accepted identifiers", () => {
        assert.deepEqual([...mergeChronicles([[a,b],[a]])], [a,b]);
        assert.equal(lastCheckpoint([[a],[b]],"box"), "B");
    });
    it("rejects a reversal within one handheld", () => {
        assert.throws(() => [...mergeChronicles([[b,a]])], /clock reversal/);
    });
});
