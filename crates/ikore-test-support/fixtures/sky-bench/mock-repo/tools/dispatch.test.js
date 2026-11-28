import test from "node:test";
import assert from "node:assert/strict";
import overloaded, { occupancy } from "./dispatch.js";
test("a departure can share a timestamp with the next arrival", () => {
    const reservations = [{from:0, until:5, trailer:"A"},{from:5, until:9, trailer:"B"}];
    assert.deepEqual(overloaded(reservations,1), []);
    assert.equal(occupancy(reservations).length,2);
});
test("report only the intersection of two reservations", () => {
    const overlap = overloaded([{from:1,until:9,trailer:"Z"},{from:2,until:4,trailer:"B"}],1);
    assert.deepEqual(overlap,[{from:2,until:4,trailers:["B","Z"]}]);
});
