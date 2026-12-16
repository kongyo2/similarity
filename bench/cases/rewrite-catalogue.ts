/**
 * Corpus for the behavior-preserving rewrites that the literature on clone
 * detector robustness catalogues, and that lint rules apply one at a time.
 *
 * The 51 operators of SCT (Xu et al. 2026, "Characterizing Robustness in
 * Semantic Code Clone Detection"), the 15 of CloneGen (Zhang et al. 2023)
 * and the fixes of `no-else-return`, `prefer-const`, `one-var`,
 * `no-unneeded-ternary`, `prefer-includes`, `logical-assignment-operators`,
 * `explicit-length-check`, `prefer-arrow-callback`,
 * `prefer-function-type` and their kin each turn a function into one a
 * reviewer calls the same code. Every operator that applies to TypeScript
 * was written out as a pair and run through the engine; the families it
 * scored as different code are here, each with the lookalike that changes
 * behavior and must stay apart: a guard clause against the nested
 * conditional, but not against a condition that is not the last
 * statement; `forEach` with a `return` against `for…of` with `continue`,
 * but not against `for…of` with `return`.
 *
 * Three pairs are lifted from the codebases the release was checked on:
 * the two percent-decoders of nest (XF-P72), the type guard redux-toolkit
 * declares three times (XT-P31), and typeorm's per-driver lookups that
 * differ in the column they read (XF-P84).
 *
 * The last function cases are the reverse check: a rewrite the engine
 * canonicalizes must not cost it the copy next door. A loop that fills an
 * array is a `.map` call to the engine; its copy with one more statement
 * in the loop is not, and the two used to share nothing (XF-P89, XF-P90).
 *
 * Evaluated with the CLI defaults from the README invocation
 * (threshold 0.8, minLines 3) in the mode each case targets.
 */

import type { BenchCase } from "../cases.js";

