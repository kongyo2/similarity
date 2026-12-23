/**
 * Corpus for what corresponds to what: which declaration there is to
 * compare, which local of a function is which of its copy, and which part
 * of a type stands where in it.
 *
 * Functions. Locals are numbered in the order they are declared in, so one
 * `const` at the top of a copy used to make every variable below it another
 * one. The reverse: a twin that calls `commit` where the other calls
 * `begin`, passes two arguments the other way round or returns the other of
 * two variables used to be a duplicate as long as both functions mentioned
 * all of them somewhere. And a function was only compared when it was
 * declared where the scan looked — not in a block, a callback, an object
 * handed to a call, or a call that wraps it.
 *
 * Types. The type of a member was rendered as text and read back by
 * splitting it at `|`, `&` and `=>`: `(A | B)[]` became `A | B[]`, a method
 * that may find nothing an optional method. `typeof schema` was one type in
 * every file with a `schema`.
 *
 * Classes. A method body was compared with every `this.<field>` alike.
 *
 * The twins that return the old and the new value (XF-N71), the watchers
 * (XF-P97), the messages (XF-P98), the inference helpers (XT-N40) and the
 * two result classes (XC-N20) are shaped after effect, viem, zod and
 * redux-toolkit, where the release was checked.
 *
 * Evaluated with the CLI defaults from the README invocation
 * (threshold 0.8, minLines 3) in the mode each case targets.
 */

import type { BenchCase } from "../cases.js";

