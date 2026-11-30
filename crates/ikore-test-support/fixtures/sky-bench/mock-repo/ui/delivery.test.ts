import { test } from "node:test";
import { deepStrictEqual, strictEqual } from "node:assert";
import { itinerary } from "./delivery.ts";
test("choose the expiring slot even when another door is nearer", () => {
    const schedule = [{id:"A",opens:0,closes:80,service:5},{id:"B",opens:0,closes:15,service:3}];
    deepStrictEqual(itinerary(schedule, [[0,2,9],[2,0,5],[9,5,0]],0), [
        { id:"B",arrival:9,finished:12 }, { id:"A",arrival:17,finished:22 }
    ]);
});
test("appointment that cannot finish in its window has no itinerary", () => {
    strictEqual(itinerary([{id:"X",opens:10,closes:12,service:3}],[[0,1],[1,0]],0), null);
});
