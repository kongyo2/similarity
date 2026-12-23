import { describe, expect, it } from "vitest";
import { runBenchmark } from "../scripts/accuracy-benchmark.js";

describe("refactoring accuracy benchmark", () => {
  it("classifies every labeled corpus pair correctly", async () => {
    const { summary } = await runBenchmark();

    expect(summary.totalPairs).toBeGreaterThanOrEqual(475);

    expect(summary.failures).toEqual([]);

    expect(summary.unresolved).toEqual([]);
  }, 240_000);
});
