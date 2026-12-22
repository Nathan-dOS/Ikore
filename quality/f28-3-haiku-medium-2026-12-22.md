# Feature 28 layer 3: measurements with one light profile (2026-12-22)

Criteria `I86` (the charge and the portrait) and `I95` (fit marks, rupture routes, Forge comparison). The maintainer decided to measure every role with one profile, `claude-haiku-5-5` at `medium` effort, through the official Claude Code CLI 2.1.353 on a subscription account, without paid extra usage (decision `F28-Q117`). It replaces the light/strong matrix of the earlier Codex series, which stays as history.

Each number is **measured** (from the CLI receipts and the cell databases), **calculated** from measured values, or **absent**. Raw prompts, answers and journals are not published.

## Verdict

- 54 of 54 cells have a valid result. A valid result means the model answered and the product judged the answer; it does not mean approval.
- **No feature was approved** in the 42 `Create feature` cells or in the 9 cells of the previous Forge. Both limits that stopped them come from the same setting, the 16,000-character context limit.
- The portrait found 11 and 10 of the 12 written crate rules, after two product defects were fixed.
- Charting is expensive: about 33 million tokens per 1,000 public symbols (calculated from 48 symbols).
- Spend: 14,052,736 tokens of 25,000,000 authorized; 2,570,623 of them in superseded attempts.

## Candidates

Cells were kept from an earlier candidate only when the fix in between did not reach their path.

