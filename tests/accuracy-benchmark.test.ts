import { describe, expect, it } from "vitest";
import { runBenchmark } from "../scripts/accuracy-benchmark.js";

// Any labeled pair of `bench/` that is classified wrongly is a regression.
describe("refactoring accuracy benchmark", () => {
  it("classifies every labeled corpus pair correctly", async () => {
    const { summary } = await runBenchmark();

    // Guard against the corpus accidentally shrinking.
    expect(summary.totalPairs).toBeGreaterThanOrEqual(475);

    // 100% accuracy: failures carry the offending pairs, so an empty-array
    // assertion names the regressed cases directly in the diff.
    expect(summary.failures).toEqual([]);

    // And every label measures something: a pair labeled under a name the
    // report does not use would count as "not reported" whatever the
    // engine did.
    expect(summary.unresolved).toEqual([]);
  }, 240_000);
});