export const correspondenceCases: BenchCase[] = [
  // -------------------------------------------------------------------
  // functions — copies whose locals are declared after something new
  // -------------------------------------------------------------------
  {
    id: "XF-P91",
    mode: "functions",
    category: "grown-copy",
    description: "A copy that takes the time first, and has every local under another number",
    files: {
      "invoices.ts": `
export function settleInvoice(invoices: Invoice[], id: string): Settlement | null {
  const invoice = invoices.find((entry) => entry.id === id);
  if (!invoice) return null;
  const due = invoice.total - invoice.paid;
  notify(invoice.customer, due, invoice.currency);
  return { invoice, due };
}
`,
      "refunds.ts": `
export function settleRefund(refunds: Refund[], id: string): Settlement | null {
  const startedAt = clock.now();
  const refund = refunds.find((entry) => entry.id === id);
  if (!refund) return null;
  const due = refund.total - refund.paid;
  notify(refund.customer, due, refund.currency);
  return { invoice: refund, due };
}
`,
    },
    expectPairs: [["settleInvoice", "settleRefund"]],
  },
  {
    id: "XF-P92",
    mode: "functions",
    category: "grown-copy",
    description: "A copy with one more parameter in front of the others",
    files: {
      "a.ts": `
export function copyRows(source: Table, target: Table, limit: number): number {
  let copied = 0;
  for (const row of source.rows) {
    if (copied >= limit) return copied;
    target.insert(row.key, row.value);
    copied += 1;
  }
  return copied;
}

export function copyRowsLogged(log: Logger, from: Table, to: Table, max: number): number {
  let count = 0;
  for (const row of from.rows) {
    if (count >= max) return count;
    to.insert(row.key, row.value);
    count += 1;
  }
  log.debug("copied");
  return count;
}
`,
    },
    expectPairs: [["copyRows", "copyRowsLogged"]],
  },
  {
    id: "XF-P93",
    mode: "functions",
    category: "parameter-order",
    description: "The same helper with its two parameters the other way round",
    files: {
      "client.ts": `
export function retryDelay(now: number, header: string | undefined): number | undefined {
  if (header === undefined) {
    return undefined;
  }
  const at = parseRetryAfter(header);
  return at.ok ? delayBetween(at.value, now) : undefined;
}
`,
      "headers.ts": `
export function delayFromHeader(value: string | undefined, nowMs: number): number | undefined {
  if (value === undefined) return undefined;
  const parsed = parseRetryAfter(value);
  return parsed.ok ? delayBetween(parsed.value, nowMs) : undefined;
}
`,
    },
    expectPairs: [["retryDelay", "delayFromHeader"]],
  },
  {
    id: "XF-P99",
    mode: "functions",
    category: "parameter-order",
    description: "A clamp that takes its three numbers in another order: their names say which is which",
    files: {
      "a.ts": `
export function clamp(value: number, low: number, high: number): number {
  if (value < low) return report("low", low, value);
  if (value > high) return report("high", high, value);
  trace(value, low, high);
  return value;
}

export function clampBetween(low: number, high: number, value: number): number {
  if (value < low) return report("low", low, value);
  if (value > high) return report("high", high, value);
  trace(value, low, high);
  return value;
}
`,
    },
    expectPairs: [["clamp", "clampBetween"]],
  },
  {
    id: "XF-P100",
    mode: "functions",
    category: "parameter-order",
    description: "The one parameter that is used, used once, is the second of the original and the first of the copy",
    files: {
      "a.ts": `
export function layOutRow(_index: number, row: Row): string[] {
  const cells = splitCells(row);
  if (cells.length === 0) return [];
  const widths = measure(cells);
  return pad(cells, widths);
}

export function layOutLine(line: Row, _index: number): string[] {
  const cells = splitCells(line);
  if (cells.length === 0) return [];
  const widths = measure(cells);
  return pad(cells, widths);
}
`,
    },
    expectPairs: [["layOutRow", "layOutLine"]],
  },

  // -------------------------------------------------------------------
  // functions — twins with something in the place of something else
  // -------------------------------------------------------------------
  {
    id: "XF-N69",
    mode: "functions",
    category: "replaced-callee",
    description: "A second begin against a second commit, where both functions call both",
    files: {
      "a.ts": `
export function postEntry(store: Store, entry: Entry, batch: Batch): Entry {
  store.begin(batch);
  store.commit(entry);
  store.begin(entry);
  const saved = store.write(entry, batch);
  audit(saved, entry);
  return saved;
}

export function sealEntry(store: Store, entry: Entry, batch: Batch): Entry {
  store.begin(batch);
  store.commit(entry);
  store.commit(entry);
  const saved = store.write(entry, batch);
  audit(saved, entry);
  return saved;
}
`,
    },
    forbidPairs: [["postEntry", "sealEntry"]],
  },
  {
    id: "XF-N70",
    mode: "functions",
    category: "replaced-argument",
    description: "Money moved from one account to the other, and back",
    files: {
      "transfers.ts": `
export function payOut(bank: Bank, own: Account, other: Account, amount: number): Receipt {
  bank.lock(own.id);
  bank.lock(other.id);
  const receipt = bank.transfer(own, other, amount);
  log.info(own.id, other.id, receipt.id);
  return receipt;
}

export function payIn(bank: Bank, own: Account, other: Account, amount: number): Receipt {
  bank.lock(own.id);
  bank.lock(other.id);
  const receipt = bank.transfer(other, own, amount);
  log.info(own.id, other.id, receipt.id);
  return receipt;
}
`,
    },
    forbidPairs: [["payOut", "payIn"]],
  },
  {
    id: "XF-N71",
    mode: "functions",
    category: "replaced-variable",
    description: "Returning the value before the update, the value after it, and what was computed",
    files: {
      "ref.ts": `
export function getAndUpdate(ref: Ref, update: (value: State) => State): State {
  const before = ref.current;
  const after = update(before);
  ref.current = after;
  ref.notify(before, after);
  return before;
}

export function updateAndGet(ref: Ref, update: (value: State) => State): State {
  const before = ref.current;
  const after = update(before);
  ref.current = after;
  ref.notify(before, after);
  return after;
}
`,
      "some.ts": `
export function getAndUpdateSome(ref: Ref, pick: (value: State) => Option): State {
  const current = ref.current;
  const option = pick(current);
  if (option.empty) return current;
  ref.current = option.value;
  ref.publish(option.value);
  return current;
}

export function updateSomeAndGet(ref: Ref, pick: (value: State) => Option): State {
  const current = ref.current;
  const option = pick(current);
  if (option.empty) return current;
  ref.current = option.value;
  ref.publish(option.value);
  return option.value;
}
`,
    },
    forbidPairs: [
      ["getAndUpdate", "updateAndGet"],
      ["getAndUpdateSome", "updateSomeAndGet"],
    ],
  },
  {
    id: "XF-N72",
    mode: "functions",
    category: "replaced-operator",
    description: "Multiplying by the rate against dividing by it, in functions that do both elsewhere",
    files: {
      "a.ts": `
export function toLocal(amount: number, rate: number, units: number, fee: number): number {
  const base = amount / units;
  const markup = fee * units;
  const converted = base * rate;
  return round(converted + markup);
}

export function toForeign(amount: number, rate: number, units: number, fee: number): number {
  const base = amount / units;
  const markup = fee * units;
  const converted = base / rate;
  return round(converted + markup);
}
`,
    },
    forbidPairs: [["toLocal", "toForeign"]],
  },
  {
    id: "XF-N73",
    mode: "functions",
    category: "inverted-condition",
    description: "The same guard and its negation, each with the rest of the function behind it",
    files: {
      "queue.ts": `
export function runWhenIdle(queue: Queue, job: Job): Ticket {
  if (queue.busy) {
    return queue.park(job);
  }
  const ticket = queue.start(job);
  queue.watch(ticket);
  return ticket;
}

export function runWhenBusy(queue: Queue, job: Job): Ticket {
  if (!queue.busy) {
    return queue.park(job);
  }
  const ticket = queue.start(job);
  queue.watch(ticket);
  return ticket;
}
`,
    },
    forbidPairs: [["runWhenIdle", "runWhenBusy"]],
  },
  {
    id: "XF-N74",
    mode: "functions",
    category: "replaced-operator",
    description: "All of the conditions against any of them, next to conditions of both kinds",
    files: {
      "a.ts": `
export function isEligible(user: User, plan: Plan, region: Region): boolean {
  const paid = plan.active && plan.balance >= 0;
  const local = region.open || user.traveling;
  log.debug(user.id, paid, local);
  return paid && local && user.verified;
}

export function isReachable(user: User, plan: Plan, region: Region): boolean {
  const paid = plan.active && plan.balance >= 0;
  const local = region.open || user.traveling;
  log.debug(user.id, paid, local);
  return paid || local || user.verified;
}
`,
    },
    forbidPairs: [["isEligible", "isReachable"]],
  },
  {
    id: "XF-N75",
    mode: "functions",
    category: "inverted-condition",
    description: "A question asked twice, and the second answer turned around",
    files: {
      "a.ts": `
export function moveTo(row: Row, target: Point, log: Log): Style {
  const axis = row.wide === true ? "x" : "y";
  log.write(axis, target.at);
  const offset = row.wide === true ? target.left : target.top;
  return { [axis]: offset - row.start, id: row.id };
}

export function moveAcross(row: Row, target: Point, log: Log): Style {
  const axis = row.wide === true ? "x" : "y";
  log.write(axis, target.at);
  const offset = row.wide !== true ? target.left : target.top;
  return { [axis]: offset - row.start, id: row.id };
}
`,
    },
    forbidPairs: [["moveTo", "moveAcross"]],
  },
  {
    id: "XF-N76",
    mode: "functions",
    category: "replaced-operator",
    description: "Work to do against more work than one worker takes: another question about one length",
    files: {
      "a.ts": `
export async function drain(queue: Job[], pool: Pool, log: Log): Promise<void> {
  log.debug("queued", queue.length);
  if (queue.length > 0) {
    const worker = await pool.acquire();
    await worker.run(queue.splice(0, worker.capacity));
    pool.release(worker);
  }
  log.debug("left", queue.length);
}

export async function share(queue: Job[], pool: Pool, log: Log): Promise<void> {
  log.debug("queued", queue.length);
  if (queue.length > 1) {
    const worker = await pool.acquire();
    await worker.run(queue.splice(0, worker.capacity));
    pool.release(worker);
  }
  log.debug("left", queue.length);
}
`,
    },
    forbidPairs: [["drain", "share"]],
  },
  {
    id: "XF-N77",
    mode: "functions",
    category: "replaced-argument",
    description: "The first path a rule covers against the first path that covers the rule",
    files: {
      "a.ts": `
export function coveredPath(rule: Path, paths: Path[], trace: Trace): Path | null {
  for (const path of paths) {
    if (contains(rule, path)) {
      return trace.found(path);
    }
  }
  return trace.missed();
}

export function coveringPath(rule: Path, paths: Path[], trace: Trace): Path | null {
  for (const path of paths) {
    if (contains(path, rule)) {
      return trace.found(path);
    }
  }
  return trace.missed();
}
`,
    },
    forbidPairs: [["coveredPath", "coveringPath"]],
  },
  {
    id: "XF-N80",
    mode: "functions",
    category: "operand-order",
    description: "Ascending against descending order: each is the other with its two parameters swapped",
    files: {
      "a.ts": `
export function byRank(a: Item, b: Item): number {
  if (a.rank < b.rank) return -1;
  if (a.rank > b.rank) return 1;
  if (a.name < b.name) return -1;
  if (a.name > b.name) return 1;
  return 0;
}

export function byRankDescending(a: Item, b: Item): number {
  if (b.rank < a.rank) return -1;
  if (b.rank > a.rank) return 1;
  if (b.name < a.name) return -1;
  if (b.name > a.name) return 1;
  return 0;
}
`,
    },
    forbidPairs: [["byRank", "byRankDescending"]],
  },
  {
    id: "XF-N81",
    mode: "functions",
    category: "replaced-local",
    description: "The two properties a function is given, each used as the other",
    files: {
      "a.ts": `
export function progressText({ done, total }: Progress): string {
  const share = Math.round((done / total) * 100);
  if (done >= total) return "complete";
  if (done === 0) return "not started";
  return format(share, done, total);
}

export function backlogText({ done, total }: Progress): string {
  const share = Math.round((total / done) * 100);
  if (total >= done) return "complete";
  if (total === 0) return "not started";
  return format(share, total, done);
}
`,
    },
    forbidPairs: [["progressText", "backlogText"]],
  },
  {
    id: "XF-N82",
    mode: "functions",
    category: "replaced-local",
    description: "Backup and restore: the two folders in each other's place, one mention in each statement",
    files: {
      "a.ts": `
export function backUp(folder: Folder, backup: Folder): number {
  const files = folder.list();
  backup.clear();
  for (const file of files) {
    backup.write(file.name, file.read());
  }
  audit.record("copied", files.length);
  return files.length;
}

export function restore(folder: Folder, backup: Folder): number {
  const files = backup.list();
  folder.clear();
  for (const file of files) {
    folder.write(file.name, file.read());
  }
  audit.record("copied", files.length);
  return files.length;
}
`,
    },
    forbidPairs: [["backUp", "restore"]],
  },
  {
    id: "XF-N78",
    mode: "functions",
    category: "replaced-property",
    description: "Two properties of one record, each read into a constant of the same name",
    files: {
      "a.ts": `
export async function ownerOf(accounts: Accounts, id: string): Promise<string> {
  const { owner: found } = await accounts.load(id);
  accounts.trace(id, found);
  if (!found) {
    throw new MissingError(id);
  }
  return found.label ?? found.id;
}

export async function payerOf(accounts: Accounts, id: string): Promise<string> {
  const { payer: found } = await accounts.load(id);
  accounts.trace(id, found);
  if (!found) {
    throw new MissingError(id);
  }
  return found.label ?? found.id;
}
`,
    },
    forbidPairs: [["ownerOf", "payerOf"]],
  },
  {
    id: "XF-P97",
    mode: "functions",
    category: "contract-keys",
    description: "One watcher per event: the callers choose the name of the handler they pass",
    files: {
      "watchBurn.ts": `
export function watchBurn(client: Client, parameters: WatchBurnParameters): Unwatch {
  const { onBurn, token, ...rest } = parameters;
  return watchContractEvent(client, {
    ...rest,
    address: resolveToken(client, { token }).address,
    abi: Abis.token,
    eventName: "Burn",
    onLogs: (logs) => {
      for (const log of logs) onBurn(log.args, log);
    },
    strict: true,
  });
}
`,
      "watchTransfer.ts": `
export function watchTransfer(client: Client, parameters: WatchTransferParameters): Unwatch {
  const { onTransfer, token, ...rest } = parameters;
  return watchContractEvent(client, {
    ...rest,
    address: resolveToken(client, { token }).address,
    abi: Abis.token,
    eventName: "Transfer",
    onLogs: (logs) => {
      for (const log of logs) onTransfer(log.args, log);
    },
    strict: true,
  });
}
`,
    },
    expectPairs: [["watchBurn", "watchTransfer"]],
  },
  {
    id: "XF-N79",
    mode: "functions",
    category: "operand-order",
    description: "An inclusive against an exclusive end, in functions too long for one operator to show",
    files: {
      "export.ts": `
export async function exportUntil(store: Store, range: Range, out: Writer): Promise<Summary> {
  const summary: Summary = { rows: 0, bytes: 0, skipped: 0, pages: 0 };
  const columns = await store.describe(range.table);
  const header = columns.filter((column) => !column.hidden).map((column) => column.title);
  await out.write(header.join(range.separator));
  let cursor = range.start;
  while (cursor < range.end) {
    const page = await store.read(range.table, { from: cursor, limit: range.pageSize });
    if (page.rows.length === 0) break;
    for (const row of page.rows) {
      if (range.filter && !range.filter.matches(row)) {
        summary.skipped += 1;
        continue;
      }
      const cells = columns
        .filter((column) => !column.hidden)
        .map((column) => column.format(row[column.key], range.locale));
      const line = cells.map((cell) => quote(cell, range.separator)).join(range.separator);
      await out.write(line);
      summary.rows += 1;
      summary.bytes += Buffer.byteLength(line, range.encoding);
    }
    summary.pages += 1;
    cursor = page.next;
    range.progress?.report({ done: cursor - range.start, total: range.size });
  }
  await out.flush();
  if (summary.rows === 0 && range.required) {
    throw new EmptyExportError(range.table, range.start, range.end);
  }
  store.audit.record("export", { table: range.table, rows: summary.rows, bytes: summary.bytes });
  return summary;
}
`,
      "archive.ts": `
export async function exportThrough(store: Store, range: Range, out: Writer): Promise<Summary> {
  const summary: Summary = { rows: 0, bytes: 0, skipped: 0, pages: 0 };
  const columns = await store.describe(range.table);
  const header = columns.filter((column) => !column.hidden).map((column) => column.title);
  await out.write(header.join(range.separator));
  let cursor = range.start;
  while (cursor <= range.end) {
    const page = await store.read(range.table, { from: cursor, limit: range.pageSize });
    if (page.rows.length === 0) break;
    for (const row of page.rows) {
      if (range.filter && !range.filter.matches(row)) {
        summary.skipped += 1;
        continue;
      }
      const cells = columns
        .filter((column) => !column.hidden)
        .map((column) => column.format(row[column.key], range.locale));
      const line = cells.map((cell) => quote(cell, range.separator)).join(range.separator);
      await out.write(line);
      summary.rows += 1;
      summary.bytes += Buffer.byteLength(line, range.encoding);
    }
    summary.pages += 1;
    cursor = page.next;
    range.progress?.report({ done: cursor - range.start, total: range.size });
  }
  await out.flush();
  if (summary.rows === 0 && range.required) {
    throw new EmptyExportError(range.table, range.start, range.end);
  }
  store.audit.record("export", { table: range.table, rows: summary.rows, bytes: summary.bytes });
  return summary;
}
`,
    },
    forbidPairs: [["exportUntil", "exportThrough"]],
  },
  {
    id: "XF-P98",
    mode: "functions",
    category: "large-copy",
    description: "The messages of two languages: one variable of a hundred names is another one",
    files: {
      "en.ts": `
export function describeIssue(issue: Issue, dictionary: Dictionary): string {
  const kind = dictionary.kinds[issue.kind] ?? issue.kind;
  const detail = issue.detail as IssueDetail;
  switch (issue.code) {
    case "invalid_type":
      if (/^[A-Z]/.test(issue.expected)) {
        return \`Invalid input: expected instanceof \${issue.expected}, received \${kind}\`;
      }
      return \`Invalid input: expected \${dictionary.types[issue.expected] ?? issue.expected}, received \${kind}\`;
    case "invalid_value":
      if (issue.values.length === 1) {
        return \`Invalid input: expected \${text.stringify(issue.values[0])}\`;
      }
      return \`Invalid option: expected one of \${text.join(issue.values, "|")}\`;
    case "too_big": {
      const bound = issue.inclusive ? "<=" : "<";
      const sizing = dictionary.sizes[issue.origin];
      if (sizing) {
        return \`Too big: expected \${issue.origin} to have \${bound}\${issue.maximum.toString()} \${sizing.unit}\`;
      }
      return \`Too big: expected \${issue.origin} to be \${bound}\${issue.maximum.toString()}\`;
    }
    case "too_small": {
      const bound = issue.inclusive ? ">=" : ">";
      const sizing = dictionary.sizes[issue.origin];
      if (sizing) {
        return \`Too small: expected \${issue.origin} to have \${bound}\${issue.minimum.toString()} \${sizing.unit}\`;
      }
      return \`Too small: expected \${issue.origin} to be \${bound}\${issue.minimum.toString()}\`;
    }
    case "invalid_format":
      if (detail.format === "starts_with") return \`Invalid string: must start with "\${detail.prefix}"\`;
      if (detail.format === "ends_with") return \`Invalid string: must end with "\${detail.suffix}"\`;
      if (detail.format === "includes") return \`Invalid string: must include "\${detail.includes}"\`;
      if (detail.format === "regex") return \`Invalid string: must match \${detail.pattern}\`;
      return \`Invalid \${dictionary.formats[detail.format] ?? issue.format}\`;
    case "not_multiple_of":
      return \`Invalid number: must be a multiple of \${issue.divisor}\`;
    case "unrecognized_keys":
      return \`Unrecognized key\${issue.keys.length > 1 ? "s" : ""}: \${text.join(issue.keys, ", ")}\`;
    case "invalid_element":
      return \`Invalid value in \${issue.origin}\`;
    default:
      return "Invalid input";
  }
}
`,
      "it.ts": `
export function descriviProblema(problema: Issue, dizionario: Dictionary): string {
  const tipo = dizionario.kinds[problema.kind] ?? problema.kind;
  const dettaglio = problema.detail as IssueDetail;
  switch (problema.code) {
    case "invalid_type":
      if (/^[A-Z]/.test(problema.expected)) {
        return \`Input non valido: atteso instanceof \${problema.expected}, ricevuto \${tipo}\`;
      }
      return \`Input non valido: atteso \${dizionario.types[problema.expected] ?? problema.expected}, ricevuto \${tipo}\`;
    case "invalid_value":
      if (problema.values.length === 1) {
        return \`Input non valido: atteso \${text.stringify(problema.values[0])}\`;
      }
      return \`Opzione non valida: atteso uno tra \${text.join(problema.values, "|")}\`;
    case "too_big": {
      const limite = problema.inclusive ? "<=" : "<";
      const misura = dizionario.sizes[problema.origin];
      if (misura) {
        return \`Troppo grande: \${problema.origin} deve avere \${limite}\${problema.maximum.toString()} \${misura.unit}\`;
      }
      return \`Troppo grande: \${problema.origin} deve essere \${limite}\${problema.maximum.toString()}\`;
    }
    case "too_small": {
      const limite = problema.inclusive ? ">=" : ">";
      const misura = dizionario.sizes[problema.origin];
      if (misura) {
        return \`Troppo piccolo: \${problema.origin} deve avere \${limite}\${problema.minimum.toString()} \${misura.unit}\`;
      }
      return \`Troppo piccolo: \${problema.origin} deve essere \${limite}\${problema.minimum.toString()}\`;
    }
    case "invalid_format":
      if (dettaglio.format === "starts_with") return \`Stringa non valida: deve iniziare con "\${problema.prefix}"\`;
      if (dettaglio.format === "ends_with") return \`Stringa non valida: deve terminare con "\${dettaglio.suffix}"\`;
      if (dettaglio.format === "includes") return \`Stringa non valida: deve includere "\${dettaglio.includes}"\`;
      if (dettaglio.format === "regex") return \`Stringa non valida: deve corrispondere a \${dettaglio.pattern}\`;
      return \`\${dizionario.formats[dettaglio.format] ?? problema.format} non valido\`;
    case "not_multiple_of":
      return \`Numero non valido: deve essere un multiplo di \${problema.divisor}\`;
    case "unrecognized_keys":
      return \`Chiav\${problema.keys.length > 1 ? "i" : "e"} non riconosciut\${problema.keys.length > 1 ? "e" : "a"}: \${text.join(problema.keys, ", ")}\`;
    case "invalid_element":
      return \`Valore non valido in \${problema.origin}\`;
    default:
      return "Input non valido";
  }
}
`,
    },
    expectPairs: [["describeIssue", "descriviProblema"]],
  },

  // -------------------------------------------------------------------
  // functions — wherever they are declared
  // -------------------------------------------------------------------
  {
    id: "XF-P94",
    mode: "functions",
    category: "declaration-place",
    description: "The handlers of objects that are handed to a call",
    files: {
      "todos.ts": `
export const todos = createSlice({
  name: "todos",
  reducers: {
    renamed(state, action) {
      const entry = state.entries.find((item) => item.id === action.payload.id);
      if (!entry) return;
      entry.title = action.payload.title.trim();
      entry.updatedAt = action.meta.at;
    },
  },
});
`,
      "notes.ts": `
export const notes = createSlice({
  name: "notes",
  reducers: {
    retitled(draft, event) {
      const note = draft.entries.find((row) => row.id === event.payload.id);
      if (!note) return;
      note.title = event.payload.title.trim();
      note.updatedAt = event.meta.at;
    },
  },
});
`,
    },
    expectPairs: [["todos.reducers.renamed", "notes.reducers.retitled"]],
  },
  {
    id: "XF-P95",
    mode: "functions",
    category: "declaration-place",
    description: "Functions in a callback, in a block, and behind a call that wraps them",
    files: {
      "retry.test.ts": `
describe("retry", () => {
  function attemptsUntil(limit: number, run: (n: number) => boolean): number {
    let attempts = 0;
    while (attempts < limit && !run(attempts)) {
      attempts += 1;
    }
    return attempts;
  }
  it("stops", () => expect(attemptsUntil(3, () => false)).toBe(3));
});
`,
      "poll.ts": `
export let countPolls: Poller | undefined;
if (typeof window !== "undefined") {
  const pollsUntil = (max: number, isDone: (n: number) => boolean): number => {
    let polls = 0;
    while (polls < max && !isDone(polls)) {
      polls += 1;
    }
    return polls;
  };
  countPolls = pollsUntil;
}
`,
      "tries.ts": `
export const triesUntil = memoize((most: number, succeeds: (n: number) => boolean): number => {
  let tries = 0;
  while (tries < most && !succeeds(tries)) {
    tries += 1;
  }
  return tries;
});
`,
    },
    expectPairs: [
      ["attemptsUntil", "pollsUntil"],
      ["attemptsUntil", "triesUntil"],
      ["pollsUntil", "triesUntil"],
    ],
  },
  {
    id: "XF-P96",
    mode: "functions",
    category: "declaration-place",
    description: "Members of the objects two factories return, and functions assigned to a path",
    files: {
      "memory.ts": `
export function memoryStore(rows: Map<string, Row>) {
  return {
    readMany(ids: string[]): Row[] {
      const found: Row[] = [];
      for (const id of ids) {
        const row = rows.get(id);
        if (row && !row.deleted) found.push(row);
      }
      return found;
    },
  };
}
`,
      "cache.ts": `
declare const module: { exports: Record<string, unknown> };
module.exports.loadAll = function (keys: string[]): Row[] {
  const hits: Row[] = [];
  for (const key of keys) {
    const row = rows.get(key);
    if (row && !row.deleted) hits.push(row);
  }
  return hits;
};
`,
    },
    expectPairs: [["readMany", "module.exports.loadAll"]],
  },

  // -------------------------------------------------------------------
  // types — the parentheses of a type are part of it
  // -------------------------------------------------------------------
  {
    id: "XT-P34",
    mode: "types",
    category: "type-spelling",
    description: "Arrays of unions, callbacks that may be missing, and unions in a return type",
    files: {
      "a.ts": `
export interface Panel {
  cells: (string | number)[];
  onClose: (() => void) | null;
  find(id: string): Row | undefined;
}
`,
      "b.ts": `
export interface Drawer {
  cells: Array<number | string>;
  onClose: null | (() => void);
  find: (key: string) => undefined | Row;
}
`,
    },
    expectPairs: [["Panel", "Drawer"]],
  },
  {
    id: "XT-P39",
    mode: "types",
    category: "type-spelling",
    description: "The same ranges, their two ends labeled and not",
    files: {
      "a.ts": `
export interface Axis {
  title: string;
  domain(): Promise<[min: number, max: number]>;
  ticks: Map<string, [at: number, label: string]>;
}

export interface Scale {
  title: string;
  domain(): Promise<[number, number]>;
  ticks: Map<string, [position: number, text: string]>;
}
`,
    },
    expectPairs: [["Axis", "Scale"]],
  },
  {
    id: "XT-N37",
    mode: "types",
    category: "type-spelling",
    description: "A list of either against one or a list; a missing callback against a missing result",
    files: {
      "a.ts": `
export type Cells = (string | number)[];
export type CellOrRow = string | number[];

export type MaybeLoader = (() => User) | null;
export type LoaderOfMaybe = () => User | null;
`,
      "b.ts": `
export interface Finder {
  find(id: string): User | undefined;
}
export interface PartialFinder {
  find?(id: string): User;
}
`,
    },
    forbidPairs: [
      ["Cells", "CellOrRow"],
      ["MaybeLoader", "LoaderOfMaybe"],
      ["Finder", "PartialFinder"],
    ],
  },
  {
    id: "XT-P35",
    mode: "types",
    category: "type-parameters",
    description: "Type parameters of methods and of the types inside a type, under other names",
    files: {
      "a.ts": `
export interface Collection<T> {
  map<U>(convert: (item: T) => U): Collection<U>;
  group<K extends string>(keyOf: (item: T) => K): Record<K, T[]>;
}
export type Unwrapped<T> = T extends Promise<infer Value> | Array<infer Value> ? Value : T;
`,
      "b.ts": `
export interface Sequence<Item> {
  group<Key extends string>(by: (entry: Item) => Key): Record<Key, Item[]>;
  map<Result>(fn: (entry: Item) => Result): Sequence<Result>;
}
export type Settled<Input> =
  Input extends Array<infer Inner> | Promise<infer Inner> ? Inner : Input;
`,
    },
    expectPairs: [["Unwrapped", "Settled"]],
  },
  {
    id: "XT-P36",
    mode: "types",
    category: "declaration-place",
    description: "The same shape declared for the whole program, in a module, and in a function",
    files: {
      "globals.d.ts": `
export {};
declare global {
  interface AppConfig {
    baseUrl: string;
    retries: number;
    features: string[];
  }
}
`,
      "config.ts": `
export interface RuntimeConfig {
  features: Array<string>;
  retries: number;
  baseUrl: string;
}
export function loadConfig(text: string) {
  interface ParsedConfig {
    baseUrl: string;
    features: string[];
    retries: number;
  }
  return JSON.parse(text) as ParsedConfig;
}
`,
    },
    expectPairs: [
      ["AppConfig", "RuntimeConfig"],
      ["AppConfig", "ParsedConfig"],
    ],
  },

  // -------------------------------------------------------------------
  // types — what a value's type is, and what a condition asks
  // -------------------------------------------------------------------
  {
    id: "XT-N38",
    mode: "types",
    category: "typeof",
    description: "The type of the one constant every module of its kind has",
    files: {
      "button.stories.ts": `
const meta = { component: Button, title: "Forms/Button", args: { kind: "primary" } };
export default meta;
export type ButtonStory = StoryObj<typeof meta>;
`,
      "dialog.stories.ts": `
const meta = { component: Dialog, title: "Overlays/Dialog", parameters: { layout: "centered" } };
export default meta;
export type DialogStory = StoryObj<typeof meta>;
`,
      "sign-in.ts": `
const schema = z.object({ email: z.string(), password: z.string().min(12) });
export type SignInForm = z.infer<typeof schema>;
`,
      "profile.ts": `
const schema = z.object({ name: z.string(), avatar: z.string().url().optional() });
export type ProfileForm = z.infer<typeof schema>;
`,
    },
    forbidPairs: [
      ["ButtonStory", "DialogStory"],
      ["SignInForm", "ProfileForm"],
    ],
  },
  {
    id: "XT-P37",
    mode: "types",
    category: "typeof",
    description: "The type of one schema that was copied, and renamed in the copy",
    files: {
      "server.ts": `
const createUser = z.object({ email: z.string().email(), name: z.string().min(1) });
export type CreateUserBody = z.infer<typeof createUser>;
`,
      "client.ts": `
const userForm = z.object({
  email: z.string().email(),
  name: z.string().min(1),
});
export type CreateUserInput = z.infer<typeof userForm>;
`,
    },
    expectPairs: [["CreateUserBody", "CreateUserInput"]],
  },
  {
    id: "XT-N42",
    mode: "types",
    category: "typeof",
    description: "Schemas of one spelling, made of constants of one name that hold something else",
    files: {
      "address.ts": `
const fields = { street: z.string(), city: z.string(), zip: z.string() };
const schema = z.object(fields).strict();
export type AddressInput = z.infer<typeof schema>;
`,
      "card.ts": `
const fields = { number: z.string(), expires: z.date() };
const schema = z.object(fields).strict();
export type AddressInputs = z.infer<typeof schema>;
`,
    },
    forbidPairs: [["AddressInput", "AddressInputs"]],
  },
  {
    id: "XT-N39",
    mode: "types",
    category: "typeof",
    description: "Markers made of symbols: every symbol is its own",
    files: {
      "markers.ts": `
const unset = Symbol("unset");
export type UnsetMarker = typeof unset;
const skipped = Symbol("skipped");
export type SkipMarker = typeof skipped;
`,
    },
    forbidPairs: [["UnsetMarker", "SkipMarker"]],
  },
  {
    id: "XT-N40",
    mode: "types",
    category: "conditional-type",
    description: "Helpers that infer something else, or give something else back",
    files: {
      "infer.ts": `
export type ReducerPathOf<D> = D extends Endpoint<any, any, infer Path, any> ? Path : never;
export type TagTypesOf<D> = D extends Endpoint<any, infer Tags, any, any> ? Tags : never;
export type StateOf<S> = S extends { state: infer State } ? State : never;

export type AsArray<T> = T extends AsyncIterable<infer Item> ? Item[] : T;
export type ItemOf<T> = T extends AsyncIterable<infer Item> ? Item : T;
`,
      "keys.ts": `
export type OptionalKeys<T extends object> = {
  [K in keyof T]: undefined extends T[K] ? K : never;
}[keyof T];
export type RequiredKeys<T extends object> = {
  [K in keyof T]: undefined extends T[K] ? never : K;
}[keyof T];

export type Mutable<T> = { -readonly [K in keyof T]: T[K] };
export type Flattened<T> = { [K in keyof T]: T[K] };
`,
    },
    forbidPairs: [
      ["ReducerPathOf", "TagTypesOf"],
      ["ReducerPathOf", "StateOf"],
      ["AsArray", "ItemOf"],
      ["OptionalKeys", "RequiredKeys"],
      ["Mutable", "Flattened"],
    ],
  },
  {
    id: "XT-N41",
    mode: "types",
    category: "signature",
    description: "Encoding against decoding: input and output in each other's place",
    files: {
      "codec.ts": `
export type Encode = <S extends Schema>(schema: S, value: Output<S>, options?: Options) => Input<S>;
export type Decode = <S extends Schema>(schema: S, value: Input<S>, options?: Options) => Output<S>;
`,
    },
    forbidPairs: [["Encode", "Decode"]],
  },
  {
    id: "XT-P38",
    mode: "types",
    category: "member-rename",
    description: "Renamed members of one type, one of them optional, that only fit one way",
    files: {
      "a.ts": `
export interface Attachment {
  size: number;
  label: string;
  labelUrl?: string;
}
`,
      "b.ts": `
export interface Enclosure {
  size: number;
  labels?: string;
  caption: string;
}
`,
    },
    expectPairs: [["Attachment", "Enclosure"]],
  },

  // -------------------------------------------------------------------
  // classes — which member is which
  // -------------------------------------------------------------------
  {
    id: "XC-N18",
    mode: "classes",
    category: "member-use",
    description: "Methods that use the two fields in each other's place",
    files: {
      "a.ts": `
export class Landscape {
  constructor(private width: number, private height: number) {}
  ratio(): number {
    return this.width / this.height;
  }
  margin(space: number): number {
    return (space - this.width) / this.height;
  }
}
`,
      "b.ts": `
export class Portrait {
  constructor(private width: number, private height: number) {}
  ratio(): number {
    return this.height / this.width;
  }
  margin(space: number): number {
    return (space - this.height) / this.width;
  }
}
`,
    },
    forbidPairs: [["Landscape", "Portrait"]],
  },
  {
    id: "XC-P21",
    mode: "classes",
    category: "member-use",
    description: "Fields under names that say nothing, told apart by what the methods do with them",
    files: {
      "a.ts": `
export class Mailbox {
  private inbox: string[] = [];
  private outbox: string[] = [];
  receive(item: string): void {
    this.inbox.push(item);
  }
  flip(): void {
    this.outbox = this.inbox;
    this.inbox = [];
  }
  pending(): number {
    return this.outbox.length;
  }
}
`,
      "b.ts": `
export class DoubleBuffer {
  private written: string[] = [];
  private collected: string[] = [];
  receive(value: string): void {
    this.collected.push(value);
  }
  flip(): void {
    this.written = this.collected;
    this.collected = [];
  }
  pending(): number {
    return this.written.length;
  }
}
`,
    },
    expectPairs: [["Mailbox", "DoubleBuffer"]],
  },
  {
    id: "XC-N19",
    mode: "classes",
    category: "member-use",
    description: "The same method around another method of the base class",
    files: {
      "a.ts": `
export class ReadSource extends EventTarget {
  start(listener: Listener): void {
    this.addEventListener("data", listener);
  }
}
`,
      "b.ts": `
export class DoneSource extends EventTarget {
  start(listener: Listener): void {
    this.removeEventListener("data", listener);
  }
}
`,
    },
    forbidPairs: [["ReadSource", "DoneSource"]],
  },
  {
    id: "XC-N20",
    mode: "classes",
    category: "member-types",
    description: "Two results kept apart by a literal that spells the class",
    files: {
      "a.ts": `
export class RejectWithValue<Payload, Meta> {
  private readonly _type!: "RejectWithValue";
  constructor(public readonly payload: Payload, public readonly meta: Meta) {}
}
export class FulfillWithMeta<Payload, Meta> {
  private readonly _type!: "FulfillWithMeta";
  constructor(public readonly payload: Payload, public readonly meta: Meta) {}
}
`,
    },
    forbidPairs: [["RejectWithValue", "FulfillWithMeta"]],
  },
  {
    id: "XC-P22",
    mode: "classes",
    category: "declaration-place",
    description: "A class handed to a decorator call against the plain declaration",
    files: {
      "a.ts": `
export class TimerView {
  private seconds = 0;
  start(limit: number): void {
    if (this.seconds < limit) this.tick(limit);
  }
  tick(limit: number): void {
    this.seconds += 1;
    schedule(() => this.start(limit));
  }
}
`,
      "b.ts": `
export const CounterView = observer(
  class {
    private count = 0;
    start(max: number): void {
      if (this.count < max) this.tick(max);
    }
    tick(max: number): void {
      this.count += 1;
      schedule(() => this.start(max));
    }
  },
);
`,
    },
    expectPairs: [["TimerView", "CounterView"]],
  },
];