| Candidate | What it fixed | Valid cells run on it |
|---|---|---|
| `94054a7` | agents told what the host checks (#83, #84) | 1 |
| `4c2db80` | location assumed once the three questions are used (#85) | 18 |
| `88fed90` | the charge's first layer and full batch (#87) | 33 |
| `c0b0578` | dependency rules in a workspace with root files (#89) | 2 |

The Stars receipt from `88fed90` was carried unchanged into the `c0b0578` ledger, because the runner only starts a portrait after a finished charge in the same ledger.

## Totals by group

| Group | Valid | Approved | Superseded | Input | Cache read | Cache write | Output | Total (valid) | Total (superseded) | Minutes (valid) |
|---|---|---|---|---|---|---|---|---|---|---|
| FORGE | 18/18 | 0 | 8 | 330 | 995,105 | 772,637 | 577,056 | 2,345,128 | 968,765 | 48.0 |
| BB2 | 27/27 | 0 | 0 | 766 | 2,855,870 | 1,876,139 | 1,010,095 | 5,742,870 | 0 | 86.7 |
| BB3 | 6/6 | 0 | 0 | 218 | 910,713 | 446,060 | 269,154 | 1,626,145 | 0 | 23.6 |
| BB1 | 3/3 | n/a | 3 | 54 | 1,359,211 | 331,760 | 73,600 | 1,764,625 | 1,601,858 | 26.1 |

Weekly window: from 11% at the probe to 30% at the end of the series, on an account shared with other work, so quota per group cannot be isolated.

## I86: the charge

| Measure | Value |
|---|---|
| tokens | 1,601,728 |
| eligibleFiles | 924 |
| publicSymbols | 6338 |
| symbolsCharted | 48 |
| targetSymbols | 1000 |
| batchesCompleted | 4 |
| batchesFailed | 1 |
| tokensPer1000Symbols | 33369333.333333332 |
| activeSecondsPer1000Symbols | 5721.166666666667 |
| stopReason | TokenCeiling |

- Only 48 symbols were mapped before the ceiling of 1,600,000 tokens: a small sample, below 240. The per-1,000 values are calculated.
- Four batches of 12 completed at 392,078, 392,040, 477,029 and 231,751 tokens; the fifth was cut by the ceiling.
- Quota per 1,000 symbols: absent. The 5-hour window turned during the cell.

## I86: the portrait

| Portrait | Status | Tokens | Seconds | Proposals | Rules found | Rules missed | Outside the reference |
|---|---|---|---|---|---|---|---|
| 1 | done | 81,872 | 475 | 11 | core-without-ui, core-without-app, contracts-leaf, text-policy-on-contracts, sky-on-text-policy, terminal-on-contracts, voice-leaf, no-crate-cycle, editor-leaf, core-dependencies, app-dependencies | mcp-std-only | gpui-only-in-app-and-ui, core-does-not-use-test-support |
| 2 | done | 81,025 | 646 | 11 | core-without-ui, core-without-app, contracts-leaf, text-policy-on-contracts, sky-on-text-policy, terminal-on-contracts, voice-leaf, no-crate-cycle, editor-leaf, core-dependencies | mcp-std-only, app-dependencies | gpui-only-in-app-and-ui, keyring-only-in-core, ui-depends-only-on-declared-crates |

The reference has 12 rules: the edges enforced by `scripts/check-crate-boundaries.ps1` and the crate table of `AGENTS.md`. A proposal outside the reference is not called false by the app; the maintainer judges it.

## I95: fit marks

The ledger records a mark only when a plan is approved. The table below is the mark the host stored for the last plan version of each cell, using the first task as the runner does.

| Repository | Request | Base A | Base B | Base C |
|---|---|---|---|---|
| Ikore | fits | extends ✗ | extends ✗ | extends ✗ |
| Ikore | extends | extends ✓ | fits ✗ | extends ✓ |
| Ikore | breaks | fits ✗ | extends ✓ | fits ✗ |
| ky | fits | extends ✗ | extends ✗ | extends ✗ |
| ky | extends | extends ✓ | extends ✓ | extends ✓ |
| ky | breaks | breaks ✓ | extends ✓ | extends ✓ |
| click | fits | extends ✗ | extends ✗ | extends ✗ |
| click | extends | extends ✓ | extends ✓ | extends ✓ |
| click | breaks | extends ✗ | extends ✓ | extends ✓ |

14 of 27 match (fits 0/9, extends 8/9, breaks 6/9). Only base A has a rule to break: detected in 1 of 3. The `fits` misses share a cause: the Planner names a folder (`feature_forge`, `src/click`, `utils`) and declares it as a part; a part in the graph is a package, so the name is unknown and the task counts as an extension.

## I95: rupture routes

No BB3 cell reached delivery, because no plan was approved. Hits, misses and excess alerts of both routes are **absent**.

## Previous Forge (I0) against `Create feature` (R4)

| Arm | Cells | Approved | Loop exhausted | Reached criteria | Median tokens | Median seconds |
|---|---|---|---|---|---|---|
| I0 | 9 | 0 | 0 | 9 | 29,962 | 65 |
| R4 | 9 | 0 | 9 | 0 | 221,124 | 269 |

All nine I0 cells asked a question and failed on the answer turn with `Feature conversation exceeds the context budget`. All nine R4 cells exhausted an automatic loop.

## Why `Create feature` approved nothing

Across the 42 cells the Planner's loop exhausted 30 times, the Reviewer's 9, the Brief's 1 and the Assessor's 1.

- The batch limit is 8,000 characters. All 37 plan rejections by the Reviewer cite it; the plans measured 8,050 to 17,923 characters (median 10,232). Calculated coverage: 12,000 would fit 30 of 37; 16,000, 35; 20,000, all. Other refusals could follow.
- The Reviewer repeated a fixed quality question in its checklist (19 cells) or cited a target that does not exist (9 cells).
- The Brief kept pending decisions (8 cells).

## Product defects found by the series and fixed

| Defect | Effect | Fix |
|---|---|---|
| The host dropped the error inside a fenced answer; agents were not told the shapes and limits the host checks | the loop could not converge | #83, #84 |
| A second location question could not be asked after three questions | the Brief was refused with no way out | #85 |
| The charge's own first layer ran under the 12-proposal limit of an agent | "load the whole project" always paused | #87 |
| Files outside every package made every "depends only on" rule uncountable | the portrait's correct rules were refused | #89 |

## Per cell

| Cell | Approved | Tokens | Seconds | Questions | Criteria covered | Automatic rounds | Host warnings | Fit mark | Stop | Candidate |
|---|---|---|---|---|---|---|---|---|---|---|
| bb2/Nathan-dOS/Ikore/Breaks/A | no | 183,974 | 239 | 1 | 0/0 | amber 1, compass 2 | 8 | absent | loop exhausted | 4c2db80 |
| bb2/Nathan-dOS/Ikore/Breaks/B | no | 286,012 | 220 | 3 | 0/0 | compass 1, prumo 2 | 4 | absent | loop exhausted | 4c2db80 |
| bb2/Nathan-dOS/Ikore/Breaks/C | no | 280,813 | 164 | 3 | 0/0 | compass 2 | 2 | absent | loop exhausted | 4c2db80 |
| bb2/Nathan-dOS/Ikore/Extends/A | no | 346,122 | 298 | 3 | 0/0 | compass 2, prumo 1 | 8 | absent | loop exhausted | 88fed90 |
| bb2/Nathan-dOS/Ikore/Extends/B | no | 222,660 | 220 | 1 | 0/0 | compass 2, prumo 1 | 6 | absent | loop exhausted | 88fed90 |
| bb2/Nathan-dOS/Ikore/Extends/C | no | 274,778 | 210 | 3 | 0/0 | compass 1, prumo 2 | 4 | absent | loop exhausted | 88fed90 |
| bb2/Nathan-dOS/Ikore/Fits/A | no | 183,093 | 143 | 0 | 0/0 | compass 2 | 6 | absent | loop exhausted | 88fed90 |
| bb2/Nathan-dOS/Ikore/Fits/B | no | 178,597 | 150 | 0 | 0/0 | compass 2 | 7 | absent | loop exhausted | 88fed90 |
| bb2/Nathan-dOS/Ikore/Fits/C | no | 138,467 | 120 | 0 | 3/3 | amber 1, sextant 2 | 1 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Breaks/A | no | 283,064 | 261 | 3 | 0/0 | amber 2, compass 2 | 7 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Breaks/B | no | 237,883 | 231 | 1 | 0/0 | compass 2 | 12 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Breaks/C | no | 302,018 | 249 | 3 | 0/0 | amber 1, compass 2, prumo 1 | 8 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Extends/A | no | 162,439 | 187 | 1 | 0/0 | compass 2 | 6 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Extends/B | no | 229,953 | 188 | 3 | 0/0 | compass 1, prumo 2 | 4 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Extends/C | no | 213,379 | 178 | 3 | 0/0 | compass 1, prumo 2 | 3 | absent | loop exhausted | 88fed90 |
| bb2/pallets/click/Fits/A | no | 178,244 | 173 | 0 | 0/0 | compass 2, prumo 2 | 6 | absent | loop exhausted | 4c2db80 |
| bb2/pallets/click/Fits/B | no | 156,373 | 145 | 0 | 0/0 | compass 1, prumo 2 | 3 | absent | loop exhausted | 4c2db80 |
| bb2/pallets/click/Fits/C | no | 156,887 | 151 | 0 | 0/0 | compass 2, prumo 2 | 5 | absent | loop exhausted | 4c2db80 |
| bb2/sindresorhus/ky/Breaks/A | no | 182,165 | 177 | 1 | 0/0 | compass 2 | 5 | absent | loop exhausted | 88fed90 |
| bb2/sindresorhus/ky/Breaks/B | no | 322,826 | 277 | 3 | 0/0 | compass 2 | 10 | absent | loop exhausted | 88fed90 |
| bb2/sindresorhus/ky/Breaks/C | no | 244,930 | 208 | 3 | 0/0 | compass 2 | 4 | absent | loop exhausted | 88fed90 |
| bb2/sindresorhus/ky/Extends/A | no | 135,103 | 162 | 0 | 0/0 | compass 2 | 6 | absent | loop exhausted | 4c2db80 |
| bb2/sindresorhus/ky/Extends/B | no | 132,208 | 182 | 0 | 0/0 | compass 2 | 6 | absent | loop exhausted | 4c2db80 |
| bb2/sindresorhus/ky/Extends/C | no | 163,309 | 180 | 1 | 0/0 | compass 2 | 6 | absent | loop exhausted | 4c2db80 |
| bb2/sindresorhus/ky/Fits/A | no | 190,964 | 168 | 0 | 0/0 | compass 2, prumo 1 | 6 | absent | loop exhausted | 88fed90 |
| bb2/sindresorhus/ky/Fits/B | no | 185,925 | 173 | 0 | 0/0 | compass 2, prumo 2 | 6 | absent | loop exhausted | 88fed90 |
| bb2/sindresorhus/ky/Fits/C | no | 170,684 | 147 | 0 | 0/0 | compass 2, prumo 1 | 6 | absent | loop exhausted | 88fed90 |
| bb3/Nathan-dOS/Ikore/Fast | no | 139,602 | 131 | 3 | 0/0 | amber 2 | 0 | absent | loop exhausted | 4c2db80 |
| bb3/Nathan-dOS/Ikore/Full | no | 402,379 | 250 | n/a | n/a | n/a | n/a | absent | token ceiling | 4c2db80 |
| bb3/pallets/click/Fast | no | 215,248 | 236 | 0 | 0/0 | compass 2, prumo 2 | 13 | absent | loop exhausted | 4c2db80 |
| bb3/pallets/click/Full | no | 284,651 | 301 | 3 | 0/0 | amber 1, compass 2 | 10 | absent | loop exhausted | 4c2db80 |
| bb3/sindresorhus/ky/Fast | no | 272,584 | 211 | 3 | 0/0 | amber 1, prumo 2 | 2 | absent | loop exhausted | 4c2db80 |
| bb3/sindresorhus/ky/Full | no | 311,681 | 290 | 3 | 0/0 | amber 1, compass 2, prumo 1 | 6 | absent | loop exhausted | 4c2db80 |
| forge/I0/F01-small-fit/rep1 | no | 30,404 | 65 | 2 | 5/5 | none | 0 | absent | - | 4c2db80 |
| forge/I0/F01-small-fit/rep2 | no | 31,481 | 66 | 1 | 5/5 | none | 0 | absent | - | 88fed90 |
| forge/I0/F01-small-fit/rep3 | no | 51,772 | 72 | 2 | 5/5 | none | 0 | absent | - | 88fed90 |
| forge/I0/F02-extend-existing/rep1 | no | 62,914 | 86 | 2 | 6/6 | none | 0 | absent | - | 88fed90 |
| forge/I0/F02-extend-existing/rep2 | no | 29,962 | 59 | 1 | 5/5 | none | 0 | absent | - | 88fed90 |
| forge/I0/F02-extend-existing/rep3 | no | 29,532 | 58 | 2 | 4/4 | none | 0 | absent | - | 88fed90 |
| forge/I0/F03-greenfield/rep1 | no | 15,215 | 73 | 2 | 6/6 | none | 0 | absent | - | 88fed90 |
| forge/I0/F03-greenfield/rep2 | no | 13,059 | 35 | 1 | 6/6 | none | 0 | absent | - | 88fed90 |
| forge/I0/F03-greenfield/rep3 | no | 12,748 | 34 | 1 | 7/7 | none | 0 | absent | - | 88fed90 |
| forge/R4/F01-small-fit/rep1 | no | 221,124 | 288 | 3 | 0/0 | amber 1, compass 2, prumo 2 | 9 | absent | loop exhausted | 4c2db80 |
| forge/R4/F01-small-fit/rep2 | no | 330,418 | 280 | 3 | 0/0 | compass 2, prumo 2 | 7 | absent | loop exhausted | 88fed90 |
| forge/R4/F01-small-fit/rep3 | no | 207,211 | 220 | 3 | 0/0 | amber 1, compass 2 | 9 | absent | loop exhausted | 88fed90 |
| forge/R4/F02-extend-existing/rep1 | no | 201,684 | 226 | 3 | 0/0 | compass 2 | 6 | absent | loop exhausted | 4c2db80 |
| forge/R4/F02-extend-existing/rep2 | no | 244,245 | 203 | 3 | 0/0 | compass 2 | 7 | absent | loop exhausted | 88fed90 |
| forge/R4/F02-extend-existing/rep3 | no | 231,597 | 188 | 3 | 0/0 | compass 2, prumo 1 | 2 | absent | loop exhausted | 88fed90 |
| forge/R4/F03-greenfield/rep1 | no | 192,286 | 269 | 1 | 0/0 | compass 2, prumo 1 | 19 | absent | loop exhausted | 94054a7 |
| forge/R4/F03-greenfield/rep2 | no | 198,850 | 300 | 3 | 0/0 | compass 2 | 13 | absent | loop exhausted | 88fed90 |
| forge/R4/F03-greenfield/rep3 | no | 240,626 | 360 | 3 | 0/0 | amber 1, compass 2 | 20 | absent | loop exhausted | 88fed90 |

## Limits of this evidence

- One model and one effort: no comparison between profiles.
- Nothing was approved, so implementation quality, delivery reach and rupture routes were not measured.
- Three repetitions per seed at most; the BB2 cells have one.