export const rewriteCatalogueCases: BenchCase[] = [
  // -------------------------------------------------------------------
  // functions — guard clauses, nested conditionals, early exits
  // -------------------------------------------------------------------
  {
    id: "XF-P62",
    mode: "functions",
    category: "guard-clause",
    description: "Guard clause with a bare return vs the nested conditional (Fowler)",
    files: {
      "a.ts": `
export function publishCacheHit(cache: Map<string, number>, key: string, emit: (value: number) => void): void {
  const hit = cache.get(key);
  if (hit === undefined) {
    return;
  }
  emit(hit);
  cache.delete(key);
}
`,
      "b.ts": `
export function flushStoreEntry(store: Map<string, number>, id: string, send: (value: number) => void): void {
  const found = store.get(id);
  if (found !== undefined) {
    send(found);
    store.delete(id);
  }
}
`,
    },
    expectPairs: [["publishCacheHit", "flushStoreEntry"]],
  },
  {
    id: "XF-P63",
    mode: "functions",
    category: "guard-clause",
    description: "Loop body guarded by continue vs wrapped in the condition",
    files: {
      "a.ts": `
export function sumPaidOrders(orders: { paid: boolean; total: number }[], ledger: number[]): number {
  let revenue = 0;
  for (const order of orders) {
    if (!order.paid) {
      continue;
    }
    revenue += order.total;
    ledger.push(order.total);
  }
  return revenue;
}

export function sumSettledSales(sales: { paid: boolean; total: number }[], book: number[]): number {
  let revenue = 0;
  for (const sale of sales) {
    if (sale.paid) {
      revenue += sale.total;
      book.push(sale.total);
    }
  }
  return revenue;
}
`,
    },
    expectPairs: [["sumPaidOrders", "sumSettledSales"]],
  },
  {
    id: "XF-P64",
    mode: "functions",
    category: "guard-clause",
    description: "if/else at the end of a void function vs a guard that returns early",
    files: {
      "a.ts": `
export function runIfReady(ok: boolean, work: () => void, log: (message: string) => void): void {
  log("start");
  if (ok) {
    work();
    log("done");
  } else {
    log("skipped");
  }
}

export function executeWhenReady(ready: boolean, run: () => void, trace: (message: string) => void): void {
  trace("start");
  if (!ready) {
    trace("skipped");
    return;
  }
  run();
  trace("done");
}
`,
    },
    expectPairs: [["runIfReady", "executeWhenReady"]],
  },
  {
    id: "XF-P65",
    mode: "functions",
    category: "guard-clause",
    description: "Two guards in a row vs nested conditions vs one conjunction",
    files: {
      "a.ts": `
export function notifyOwner(user: { active: boolean; email?: string }, send: (to: string) => void, audit: (m: string) => void): void {
  if (!user.active) return;
  if (!user.email) return;
  send(user.email);
  audit("notified");
}

export function alertHolder(account: { active: boolean; email?: string }, mail: (to: string) => void, log: (m: string) => void): void {
  if (account.active) {
    if (account.email) {
      mail(account.email);
      log("notified");
    }
  }
}

export function pingMember(member: { active: boolean; email?: string }, deliver: (to: string) => void, record: (m: string) => void): void {
  if (member.active && member.email) {
    deliver(member.email);
    record("notified");
  }
}
`,
    },
    expectPairs: [
      ["notifyOwner", "alertHolder"],
      ["alertHolder", "pingMember"],
      ["notifyOwner", "pingMember"],
    ],
  },
  {
    id: "XF-N52",
    mode: "functions",
    category: "guard-clause",
    description: "A condition that is not the last statement is no guard: the rest runs either way",
    files: {
      "a.ts": `
export function refreshThenReport(stale: boolean, refresh: () => void, report: (m: string) => void, stamp: () => void): void {
  if (stale) {
    refresh();
    stamp();
  }
  report("checked");
}

export function refreshOrSkipReport(stale: boolean, refresh: () => void, report: (m: string) => void, stamp: () => void): void {
  if (!stale) {
    return;
  }
  refresh();
  stamp();
  report("checked");
}
`,
    },
    forbidPairs: [["refreshThenReport", "refreshOrSkipReport"]],
  },
  {
    id: "XF-N53",
    mode: "functions",
    category: "guard-clause",
    description: "A guard that skips an element (continue) vs one that stops the loop (break)",
    files: {
      "a.ts": `
export function sumValidReadings(readings: { ok: boolean; value: number }[], seen: number[]): number {
  let total = 0;
  for (const reading of readings) {
    if (!reading.ok) {
      continue;
    }
    total += reading.value;
    seen.push(reading.value);
  }
  return total;
}

export function sumLeadingReadings(readings: { ok: boolean; value: number }[], seen: number[]): number {
  let total = 0;
  for (const reading of readings) {
    if (!reading.ok) {
      break;
    }
    total += reading.value;
    seen.push(reading.value);
  }
  return total;
}
`,
    },
    forbidPairs: [["sumValidReadings", "sumLeadingReadings"]],
  },
  {
    id: "XF-P66",
    mode: "functions",
    category: "wrapped-body",
    description: "The same body inside a feature-flag condition (a copy that grew a wrapper)",
    files: {
      "a.ts": `
export function flushQueue(items: string[], sink: string[], log: (m: string) => void): void {
  log("flush " + items.length);
  for (const item of items) {
    sink.push(item.trim());
  }
  items.length = 0;
  log("flushed");
}
`,
      "b.ts": `
export function flushQueueIfEnabled(queue: string[], out: string[], trace: (m: string) => void, enabled: boolean): void {
  if (enabled) {
    trace("flush " + queue.length);
    for (const entry of queue) {
      out.push(entry.trim());
    }
    queue.length = 0;
    trace("flushed");
  }
}
`,
    },
    expectPairs: [["flushQueue", "flushQueueIfEnabled"]],
  },

  // -------------------------------------------------------------------
  // functions — booleans spelled as branches
  // -------------------------------------------------------------------
  {
    id: "XF-P67",
    mode: "functions",
    category: "boolean-idiom",
    description: "if (c) return true; return false; vs return c",
    files: {
      "a.ts": `
export function isEligible(user: { age: number; verified: boolean }, minimum: number): boolean {
  const verified = user.verified;
  if (user.age >= minimum && verified === true) {
    return true;
  }
  return false;
}

export function canEnroll(member: { age: number; verified: boolean }, min: number): boolean {
  const verified = member.verified;
  return member.age >= min && verified === true;
}
`,
    },
    expectPairs: [["isEligible", "canEnroll"]],
  },
  {
    id: "XF-P68",
    mode: "functions",
    category: "boolean-idiom",
    description: "c ? true : false and c ? false : true vs the boolean and its negation",
    files: {
      "a.ts": `
export function sameShape(a: number[], b: number[]): boolean {
  const sameLength = a.length === b.length ? true : false;
  const disjoint = a.some((x) => b.includes(x)) ? false : true;
  return sameLength && disjoint;
}

export function matchingShape(xs: number[], ys: number[]): boolean {
  const sameLength = xs.length === ys.length;
  const disjoint = !xs.some((x) => ys.includes(x));
  return sameLength && disjoint;
}
`,
    },
    expectPairs: [["sameShape", "matchingShape"]],
  },
  {
    id: "XF-N54",
    mode: "functions",
    category: "boolean-idiom",
    description: "x ? true : false is a boolean; returning x hands the value itself on",
    files: {
      "a.ts": `
export function hasNickname(profile: { nick?: string; name: string }, log: (m: string) => void): boolean {
  log("lookup " + profile.name);
  return profile.nick ? true : false;
}

export function nicknameOf(profile: { nick?: string; name: string }, log: (m: string) => void): string | undefined {
  log("lookup " + profile.name);
  return profile.nick;
}
`,
    },
    forbidPairs: [["hasNickname", "nicknameOf"]],
  },

  // -------------------------------------------------------------------
  // functions — declarations
  // -------------------------------------------------------------------
  {
    id: "XF-P69",
    mode: "functions",
    category: "declaration-form",
    description: "One declaration of two variables, let for a constant, and a declaration split from its value",
    files: {
      "a.ts": `
export function averageAmount(rows: { amount: number; tax: number }[]): number {
  let total = 0, taxes = 0;
  let count = rows.length;
  for (const row of rows) {
    total += row.amount;
    taxes += row.tax;
  }
  return (total + taxes) / count;
}

export function meanCharge(lines: { amount: number; tax: number }[]): number {
  let sum;
  let vat = 0;
  sum = 0;
  const size = lines.length;
  for (const line of lines) {
    sum += line.amount;
    vat += line.tax;
  }
  return (sum + vat) / size;
}
`,
    },
    expectPairs: [["averageAmount", "meanCharge"]],
  },
  {
    id: "XF-P70",
    mode: "functions",
    category: "declaration-form",
    description: "Extract variable vs the computation in place",
    files: {
      "a.ts": `
export function invoiceTotal(price: number, quantity: number, rate: number): number {
  const subtotal = price * quantity;
  const tax = subtotal * rate;
  const total = subtotal + tax;
  return Math.round(total * 100) / 100;
}

export function billTotal(unit: number, count: number, taxRate: number): number {
  const subtotal = unit * count;
  return Math.round((subtotal + subtotal * taxRate) * 100) / 100;
}
`,
    },
    expectPairs: [["invoiceTotal", "billTotal"]],
  },
  {
    id: "XF-N55",
    mode: "functions",
    category: "declaration-form",
    description: "A call moved past another call is another order of effects, not an inlined variable",
    files: {
      "a.ts": `
export function nextTicketLogged(next: () => number, log: (m: string) => void, prefix: string): string {
  const id = next();
  log("issuing");
  const label = prefix + "-" + id;
  return label.toUpperCase();
}

export function logThenNextTicket(next: () => number, log: (m: string) => void, prefix: string): string {
  log("issuing");
  log("numbering");
  const label = prefix + "-" + next();
  return label.toLowerCase();
}
`,
    },
    forbidPairs: [["nextTicketLogged", "logThenNextTicket"]],
  },

  // -------------------------------------------------------------------
  // functions — statements that are an `if` in disguise
  // -------------------------------------------------------------------
  {
    id: "XF-P71",
    mode: "functions",
    category: "statement-form",
    description: "Short-circuit and ternary statements vs if statements",
    files: {
      "a.ts": `
export function settle(done: ((error: Error | null) => void) | undefined, ready: boolean, init: () => void, ok: boolean): void {
  ready || init();
  ok ? console.log("settled") : console.warn("failed");
  done && done(null);
}

export function finish(callback: ((error: Error | null) => void) | undefined, prepared: boolean, setup: () => void, success: boolean): void {
  if (!prepared) {
    setup();
  }
  if (success) {
    console.log("settled");
  } else {
    console.warn("failed");
  }
  if (callback) {
    callback(null);
  }
}
`,
    },
    expectPairs: [["settle", "finish"]],
  },
  {
    id: "XF-P73",
    mode: "functions",
    category: "statement-form",
    description: "Logical assignment vs the expanded assignment vs the guarded one",
    files: {
      "a.ts": `
export function applyDefaults(options: { retries?: number; label?: string; tags?: string[] }): string {
  options.retries = options.retries ?? 3;
  options.label = options.label || "default";
  if (options.tags == null) {
    options.tags = [];
  }
  return options.label + ":" + options.retries + ":" + options.tags.length;
}

export function fillDefaults(config: { retries?: number; label?: string; tags?: string[] }): string {
  config.retries ??= 3;
  config.label ||= "default";
  config.tags ??= [];
  return config.label + ":" + config.retries + ":" + config.tags.length;
}
`,
    },
    expectPairs: [["applyDefaults", "fillDefaults"]],
  },
  {
    id: "XF-N56",
    mode: "functions",
    category: "statement-form",
    description: "&&= keeps a falsy value where ||= replaces it",
    files: {
      "a.ts": `
export function keepWhenSet(state: { owner: string | null; count: number }, fallback: string): string {
  state.owner &&= fallback;
  state.count += 1;
  return String(state.owner) + state.count;
}

export function fillWhenUnset(state: { owner: string | null; count: number }, fallback: string): string {
  state.owner ||= fallback;
  state.count += 1;
  return String(state.owner) + state.count;
}
`,
    },
    forbidPairs: [["keepWhenSet", "fillWhenUnset"]],
  },

  // -------------------------------------------------------------------
  // functions — loops
  // -------------------------------------------------------------------
  {
    id: "XF-P74",
    mode: "functions",
    category: "loop-form",
    description: "forEach over destructured entries vs for…of, with the callback's return as continue",
    files: {
      "a.ts": `
export function listPositiveScores(scores: [string, number][], out: string[]): number {
  let total = 0;
  scores.forEach(([name, score]) => {
    if (score <= 0) {
      return;
    }
    out.push(name + "=" + score);
    total += score;
  });
  return total;
}

export function collectPositivePoints(points: [string, number][], lines: string[]): number {
  let total = 0;
  for (const [key, value] of points) {
    if (value <= 0) {
      continue;
    }
    lines.push(key + "=" + value);
    total += value;
  }
  return total;
}
`,
    },
    expectPairs: [["listPositiveScores", "collectPositivePoints"]],
  },
  {
    id: "XF-N57",
    mode: "functions",
    category: "loop-form",
    description: "A return in a forEach callback skips one element; a return in the loop stops at it",
    files: {
      "a.ts": `
export function exportReadyRows(rows: { ok: boolean; id: string }[], out: string[], log: (s: string) => void): void {
  rows.forEach((row) => {
    if (!row.ok) {
      return;
    }
    out.push(row.id);
    log(row.id);
  });
}

export function exportUntilBlocked(rows: { ok: boolean; id: string }[], out: string[], log: (s: string) => void): void {
  for (const row of rows) {
    if (!row.ok) {
      return;
    }
    out.push(row.id);
    log(row.id);
  }
}
`,
    },
    forbidPairs: [["exportReadyRows", "exportUntilBlocked"]],
  },
  {
    id: "XF-P75",
    mode: "functions",
    category: "loop-form",
    description: "for vs the while that steps its own counter (CloneGen Op2, SCT CL3)",
    files: {
      "a.ts": `
export function antiDiagonalTrace(grid: number[][], size: number): number {
  let trace = 0;
  for (let i = 0; i < size; i++) {
    trace += grid[i][i] * grid[i][size - 1 - i];
  }
  return trace;
}

export function crossDiagonalSum(matrix: number[][], n: number): number {
  let trace = 0;
  let k = 0;
  while (k < n) {
    trace += matrix[k][k] * matrix[k][n - 1 - k];
    k++;
  }
  return trace;
}
`,
    },
    expectPairs: [["antiDiagonalTrace", "crossDiagonalSum"]],
  },
  {
    id: "XF-P76",
    mode: "functions",
    category: "loop-form",
    description: "do…while vs while (true) that checks last (SCT CL6/CL7)",
    files: {
      "a.ts": `
export function drainReader(reader: { next(): string | null }, sink: string[]): number {
  let count = 0;
  let line: string | null;
  do {
    line = reader.next();
    count += 1;
    sink.push(String(line));
  } while (line !== null);
  return count;
}

export function pumpSource(source: { next(): string | null }, out: string[]): number {
  let count = 0;
  let line: string | null;
  while (true) {
    line = source.next();
    count += 1;
    out.push(String(line));
    if (line === null) break;
  }
  return count;
}
`,
    },
    expectPairs: [["drainReader", "pumpSource"]],
  },
  {
    id: "XF-N58",
    mode: "functions",
    category: "loop-form",
    description: "do…while runs its body once whatever the test; while may not run it at all",
    files: {
      "a.ts": `
export function readAtLeastOnce(reader: { next(): string | null }, sink: string[]): number {
  let count = 0;
  let line: string | null = null;
  do {
    line = reader.next();
    count += 1;
    sink.push(String(line));
  } while (line !== null);
  return count;
}

export function readWhilePresent(reader: { next(): string | null }, sink: string[]): number {
  let count = 0;
  let line: string | null = null;
  while (line !== null) {
    line = reader.next();
    count += 1;
    sink.push(String(line));
  }
  return count;
}
`,
    },
    forbidPairs: [["readAtLeastOnce", "readWhilePresent"]],
  },

  // -------------------------------------------------------------------
  // functions — tests that ask one question two ways
  // -------------------------------------------------------------------
  {
    id: "XF-P77",
    mode: "functions",
    category: "predicate-form",
    description: "A length compared with zero vs its truthiness (explicit-length-check)",
    files: {
      "a.ts": `
export function queueState(queue: string[], backlog: string[]): string {
  if (!queue.length) {
    return "idle";
  }
  if (backlog.length) {
    return "busy:" + backlog.length;
  }
  return "draining:" + queue.length;
}

export function jobState(jobs: string[], pending: string[]): string {
  if (jobs.length === 0) {
    return "idle";
  }
  if (pending.length > 0) {
    return "busy:" + pending.length;
  }
  return "draining:" + jobs.length;
}
`,
    },
    expectPairs: [["queueState", "jobState"]],
  },
  {
    id: "XF-N59",
    mode: "functions",
    category: "predicate-form",
    description: "More than one element is another question than any element",
    files: {
      "a.ts": `
export function needsMerge(branches: string[], log: (m: string) => void): boolean {
  log("branches " + branches.join(","));
  const several = branches.length > 1;
  return several;
}

export function hasBranches(branches: string[], log: (m: string) => void): boolean {
  log("branches " + branches.join(","));
  const several = branches.length > 0;
  return several;
}
`,
    },
    forbidPairs: [["needsMerge", "hasBranches"]],
  },
  {
    id: "XF-P72",
    mode: "functions",
    category: "predicate-form",
    description: "indexOf against -1 vs includes — the two percent-decoders of nest (prefer-includes)",
    files: {
      "cookies.ts": `
export function safeDecode(value: string): string {
  if (!value.includes('%')) {
    return value;
  }
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}
`,
      "route-table.ts": `
export function decodeSegment(value: string) {
  if (value.indexOf('%') === -1) {
    return value;
  }
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}
`,
    },
    expectPairs: [["safeDecode", "decodeSegment"]],
  },
  {
    id: "XF-N60",
    mode: "functions",
    category: "predicate-form",
    description: "indexOf(x) > 0 asks for a position past the first, not for membership",
    files: {
      "a.ts": `
export function hasInnerSeparator(path: string, log: (m: string) => void): boolean {
  log("checking " + path);
  const found = path.indexOf("/") > 0;
  return found;
}

export function hasSeparator(path: string, log: (m: string) => void): boolean {
  log("checking " + path);
  const found = path.includes("/");
  return found;
}
`,
    },
    forbidPairs: [["hasInnerSeparator", "hasSeparator"]],
  },
  {
    id: "XF-P78",
    mode: "functions",
    category: "predicate-form",
    description: "typeof x === 'undefined' on a declared value vs x === undefined",
    files: {
      "a.ts": `
export function scaleOrFallback(value: number | undefined, fallback: number, scale: number): number {
  if (typeof value === "undefined") {
    return fallback * scale;
  }
  if (typeof scale !== "undefined" && scale > 1) {
    return value * scale;
  }
  return value;
}

export function factorOrDefault(input: number | undefined, def: number, factor: number): number {
  if (input === undefined) {
    return def * factor;
  }
  if (factor !== undefined && factor > 1) {
    return input * factor;
  }
  return input;
}
`,
    },
    expectPairs: [["scaleOrFallback", "factorOrDefault"]],
  },
  {
    id: "XF-N61",
    mode: "functions",
    category: "predicate-form",
    description: "typeof on a global asks whether it exists; comparing it would throw where it does not",
    files: {
      "a.ts": `
export function storageOrNull(log: (m: string) => void) {
  log("probing storage");
  if (typeof localStorage === "undefined") {
    return null;
  }
  return localStorage;
}

export function storageOrThrow(log: (m: string) => void) {
  log("probing storage");
  if (localStorage === undefined) {
    return null;
  }
  return localStorage;
}
`,
    },
    forbidPairs: [["storageOrNull", "storageOrThrow"]],
  },
  {
    id: "XF-P79",
    mode: "functions",
    category: "predicate-form",
    description: "A comparison read from the other side (SCT SE4, CloneGen Op8)",
    files: {
      "a.ts": `
export function keepBelow(items: number[], limit: number): number[] {
  const kept: number[] = [];
  for (const item of items) {
    if (item < limit && item >= 0) {
      kept.push(item * 2);
    }
  }
  return kept;
}

export function retainUnder(values: number[], max: number): number[] {
  const out: number[] = [];
  for (const value of values) {
    if (max > value && 0 <= value) {
      out.push(value * 2);
    }
  }
  return out;
}
`,
    },
    expectPairs: [["keepBelow", "retainUnder"]],
  },
  {
    id: "XF-N62",
    mode: "functions",
    category: "predicate-form",
    description: "The operands of one comparison the other way round keep the opposite elements",
    files: {
      "a.ts": `
export function keepSmaller(items: number[], limit: number): number[] {
  const kept: number[] = [];
  for (const item of items) {
    if (item < limit) {
      kept.push(item * 2);
    }
  }
  return kept;
}

export function keepLarger(values: number[], max: number): number[] {
  const out: number[] = [];
  for (const value of values) {
    if (value > max) {
      out.push(value * 2);
    }
  }
  return out;
}
`,
    },
    forbidPairs: [["keepSmaller", "keepLarger"]],
  },
  {
    id: "XF-N63",
    mode: "functions",
    category: "operator-twin",
    description: "Subtraction and division with their operands swapped: two renames apart in the tree",
    files: {
      "a.ts": `
export function elapsedUnits(start: number, end: number, scale: number): number {
  const span = end - start;
  const scaled = span / scale;
  return Math.round(scaled);
}

export function remainingUnits(start: number, end: number, scale: number): number {
  const span = start - end;
  const scaled = scale / span;
  return Math.round(scaled);
}
`,
    },
    forbidPairs: [["elapsedUnits", "remainingUnits"]],
  },

  // -------------------------------------------------------------------
  // functions — builtins and callbacks with two spellings
  // -------------------------------------------------------------------
  {
    id: "XF-P80",
    mode: "functions",
    category: "builtin-alias",
    description: "Math.pow vs **, Number.parseInt vs parseInt, hasOwnProperty.call vs Object.hasOwn",
    files: {
      "a.ts": `
export function readScaled(record: Record<string, string>, key: string, exponent: number): number {
  if (!Object.prototype.hasOwnProperty.call(record, key)) {
    return 0;
  }
  const digits = Number.parseInt(record[key], 10);
  return digits * Math.pow(10, exponent);
}

export function parseScaled(entry: Record<string, string>, field: string, exp: number): number {
  if (!Object.hasOwn(entry, field)) {
    return 0;
  }
  const digits = parseInt(entry[field], 10);
  return digits * 10 ** exp;
}
`,
    },
    expectPairs: [["readScaled", "parseScaled"]],
  },
  {
    id: "XF-P81",
    mode: "functions",
    category: "callback-form",
    description: "Anonymous function callbacks vs arrows (prefer-arrow-callback)",
    files: {
      "a.ts": `
export function adultNames(users: { name: string; age: number }[]): string[] {
  return users
    .filter(function (user) {
      return user.age >= 18;
    })
    .map(function (user) {
      return user.name.toUpperCase();
    });
}

export function grownUpNames(people: { name: string; age: number }[]): string[] {
  return people
    .filter((person) => person.age >= 18)
    .map((person) => person.name.toUpperCase());
}
`,
    },
    expectPairs: [["adultNames", "grownUpNames"]],
  },

  // -------------------------------------------------------------------
  // functions — one result, returned at the end or where it is known
  // -------------------------------------------------------------------
  {
    id: "XF-P82",
    mode: "functions",
    category: "single-exit",
    description: "A result variable assigned in every branch vs early returns",
    files: {
      "a.ts": `
export function shippingFee(order: { total: number; vip: boolean }, base: number): number {
  let fee;
  if (order.vip) {
    fee = 0;
  } else if (order.total > 100) {
    fee = base / 2;
  } else {
    fee = base;
  }
  return fee;
}

export function deliveryCharge(cart: { total: number; vip: boolean }, rate: number): number {
  if (cart.vip) {
    return 0;
  }
  if (cart.total > 100) {
    return rate / 2;
  }
  return rate;
}
`,
    },
    expectPairs: [["shippingFee", "deliveryCharge"]],
  },
  {
    id: "XF-P83",
    mode: "functions",
    category: "single-exit",
    description: "A default overwritten under a condition vs the conditional return",
    files: {
      "a.ts": `
export function displayName(user: { name: string; nick?: string }, log: (m: string) => void): string {
  log("resolving name");
  let label = user.name;
  if (user.nick) {
    label = user.nick;
  }
  return label;
}

export function shownName(person: { name: string; nick?: string }, trace: (m: string) => void): string {
  trace("resolving name");
  if (person.nick) {
    return person.nick;
  }
  return person.name;
}
`,
    },
    expectPairs: [["displayName", "shownName"]],
  },
  {
    id: "XF-N64",
    mode: "functions",
    category: "single-exit",
    description: "A default that is computed by a call runs before the test, not only when the test fails",
    files: {
      "a.ts": `
export function tokenOrFresh(issue: () => string, session: { token?: string }, log: (m: string) => void): string {
  log("resolving token");
  let token = issue();
  if (session.token) {
    token = session.token;
  }
  return token;
}

export function tokenOrLazy(issue: () => string, session: { token?: string }, log: (m: string) => void): string {
  log("resolving token");
  if (session.token) {
    return session.token;
  }
  return issue();
}
`,
    },
    forbidPairs: [["tokenOrFresh", "tokenOrLazy"]],
  },

  // -------------------------------------------------------------------
  // functions — cases and branches without an order
  // -------------------------------------------------------------------
  {
    id: "XF-P85",
    mode: "functions",
    category: "branch-order",
    description: "The cases of a switch in another order (SCT CC1)",
    files: {
      "a.ts": `
export function sizeWeight(kind: string): number {
  switch (kind) {
    case "small":
      return 1;
    case "medium":
      return 5;
    case "large":
      return 10;
    default:
      return 0;
  }
}

export function parcelWeight(size: string): number {
  switch (size) {
    case "large":
      return 10;
    case "small":
      return 1;
    case "medium":
      return 5;
    default:
      return 0;
  }
}
`,
    },
    expectPairs: [["sizeWeight", "parcelWeight"]],
  },
  {
    id: "XF-P86",
    mode: "functions",
    category: "branch-order",
    description: "Guards with one outcome vs their disjunction (SCT CC13/CC14)",
    files: {
      "a.ts": `
export function normalizeInput(input: string | null, max: number): string {
  if (input === null || input.length > max) {
    return "invalid";
  }
  const trimmed = input.trim();
  return trimmed.toLowerCase();
}

export function cleanText(text: string | null, limit: number): string {
  if (text === null) {
    return "invalid";
  }
  if (text.length > limit) {
    return "invalid";
  }
  const trimmed = text.trim();
  return trimmed.toLowerCase();
}
`,
    },
    expectPairs: [["normalizeInput", "cleanText"]],
  },
  {
    id: "XF-N65",
    mode: "functions",
    category: "branch-order",
    description: "Guards with different outcomes are no disjunction",
    files: {
      "a.ts": `
export function validateInput(input: string | null, max: number): string {
  if (input === null || input.length > max) {
    return "invalid";
  }
  const trimmed = input.trim();
  return trimmed.toLowerCase();
}

export function explainInput(text: string | null, limit: number): string {
  if (text === null) {
    return "missing";
  }
  if (text.length > limit) {
    return "too long";
  }
  const trimmed = text.trim();
  return trimmed.toLowerCase();
}
`,
    },
    forbidPairs: [["validateInput", "explainInput"]],
  },
  {
    id: "XF-N66",
    mode: "functions",
    category: "branch-order",
    description: "An inner else answers the inner test alone: the nested ifs are no conjunction",
    files: {
      "a.ts": `
export function grantAdmin(user: { active: boolean; roles: string[] }, audit: (m: string) => void): number {
  let granted = 0;
  if (user.active && user.roles.includes("admin")) {
    audit("admin access");
    granted = granted + 1;
  }
  return granted;
}

export function grantOrPenalize(account: { active: boolean; roles: string[] }, log: (m: string) => void): number {
  let granted = 0;
  if (account.active) {
    if (account.roles.includes("admin")) {
      log("admin access");
      granted = granted + 1;
    } else {
      granted = granted - 1;
    }
  }
  return granted;
}
`,
    },
    forbidPairs: [["grantAdmin", "grantOrPenalize"]],
  },

  // -------------------------------------------------------------------
  // functions — names that are data
  // -------------------------------------------------------------------
  {
    id: "XF-P84",
    mode: "functions",
    category: "literal-twin",
    description:
      "typeorm's per-driver lookups: twins that differ in the query text and the column read through brackets",
    files: {
      "mysql.ts": `
export class MysqlQueryRunner {
  constructor(private readonly query: (sql: string) => Promise<Record<string, string>[]>) {}

  async getCurrentDatabase(): Promise<string> {
    const rows = await this.query("SELECT DATABASE() AS db_name");
    return rows[0]["db_name"];
  }
}
`,
      "postgres.ts": `
export class PostgresQueryRunner {
  constructor(private readonly query: (sql: string) => Promise<Record<string, string>[]>) {}

  async getCurrentSchema(): Promise<string> {
    const rows = await this.query("SELECT * FROM current_schema()");
    return rows[0]["current_schema"];
  }
}
`,
    },
    expectPairs: [["MysqlQueryRunner.getCurrentDatabase", "PostgresQueryRunner.getCurrentSchema"]],
  },
  {
    id: "XF-P87",
    mode: "functions",
    category: "literal-twin",
    description: "Quoted member keys vs bare ones, and undefined spelled out vs left out",
    files: {
      "a.ts": `
export function authHeaders(token: string | undefined, accept: string) {
  if (!token) {
    return undefined;
  }
  return { "accept": accept, "authorization": "Bearer " + token, "x-request": "1" };
}

export function bearerHeaders(jwt: string | undefined, accepts: string) {
  if (!jwt) {
    return;
  }
  return { accept: accepts, authorization: "Bearer " + jwt, "x-request": "1" };
}
`,
    },
    expectPairs: [["authHeaders", "bearerHeaders"]],
  },

  // -------------------------------------------------------------------
  // functions — loops over an array, and the copy that does a little more
  // -------------------------------------------------------------------
  {
    id: "XF-P88",
    mode: "functions",
    category: "loop-form",
    description: "Index loop that only reads the element in place vs for…of (prefer-for-of)",
    files: {
      "a.ts": `
export function totalWeight(parcels: { weight: number; count: number; fragile: boolean }[]): number {
  let total = 0;
  for (let i = 0; i < parcels.length; i++) {
    if (parcels[i].fragile) {
      total += parcels[i].weight * parcels[i].count * 2;
    } else {
      total += parcels[i].weight * parcels[i].count;
    }
  }
  return total;
}
`,
      "b.ts": `
export function totalMass(crates: { weight: number; count: number; fragile: boolean }[]): number {
  let sum = 0;
  for (const crate of crates) {
    if (crate.fragile) {
      sum += crate.weight * crate.count * 2;
    } else {
      sum += crate.weight * crate.count;
    }
  }
  return sum;
}
`,
    },
    expectPairs: [["totalWeight", "totalMass"]],
  },
  {
    id: "XF-N67",
    mode: "functions",
    category: "loop-form",
    description: "Index loop that writes the element back vs for…of that only reads it",
    files: {
      "a.ts": `
export function clampReadings(readings: number[], floor: number, ceiling: number): void {
  for (let i = 0; i < readings.length; i++) {
    if (readings[i] < floor) {
      readings[i] = floor;
    }
    if (readings[i] > ceiling) {
      readings[i] = ceiling;
    }
  }
}
`,
      "b.ts": `
export function reportOutliers(readings: number[], floor: number, ceiling: number, report: (value: number) => void): void {
  for (const reading of readings) {
    if (reading < floor) {
      report(floor);
    }
    if (reading > ceiling) {
      report(ceiling);
    }
  }
}
`,
    },
    forbidPairs: [["clampReadings", "reportOutliers"]],
  },
  {
    id: "XF-P89",
    mode: "functions",
    category: "copy-and-extend",
    description:
      "A loop that fills an array vs its copy with one more statement in the loop: only the first is a .map call",
    files: {
      "invoice-rows.ts": `
export function toInvoiceRows(orders: Order[], rate: number, limit: number): InvoiceRow[] {
  if (orders.length > limit) {
    throw new RangeError("too many orders: " + orders.length);
  }
  const rows: InvoiceRow[] = [];
  for (const order of orders) {
    rows.push({ id: order.id, net: order.total, gross: order.total * rate, due: order.due });
  }
  rows.sort((a, b) => a.due - b.due);
  return rows;
}
`,
      "receipt-rows.ts": `
export function toReceiptRows(receipts: Order[], factor: number, max: number): InvoiceRow[] {
  if (receipts.length > max) {
    throw new RangeError("too many orders: " + receipts.length);
  }
  const out: InvoiceRow[] = [];
  for (const receipt of receipts) {
    out.push({ id: receipt.id, net: receipt.total, gross: receipt.total * factor, due: receipt.due });
    console.log("receipt row", receipt.id);
  }
  out.sort((a, b) => a.due - b.due);
  return out;
}
`,
    },
    expectPairs: [["toInvoiceRows", "toReceiptRows"]],
  },
  {
    id: "XF-P90",
    mode: "functions",
    category: "copy-and-extend",
    description:
      "A guarded push vs its copy that also audits what it keeps: only the first is a .filter call",
    files: {
      "a.ts": `
export function activeAdults(users: User[], minimumAge: number): User[] {
  const kept: User[] = [];
  for (const user of users) {
    if (user.active && user.age >= minimumAge && user.name.length > 0) {
      kept.push(user);
    }
  }
  return kept;
}

export function auditedActiveAdults(people: User[], floor: number): User[] {
  const selected: User[] = [];
  for (const person of people) {
    if (person.active && person.age >= floor && person.name.length > 0) {
      selected.push(person);
      audit(person.name);
    }
  }
  return selected;
}
`,
    },
    expectPairs: [["activeAdults", "auditedActiveAdults"]],
  },
  {
    id: "XF-N68",
    mode: "functions",
    category: "copy-and-extend",
    description: "A loop that fills an array vs the loop that stops at the first voided entry",
    files: {
      "a.ts": `
export function toLedgerRows(orders: Order[], rate: number, limit: number): InvoiceRow[] {
  if (orders.length > limit) {
    throw new RangeError("too many orders: " + orders.length);
  }
  const rows: InvoiceRow[] = [];
  for (const order of orders) {
    rows.push({ id: order.id, net: order.total, gross: order.total * rate, due: order.due });
  }
  rows.sort((a, b) => a.due - b.due);
  return rows;
}

export function toLedgerRowsUntilVoid(entries: Order[], factor: number, max: number): InvoiceRow[] {
  if (entries.length > max) {
    throw new RangeError("too many orders: " + entries.length);
  }
  const out: InvoiceRow[] = [];
  for (const entry of entries) {
    if (entry.voided) break;
    out.push({ id: entry.id, net: entry.total, gross: entry.total * factor, due: entry.due });
  }
  out.sort((a, b) => a.due - b.due);
  return out;
}
`,
    },
    forbidPairs: [["toLedgerRows", "toLedgerRowsUntilVoid"]],
  },

  // -------------------------------------------------------------------
  // types — one type, declared as an alias or as an interface
  // -------------------------------------------------------------------
  {
    id: "XT-P31",
    mode: "types",
    category: "alias-vs-interface",
    description:
      "The type guard redux-toolkit declares three times: a call-signature interface and two function aliases (prefer-function-type)",
    files: {
      "tsHelpers.ts": `
export interface TypeGuard<T> {
  (value: any): value is T
}
`,
      "listenerMiddleware/types.ts": `
export type MatchFunction<T> = (v: any) => v is T
`,
      "query/core/buildThunks.ts": `
export type Matcher<M> = (value: any) => value is M
`,
    },
    expectPairs: [
      ["TypeGuard", "MatchFunction"],
      ["TypeGuard", "Matcher"],
      ["MatchFunction", "Matcher"],
    ],
  },
  {
    id: "XT-N34",
    mode: "types",
    category: "alias-vs-interface",
    description: "A callable interface and a function alias that take and return other types",
    files: {
      "a.ts": `
export interface RequestHandler {
  (request: Request, context: RouteContext): Promise<Response>
}

export type ErrorReporter = (error: Error, attempt: number) => void;
`,
    },
    forbidPairs: [["RequestHandler", "ErrorReporter"]],
  },
  {
    id: "XT-P32",
    mode: "types",
    category: "alias-vs-interface",
    description: "Record<string, V> vs an index signature, as a member and as the whole type",
    files: {
      "a.ts": `
export interface RequestOptions {
  headers: Record<string, string>;
  counters: Record<string, number>;
  flags: { [name: string]: boolean };
}

export interface CallSettings {
  headers: { [key: string]: string };
  counters: { [id: string]: number };
  flags: Record<string, boolean>;
}

export type ScoreBoard = Record<string, PlayerScore>;

export interface ScoreTable {
  [player: string]: PlayerScore;
}
`,
    },
    expectPairs: [
      ["RequestOptions", "CallSettings"],
      ["ScoreBoard", "ScoreTable"],
    ],
  },
  {
    id: "XT-N35",
    mode: "types",
    category: "alias-vs-interface",
    description: "Dictionaries of different values",
    files: {
      "a.ts": `
export type PriceList = Record<string, MoneyAmount>;

export interface StockLevels {
  [sku: string]: WarehouseCount;
}
`,
    },
    forbidPairs: [["PriceList", "StockLevels"]],
  },
  {
    id: "XT-P33",
    mode: "types",
    category: "alias-vs-interface",
    description: "An intersection with an object type vs the interface that extends",
    files: {
      "a.ts": `
export type AuditedRecord = BaseRecord & {
  createdAt: Date;
  updatedAt: Date;
  version: number;
};

export interface TrackedRecord extends BaseRecord {
  createdAt: Date;
  updatedAt: Date;
  version: number;
}
`,
    },
    expectPairs: [["AuditedRecord", "TrackedRecord"]],
  },
  {
    id: "XT-N36",
    mode: "types",
    category: "alias-vs-interface",
    description: "The same members on top of another base",
    files: {
      "a.ts": `
export type AuditedInvoice = InvoiceBase & {
  createdAt: Date;
  updatedAt: Date;
};

export interface AuditedShipment extends ShipmentBase {
  createdAt: Date;
  updatedAt: Date;
}
`,
    },
    forbidPairs: [["AuditedInvoice", "AuditedShipment"]],
  },
];
