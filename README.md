# @kongyo2/similarity-ts

[![npm version](https://img.shields.io/npm/v/@kongyo2/similarity-ts.svg)](https://www.npmjs.com/package/@kongyo2/similarity-ts)
[![npm downloads](https://img.shields.io/npm/dm/@kongyo2/similarity-ts.svg)](https://www.npmjs.com/package/@kongyo2/similarity-ts)
[![CI](https://github.com/kongyo2/similarity/actions/workflows/ci.yml/badge.svg)](https://github.com/kongyo2/similarity/actions/workflows/ci.yml)
[![node](https://img.shields.io/node/v/@kongyo2/similarity-ts.svg)](https://www.npmjs.com/package/@kongyo2/similarity-ts)
[![license](https://img.shields.io/npm/l/@kongyo2/similarity-ts.svg)](https://github.com/kongyo2/similarity/blob/main/LICENSE)
[![DeepWiki](https://img.shields.io/badge/DeepWiki-kongyo2%2Fsimilarity-blue.svg?logo=data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACwAAAAyCAYAAAAnWDnqAAAAAXNSR0IArs4c6QAAA05JREFUaEPtmUtyEzEQhtWTQyQLHNak2AB7ZnyXZMEjXMGeK/AIi+QuHrMnbChYY7MIh8g01fJoopFb0uhhEqqcbWTp06/uv1saEDv4O3n3dV60RfP947Mm9/SQc0ICFQgzfc4CYZoTPAswgSJCCUJUnAAoRHOAUOcATwbmVLWdGoH//PB8mnKqScAhsD0kYP3j/Yt5LPQe2KvcXmGvRHcDnpxfL2zOYJ1mFwrryWTz0advv1Ut4CJgf5uhDuDj5eUcAUoahrdY/56ebRWeraTjMt/00Sh3UDtjgHtQNHwcRGOC98BJEAEymycmYcWwOprTgcB6VZ5JK5TAJ+fXGLBm3FDAmn6oPPjR4rKCAoJCal2eAiQp2x0vxTPB3ALO2CRkwmDy5WohzBDwSEFKRwPbknEggCPB/imwrycgxX2NzoMCHhPkDwqYMr9tRcP5qNrMZHkVnOjRMWwLCcr8ohBVb1OMjxLwGCvjTikrsBOiA6fNyCrm8V1rP93iVPpwaE+gO0SsWmPiXB+jikdf6SizrT5qKasx5j8ABbHpFTx+vFXp9EnYQmLx02h1QTTrl6eDqxLnGjporxl3NL3agEvXdT0WmEost648sQOYAeJS9Q7bfUVoMGnjo4AZdUMQku50McDcMWcBPvr0SzbTAFDfvJqwLzgxwATnCgnp4wDl6Aa+Ax283gghmj+vj7feE2KBBRMW3FzOpLOADl0Isb5587h/U4gGvkt5v60Z1VLG8BhYjbzRwyQZemwAd6cCR5/XFWLYZRIMpX39AR0tjaGGiGzLVyhse5C9RKC6ai42ppWPKiBagOvaYk8lO7DajerabOZP46Lby5wKjw1HCRx7p9sVMOWGzb/vA1hwiWc6jm3MvQDTogQkiqIhJV0nBQBTU+3okKCFDy9WwferkHjtxib7t3xIUQtHxnIwtx4mpg26/HfwVNVDb4oI9RHmx5WGelRVlrtiw43zboCLaxv46AZeB3IlTkwouebTr1y2NjSpHz68WNFjHvupy3q8TFn3Hos2IAk4Ju5dCo8B3wP7VPr/FGaKiG+T+v+TQqIrOqMTL1VdWV1DdmcbO8KXBz6esmYWYKPwDL5b5FA1a0hwapHiom0r/cKaoqr+27/XcrS5UwSMbQAAAABJRU5ErkJggg==)](https://deepwiki.com/kongyo2/similarity)
![CodeRabbit Pull Request Reviews](https://img.shields.io/coderabbit/prs/github/kongyo2/similarity?utm_source=oss&utm_medium=github&utm_campaign=kongyo2%2Fsimilarity&labelColor=171717&color=FF570A&link=https%3A%2F%2Fcoderabbit.ai&label=CodeRabbit+Reviews)

**Finds duplicated TypeScript, also when the copy was renamed and rewritten.**

`similarity-ts` compares the functions, types and classes of a codebase as
syntax trees and reports the ones that are the same code written twice. A
copy does not have to look like its original: every name can differ, a
`forEach` can be a `for…of`, a guard clause can be the condition around the
rest, an `interface` can be a `type` alias. Code that only looks alike
(another callee, a flipped operator, a different payload type) is told
apart.

- **Four analyses in one run**: whole functions, type shapes, classes, and
  fragments pasted into functions that differ as a whole.
- **Clusters instead of pair lists**: three or more copies of one thing are
  one finding.
- **Nothing to set up**: one `npx` command on Node.js 20 or later. The
  engine is Rust compiled to WebAssembly and ships inside the package.
- **Built for automation**: a JSON report, exit codes for CI, a library
  API, and a Claude Code skill that turns the report into a refactoring
  plan.
- **Measured**: a labeled corpus of 475 pairs, duplicates and lookalikes,
  gates every change to the engine.

A TypeScript-only fork of [mizchi/similarity](https://github.com/mizchi/similarity).

[Quick start](#quick-start) ·
[What it reports](#what-it-reports) ·
[What counts as the same code](#what-counts-as-the-same-code) ·
[Reading the report](#reading-the-report) ·
[Command line](#command-line) ·
[Continuous integration](#continuous-integration) ·
[AI assistants](#refactoring-with-an-ai-assistant) ·
[Library](#library) ·
[Accuracy](#accuracy) ·
[Performance](#performance) ·
[How it works](#how-it-works) ·
[Development](#development) ·
[References](#references)

## Quick start

```bash
npx @kongyo2/similarity-ts .
```

This scans the TypeScript files (`.ts`, `.tsx`, `.mts`, `.cts`) under the
current directory, leaves out what `.gitignore` ignores, and prints a
report. To pin the version, add the package to a project and call it by its
command name:

```bash
npm install --save-dev @kongyo2/similarity-ts
```

```bash
npx similarity-ts src
```

Take two files. `src/orders.ts`:

```ts
export interface Order {
  id: string;
  status: "open" | "paid" | "void";
  amount: number;
}

export function totalOfPaidOrders(orders: Order[]): number {
  let total = 0;
  for (const order of orders) {
    if (order.status !== "paid") continue;
    total += order.amount;
  }
  return total;
}
```

`src/invoices.ts`:

```ts
export type Invoice = {
  amount: number;
  status: "paid" | "void" | "open";
  id: string;
};

export const sumSettledInvoices = (invoices: Invoice[]) => {
  let sum = 0;
  invoices.forEach((invoice) => {
    if (invoice.status === "paid") {
      sum = sum + invoice.amount;
    }
  });
  return sum;
};
```

`npx @kongyo2/similarity-ts src` reports the two functions as the same code
and the two types as the same shape:

```text
Analyzing code similarity...
Files analyzed: 2
Pairs detected: 2
Elapsed: 46 ms

=== Function Similarity ===
┌────────────┬────────────────────────────────────────────────────────┬────────────────────────────────────────────────────────┐
│ Similarity │ Left                                                   │ Right                                                  │
├────────────┼────────────────────────────────────────────────────────┼────────────────────────────────────────────────────────┤
│ 1.000      │ src/invoices.ts:7-15 sumSettledInvoices                │ src/orders.ts:7-14 totalOfPaidOrders                   │
└────────────┴────────────────────────────────────────────────────────┴────────────────────────────────────────────────────────┘
Total pairs: 1

=== Type Similarity ===
┌────────────┬────────────────────────────────────────────────────────┬────────────────────────────────────────────────────────┐
│ Similarity │ Left                                                   │ Right                                                  │
├────────────┼────────────────────────────────────────────────────────┼────────────────────────────────────────────────────────┤
│ 0.974      │ src/invoices.ts:1-5 Invoice                            │ src/orders.ts:1-5 Order                                │
└────────────┴────────────────────────────────────────────────────────┴────────────────────────────────────────────────────────┘
Total pairs: 1

=== Class Similarity ===
No similar pairs found.

=== Overlap Detection ===
No similar pairs found.
```

The functions share no line of text. They are the same loop (`for…of` and
`forEach`), the same test (a `continue` guard on `!==` and a block on
`===`) and the same sum (`+=` and its long form) under other names, so
their canonical trees are identical: 1.000. The types declare the same
members in another order; only their names keep them from 1.000.

## What it reports

| Mode | What is compared | What a finding says |
| --- | --- | --- |
| `functions` | Every function with a body: declarations; arrows and function expressions bound to a name by a variable, by an assignment (`module.exports.load = …`) or through the call they are handed to (`const load = memo(() => {…})`); methods, accessors and constructors; arrow-valued class fields; members of object literals | Two functions are the same code up to renames and rewrites |
| `types` | Interfaces and type aliases | Two declarations describe the same shape |
| `classes` | Class declarations and class expressions | Two classes have the same fields, methods and constructor |
| `overlap` | Fragments inside functions, as written | A piece of code was pasted into functions that differ as a whole |

All four run by default; `--modes` selects. A pair gets a similarity from 0
to 1 and is reported from 0.8 (`--threshold`). Declarations are found
wherever they are: at the top level, in a block, in a function or a
callback, in a `namespace` or in `declare global`. Two kinds are not
compared: those without a body (overload signatures, `declare function`,
`abstract` methods), which have no code behind them, and callbacks that
nothing gives a name to, as in `app.get("/", (req, res) => {…})`.

## What counts as the same code

Before two functions are compared, each is rewritten into a canonical
form. The names a function declares itself (parameters, locals, inner
functions, its own name) are replaced by their position, so a consistent
rename changes nothing, however many identifiers it touches. When one of
the two functions declares more than the other, its names are matched by
what takes whose place: a `const` more at the top of a copy leaves every
variable below it what it was. What its callers know is matched the way
they know it: a parameter by its place, unless its name or its type says
that the copy takes them in another order, and what is taken out of one
(`({ from, to }) => …`) by its key. The names a function does not declare
(imported helpers, globals, properties) are kept: which function is called
is behavior. Then the spellings below are brought onto one shape.

### Functions

| Rewrite | Spellings that compare as equal |
| --- | --- |
| Function forms | `function f() {…}` ⇔ `const f = () => {…}` ⇔ a class method ⇔ an object-literal method ⇔ an arrow-valued class field; an expression body ⇔ a block that returns the expression |
| Callbacks | `function (x) {…}` ⇔ `(x) => {…}`, unless the callback uses its own `this` or `arguments` |
| Promises | `return p.then((v) => {…})` ⇔ `const v = await p; …`, one level of `.then`. A function that returns the chain without being `async` scores just below 1.000 |
| Iteration | `xs.forEach((x) => {…})` ⇔ `for (const x of xs) {…}` ⇔ `for (let i = 0; i < xs.length; i++) { const x = xs[i]; … }` ⇔ the same loop reading `xs[i]` in place; `return` in the callback ⇔ `continue` in the loop |
| Loop statements | `for (init; test; step) {…}` ⇔ `init; while (test) {…; step}`; `do {…} while (c)` ⇔ `while (true) {…; if (!c) break;}`; `for (; c; )` ⇔ `while (c)` |
| Collecting loops | a loop that pushes every element, or every element that passes a test, into an array ⇔ `xs.map(…)` / `xs.filter(…)` |
| Branches | `return c ? a : b` ⇔ `if (c) { return a } else { return b }` ⇔ `if (c) { return a } return b`; `const x = c ? a : b` ⇔ `let x; if (c) { x = a } else { x = b }` |
| Negation | `if (!c) { A } else { B }` ⇔ `if (c) { B } else { A }`; a `!==` test ⇔ the flipped `===` test; `!(a && b)` ⇔ `!a \|\| !b` |
| Guard clauses | `if (!x) return; rest` ⇔ `if (x) { rest }` at the end of a function; `if (!x) continue; rest` ⇔ `if (x) { rest }` in a loop; guards in a row ⇔ nested conditions ⇔ one `&&` condition; guards with the same outcome ⇔ one `\|\|` condition |
| Single exit | a result variable assigned in every branch and returned at the end ⇔ every branch returning; a default overwritten under a condition ⇔ the conditional return |
| `switch` | cases that each end in a jump ⇔ an `if`/`else if` chain ⇔ a ladder of guards, with the cases in any order |
| Booleans | `if (a < b) return true; return false;` ⇔ `return a < b`; `c ? true : false` ⇔ `Boolean(c)` ⇔ `!!c`; `c ? false : true` ⇔ `!c` |
| Statements as expressions | `ready && start()` ⇔ `if (ready) start()`; `c ? f() : g()` as a statement ⇔ `if`/`else`; `x \|\|= v` ⇔ `x = x \|\| v` ⇔ `if (!x) x = v`, and the `&&=` and `??=` forms |
| Conditions | `xs.length > 0` ⇔ `xs.length !== 0` ⇔ `xs.length`; `xs.length === 0` ⇔ `!xs.length`; `xs.indexOf(x) !== -1` ⇔ `xs.includes(x)`; `typeof x === "undefined"` ⇔ `x === undefined` for an `x` the function declares; `limit > n` ⇔ `n < limit`; `0 === n` ⇔ `n === 0` |
| Null and defaults | `x ? x : y` ⇔ `x \|\| y`; `x == null ? d : x` ⇔ `x ?? d`; `x === null \|\| x === undefined` ⇔ `x == null` ⇔ `x == undefined`; `void 0` ⇔ `undefined` |
| Operators and builtins | `` `Hello ${name}` `` ⇔ `"Hello " + name`; `total += n` ⇔ `total = total + n`; `i++` ⇔ `i += 1` as a statement; `Math.pow(a, b)` ⇔ `a ** b`; `Number.parseInt` ⇔ `parseInt`; `Object.prototype.hasOwnProperty.call(o, k)` ⇔ `Object.hasOwn(o, k)`; `xs[xs.length - 1]` ⇔ `xs.at(-1)` |
| Objects | `Object.assign({}, a, b)` ⇔ `{ ...a, ...b }`; `{ "key": v }` ⇔ `{ key: v }`; `const { a, b } = obj` ⇔ `const a = obj.a; const b = obj.b;` |
| Declarations | `let a = 1, b = 2` ⇔ two declarations; a `let` that is never assigned again ⇔ `const`; `let x; x = v;` ⇔ `const x = v`; a computation over locals kept in a variable ⇔ the computation in place; independent `const` declarations in any order |
| Blocks and returns | a braced body ⇔ the same statement without braces; `else { if … }` ⇔ `else if`; `const r = value; return r;` ⇔ `return value`; `return undefined` ⇔ `return` |
| Constructors | `constructor(private readonly repo: Repo) {}` ⇔ `constructor(repo: Repo) { this.repo = repo; }` |

These are the rewrites that lint autofixes and reviewers treat as style,
and they come with the caveats of those autofixes: a getter that notices
an extra read, `NaN` in an array searched with `indexOf`, a list that is
changed while it is looped over.

JSX is compared as structure: elements, attributes and children are nodes
like any other, so two components pair when their markup does.

### Types

| Rewrite | Spellings that compare as equal |
| --- | --- |
| Declaration kind | an `interface` ⇔ a `type` alias with the same members (`--no-allow-cross-kind` turns this off) |
| Members | the same members in any order; members under other names when their types line up |
| Type spellings | `Array<T>` ⇔ `T[]`; `ReadonlyArray<T>` ⇔ `readonly T[]`; `x?: T` ⇔ `x: T \| undefined`; `run(x: T): R` ⇔ `run: (x: T) => R`; a union or an intersection in any order; `[from: Date]` ⇔ `[Date]`; `'a'` ⇔ `"a"` |
| Type parameters | under other names, also those of a method, a mapped type or an `infer` |
| Types of values | `typeof userSchema` ⇔ `typeof accountSchema` when both constants hold the same value, written with the same types, as in the `z.infer<typeof …>` of a copied schema |
| Aliases of a shape | `type F = (a: A) => R` ⇔ `interface F { (a: A): R }`; `Record<string, V>` ⇔ `{ [key: string]: V }`; `Base & { … }` ⇔ an interface that extends `Base` |

### Classes

| Rewrite | Spellings that compare as equal |
| --- | --- |
| Members | fields and methods in any order |
| Names | private fields under other names, matched by the methods that use them; class type parameters under other names (`ItemList<T> extends Collection<T>` ⇔ `EntryList<U> extends Collection<U>`); methods under other names when their bodies are the same code |
| Constructors | parameter properties ⇔ fields assigned in the constructor |

### What stays different

A rewrite that changes what the code does is not canonicalized away. Two
functions that are the same except for one of these do not compare as
equal:

| Difference | Examples |
| --- | --- |
| A builtin | `.map` and `.filter`, `Math.max` and `Math.min` |
| A callee the function does not declare | `sendEmail(…)` and `sendSms(…)` |
| An operator | `*` and `/`, `&&` and `\|\|`, `<` and `<=`, `??` and `\|\|`, `&&=` and `\|\|=`, `== null` and `=== null` |
| The order of operands | `a - b` and `b - a`, `n < limit` and `limit < n`, `move(from, to)` and `move(to, from)` |
| A condition | `if (ready) { start(); }` and `if (!ready) { start(); }` |
| A variable or a property | `return total` and `return fee`, `invoice.paid` and `invoice.due`; `open(from); close(to)` and `open(to); close(from)`; an ascending and a descending order |
| A boundary | `.at(-1)` and `.at(0)`, `.slice(0, n)` and `.slice(n)`, `xs.length > 0` and `xs.length > 1`, `includes(x)` and `indexOf(x) > 0` |
| Optionality | `a?.b` and `a.b`; `typeof x === "undefined"` and `x === undefined` for a global `x` |
| The loop | `for…of` and `for…in`; `while` and `do…while`; an added `break`; a `return` in a `forEach` callback and a `return` in a loop; a loop that reads `xs[i]` and one that writes it |
| The order of effects | statements that share data, in another order; a default computed up front and one computed only when needed; a guard and a condition that is followed by more statements |
| The call contract | `async` and sync; a generator and a plain function; `then(onFulfilled)` and `then(onFulfilled, onRejected)` |
| String building | `trail + seg` and `seg + trail`; `` `${a}${b}` `` and numeric `a + b` |
| Fall-through and mutation | `switch` cases that fall through and cases that break; `Object.assign(target, …)` and `Object.assign({}, …)` |

A sync function still pairs with its `async` twin when it visibly returns
a promise: a `Promise<…>` return type, a returned `Promise.resolve(…)`, or
the `.then` chain the other one awaits.

How far below 1.000 such a pair lands depends on how much else the two
functions share. These rules keep the most telling differences out of a
default report, the first two whatever the size of the functions:

- **A substitution caps the score at 0.75.** When each function uses
  something the other does not use at all (a free name such as a callee or
  a builtin method, an operator, an index passed to `at` or `slice`, the
  direction of a string fold), or applies `-`, `/`, `<` and their kin to
  the same operands in another way (the other way round, or `<=` for `<`),
  the pair scores at most 0.75, and less the more such places there are.
- **A different loop or call contract caps it at 0.72**: another kind of
  loop, a `break` or `continue` only one side has, `async` against sync, a
  generator against a plain function.
- **One thing in the place of another caps it by its share.** Both
  functions may use both and still not do the same: one of three calls of
  `begin` is a call of `commit`, two arguments change places, `total` is
  returned where `fee` was, a condition is turned around. (A statement or
  a property that is elsewhere in the same list has only moved.) That caps
  the score at 0.75 too, until the function is so large that it is a detail:
  with more than 80 names and operators to one such place the cap rises,
  and at 100 it is 0.8.
- **Dependent statements in another order cost 15%.**

Everything else is priced by the size of the difference. Something only
one of the two functions has, such as an added call or an added `?.`, is
not a substitution but a copy that grew (see below). Neither is another
key by which a function takes its own parameter apart, `{ onOpen }` for
`{ onClose }`: that is a name its callers chose (two keys that both
functions have, each used as the other, are another matter). So 1.000 says
the canonical trees are identical; a pair below it deserves a look at what
differs before the two are merged.

In type and class mode a difference is priced by the member it is in:

| Mode | Counts as a difference |
| --- | --- |
| `types` | a different payload (`Promise<ShopUser>` and `Promise<ShopOrder>`); swapped type arguments (`Map<K, V>` and `Map<V, K>`); an index signature against a concrete member; another `extends` clause, type arguments included (`Box<string>` and `Box<number>`); the same generic under another qualifier (`React.ComponentType<P>` and `Preact.ComponentType<P>`); a list of either type and one or a list (`(A \| B)[]` and `A \| B[]`); a conditional type on another condition; the type of a constant that holds another value; the `kind` literal of a discriminated-union variant; an optional member against a required one |
| `classes` | another base class, or a base class only one side has; an `implements` clause only one side has; a static member against its instance namesake; an optional member against a required one; constructors that store the same parameters in different fields; a constructor that does more than store its parameters; methods that use two fields in each other's place (`width / height` and `height / width`) |

Shapes too small to be evidence do not pair on structure alone: two types
of one or two members that share nothing but primitive types
(`{ x: number; y: number }` and `{ width: number; height: number }`), or
two classes with a single field. Two aliases of a single type
(`type GLsizei = number`) pair only when they are also named alike.

### Copies that differ in data, copies that grew

Two kinds of near-duplicates are reported on purpose:

- **Twins that differ only in data literals**: a table name, a status
  code, a message. Parameterizing the literal is the refactoring.
- **A copy that does one thing more**: the same statements with one added,
  or wrapped in an `if (enabled) { … }` or a `try { … }` the original
  lacks. It stays next to its original at a score below 1.000.

### Not unified

Some rewrites that keep behavior are compared as written, and pairs like
these score low:

- an accumulating loop and `reduce`
- `.then(…).catch(…)` and `try`/`await`; a chain of several `.then` calls
  and a sequence of `await`s
- a loop over `Object.keys` and a loop over `Object.entries`
- `x == null ? undefined : x.y` and `x?.y`
- a name taken from a namespace and the same name imported on its own
  (`React.useState` and `useState`, `React.ReactNode` and `ReactNode`)

## Reading the report

The report starts with a summary and has one section per mode. Three or
more copies of one declaration are listed once, as a **cluster**, instead
of as every pair among them; the pairs that belong to no cluster follow in
a table. Here three files each hold a copy of a `dispose` function, and
three request handlers that differ as a whole start with the same two
statements:

```text
=== Function Similarity ===
Cluster 1: 3 functions, 3 pairwise matches, similarity 1.000
  src/orders.ts:12-16 dispose
  src/reports.ts:10-14 dispose
  src/users.ts:10-14 dispose

Total pairs: 3 (3 in 1 cluster, 0 standalone)

=== Overlap Detection ===
Cluster 1: 3 fragments (VariableDeclaration, 8 nodes), 3 pairwise matches, similarity 1.000
  src/orders.ts:2-2 cancelOrder
  src/reports.ts:2-2 exportReport
  src/users.ts:2-2 createUser

Cluster 2: 3 fragments (IfStatement, 16 nodes), 3 pairwise matches, similarity 1.000
  src/orders.ts:3-5 cancelOrder
  src/reports.ts:3-5 exportReport
  src/users.ts:3-5 createUser

Cluster 3: 3 fragments (FunctionDeclaration, 22 nodes), 3 pairwise matches, similarity 1.000
  src/orders.ts:12-16 dispose
  src/reports.ts:10-14 dispose
  src/users.ts:10-14 dispose

Total pairs: 9 (9 in 3 clusters, 0 standalone)
```

- **A location** is `path:startLine-endLine name`. The name is the path to
  the declaration: a member under its class or object (`Repo.save`,
  `Repo.constructor`, `handlers.onSave`), a declaration in a namespace
  under the namespace (`Legacy.Options`, `Legacy.Repo.save`), a function
  that is assigned under what it is assigned to (`exports.load`). In the
  overlap section the lines are those of the fragment and the name is the
  function that holds it.
- **A cluster** is connected through reported pairs, so two of its members
  need not be a reported pair themselves. The number of pairwise matches
  against the number of members shows how tightly the group holds
  together; when the pairs score differently, the heading gives the range
  and the average.
- **An overlap fragment** comes with its size in syntax nodes and the kind
  of its root (`IfStatement`, `VariableDeclaration`, …). Fragments are
  compared as written, without renaming: this mode finds pasted code, the
  other three find rewritten code. A small function that was copied whole
  is a fragment too, and appears in both sections.
- **A function score** of 1.000 says the canonical trees are identical.
  Below that, the score is the share of the larger tree that an edit
  script leaves alone, lowered for short functions, where a few shared
  nodes say little.
- **A type or class score** is 85% structure and 15% naming, so identical
  shapes under unrelated names score a little below 1.000.

The same input gives the same report: it does not depend on the order in
which the paths are given or on the machine.

### JSON

`--format json` prints the report as data. Paths are absolute; the pairs
of every mode are in `results`, most similar first, and again per mode in
`byMode`:

```jsonc
{
  "analyzedFiles": ["/project/src/invoices.ts", "/project/src/orders.ts"],
  "skippedFiles": [],
  "warnings": [],
  "results": [
    {
      "mode": "functions",
      "similarity": 1,
      "left": {
        "filePath": "/project/src/invoices.ts",
        "startLine": 7,
        "endLine": 15,
        "symbolName": "sumSettledInvoices",
        "kind": "arrow"
      },
      "right": {
        "filePath": "/project/src/orders.ts",
        "startLine": 7,
        "endLine": 14,
        "symbolName": "totalOfPaidOrders",
        "kind": "function"
      },
      "details": { "impact": 8 }
    }
    // …
  ],
  "byMode": { "functions": [/* … */], "types": [/* … */], "classes": [], "overlap": [] },
  "stats": { "fileCount": 2, "pairCount": 2, "clusterCount": 0, "elapsedMs": 27 },
  "clusters": []
}
```

| Field | Content |
| --- | --- |
| `results`, `byMode` | Every pair: `mode`, `similarity`, `left` and `right` (`filePath`, `startLine`, `endLine`, `symbolName`, `kind`), and `details` |
| `details` | Functions: `impact`, the line count of the smaller function. Types and classes: `structuralSimilarity` and `namingSimilarity`. Overlap: `nodeCount` and `nodeType` of the fragment |
| `kind` | `function`, `method`, `arrow` or `constructor`; `interface`, `type` or `typeLiteral`; `class`; `token-window` for an overlap fragment |
| `clusters` | Groups of three or more members: `mode`, `members` (locations in path and line order), `pairCount`, `minSimilarity`, `maxSimilarity`, `averageSimilarity`, and for overlap clusters `fragment` (`nodeCount`, `nodeType`) |
| `analyzedFiles`, `skippedFiles`, `warnings` | What was read, what was left out, and why |
| `stats` | `fileCount`, `pairCount`, `clusterCount`, `elapsedMs` |

## Command line

```text
similarity-ts [options] <paths...>
```

`<paths...>` are the files and directories to analyze.

### Options

| Option | Default | Description |
| --- | --- | --- |
| `--modes <list>` | `functions,types,classes,overlap` | The analyses to run, separated by commas |
| `-t, --threshold <number>` | `0.8` | Lowest similarity that is reported, from 0 to 1, in every mode |
| `--same-file-only` | off | Report only pairs within one file |
| `--cross-file-only` | off | Report only pairs across two files |
| `--extensions <list>` | `ts,tsx,mts,cts` | Extensions of the files to scan |
| `--exclude <pattern>` | none | Leave out what a gitignore-style pattern matches; repeatable |
| `--min-lines <number>` | `3` | Function mode: functions of fewer lines are not compared |
| `--min-tokens <number>` | none | Function mode: functions of fewer syntax nodes are not compared. Replaces `--min-lines`; about 50 suits noisy code |
| `--no-size-penalty` | off | Function mode: do not lower the scores of short functions |
| `--types-only <kind>` | `all` | Type mode: compare only `interface` declarations or only `type` aliases |
| `--no-allow-cross-kind` | off | Type mode: do not pair an interface with a type alias |
| `--type-literals` | off | Type mode: also compare anonymous object types written inline |
| `--overlap-min-window <number>` | `8` | Overlap mode: smallest fragment, in syntax nodes |
| `--overlap-max-window <number>` | `30` | Overlap mode: largest fragment, in syntax nodes (at most 1000) |
| `--overlap-size-tolerance <number>` | `0.2` | Overlap mode: how far the sizes of two matching fragments may differ, from 0 to 1 |
| `--format <pretty\|json>` | `pretty` | Report format |
| `--output <path>` | none | Write the report to a file instead of printing it; parent directories are created |
| `--fail-on-duplicates` | off | Exit with status 1 when any pair is reported |
| `--fail-on-warnings` | off | Exit with status 1 when the analysis emits a warning |

A threshold below 0.75 lets the lookalikes of
[What stays different](#what-stays-different) into the report: their
scores are capped just under the default, not at zero.

### Exit status

| Status | When |
| --- | --- |
| `0` | The analysis ran, whether or not it reported pairs |
| `1` | The arguments are invalid; or no file was analyzed and there are warnings (a path that does not exist, say); or `--fail-on-duplicates` is set and a pair was reported; or `--fail-on-warnings` is set and there is a warning |

The report goes to standard output. Warnings are part of it and are also
written to standard error, where errors go.

### Which files are scanned

Directories are walked for files with the given extensions. Left out are:

- what `--exclude` matches;
- what the `.gitignore` files from the repository root down to the file
  ignore, with git's precedence;
- `node_modules`, `dist` and `coverage` at any depth;
- entries whose name starts with a dot. Symbolic links are not followed.

A path named on the command line is scanned whatever it is called
(`similarity-ts dist`), but not against `.gitignore` or `--exclude`. A
file that cannot be read or parsed, or that is nested too deeply to
analyze, is skipped with a warning and listed in `skippedFiles`; the rest
is analyzed without it.

### Ignoring a declaration

A comment that contains `similarity-ignore`, directly above a declaration,
keeps it out of every mode:

```ts
// similarity-ignore
export function legacyTotal(orders: Order[]): number {
  // …
}
```

A line comment, a block comment and a JSDoc block all work. The comment
also covers what the declaration holds: the members of a class or object
literal, the functions declared inside a function or namespace.

## Continuous integration

`--fail-on-duplicates` turns the report into a gate. Install the package as
a development dependency so the version is fixed, and add a step:

```yaml
- name: Check for duplicated code
  run: npx similarity-ts src --modes functions,types,classes --fail-on-duplicates
```

The step fails when any pair of the selected modes is reported, so select
the modes and the threshold the team treats as an error. Mark duplicates
that are meant to stay with `// similarity-ignore`, and leave generated
code out with `--exclude "**/*.generated.ts"`. To keep a report with the
build instead of failing it:

```bash
npx similarity-ts src --format json --output reports/similarity.json
```

## Refactoring with an AI assistant

Give a coding assistant this prompt:

```text
Run `npx @kongyo2/similarity-ts .` to detect semantic code similarities.
Execute this command, analyze the duplicate code patterns, and create a refactoring plan.
```

For Claude Code, copy
[`.claude/skills/check-similarity-ts`](.claude/skills/check-similarity-ts/SKILL.md)
into the `.claude/skills/` directory of your project. The skill runs the
analyzer on TypeScript files, reads the clusters and pairs, and proposes
one refactoring for each: a shared function for a cluster of copies, a
parameter for twins that differ in a literal, a helper for a pasted
fragment.

## Library

The package is also an ES module for Node.js 20 or later:

```ts
import { analyzeProject, formatPrettyReport } from "@kongyo2/similarity-ts";

const report = await analyzeProject({
  paths: ["src"],
  cwd: process.cwd(),
  modes: ["functions", "types"],
  threshold: 0.85,
  exclude: ["**/*.generated.ts"],
});

for (const cluster of report.clusters) {
  console.log(cluster.mode, cluster.members.map((member) => member.symbolName));
}
console.log(formatPrettyReport(report, process.cwd(), ["functions", "types"]));
```

| Export | What it is |
| --- | --- |
| `analyzeProject(options)` | Runs the analysis and resolves to the report that `--format json` prints. Only `paths` is required; `cwd` defaults to the working directory. An invalid option throws an `Error` |
| `resolveAnalyzeOptions(options)` | Validates options and fills in the defaults |
| `formatPrettyReport(report, cwd, modes, { color })` | The text report; plain unless `color` is `true` |
| `formatJsonReport(report)` | The JSON report |
| `DEFAULT_THRESHOLD`, `DEFAULT_MODES`, `DEFAULT_EXTENSIONS`, `DEFAULT_EXCLUDES`, `DEFAULT_MIN_LINES`, `DEFAULT_OVERLAP_MIN_WINDOW`, `DEFAULT_OVERLAP_MAX_WINDOW`, `DEFAULT_OVERLAP_SIZE_TOLERANCE`, `MAX_OVERLAP_WINDOW`, `ANALYZER_MODES`, `TYPE_FILTERS` | The defaults and the accepted values |

The options are those of the command line in camel case: `modes`,
`threshold`, `minLines`, `minTokens`, `noSizePenalty`, `sameFileOnly`,
`crossFileOnly`, `extensions`, `exclude`, `typesOnly`, `allowCrossKind`,
`includeTypeLiterals`, `overlapMinWindow`, `overlapMaxWindow` and
`overlapSizeTolerance`. The types of the options and of the report
(`AnalyzeProjectOptions`, `AnalyzeReport`, `SimilarityPair`,
`SimilarityCluster`, …) are exported too.

## Accuracy

The engine is held to a labeled corpus in [`bench/`](bench): 475 pairs of
declarations, each labeled as a duplicate that a refactoring plan must see
(275) or as a lookalike it must not flag (200). At the default settings
every pair is classified correctly:

| Mode | Labeled pairs | Classified correctly |
| --- | ---: | ---: |
| `functions` | 296 | 296 |
| `types` | 130 | 130 |
| `classes` | 49 | 49 |

`npm run bench:accuracy` prints the report that is kept in
[`docs/accuracy-benchmark.md`](docs/accuracy-benchmark.md), and the test
suite fails when a pair is mislabeled or when a label names something the
report does not.

The corpus is a regression gate, not a sample of real code. It pins the
rewrites and the lookalikes listed above, so a full score says that
nothing the engine is known to handle has broken; it does not estimate
precision or recall on another codebase. Overlap mode is not part of the
corpus and is covered by unit tests.

For function mode there is a second measure, on code nobody wrote for it.
`npm run bench:mutation -- <directories>` takes functions of 5 to 60 lines
out of a codebase, changes one thing in each, and compares the original
with the changed one. A *twin* has another name, operator, variable or
order of arguments in one place, or does with either of two parameters
what the original does with the other: it does something else and should
not be reported. A *copy* has a statement or a parameter more, or its
parameters in another order: it is what the report is for. On the sources
of 21 npm packages (the changelog lists them, and what they had a say in):

| Made from real functions | Pairs | Reported |
| --- | ---: | ---: |
| Twins | 11,418 | 0.5% |
| Copies of functions of 10 to 60 lines | 4,217 | 97.1% |
| Copies of functions of 5 to 9 lines | 1,755 | 70.5% |

In a function of three statements one more is a quarter of it, which is
where the copies that are not reported come from.

What each release changed, on the corpus and on real codebases, is in the
[changelog](CHANGELOG.md).

## Performance

A default run, all four modes, over the sources that these packages
publish to npm:

| Sources | Files | Time |
| --- | ---: | ---: |
| `rxjs@7.8.2`, `src` | 251 | 0.4 s |
| `@reduxjs/toolkit@2.16.0`, `src` | 107 | 0.8 s |
| `zod@4.6.7`, `src` | 332 | 28 s |
| `effect@4.2.1`, `src` | 904 | 65 s |

Measured on a shared 4-core 2.8 GHz Xeon with Node.js 22, without the
start of the Node.js process. The time follows the number and
the size of the declarations rather than the number of files: every mode
compares candidates pairwise, after bounds and indexes have ruled out
most of them. What is left in function mode, the pairs that are about to
be reported, are laid over each other node by node; many near-identical
functions of a hundred lines, like the fifty locales of `zod`, are what
takes the longest. On a large codebase run the modes you need and exclude
generated code.

## How it works

1. **Parse.** Each file is parsed once with [oxc](https://oxc.rs), and one
   walk over the tree finds the functions, types and classes of all modes,
   wherever the grammar lets them be.
2. **Canonicalize.** A function becomes a tree in which the names it
   declares are positions and the spellings listed above have one shape.
   A function with a collecting loop keeps a second tree in which the
   loop stays a loop; a pair is scored on whichever trees are closest, so
   the copy of such a loop with one more statement stays next to it.
3. **Measure.** The distance δ between two trees is the cheapest edit
   script: two nodes are matched by renaming one into the other and
   aligning their children in order, a child without a partner is deleted
   or inserted with its subtree, and a run of statements may match the
   statements an `if` or a `try` holds on the other side at the price of
   the wrapper. Deleting or inserting a node costs 1. Replacing a name
   costs 0.3, an operator or a literal 0.6, a node by one of another kind
   0.9, and one builtin method by another nearly as much as deleting and
   inserting it.
4. **Match the names.** The distance says how much two trees differ, not in
   what. When two functions do not declare the same locals, their trees are
   laid over each other with all locals alike, along the cheapest edit
   script between them ([APTED](https://crates.io/crates/apted)), and each
   local is matched with the one it shares the most places with, as long as
   that leaves their callers the parameters and keys they know. The trees
   in the same names, laid over each other again, then say what stands in
   the place of what. A script keeps to the order of the nodes; statements,
   properties and operands that have changed places are laid over
   themselves.
5. **Score.** The similarity is TSED: `max(1 − δ / MaxNodes(G1, G2), 0)`.
   It is lowered for short functions, capped for substituted atoms,
   replaced names and different contracts, and discounted for dependent
   statements in another order (see
   [What stays different](#what-stays-different)).
6. **Types and classes** are compared member by member: by name first,
   then the members that are left by the pairing that fits best as a
   whole. The type of a member is a syntax tree too, brought onto one
   spelling and compared part by part, each part weighted by its size.
   Class methods carry a fingerprint of their canonical body, so equal
   signatures do not hide different bodies and other names do not hide
   equal ones, and what a method does with which field tells the fields
   apart.
7. **Overlap** hashes every subtree of every function as written and
   answers from an index over all functions which fragments of 8 to 30
   nodes two functions share.
8. **Cluster.** In each mode the reported pairs are grouped into their
   connected components; those of three or more members are the clusters.

## Development

The package runs on Node.js 20 and later. Working on it takes Node.js
22.18 or later, Rust (stable) with the `wasm32-unknown-unknown` target,
and [wasm-pack](https://rustwasm.github.io/wasm-pack/).

```bash
npm ci
```

```bash
npm run build:wasm
```

```bash
npm test
```

`npm run build:wasm` compiles the engine into `dist/wasm`, where the tests
and the command line load it from. `npm test` includes the accuracy gate.

| Command | What it does |
| --- | --- |
| `npm run dev -- <paths>` | Runs the command line from source |
| `npm run lint`, `npm run typecheck` | ESLint and `tsc --noEmit` |
| `cargo test --manifest-path native/Cargo.toml --workspace` | The unit tests of the engine |
| `npm run bench:accuracy:report` | Rewrites `docs/accuracy-benchmark.md` |
| `npm run bench:mutation -- <directories>` | Makes twins and copies out of the functions there and prints which are reported; `--wrong` lists the others |
| `npm pack`, then `npm run test:package -- <tarball>` | Installs the tarball into an empty project and uses it the way a user gets it |

CI runs the linters, the type check, both test suites and the package
check, and `cargo fmt --check` and `cargo clippy` with warnings as errors.

| Path | Content |
| --- | --- |
| `native/similarity-core-fork` | The engine: parsing, canonicalization, and the function, type, class and overlap comparisons |
| `native/similarity-core-ts`, `native/similarity-wasm` | The JSON boundary and its WebAssembly exports |
| `src` | The command line, the library, file discovery, clusters and report formatting |
| `bench` | The labeled accuracy corpus |
| `tests` | The test suite; `tests/accuracy-benchmark.test.ts` is the accuracy gate |
| `.claude/skills/check-similarity-ts` | The Claude Code skill |

## References

The function score is **TSED**, Tree Similarity of Edit Distance: two
fragments are parsed into syntax trees, the edit distance δ between the
trees is computed, and the result is normalized by the size of the larger
tree, `max(1 − δ / MaxNodes(G1, G2), 0)`. The papers that define TSED
compute δ with APTED, an algorithm for the general tree edit distance, in
which a deleted node hands its children to its parent. This project
computes a top-down distance instead, in which a node is matched with a
node at its own depth (with the one exception for statements inside an
`if` or a `try`), and adds the canonical form, the caps and the size
adjustment described above. APTED takes part in another place: the edit
script it gives next to the distance tells which local of one function is
which of the other, and what is replaced by what. What has moved is looked
for the way GumTree does, by what two nodes have in common. That copies
are the same up to a systematic substitution of names goes back to Baker's
`dup`.

Song et al. find that the weights of the three edit operations influence
the metric and note that the best setting may differ between languages.
The weights used here (rename 0.3, delete 1.0, insert 1.0) are calibrated
on the labeled corpus: every setting in rename 0.2–0.4 × delete and insert
0.8–1.0 classifies all 475 pairs correctly.

Which rewrites keep behavior, and which lookalikes do not, follows the
catalogues of the work on the robustness of clone and plagiarism detectors
listed below, and the autofixes of lint rules (`no-else-return`,
`prefer-const`, `one-var`, `no-unneeded-ternary`, `prefer-includes`,
`prefer-for-of`, `logical-assignment-operators`, `prefer-function-type`).
Ebrahim and Joy measure what TSED makes of such rewrites without a
canonical form: its AUROC falls from 0.98 for copies that differ in layout
to 0.61 and 0.60 for copies with rewritten control structures and
decision logic.

- Yewei Song, Cedric Lothritz, Daniel Tang, Tegawendé F. Bissyandé, and
  Jacques Klein. 2024. *Revisiting Code Similarity Evaluation with
  Abstract Syntax Tree Edit Distance.* In Proceedings of the 62nd Annual
  Meeting of the Association for Computational Linguistics (Volume 2:
  Short Papers). TSED for programming languages, and the influence of its
  operation weights.
  [ACL Anthology 2024.acl-short.3](https://aclanthology.org/2024.acl-short.3/)
  · [arXiv:2404.08817](https://arxiv.org/abs/2404.08817)
- Yewei Song, Saad Ezzini, Xunzhu Tang, Cedric Lothritz, Jacques Klein,
  Tegawendé Bissyandé, Andrey Boytsov, Ulrick Ble, and Anne Goujon. 2024.
  *Enhancing Text-to-SQL Translation for Financial System Design.* In
  ICSE-SEIP '24. The paper that introduced TSED, for SQL queries.
  [arXiv:2312.14725](https://arxiv.org/abs/2312.14725)
- Mateusz Pawlik and Nikolaus Augsten. 2015. *Efficient Computation of
  the Tree Edit Distance.* ACM Transactions on Database Systems 40(1), and
  2016. *Tree edit distance: Robust and memory-efficient.* Information
  Systems 56. The APTED algorithms.
- Jean-Rémy Falleri, Floréal Morandat, Xavier Blanc, Matias Martinez, and
  Martin Monperrus. 2014. *Fine-grained and Accurate Source Code
  Differencing.* In ASE '14. GumTree: edit scripts for syntax trees in
  which nodes move.
  [doi:10.1145/2642937.2642982](https://doi.org/10.1145/2642937.2642982)
- Brenda S. Baker. 1995. *On Finding Duplication and Near-Duplication in
  Large Software Systems.* In Proceedings of the 2nd Working Conference on
  Reverse Engineering. Code that is the same except for a systematic
  substitution of one set of names for another.
  [doi:10.1109/WCRE.1995.514697](https://doi.org/10.1109/WCRE.1995.514697)
- Chanchal K. Roy and James R. Cordy. 2009. *A Mutation/Injection-Based
  Automatic Framework for Evaluating Code Clone Detection Tools.* In ICST
  Workshops. Measuring a detector on edited copies, as the mutation
  benchmark does.
  [doi:10.1109/ICSTW.2009.18](https://doi.org/10.1109/ICSTW.2009.18)
- Zhiwei Xu, Weixian Deng, Xuyang Liu, Xiaolin Peng, Jiabao Gao, Tian
  Qiu, Hai Wan, and Xibin Zhao. 2026. *Characterizing Robustness in
  Semantic Code Clone Detection.* SCT, 51 behavior-preserving operators
  organized by code level, target and kind of edit.
  [arXiv:2606.25272](https://arxiv.org/abs/2606.25272)
- Weiwei Zhang, Shengjian Guo, Hongyu Zhang, Yulei Sui, Yinxing Xue, and
  Yun Xu. 2023. *Challenging Machine Learning-Based Clone Detectors via
  Semantic-Preserving Code Transformations.* IEEE Transactions on
  Software Engineering 49(5). CloneGen and its 15 transformation
  operators.
  [arXiv:2111.10793](https://arxiv.org/abs/2111.10793)
- Robin Maisch, Larissa Schmid, Timur Sağlam, and Nils Niehues. 2026.
  *Same Same But Different: Preventing Refactoring Attacks on Software
  Plagiarism Detection.* In Proceedings of the 48th International
  Conference on Software Engineering (ICSE '26). Normalizing programs
  against the refactorings an obfuscator applies.
  [arXiv:2510.25057](https://arxiv.org/abs/2510.25057)
- Fahad Ebrahim and Mike Joy. 2026. *Can Code Evaluation Metrics Detect
  Code Plagiarism?* TSED and four other metrics across six levels of
  program modification.
  [arXiv:2604.25778](https://arxiv.org/abs/2604.25778)
- Ashish Hooda, Mihai Christodorescu, Chuangang Ren, Aaron Wilson,
  Kassem Fawaz, and Somesh Jha. 2025. *Auto-SPT: Automating Semantic
  Preserving Transformations for Code.* Generated transformations, and
  why their diversity matters to a detector.
  [arXiv:2512.06042](https://arxiv.org/abs/2512.06042)

## License

[MIT](LICENSE)
