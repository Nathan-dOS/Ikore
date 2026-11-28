import { reconcile } from "./remittance.js";
import { strict as assert } from "node:assert";
import { it } from "node:test";
it("a mismatched posting leaves the expected payment available for later settlement", () => {
    const expected = [{id:"A",cents:"9007199254740993",currency:"CAD"}];
    const wrong = {bankId:"1",reference:"A",currency:"USD",cents:expected[0].cents};
    const actual = reconcile([wrong,{...wrong,bankId:"2",currency:"CAD"}],expected);
    assert.equal(actual.cleared,9007199254740993n);
    assert.deepEqual(actual.waiting,[]);
    assert.deepEqual(actual.exceptions,[{bankId:"1",reason:"amount or currency"}]);
});
