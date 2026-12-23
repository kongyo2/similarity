//! Canonicalization tests: which spellings convert to the same tree.

use std::rc::Rc;

use super::{parse_and_convert_to_tree, parse_and_convert_to_tree_canonical};
use crate::tree::TreeNode;
use crate::tree_distance::{compute_edit_distance, EditCosts};

fn canonical_tree(source: &str) -> Rc<TreeNode> {
    parse_and_convert_to_tree_canonical("test.ts", source).expect("source must parse")
}

fn structural_options() -> EditCosts {
    EditCosts { rename_cost: 0.3, delete_cost: 1.0, insert_cost: 1.0 }
}

fn assert_canonically_equal(source1: &str, source2: &str) {
    let tree1 = canonical_tree(source1);
    let tree2 = canonical_tree(source2);
    let distance = compute_edit_distance(&tree1, &tree2, &structural_options());
    assert!(
        distance == 0.0,
        "expected canonical trees to be identical (distance {distance}):\n--- left ---\n{source1}\n--- right ---\n{source2}"
    );
}

fn assert_canonically_distinct(source1: &str, source2: &str) {
    let tree1 = canonical_tree(source1);
    let tree2 = canonical_tree(source2);
    let distance = compute_edit_distance(&tree1, &tree2, &structural_options());
    assert!(
        distance > 0.0,
        "expected canonical trees to differ but they were identical:\n--- left ---\n{source1}\n--- right ---\n{source2}"
    );
}

#[test]
fn template_literal_equals_string_concatenation() {
    assert_canonically_equal(
        r#"function f(name: string) { return `Hello ${name}!`; }"#,
        r#"function f(name: string) { return "Hello " + name + "!"; }"#,
    );
}

#[test]
fn expression_only_template_equals_plain_string() {
    assert_canonically_equal(
        r#"function f() { const greeting = `plain`; return greeting; }"#,
        r#"function f() { const greeting = "plain"; return greeting; }"#,
    );
}

#[test]
fn adjacent_interpolations_stay_distinct_from_numeric_addition() {
    // `` `${a}${b}` `` stringifies both values ("1" + "2" → "12");
    // `a + b` adds them (3). The trees must not collapse.
    assert_canonically_distinct(
        "function f(a: number, b: number) { const t = `${a}${b}`; return t; }",
        "function f(a: number, b: number) { const t = a + b; return t; }",
    );
}

#[test]
fn adjacent_interpolations_equal_empty_string_headed_concatenation() {
    assert_canonically_equal(
        r#"function f(a: number, b: number) { const t = `${a}${b}`; return t; }"#,
        r#"function f(a: number, b: number) { const t = "" + a + b; return t; }"#,
    );
}

#[test]
fn lone_interpolation_stays_distinct_from_bare_value() {
    assert_canonically_distinct(
        "function f(v: number) { const out = `${v}`; return out; }",
        "function f(v: number) { const out = v; return out; }",
    );
}

#[test]
fn lone_interpolation_equals_empty_string_concatenation() {
    assert_canonically_equal(
        r#"function f(v: number) { const out = `${v}`; return out; }"#,
        r#"function f(v: number) { const out = "" + v; return out; }"#,
    );
}

#[test]
fn leading_interpolation_followed_by_text_still_equals_concatenation() {
    // With a string in the second slot the chain is already guaranteed
    // to concatenate, so no `""` head appears on either side.
    assert_canonically_equal(
        r#"function f(name: string) { return `${name} is ready`; }"#,
        r#"function f(name: string) { return name + " is ready"; }"#,
    );
}

#[test]
fn template_literals_with_different_text_stay_distinct() {
    assert_canonically_distinct(
        r#"function f(name: string) { return `Hello ${name}`; }"#,
        r#"function f(name: string) { return `Goodbye ${name}`; }"#,
    );
}

#[test]
fn expanded_assignment_contracts_onto_compound_form() {
    assert_canonically_equal(
        "function f(x: number, y: number) { x = x + y; return x; }",
        "function f(x: number, y: number) { x += y; return x; }",
    );
}

#[test]
fn member_target_assignment_contracts_too() {
    assert_canonically_equal(
        "class C { total = 0; add(n: number) { this.total = this.total + n; } }",
        "class C { total = 0; add(n: number) { this.total += n; } }",
    );
}

#[test]
fn prepend_fold_does_not_contract() {
    // `x = y + x` reverses operand order (string prepend) — it must NOT
    // collapse onto `x += y`.
    assert_canonically_distinct(
        "function f(x: string, y: string) { x = y + x; return x; }",
        "function f(x: string, y: string) { x += y; return x; }",
    );
}

#[test]
fn logical_assignment_contracts_onto_its_operator() {
    assert_canonically_equal(
        "function f(x: boolean, y: boolean) { x = x && y; return x; }",
        "function f(x: boolean, y: boolean) { x &&= y; return x; }",
    );
    assert_canonically_equal(
        "function f(o: { tags?: string[] }) { o.tags = o.tags ?? []; return o; }",
        "function f(o: { tags?: string[] }) { o.tags ??= []; return o; }",
    );
    // The guarded assignment is the same statement.
    assert_canonically_equal(
        "function f(o: { label?: string }) { if (!o.label) { o.label = 'none'; } return o; }",
        "function f(o: { label?: string }) { o.label ||= 'none'; return o; }",
    );
    assert_canonically_equal(
        "function f(o: { label?: string }) { if (o.label == null) o.label = 'none'; return o; }",
        "function f(o: { label?: string }) { o.label ??= 'none'; return o; }",
    );
    assert_canonically_equal(
        "function f(cache: Map<string, number> | null) { cache || (cache = new Map()); return cache; }",
        "function f(cache: Map<string, number> | null) { cache ||= new Map(); return cache; }",
    );
    // Another operator, or another variable, is another statement.
    assert_canonically_distinct(
        "function f(x: boolean, y: boolean) { x = x && y; return x; }",
        "function f(x: boolean, y: boolean) { x ||= y; return x; }",
    );
    assert_canonically_distinct(
        "function f(x: boolean, y: boolean, z: boolean) { x = y && z; return x; }",
        "function f(x: boolean, y: boolean, z: boolean) { x &&= z; return x; }",
    );
}

#[test]
fn increment_statement_equals_compound_and_expanded_forms() {
    assert_canonically_equal(
        "function f(i: number) { i++; return i; }",
        "function f(i: number) { i += 1; return i; }",
    );
    assert_canonically_equal(
        "function f(i: number) { i++; return i; }",
        "function f(i: number) { i = i + 1; return i; }",
    );
}

#[test]
fn return_ternary_equals_if_else_return() {
    assert_canonically_equal(
        r#"function f(n: number) { return n >= 0 ? "pos" : "neg"; }"#,
        r#"function f(n: number) { if (n >= 0) { return "pos"; } else { return "neg"; } }"#,
    );
}

#[test]
fn declaration_ternary_equals_let_if_else() {
    assert_canonically_equal(
        r#"function f(w: number) { const label = w > 20 ? "freight" : "parcel"; return label; }"#,
        r#"function f(w: number) { let label; if (w > 20) { label = "freight"; } else { label = "parcel"; } return label; }"#,
    );
}

#[test]
fn foreach_equals_for_of() {
    assert_canonically_equal(
        "function f(items: string[]) { items.forEach((item) => { console.log(item); }); }",
        "function f(items: string[]) { for (const item of items) { console.log(item); } }",
    );
}

#[test]
fn foreach_with_index_param_stays_a_call() {
    assert_canonically_distinct(
        "function f(items: string[]) { items.forEach((item, index) => { console.log(item, index); }); }",
        "function f(items: string[]) { for (const item of items) { console.log(item, item); } }",
    );
}

#[test]
fn then_chain_equals_await_sequence() {
    assert_canonically_equal(
        r#"
async function f(url: string) {
  return fetch(url).then((res) => {
    if (!res.ok) {
      throw new Error("bad");
    }
    return res.json();
  });
}
"#,
        r#"
async function f(url: string) {
  const res = await fetch(url);
  if (!res.ok) {
    throw new Error("bad");
  }
  return res.json();
}
"#,
    );
}

#[test]
fn statement_then_without_return_still_lowers_to_await() {
    assert_canonically_equal(
        r#"
async function f(p: Promise<number>) {
  p.then((v) => {
    console.log(v);
  });
  console.log("after");
}
"#,
        r#"
async function f(p: Promise<number>) {
  const v = await p;
  console.log(v);
  console.log("after");
}
"#,
    );
}

#[test]
fn statement_then_with_returning_callback_stays_a_call() {
    // The callback's `return` only exits the callback — `"after"` is
    // always logged. In the await form the `return` exits `f` and
    // skips it. Inlining would erase that difference.
    assert_canonically_distinct(
        r#"
async function f(p: Promise<number>, flag: boolean) {
  p.then((v) => {
    if (flag) return;
    console.log(v);
  });
  console.log("after");
}
"#,
        r#"
async function f(p: Promise<number>, flag: boolean) {
  const v = await p;
  if (flag) return;
  console.log(v);
  console.log("after");
}
"#,
    );
}

#[test]
fn two_argument_then_stays_a_call() {
    // `then(onFulfilled, onRejected)` also handles rejection — it is not
    // equivalent to a bare await sequence.
    assert_canonically_distinct(
        "async function f(p: Promise<number>) { return p.then((v) => v + 1, (e) => 0); }",
        "async function f(p: Promise<number>) { const v = await p; return v + 1; }",
    );
}

#[test]
fn return_await_equals_plain_return() {
    assert_canonically_equal(
        "async function f(p: Promise<number>) { return await p; }",
        "async function f(p: Promise<number>) { return p; }",
    );
}

#[test]
fn for_without_init_and_update_equals_while() {
    assert_canonically_equal(
        "function f(q: { pop(): string | undefined }) { let item = q.pop(); for (; item !== undefined; ) { item = q.pop(); } }",
        "function f(q: { pop(): string | undefined }) { let item = q.pop(); while (item !== undefined) { item = q.pop(); } }",
    );
}

#[test]
fn jump_terminated_switch_equals_if_chain() {
    assert_canonically_equal(
        r#"
function f(code: number) {
  switch (code) {
    case 200:
      return "ok";
    case 404:
      return "missing";
    default:
      return "unknown";
  }
}
"#,
        r#"
function f(code: number) {
  if (code === 200) {
    return "ok";
  } else if (code === 404) {
    return "missing";
  } else {
    return "unknown";
  }
}
"#,
    );
}

#[test]
fn fallthrough_switch_stays_a_switch() {
    let source = r#"
function f(code: number) {
  let label = "";
  switch (code) {
    case 200:
      label = "ok";
    case 201:
      label += "!";
      break;
    default:
      label = "unknown";
  }
  return label;
}
"#;
    // The first case falls through; lowering it to an if-chain would
    // change behaviour, so the canonical tree keeps a SwitchStatement.
    let tree = canonical_tree(source);
    fn contains_label(node: &TreeNode, label: &str) -> bool {
        node.label == label || node.children.iter().any(|c| contains_label(c, label))
    }
    assert!(contains_label(&tree, "SwitchStatement"));
}

#[test]
fn object_assign_with_empty_target_equals_spread() {
    assert_canonically_equal(
        "function f(a: object, b: object) { return Object.assign({}, a, b, { done: true }); }",
        "function f(a: object, b: object) { return { ...a, ...b, done: true }; }",
    );
}

#[test]
fn object_assign_with_mutating_target_stays_a_call() {
    assert_canonically_distinct(
        "function f(a: object, b: object) { return Object.assign(a, b); }",
        "function f(a: object, b: object) { return { ...a, ...b }; }",
    );
}

#[test]
fn braceless_bodies_equal_braced_bodies() {
    assert_canonically_equal(
        r#"function f(tag: string) { if (!tag) return ""; return tag.trim(); }"#,
        r#"function f(tag: string) { if (!tag) { return ""; } return tag.trim(); }"#,
    );
}

#[test]
fn async_marker_survives_canonicalization() {
    assert_canonically_distinct(
        "async function f() { const next = 42; return next; }",
        "function f() { const next = 42; return next; }",
    );
}

#[test]
fn canonical_flag_does_not_leak_into_plain_parses() {
    let canonical = canonical_tree("function f() { return `a ${1}`; }");
    let plain = parse_and_convert_to_tree("test.ts", "function f() { return `a ${1}`; }")
        .expect("source must parse");
    // The canonical tree rewrites the template into a concatenation;
    // the plain parse right after must still see a TemplateLiteral.
    fn contains_kind(node: &TreeNode, kind: &str) -> bool {
        node.kind == kind || node.children.iter().any(|c| contains_kind(c, kind))
    }
    assert!(!contains_kind(&canonical, "TemplateLiteral"));
    assert!(contains_kind(&plain, "TemplateLiteral"));
}

// -- alpha-renaming ---------------------------------------------------

#[test]
fn consistent_local_renames_produce_identical_trees() {
    assert_canonically_equal(
        r"function calculateCartTotal(prices: number[]): number {
  if (prices.length === 0) return 0;
  let total = 0;
  for (const price of prices) {
    total += price;
  }
  return total;
}",
        r"function sumInvoiceAmounts(amounts: number[]): number {
  if (amounts.length === 0) return 0;
  let sum = 0;
  for (const amount of amounts) {
    sum += amount;
  }
  return sum;
}",
    );
}

#[test]
fn free_identifiers_keep_their_names() {
    assert_canonically_distinct(
        "function f(user: string) { notifyByEmail(user); logDelivery(user); return user; }",
        "function g(user: string) { notifyBySms(user); logDelivery(user); return user; }",
    );
}

#[test]
fn recursion_renames_consistently() {
    assert_canonically_equal(
        "function fib(n: number): number { if (n < 2) return n; return fib(n - 1) + fib(n - 2); }",
        "function fibonacci(k: number): number { if (k < 2) return k; return fibonacci(k - 1) + fibonacci(k - 2); }",
    );
}

#[test]
fn shadowing_stays_distinct_from_reuse() {
    // Inner `value` shadows the parameter in the left function; the
    // right one keeps using the parameter. Different data flow.
    assert_canonically_distinct(
        "function f(value: number) { const inner = () => { const value = 1; return value; }; return inner() + value; }",
        "function f(value: number) { const inner = () => { return value; }; return inner() + value; }",
    );
}

// -- guard style / negation -------------------------------------------

#[test]
fn else_return_equals_guard_return() {
    assert_canonically_equal(
        r#"function f(ok: boolean) { if (ok) { return "yes"; } else { return "no"; } }"#,
        r#"function f(ok: boolean) { if (ok) { return "yes"; } return "no"; }"#,
    );
}

#[test]
fn ternary_return_equals_guard_return() {
    assert_canonically_equal(
        r#"function f(ok: boolean) { return ok ? "yes" : "no"; }"#,
        r#"function f(ok: boolean) { if (ok) { return "yes"; } return "no"; }"#,
    );
}

#[test]
fn negated_if_swaps_branches() {
    assert_canonically_equal(
        "function f(ready: boolean) { if (!ready) { prepare(); } else { launch(); } }",
        "function f(ready: boolean) { if (ready) { launch(); } else { prepare(); } }",
    );
}

#[test]
fn inequality_guard_equals_flipped_equality_guard() {
    assert_canonically_equal(
        r#"function f(mode: string) { if (mode !== "on") { return 0; } return 1; }"#,
        r#"function f(mode: string) { if (mode === "on") { return 1; } return 0; }"#,
    );
}

#[test]
fn terminating_else_hoists_to_guard() {
    // NOTE: `!==` is used rather than `> 0` because only exact
    // complements (equality operators, `!`) participate in negation
    // normalization — `!(x > 0)` is not `x <= 0` when NaN is around.
    assert_canonically_equal(
        "function f(input: string) { if (input.length !== 0) { process(input); } else { return; } finish(input); }",
        "function f(input: string) { if (input.length === 0) { return; } process(input); finish(input); }",
    );
}

#[test]
fn de_morgan_forms_converge() {
    assert_canonically_equal(
        "function f(a: boolean, b: boolean) { if (!(a && b)) { return 1; } return 2; }",
        "function f(a: boolean, b: boolean) { if (!a || !b) { return 1; } return 2; }",
    );
}

#[test]
fn wrong_de_morgan_distribution_stays_distinct() {
    assert_canonically_distinct(
        "function f(a: boolean, b: boolean) { if (!(a && b)) { return 1; } return 2; }",
        "function f(a: boolean, b: boolean) { if (!a && !b) { return 1; } return 2; }",
    );
}

#[test]
fn negated_equality_flips_operator() {
    assert_canonically_equal(
        "function f(n: number) { if (!(n === 0)) { return n; } return 1; }",
        "function f(n: number) { if (n !== 0) { return n; } return 1; }",
    );
}

#[test]
fn yoda_comparison_equals_natural_order() {
    assert_canonically_equal(
        "function f(n: number) { if (0 === n) { return 1; } return 2; }",
        "function f(n: number) { if (n === 0) { return 1; } return 2; }",
    );
}

// -- logic sugar -------------------------------------------------------

#[test]
fn self_selecting_ternary_equals_logical_or() {
    assert_canonically_equal(
        "function f(label: string, fallback: string) { const chosen = label ? label : fallback; return chosen; }",
        "function f(label: string, fallback: string) { const chosen = label || fallback; return chosen; }",
    );
}

#[test]
fn nullish_ternary_equals_coalesce() {
    assert_canonically_equal(
        "function f(input: string | null, fallback: string) { const value = input == null ? fallback : input; return value; }",
        "function f(input: string | null, fallback: string) { const value = input ?? fallback; return value; }",
    );
    assert_canonically_equal(
        "function f(input: string | null, fallback: string) { const value = input != null ? input : fallback; return value; }",
        "function f(input: string | null, fallback: string) { const value = input ?? fallback; return value; }",
    );
}

#[test]
fn strict_null_pair_equals_loose_null_check() {
    assert_canonically_equal(
        "function f(x: unknown) { if (x === null || x === undefined) { return 0; } return 1; }",
        "function f(x: unknown) { if (x == null) { return 0; } return 1; }",
    );
    assert_canonically_equal(
        "function f(x: unknown) { if (x !== null && x !== undefined) { return 1; } return 0; }",
        "function f(x: unknown) { if (x != null) { return 1; } return 0; }",
    );
}

#[test]
fn loose_null_stays_distinct_from_strict_null_only() {
    assert_canonically_distinct(
        "function f(x: unknown) { if (x == null) { return 0; } return 1; }",
        "function f(x: unknown) { if (x === null) { return 0; } return 1; }",
    );
}

#[test]
fn coalesce_stays_distinct_from_logical_or() {
    assert_canonically_distinct(
        "function f(count: number | null) { const value = count ?? 10; return value; }",
        "function f(count: number | null) { const value = count || 10; return value; }",
    );
}

#[test]
fn void_zero_equals_undefined() {
    assert_canonically_equal(
        "function f(x: unknown) { if (x === void 0) { return 1; } return 0; }",
        "function f(x: unknown) { if (x === undefined) { return 1; } return 0; }",
    );
}

#[test]
fn boolean_call_equals_double_negation() {
    assert_canonically_equal(
        "function f(x: unknown) { const flag = Boolean(x); return flag; }",
        "function f(x: unknown) { const flag = !!x; return flag; }",
    );
}

#[test]
fn test_position_double_negation_is_transparent() {
    assert_canonically_equal(
        "function f(x: unknown) { if (!!x) { return 1; } return 0; }",
        "function f(x: unknown) { if (x) { return 1; } return 0; }",
    );
}

// -- destructuring ------------------------------------------------------

#[test]
fn object_destructuring_equals_member_declarations() {
    assert_canonically_equal(
        "function f(config: { host: string; port: number }) { const { host, port } = config; return host + port; }",
        "function f(config: { host: string; port: number }) { const host = config.host; const port = config.port; return host + port; }",
    );
}

#[test]
fn renaming_destructuring_equals_member_declaration() {
    assert_canonically_equal(
        "function f(response: { data: string }) { const { data: payload } = response; return payload; }",
        "function f(response: { data: string }) { const payload = response.data; return payload; }",
    );
}

#[test]
fn destructuring_with_defaults_keeps_its_shape() {
    assert_canonically_distinct(
        "function f(config: { host?: string }) { const { host = \"localhost\" } = config; return host; }",
        "function f(config: { host?: string }) { const host = config.host; return host; }",
    );
}

// -- loop forms ----------------------------------------------------------

#[test]
fn index_loop_equals_for_of() {
    assert_canonically_equal(
        r"function f(items: string[]) {
  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    handle(item);
  }
}",
        r"function f(items: string[]) {
  for (const item of items) {
    handle(item);
  }
}",
    );
}

#[test]
fn an_index_that_only_reads_the_element_is_the_loop_over_the_elements() {
    // `prefer-for-of`: the element needs no name of its own.
    assert_canonically_equal(
        "function f(items: string[]) { for (let i = 0; i < items.length; i++) { handle(items[i]); } }",
        "function f(items: string[]) { for (const item of items) { handle(item); } }",
    );
    // However often it is read.
    assert_canonically_equal(
        "function f(rows: Row[], out: string[]) { for (let i = 0; i < rows.length; i++) { if (rows[i].ok) { out.push(rows[i].name); } } }",
        "function f(rows: Row[], out: string[]) { for (const row of rows) { if (row.ok) { out.push(row.name); } } }",
    );
    // Writing the element needs the index…
    assert_canonically_distinct(
        "function f(xs: number[]) { for (let i = 0; i < xs.length; i++) { xs[i] = xs[i] * 2; } }",
        "function f(xs: number[]) { for (const x of xs) { use(x * 2); } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[]) { for (let i = 0; i < xs.length; i++) { xs[i]++; } }",
        "function f(xs: number[]) { for (let x of xs) { x++; } }",
    );
    // …in whatever way it is written: as the target of a destructuring,
    // with a default, as its rest, or as the variable of an inner loop.
    assert_canonically_distinct(
        "function f(xs: number[], pair: number[]) { for (let i = 0; i < xs.length; i++) { [xs[i]] = pair; } }",
        "function f(xs: number[], pair: number[]) { for (let x of xs) { [x] = pair; } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[], pair: number[]) { for (let i = 0; i < xs.length; i++) { [xs[i] = 0] = pair; } }",
        "function f(xs: number[], pair: number[]) { for (let x of xs) { [x = 0] = pair; } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[][], all: number[]) { for (let i = 0; i < xs.length; i++) { [...xs[i]] = all; } }",
        "function f(xs: number[][], all: number[]) { for (let x of xs) { [...x] = all; } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[], ys: number[]) { for (let i = 0; i < xs.length; i++) { for (xs[i] of ys) { use(ys); } } }",
        "function f(xs: number[], ys: number[]) { for (let x of xs) { for (x of ys) { use(ys); } } }",
    );
    // Writing a property of the element is reading the element.
    assert_canonically_equal(
        "function f(rows: Row[]) { for (let i = 0; i < rows.length; i++) { rows[i].seen = true; } }",
        "function f(rows: Row[]) { for (const row of rows) { row.seen = true; } }",
    );
    // …and so does reading another array at the same position.
    assert_canonically_distinct(
        "function f(xs: number[], ys: number[]) { for (let i = 0; i < xs.length; i++) { use(xs[i], ys[i]); } }",
        "function f(xs: number[], ys: number[]) { for (const x of xs) { use(x, ys[0]); } }",
    );
}

#[test]
fn index_loop_using_index_elsewhere_keeps_its_shape() {
    assert_canonically_distinct(
        r"function f(items: string[]) {
  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    handle(item, i);
  }
}",
        r"function f(items: string[]) {
  for (const item of items) {
    handle(item);
  }
}",
    );
}

#[test]
fn push_loop_equals_map_call() {
    assert_canonically_equal(
        r"function f(values: number[]) {
  const doubled = [];
  for (const value of values) {
    doubled.push(value * 2);
  }
  return doubled;
}",
        r"function f(values: number[]) {
  return values.map((value) => value * 2);
}",
    );
}

#[test]
fn guarded_push_loop_equals_filter_call() {
    assert_canonically_equal(
        r"function f(values: number[]) {
  const positive = [];
  for (const value of values) {
    if (value > 0) {
      positive.push(value);
    }
  }
  return positive;
}",
        r"function f(values: number[]) {
  return values.filter((value) => value > 0);
}",
    );
}

#[test]
fn map_stays_distinct_from_filter() {
    assert_canonically_distinct(
        "function f(xs: number[]) { const out = xs.map((x) => x > 0); return out; }",
        "function f(xs: number[]) { const out = xs.filter((x) => x > 0); return out; }",
    );
}

// -- micro idioms ----------------------------------------------------------

#[test]
fn temp_return_equals_direct_return() {
    assert_canonically_equal(
        "function f(a: number, b: number) { const result = a * b + 1; return result; }",
        "function f(a: number, b: number) { return a * b + 1; }",
    );
}

#[test]
fn last_index_access_equals_at_minus_one() {
    assert_canonically_equal(
        "function f(items: string[]) { const last = items[items.length - 1]; return last; }",
        "function f(items: string[]) { const last = items.at(-1); return last; }",
    );
}

#[test]
fn at_minus_one_stays_distinct_from_at_zero() {
    assert_canonically_distinct(
        "function f(items: string[]) { const edge = items.at(-1); return edge; }",
        "function f(items: string[]) { const edge = items.at(0); return edge; }",
    );
}

#[test]
fn arrow_expression_body_equals_block_body_in_callbacks() {
    assert_canonically_equal(
        "function f(xs: number[]) { const out = xs.map((x) => x * 2); return out; }",
        "function f(xs: number[]) { const out = xs.map((x) => { return x * 2; }); return out; }",
    );
}

#[test]
fn else_block_wrapping_an_if_equals_else_if() {
    assert_canonically_equal(
        "function f(n: number) { if (n > 10) { big(); } else { if (n > 5) { medium(); } } }",
        "function f(n: number) { if (n > 10) { big(); } else if (n > 5) { medium(); } }",
    );
}

#[test]
fn optional_chain_stays_distinct_from_plain_access() {
    assert_canonically_distinct(
        "function f(user: { name?: string } | null) { const name = user?.name; return name; }",
        "function f(user: { name: string }) { const name = user.name; return name; }",
    );
}

#[test]
fn combo_of_transforms_converges() {
    assert_canonically_equal(
        r#"function describeOrders(orders: { id: string; total: number }[]) {
  const labels = [];
  for (const order of orders) {
    labels.push(`Order ${order.id}: ${order.total}`);
  }
  if (labels.length === 0) {
    return "none";
  } else {
    const joined = labels.join(", ");
    return joined;
  }
}"#,
        r#"function summarizeInvoices(invoices: { id: string; total: number }[]) {
  const lines = invoices.map((invoice) => "Order " + invoice.id + ": " + invoice.total);
  if (0 === lines.length) return "none";
  return lines.join(", ");
}"#,
    );
}

// -- constructor parameter properties -----------------------------------

#[test]
fn parameter_properties_equal_explicit_field_assignments() {
    assert_canonically_equal(
        "class A { constructor(private readonly repo: Repo, public clock: Clock) { this.startedAt = clock.now(); } }",
        "class A { constructor(repo: Repo, clock: Clock) { this.repo = repo; this.clock = clock; this.startedAt = clock.now(); } }",
    );
}

#[test]
fn parameter_property_assignments_follow_the_super_call() {
    assert_canonically_equal(
        "class A extends B { constructor(private readonly repo: Repo) { super(); } }",
        "class A extends B { constructor(repo: Repo) { super(); this.repo = repo; } }",
    );
    // Statements may precede `super()` (TS 4.6+); the assignments
    // still land right after it, never ahead of it.
    assert_canonically_equal(
        "class A extends B { constructor(private readonly repo: Repo) { logStart(); super(); } }",
        "class A extends B { constructor(repo: Repo) { logStart(); super(); this.repo = repo; } }",
    );
    assert_canonically_distinct(
        "class A extends B { constructor(private readonly repo: Repo) { logStart(); super(); } }",
        "class A extends B { constructor(repo: Repo) { this.repo = repo; logStart(); super(); } }",
    );
}

#[test]
fn plain_constructor_parameters_are_not_desugared() {
    assert_canonically_distinct(
        "class A { constructor(repo: Repo) { this.other = repo; } }",
        "class A { constructor(repo: Repo) { this.repo = repo; this.other = repo; } }",
    );
}

// -- destructuring assignment --------------------------------------------

#[test]
fn a_destructuring_assignment_says_what_goes_where() {
    // The pattern on the left used to be one leaf, whatever it held: any
    // two destructuring assignments were the same tree.
    assert_canonically_distinct(
        "function f(s: T) { let { a, b, c } = s; [a, b, c] = [b, c, a]; return [a, b, c]; }",
        "function f(s: T) { let { a, b, c } = s; [c, b, a] = [b, c, a]; return [a, b, c]; }",
    );
    assert_canonically_distinct(
        "function f(e: E, p: P) { let x = p.x; let y = p.y; ({ clientX: x, clientY: y } = e); return [x, y]; }",
        "function f(e: E, p: P) { let x = p.x; let y = p.y; ({ offsetX: x, offsetY: y } = e); return [x, y]; }",
    );
    // The variables assigned are the function's own: renamed, a twin.
    assert_canonically_equal(
        "function swap(pair: P) { let lo = pair.lo; let hi = pair.hi; [lo, hi] = [hi, lo]; return [lo, hi]; }",
        "function flip(input: P) { let min = input.lo; let max = input.hi; [min, max] = [max, min]; return [min, max]; }",
    );
    // `{ a }` reads the property `a` into the variable `a`; so does
    // `{ a: b }` into `b`.
    assert_canonically_equal(
        "function f(o: O) { let a = 0; ({ a } = o); return a; }",
        "function g(o: O) { let b = 0; ({ a: b } = o); return b; }",
    );
    assert_canonically_distinct(
        "function f(o: O) { let a = 0; ({ a } = o); return a; }",
        "function g(o: O) { let b = 0; ({ c: b } = o); return b; }",
    );
}

#[test]
fn destructuring_assignments_keep_their_holes_defaults_and_rest() {
    let assign = |pattern: &str| {
        format!(
            "function f(xs: number[]) {{ let a = 0; let b = 0; {pattern} = xs; return a + b; }}"
        )
    };
    let object = |pattern: &str| {
        format!("function f(o: O) {{ let a = 0; let b = 0; ({pattern} = o); return a + b; }}")
    };
    for (left, right) in [
        (assign("[a, b]"), assign("[, a, b]")),
        (assign("[a, b]"), assign("[a = 1, b]")),
        (assign("[a = 1, b]"), assign("[a = 2, b]")),
        (assign("[a, b]"), assign("[a, ...b]")),
        (object("{ a, b }"), object("{ a, b = 1 }")),
        (object("{ a, b }"), object("{ a, ...b }")),
        (object("{ a, b }"), object("{ a, [b]: b }")),
        // Nested patterns and member targets are targets like any other.
        (object("{ a, p: [b] }"), object("{ a, p: { b } }")),
        (assign("[this.x, this.y]"), assign("[this.y, this.x]")),
    ] {
        assert_canonically_distinct(&left, &right);
    }
    // A default is spelled the way a declaration's pattern spells it.
    assert_canonically_equal(&assign("[a = 1, b]"), &assign("[a = 1, b]"));
}

#[test]
fn a_loop_head_that_destructures_says_what_goes_where() {
    assert_canonically_distinct(
        "function f(entries: [string, number][]) { let key = ''; let value = 0; for ([key, value] of entries) { use(key, value); } }",
        "function f(entries: [string, number][]) { let key = ''; let value = 0; for ([value, key] of entries) { use(key, value); } }",
    );
    assert_canonically_distinct(
        "function f(rows: Row[]) { let id = ''; let name = ''; for ({ id, name } of rows) { use(id, name); } }",
        "function f(rows: Row[]) { let id = ''; let name = ''; for ({ id, title: name } of rows) { use(id, name); } }",
    );
}

// -- parameters ----------------------------------------------------------

#[test]
fn default_parameter_values_are_part_of_the_signature() {
    // The default used to be dropped: all three were one signature.
    assert_canonically_distinct(
        "function page(items: Item[], size = 10) { return items.slice(0, size); }",
        "function page(items: Item[], size: number) { return items.slice(0, size); }",
    );
    assert_canonically_distinct(
        "function page(items: Item[], size = 10) { return items.slice(0, size); }",
        "function page(items: Item[], size = pageSize()) { return items.slice(0, size); }",
    );
    assert_canonically_equal(
        "function page(items: Item[], size = 10) { return items.slice(0, size); }",
        "function paginate(rows: Item[], limit = 10) { return rows.slice(0, limit); }",
    );
    // Arrows and methods take their parameters the same way.
    assert_canonically_distinct(
        "const page = (items: Item[], size = 10) => items.slice(0, size);",
        "const page = (items: Item[], size = 20) => items.slice(0, size);",
    );
    assert_canonically_distinct(
        "class Pager { page(items: Item[], size = 10) { return items.slice(0, size); } }",
        "class Pager { page(items: Item[], size: number) { return items.slice(0, size); } }",
    );
}

#[test]
fn a_default_value_costs_what_it_holds() {
    // The value sits next to the binding. Wrapped around it, a literal
    // default cost 2.9: the binding renamed into the wrapper, and the
    // wrapper's two children inserted.
    let distance = |left: &str, right: &str| {
        compute_edit_distance(&canonical_tree(left), &canonical_tree(right), &structural_options())
    };
    let plain = "function page(items: Item[], size: number) { return items.slice(0, size); }";
    let with_literal = "function page(items: Item[], size = 10) { return items.slice(0, size); }";
    let with_call =
        "function page(items: Item[], size = pageSize()) { return items.slice(0, size); }";
    assert!(
        (distance(plain, with_literal) - 1.0).abs() < 1e-9,
        "{}",
        distance(plain, with_literal)
    );
    // A call is the call and its callee.
    assert!((distance(plain, with_call) - 2.0).abs() < 1e-9, "{}", distance(plain, with_call));
}

#[test]
fn the_rest_parameter_is_a_parameter() {
    // The rest parameter used to be dropped, so `log(...parts)` had the
    // signature of `log()` and `parts` was a free identifier.
    assert_canonically_distinct(
        "function log(...parts: string[]) { return parts.join(\" \"); }",
        "function log() { return parts.join(\" \"); }",
    );
    assert_canonically_distinct(
        "function log(...parts: string[]) { return parts.join(\" \"); }",
        "function log(parts: string[]) { return parts.join(\" \"); }",
    );
    assert_canonically_equal(
        "function log(level: Level, ...parts: string[]) { return level + parts.join(\" \"); }",
        "function write(severity: Level, ...pieces: string[]) { return severity + pieces.join(\" \"); }",
    );
}

#[test]
fn callbacks_with_defaults_or_rest_parameters_are_not_lowered() {
    // `for (const row of rows)` binds every element as it is; the callback
    // parameter `row = fallback` replaces `undefined` elements.
    assert_canonically_distinct(
        "function f(rows: Row[]) { rows.forEach((row = fallback) => { use(row); }); }",
        "function f(rows: Row[]) { for (const row of rows) { use(row); } }",
    );
    assert_canonically_distinct(
        "function f(rows: Row[]) { rows.forEach((...args) => { use(args); }); }",
        "function f(rows: Row[]) { for (const args of rows) { use(args); } }",
    );
    assert_canonically_distinct(
        "async function f(p: Promise<Row>) { return p.then((row = fallback) => { return use(row); }); }",
        "async function f(p: Promise<Row>) { const row = await p; return use(row); }",
    );
    // The plain forms still lower.
    assert_canonically_equal(
        "function f(rows: Row[]) { rows.forEach((row) => { use(row); }); }",
        "function f(rows: Row[]) { for (const row of rows) { use(row); } }",
    );
}

// -- member access --------------------------------------------------------

#[test]
fn each_link_of_an_optional_chain_has_its_own_optionality() {
    // Every link used to be labelled optional: these pairs were one tree.
    assert_canonically_distinct(
        "function f(a: A) { return a?.b.c; }",
        "function f(a: A) { return a?.b?.c; }",
    );
    assert_canonically_distinct(
        "function f(a: A) { return a?.run(); }",
        "function f(a: A) { return a?.run?.(); }",
    );
    assert_canonically_distinct(
        "function f(a: A) { return a?.items[0]; }",
        "function f(a: A) { return a?.items?.[0]; }",
    );
    assert_canonically_equal(
        "function f(a: A) { return a?.b.c(); }",
        "function g(value: A) { return value?.b.c(); }",
    );
    // A non-null assertion inside a chain is erased like any other.
    assert_canonically_equal(
        "function f(a: A) { return a?.b!.c; }",
        "function f(a: A) { return a?.b.c; }",
    );
}

#[test]
fn computed_keys_stay_distinct_from_static_keys() {
    // `{ [id]: value }` reads the variable `id` for its key; `{ id: value }`
    // names the key `id`. Both keys used to convert alike.
    assert_canonically_distinct(
        "function f(id: string, value: number) { return { [id]: value }; }",
        "function f(id: string, value: number) { return { id: value }; }",
    );
    assert_canonically_distinct(
        "function f(source: Source, key: string) { const { [key]: found } = source; return found; }",
        "function f(source: Source, key: string) { const { key: found } = source; return found; }",
    );
    // A literal in brackets is the static key it spells.
    assert_canonically_equal(
        "function f(value: number) { return { [\"total\"]: value }; }",
        "function f(value: number) { return { \"total\": value }; }",
    );
}

#[test]
fn private_brand_checks_are_converted() {
    assert_canonically_distinct(
        "class A { #brand = 1; static is(value: object) { return #brand in value; } }",
        "class A { #brand = 1; static is(value: object) { return #other in value; } }",
    );
    assert_canonically_distinct(
        "class A { #brand = 1; static is(value: object, other: object) { return #brand in value; } }",
        "class A { #brand = 1; static is(value: object, other: object) { return #brand in other; } }",
    );
}

// -- function bodies -----------------------------------------------------

#[test]
fn directives_are_part_of_the_body() {
    // oxc keeps the directive prologue apart from the statements; it used
    // to be dropped, so a server action equalled its plain twin.
    assert_canonically_distinct(
        "async function save(form: FormData) { \"use server\"; await store(form); }",
        "async function save(form: FormData) { await store(form); }",
    );
    assert_canonically_distinct(
        "function f() { \"use strict\"; return this; }",
        "function f() { \"use asm\"; return this; }",
    );
    assert_canonically_equal(
        "class A { constructor(private repo: Repo) { \"use strict\"; this.ready = true; } }",
        "class A { constructor(private repo: Repo) { 'use strict'; this.ready = true; } }",
    );
    assert_canonically_distinct(
        "class A { constructor(private repo: Repo) { \"use strict\"; this.ready = true; } }",
        "class A { constructor(private repo: Repo) { this.ready = true; } }",
    );
}

#[test]
fn a_labeled_statement_keeps_every_statement_its_body_lowers_to() {
    // `return c ? a : b` lowers to two statements; under a label they stay
    // together, in a block.
    assert_canonically_equal(
        "function f(c: boolean, a: number, b: number) { pick: return c ? a : b; }",
        "function f(c: boolean, a: number, b: number) { pick: { if (c) { return a; } return b; } }",
    );
    assert_canonically_distinct(
        "function f(c: boolean, a: number, b: number) { pick: return c ? a : b; }",
        "function f(c: boolean, a: number, b: number) { pick: { if (c) { return a; } } }",
    );
}

#[test]
fn redeclared_variables_keep_one_name() {
    // `var` may declare one variable twice; the second declaration used to
    // keep its source name while every other occurrence was renamed.
    assert_canonically_equal(
        "function f(n: number) { var total = 0; if (n > 0) { var total = n; } return total; }",
        "function g(n: number) { var sum = 0; if (n > 0) { var sum = n; } return sum; }",
    );
}

// -- JSX -------------------------------------------------------------------

fn canonical_tsx(source: &str) -> Rc<TreeNode> {
    parse_and_convert_to_tree_canonical("test.tsx", source).expect("source must parse")
}

fn tsx_distance(source1: &str, source2: &str) -> f64 {
    compute_edit_distance(&canonical_tsx(source1), &canonical_tsx(source2), &structural_options())
}

#[test]
fn jsx_is_converted_structurally() {
    // Every JSX expression used to be one opaque leaf: two components were
    // the same tree whatever they rendered.
    let card = "function Card({ title }: Props) { return <section className=\"card\"><h2>{title}</h2><Body compact /></section>; }";
    let list = "function List({ items }: Props) { return <ul>{items.map((item) => <li key={item.id}>{item.name}</li>)}</ul>; }";
    assert!(tsx_distance(card, list) > 5.0, "{}", tsx_distance(card, list));

    // A renamed parameter is the same component; another property is not.
    let by_props = "function Card(props: Props) { return <section className=\"card\"><h2>{props.title}</h2><Body compact /></section>; }";
    let renamed = "function Panel(p: Props) { return <section className=\"card\"><h2>{p.title}</h2><Body compact /></section>; }";
    assert!(tsx_distance(by_props, renamed) == 0.0, "{}", tsx_distance(by_props, renamed));
    let other_property = "function Panel(p: Props) { return <section className=\"card\"><h2>{p.heading}</h2><Body compact /></section>; }";
    assert!(tsx_distance(by_props, other_property) > 0.0);
}

#[test]
fn jsx_elements_differ_by_tag_attribute_and_text() {
    let base = "function View() { return <div className=\"a\">Hello</div>; }";
    for other in [
        // Another intrinsic tag.
        "function View() { return <span className=\"a\">Hello</span>; }",
        // Another attribute, and another value of the same attribute.
        "function View() { return <div id=\"a\">Hello</div>; }",
        "function View() { return <div className=\"b\">Hello</div>; }",
        // Another text.
        "function View() { return <div className=\"a\">Goodbye</div>; }",
        // A spread instead of the attribute.
        "function View() { return <div {...props}>Hello</div>; }",
        // A fragment around it.
        "function View() { return <><div className=\"a\">Hello</div></>; }",
    ] {
        assert!(tsx_distance(base, other) > 0.0, "{other}");
    }
}

#[test]
fn jsx_text_follows_the_compiler_whitespace_rule() {
    // Indentation and line breaks around JSX children are not text.
    assert!(
        tsx_distance(
            "function View() { return <p>Hello world</p>; }",
            "function View() {\n  return (\n    <p>\n      Hello world\n    </p>\n  );\n}",
        ) == 0.0
    );
    // An expression container with a string is the text it holds; an empty
    // container (a comment) is nothing.
    assert!(
        tsx_distance(
            "function View() { return <p>{/* note */}Hello</p>; }",
            "function View() { return <p>Hello</p>; }",
        ) == 0.0
    );
}

#[test]
fn jsx_components_are_references_and_intrinsic_tags_are_not() {
    // `<Row />` refers to the binding `Row`: a local component renames
    // with its declaration, and a tag name never does.
    assert!(
        tsx_distance(
            "function Table() { const Row = pick(); return <Row dense />; }",
            "function Table() { const Line = pick(); return <Line dense />; }",
        ) == 0.0
    );
    assert!(
        tsx_distance(
            "function Table() { const tr = pick(); return <tr />; }",
            "function Table() { const td = pick(); return <td />; }",
        ) > 0.0
    );
    // Member components keep their path.
    assert!(
        tsx_distance(
            "function Menu() { return <Menu.Item />; }",
            "function Menu() { return <Menu.Group />; }",
        ) > 0.0
    );
}

// -- source positions -------------------------------------------------------

#[test]
fn converted_nodes_know_the_source_they_come_from() {
    let source = "function total(rows: Row[], rate = 2) {\n  let sum = 0;\n  for (const row of rows) {\n    sum += row.price * rate;\n  }\n  return { sum, rate };\n}\n";
    let tree = parse_and_convert_to_tree("test.ts", source).unwrap();

    fn collect<'t>(node: &'t TreeNode, out: &mut Vec<&'t TreeNode>) {
        out.push(node);
        for child in &node.children {
            collect(child, out);
        }
    }
    let mut nodes = Vec::new();
    collect(&tree, &mut nodes);
    let text_of = |kind: &str| -> Vec<&str> {
        nodes
            .iter()
            .filter(|node| node.kind == kind && node.has_source_span())
            .map(|node| &source[node.source_span.0 as usize..node.source_span.1 as usize])
            .collect()
    };
    // Statements, expressions, parameters and object members each carry
    // the span of their own text, not that of the statement around them.
    assert_eq!(text_of("Parameter"), ["rows: Row[]", "rate = 2"]);
    assert_eq!(text_of("BinaryExpression"), ["row.price * rate"]);
    assert_eq!(text_of("ReturnStatement"), ["return { sum, rate };"]);
    assert_eq!(text_of("ObjectProperty"), ["sum", "rate"]);
    assert_eq!(text_of("ForOfStatement").len(), 1);
    assert!(text_of("ForOfStatement")[0].starts_with("for (const row of rows) {"));
}

// ---------------------------------------------------------------------
// 0.10.0 — equivalences from the behavior-preserving rewrites catalogued
// in the clone-robustness literature (SCT, CloneGen) and in the lint
// rules that apply them.
// ---------------------------------------------------------------------

#[test]
fn a_declaration_of_several_variables_is_several_declarations() {
    assert_canonically_equal(
        "function f(rows: number[]) { let total = 0, count = 0; for (const row of rows) { total += row; count += 1; } return total / count; }",
        "function f(rows: number[]) { let total = 0; let count = 0; for (const row of rows) { total += row; count += 1; } return total / count; }",
    );
}

#[test]
fn the_declaration_keyword_says_only_whether_the_variable_is_reassigned() {
    assert_canonically_equal(
        "function f(user: { name: string }) { let label = user.name.trim(); var size = label.length; return label + size; }",
        "function f(user: { name: string }) { const label = user.name.trim(); const size = label.length; return label + size; }",
    );
    assert_canonically_equal(
        "function f(xs: number[]) { let n = 0; for (let x of xs) { n += x; } return n; }",
        "function f(xs: number[]) { var n = 0; for (const x of xs) { n += x; } return n; }",
    );
    // A variable that is assigned again is not a constant.
    assert_canonically_distinct(
        "function f(a: number) { let x = a * 2; x = x + 1; return x; }",
        "function f(a: number) { const x = a * 2; const y = x + 1; return y; }",
    );
}

#[test]
fn a_declaration_joins_the_assignment_that_initializes_it() {
    assert_canonically_equal(
        "function f(rows: number[]) { let total; let count; total = 0; count = rows.length; for (const row of rows) { total += row; } return total / count; }",
        "function f(rows: number[]) { let total = 0; const count = rows.length; for (const row of rows) { total += row; } return total / count; }",
    );
    assert_canonically_equal(
        "function f(a: number) { let x = undefined; x = a + 1; return x * 2; }",
        "function f(a: number) { const x = a + 1; return x * 2; }",
    );
    // Not when the variable is read before, or by, the assignment.
    assert_canonically_distinct(
        "function f(a: number, log: (v: unknown) => void) { let x; log(x); x = a; return x; }",
        "function f(a: number, log: (v: unknown) => void) { log(undefined); const x = a; return x; }",
    );
}

#[test]
fn for_each_over_a_pattern_is_for_of_over_the_pattern() {
    assert_canonically_equal(
        "function f(entries: [string, number][], out: string[]) { entries.forEach(([key, value]) => { out.push(key + value); }); }",
        "function f(entries: [string, number][], out: string[]) { for (const [key, value] of entries) { out.push(key + value); } }",
    );
    assert_canonically_equal(
        "function f(rows: { id: string }[], out: string[]) { rows.forEach(({ id }) => out.push(id)); }",
        "function f(rows: { id: string }[], out: string[]) { for (const { id } of rows) { out.push(id); } }",
    );
}

#[test]
fn a_return_in_a_for_each_callback_is_the_continue_of_the_loop() {
    let callback = "function f(rows: { ok: boolean; id: string }[], out: string[]) { rows.forEach((row) => { if (!row.ok) { return; } out.push(row.id); }); }";
    assert_canonically_equal(
        callback,
        "function f(rows: { ok: boolean; id: string }[], out: string[]) { for (const row of rows) { if (!row.ok) { continue; } out.push(row.id); } }",
    );
    // A `return` in the loop ends the function, not the iteration.
    assert_canonically_distinct(
        callback,
        "function f(rows: { ok: boolean; id: string }[], out: string[]) { for (const row of rows) { if (!row.ok) { return; } out.push(row.id); } }",
    );
}

#[test]
fn for_each_callbacks_that_are_no_loop_body_stay_calls() {
    // A returned value is no loop statement.
    assert_canonically_distinct(
        "function f(rows: number[], out: number[]) { rows.forEach((row) => { if (row < 0) { return out.push(0); } out.push(row); }); }",
        "function f(rows: number[], out: number[]) { for (const row of rows) { if (row < 0) { continue; } out.push(row); } }",
    );
    // A `return` inside a loop of the callback leaves both loops.
    assert_canonically_distinct(
        "function f(rows: number[][], out: number[]) { rows.forEach((row) => { for (const cell of row) { if (cell < 0) { return; } out.push(cell); } }); }",
        "function f(rows: number[][], out: number[]) { for (const row of rows) { for (const cell of row) { if (cell < 0) { continue; } out.push(cell); } } }",
    );
    // A `function` callback has a `this` of its own.
    assert_canonically_distinct(
        "function f(this: { out: number[] }, rows: number[]) { rows.forEach(function (row) { this.out.push(row); }); }",
        "function f(this: { out: number[] }, rows: number[]) { for (const row of rows) { this.out.push(row); } }",
    );
}

#[test]
fn a_short_circuit_statement_is_an_if() {
    assert_canonically_equal(
        "function f(done: (() => void) | undefined, ready: boolean, init: () => void) { ready || init(); done && done(); }",
        "function f(done: (() => void) | undefined, ready: boolean, init: () => void) { if (!ready) { init(); } if (done) { done(); } }",
    );
    assert_canonically_equal(
        "function f(ok: boolean, yes: () => void, no: () => void) { ok ? yes() : no(); }",
        "function f(ok: boolean, yes: () => void, no: () => void) { if (ok) { yes(); } else { no(); } }",
    );
    // As a value the operator keeps its meaning.
    assert_canonically_distinct(
        "function f(a: number, b: () => number) { const v = a && b(); return v; }",
        "function f(a: number, b: () => number) { let v; if (a) { v = b(); } return v; }",
    );
}

#[test]
fn a_boolean_spelled_as_two_branches_is_the_boolean() {
    assert_canonically_equal(
        "function f(a: number, b: number) { if (a === b) { return true; } return false; }",
        "function f(a: number, b: number) { return a === b; }",
    );
    assert_canonically_equal(
        "function f(a: number, b: number) { if (a === b) { return false; } else { return true; } }",
        "function f(a: number, b: number) { return a !== b; }",
    );
    assert_canonically_equal(
        "function f(a: number, b: number) { return a > b ? true : false; }",
        "function f(a: number, b: number) { return a > b; }",
    );
    assert_canonically_equal(
        "function f(xs: number[], x: number) { const missing = xs.some((y) => y === x) ? false : true; return missing; }",
        "function f(xs: number[], x: number) { const missing = !xs.some((y) => y === x); return missing; }",
    );
    assert_canonically_equal(
        "function f(o: { ok: boolean }, n: number) { if (n > 0) { o.ok = true; } else { o.ok = false; } }",
        "function f(o: { ok: boolean }, n: number) { o.ok = n > 0; }",
    );
    // A value that is no boolean becomes one: `x ? true : false` is `!!x`.
    assert_canonically_equal(
        "function f(x: string) { return x ? true : false; }",
        "function f(x: string) { return !!x; }",
    );
    assert_canonically_distinct(
        "function f(x: string) { return x ? true : false; }",
        "function f(x: string) { return x; }",
    );
    // The same value on both sides is no boolean of the test.
    assert_canonically_distinct(
        "function f(a: number) { if (a > 0) { return true; } return true; }",
        "function f(a: number) { return a > 0; }",
    );
}

#[test]
fn a_guard_clause_is_the_nested_conditional() {
    // Fowler's "replace nested conditional with guard clauses".
    assert_canonically_equal(
        "function f(cache: Map<string, number>, key: string, emit: (v: number) => void) { const hit = cache.get(key); if (hit === undefined) { return; } emit(hit); cache.delete(key); }",
        "function f(cache: Map<string, number>, key: string, emit: (v: number) => void) { const hit = cache.get(key); if (hit !== undefined) { emit(hit); cache.delete(key); } }",
    );
    assert_canonically_equal(
        "function f(a: boolean, b: boolean, x: () => void, y: () => void) { if (!a) return; x(); if (!b) return; y(); }",
        "function f(a: boolean, b: boolean, x: () => void, y: () => void) { if (a) { x(); if (b) { y(); } } }",
    );
    // In a loop the guard continues.
    assert_canonically_equal(
        "function f(orders: { paid: boolean; total: number }[]) { let sum = 0; for (const order of orders) { if (!order.paid) { continue; } sum += order.total; } return sum; }",
        "function f(orders: { paid: boolean; total: number }[]) { let sum = 0; for (const order of orders) { if (order.paid) { sum += order.total; } } return sum; }",
    );
    // An `if`/`else` at the end is a guard that returns.
    assert_canonically_equal(
        "function f(ok: boolean, work: () => void, log: (m: string) => void) { if (ok) { work(); log('done'); } else { log('skipped'); } }",
        "function f(ok: boolean, work: () => void, log: (m: string) => void) { if (!ok) { log('skipped'); return; } work(); log('done'); }",
    );
    // A `return` at the very end says nothing.
    assert_canonically_equal(
        "function f(log: (m: string) => void) { log('a'); log('b'); return; }",
        "function f(log: (m: string) => void) { log('a'); log('b'); }",
    );
}

#[test]
fn a_conditional_that_is_not_last_is_no_guard() {
    assert_canonically_distinct(
        "function f(c: boolean, a: () => void, b: () => void) { if (c) { a(); } b(); }",
        "function f(c: boolean, a: () => void, b: () => void) { if (!c) { return; } a(); b(); }",
    );
    // Leaving the loop is not leaving the iteration.
    assert_canonically_distinct(
        "function f(xs: number[], use: (x: number) => void) { for (const x of xs) { if (x > 0) { use(x); } } }",
        "function f(xs: number[], use: (x: number) => void) { for (const x of xs) { if (!(x > 0)) { return; } use(x); } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[], use: (x: number) => void) { for (const x of xs) { if (x > 0) { use(x); } } }",
        "function f(xs: number[], use: (x: number) => void) { for (const x of xs) { if (!(x > 0)) { break; } use(x); } }",
    );
}

#[test]
fn the_single_jump_is_the_guard_whatever_the_test() {
    // The long branch stays at the level of the function.
    assert_canonically_equal(
        "function f(x: number | null, g: (n: number) => number) { if (x === null) { throw new Error('missing'); } const y = g(x); return y * 2; }",
        "function f(x: number | null, g: (n: number) => number) { if (x !== null) { const y = g(x); return y * 2; } throw new Error('missing'); }",
    );
    assert_canonically_equal(
        "function f(x: number | null, g: (n: number) => number) { if (x !== null) { const y = g(x); return y * 2; } else { throw new Error('missing'); } }",
        "function f(x: number | null, g: (n: number) => number) { if (x === null) throw new Error('missing'); const y = g(x); return y * 2; }",
    );
    // Between two jumps the positive test decides, as before.
    assert_canonically_equal(
        "function f(a: number, b: number) { if (a !== b) { return 'diff'; } return 'same'; }",
        "function f(a: number, b: number) { if (a === b) { return 'same'; } return 'diff'; }",
    );
    // …also when the negation is spread over a condition.
    assert_canonically_equal(
        "function f(a: boolean, b: boolean) { if (!a || !b) { return 'no'; } return 'yes'; }",
        "function f(a: boolean, b: boolean) { if (a && b) { return 'yes'; } return 'no'; }",
    );
}

#[test]
fn nested_conditions_are_one_condition() {
    assert_canonically_equal(
        "function f(a: boolean, b: boolean, run: () => void, log: () => void) { if (a) { if (b) { run(); } } log(); }",
        "function f(a: boolean, b: boolean, run: () => void, log: () => void) { if (a && b) { run(); } log(); }",
    );
    // An inner `else` belongs to the inner test alone.
    assert_canonically_distinct(
        "function f(a: boolean, b: boolean, run: () => void, other: () => void, log: () => void) { if (a) { if (b) { run(); } else { other(); } } log(); }",
        "function f(a: boolean, b: boolean, run: () => void, other: () => void, log: () => void) { if (a && b) { run(); } else { other(); } log(); }",
    );
}

#[test]
fn guards_that_do_the_same_are_one_guard() {
    assert_canonically_equal(
        "function f(s: string | null, max: number) { if (s === null) { return 'invalid'; } if (s.length > max) { return 'invalid'; } return s.trim(); }",
        "function f(s: string | null, max: number) { if (s === null || s.length > max) { return 'invalid'; } return s.trim(); }",
    );
    assert_canonically_equal(
        "function f(a: boolean, b: boolean, run: () => void, log: () => void) { if (a) { run(); } else if (b) { run(); } log(); }",
        "function f(a: boolean, b: boolean, run: () => void, log: () => void) { if (a || b) { run(); } log(); }",
    );
    assert_canonically_distinct(
        "function f(s: string | null, max: number) { if (s === null) { return 'missing'; } if (s.length > max) { return 'too long'; } return s.trim(); }",
        "function f(s: string | null, max: number) { if (s === null || s.length > max) { return 'missing'; } return s.trim(); }",
    );
}

#[test]
fn a_length_compared_with_zero_is_its_truthiness() {
    assert_canonically_equal(
        "function f(queue: string[], backlog: string[]) { if (!queue.length) { return 'idle'; } return backlog.length ? 'busy' : 'free'; }",
        "function f(queue: string[], backlog: string[]) { if (queue.length === 0) { return 'idle'; } return backlog.length > 0 ? 'busy' : 'free'; }",
    );
    assert_canonically_equal(
        "function f(seen: Set<string>) { const empty = seen.size === 0; return empty; }",
        "function f(seen: Set<string>) { const empty = !seen.size; return empty; }",
    );
    assert_canonically_equal(
        "function f(xs: number[]) { return 0 < xs.length; }",
        "function f(xs: number[]) { return xs.length !== 0; }",
    );
    // Another bound, or another property, is another test.
    assert_canonically_distinct(
        "function f(xs: number[]) { return xs.length > 1; }",
        "function f(xs: number[]) { return xs.length > 0; }",
    );
    assert_canonically_distinct(
        "function f(o: { count: number }) { return o.count === 0; }",
        "function f(o: { count: number }) { return !o.count; }",
    );
}

#[test]
fn typeof_undefined_is_the_comparison_with_undefined() {
    assert_canonically_equal(
        "function f(value: number | undefined, fallback: number) { if (typeof value === 'undefined') { return fallback; } return value; }",
        "function f(value: number | undefined, fallback: number) { if (value === undefined) { return fallback; } return value; }",
    );
    assert_canonically_equal(
        "function f(o: { limit?: number }) { return typeof o.limit != 'undefined' ? o.limit : 10; }",
        "function f(o: { limit?: number }) { return o.limit !== undefined ? o.limit : 10; }",
    );
    // A global may not exist at all: `typeof` is how to ask.
    assert_canonically_distinct(
        "function f() { return typeof window === 'undefined'; }",
        "function f() { return window === undefined; }",
    );
}

#[test]
fn index_of_against_not_found_is_includes() {
    assert_canonically_equal(
        "function f(allowed: string[], name: string) { if (allowed.indexOf(name) === -1) { return 'unknown'; } return name.indexOf('admin') >= 0 ? 'admin' : 'user'; }",
        "function f(allowed: string[], name: string) { if (!allowed.includes(name)) { return 'unknown'; } return name.includes('admin') ? 'admin' : 'user'; }",
    );
    assert_canonically_equal(
        "function f(xs: number[], x: number) { return xs.indexOf(x) !== -1; }",
        "function f(xs: number[], x: number) { return xs.includes(x); }",
    );
    // A position is not a membership test.
    assert_canonically_distinct(
        "function f(xs: number[], x: number) { return xs.indexOf(x) > 0; }",
        "function f(xs: number[], x: number) { return xs.includes(x); }",
    );
}

#[test]
fn undefined_spelled_out_is_undefined_left_out() {
    assert_canonically_equal(
        "function f(map: Map<string, string>, key: string) { if (!map.has(key)) { return undefined; } return map.get(key); }",
        "function f(map: Map<string, string>, key: string) { if (!map.has(key)) { return; } return map.get(key); }",
    );
    assert_canonically_equal(
        "function f(a: number) { let seen = undefined; if (a > 0) { seen = a; } return seen; }",
        "function f(a: number) { let seen; if (a > 0) { seen = a; } return seen; }",
    );
}

#[test]
fn a_quoted_key_is_the_key() {
    assert_canonically_equal(
        "function f(accept: string, token: string) { return { 'accept': accept, 'authorization': token, 'x-type': 1 }; }",
        "function f(accept: string, token: string) { return { accept: accept, authorization: token, 'x-type': 1 }; }",
    );
    // A key that is no identifier stays a string.
    assert_canonically_distinct(
        "function f(v: string) { return { 'content-type': v }; }",
        "function f(v: string) { return { contentType: v }; }",
    );
    // Reading through brackets names the key as data; it is not the
    // member access.
    assert_canonically_distinct(
        "function f(row: Record<string, string>) { return row['db_name']; }",
        "function f(row: Record<string, string>) { return row.db_name; }",
    );
}

#[test]
fn a_comparison_reads_the_same_from_either_side() {
    assert_canonically_equal(
        "function f(items: number[], limit: number) { const kept = []; for (const item of items) { if (item < limit) { kept.push(item); } } return kept; }",
        "function f(items: number[], limit: number) { const kept = []; for (const item of items) { if (limit > item) { kept.push(item); } } return kept; }",
    );
    assert_canonically_equal(
        "function f(n: number, cap: number) { return 0 < n && cap >= n; }",
        "function f(n: number, cap: number) { return n > 0 && n <= cap; }",
    );
    assert_canonically_distinct(
        "function f(a: number, b: number) { return a < b; }",
        "function f(a: number, b: number) { return a > b; }",
    );
    // Two calls are made in the order they are written.
    assert_canonically_distinct(
        "function f(a: () => number, b: () => number) { return a() > b(); }",
        "function f(a: () => number, b: () => number) { return b() < a(); }",
    );
}

#[test]
fn builtins_with_two_spellings_are_one() {
    assert_canonically_equal(
        "function f(base: number, exponent: number) { return Math.pow(base, 2) * Math.pow(10, exponent); }",
        "function f(base: number, exponent: number) { return base ** 2 * 10 ** exponent; }",
    );
    assert_canonically_equal(
        "function f(a: string, b: string) { return Number.parseInt(a, 10) + Number.parseFloat(b); }",
        "function f(a: string, b: string) { return parseInt(a, 10) + parseFloat(b); }",
    );
    assert_canonically_equal(
        "function f(o: object, k: string) { return Object.prototype.hasOwnProperty.call(o, k); }",
        "function f(o: object, k: string) { return Object.hasOwn(o, k); }",
    );
    assert_canonically_equal(
        "function f(o: object, k: string) { return {}.hasOwnProperty.call(o, k); }",
        "function f(o: object, k: string) { return Object.hasOwn(o, k); }",
    );
    // A local of the same name is not the builtin.
    assert_canonically_distinct(
        "function f(Math: { pow(a: number, b: number): number }, x: number) { return Math.pow(x, 2); }",
        "function f(Math: { pow(a: number, b: number): number }, x: number) { return x ** 2; }",
    );
    // `o.hasOwnProperty(k)` asks the object, which may answer for itself.
    assert_canonically_distinct(
        "function f(o: object, k: string) { return o.hasOwnProperty(k); }",
        "function f(o: object, k: string) { return Object.hasOwn(o, k); }",
    );
}

#[test]
fn an_anonymous_function_without_a_receiver_is_an_arrow() {
    assert_canonically_equal(
        "function f(users: { name: string; age: number }[]) { return users.filter(function (user) { return user.age >= 18; }).map(function (user) { return user.name; }); }",
        "function f(users: { name: string; age: number }[]) { return users.filter((user) => user.age >= 18).map((user) => user.name); }",
    );
    // `this` and `arguments` are the function's own.
    assert_canonically_distinct(
        "function f(this: { min: number }, ages: number[]) { return ages.filter(function (age) { return age >= this.min; }); }",
        "function f(this: { min: number }, ages: number[]) { return ages.filter((age) => age >= this.min); }",
    );
    assert_canonically_distinct(
        "function f(run: (g: () => number) => number) { return run(function () { return arguments.length; }); }",
        "function f(run: (g: () => number) => number) { return run(() => arguments.length); }",
    );
}

#[test]
fn a_ternary_shows_its_positive_test() {
    assert_canonically_equal(
        "function f(c: boolean, a: number, b: number, use: (n: number) => void) { use(!c ? a : b); }",
        "function f(c: boolean, a: number, b: number, use: (n: number) => void) { use(c ? b : a); }",
    );
    assert_canonically_equal(
        "function f(x: string, y: string, use: (n: number) => void) { use(x !== y ? 1 : 2); }",
        "function f(x: string, y: string, use: (n: number) => void) { use(x === y ? 2 : 1); }",
    );
    assert_canonically_distinct(
        "function f(c: boolean, a: number, b: number, use: (n: number) => void) { use(!c ? a : b); }",
        "function f(c: boolean, a: number, b: number, use: (n: number) => void) { use(c ? a : b); }",
    );
}

#[test]
fn truthiness_reaches_through_logical_operators_in_a_test() {
    assert_canonically_equal(
        "function f(a: string, b: string, run: () => void, log: () => void) { if (!!a && Boolean(b)) { run(); } log(); }",
        "function f(a: string, b: string, run: () => void, log: () => void) { if (a && b) { run(); } log(); }",
    );
    assert_canonically_equal(
        "function f(a: number, b: number) { return !!(a === b); }",
        "function f(a: number, b: number) { return a === b; }",
    );
    assert_canonically_equal(
        "function f(x: string | null) { return x == undefined ? 'none' : x; }",
        "function f(x: string | null) { return x == null ? 'none' : x; }",
    );
    // As a value `!!a` is a boolean and `a` is not.
    assert_canonically_distinct(
        "function f(a: string) { const v = !!a; return v; }",
        "function f(a: string) { const v = a; return v; }",
    );
}

#[test]
fn a_result_variable_is_the_result_returned_where_it_is_known() {
    assert_canonically_equal(
        "function f(o: { vip: boolean; total: number }, base: number) { let fee; if (o.vip) { fee = 0; } else if (o.total > 100) { fee = base / 2; } else { fee = base; } return fee; }",
        "function f(o: { vip: boolean; total: number }, base: number) { if (o.vip) { return 0; } if (o.total > 100) { return base / 2; } return base; }",
    );
    assert_canonically_equal(
        "function f(user: { name: string; nick?: string }) { let label = user.name; if (user.nick) { label = user.nick; } return label; }",
        "function f(user: { name: string; nick?: string }) { if (user.nick) { return user.nick; } return user.name; }",
    );
    assert_canonically_equal(
        "function f(n: number, max: number) { const bounded = n > max ? max : n; return bounded; }",
        "function f(n: number, max: number) { return n > max ? max : n; }",
    );
    // An initial value that must be computed first stays where it is.
    assert_canonically_distinct(
        "function f(next: () => string, user: { nick?: string }) { let label = next(); if (user.nick) { label = user.nick; } return label; }",
        "function f(next: () => string, user: { nick?: string }) { if (user.nick) { return user.nick; } return next(); }",
    );
    // A branch that reads the variable needs it.
    assert_canonically_distinct(
        "function f(a: number, c: boolean) { let x = a; if (c) { x = x + 1; } return x; }",
        "function f(a: number, c: boolean) { if (c) { return a; } return a; }",
    );
}

#[test]
fn a_counting_while_is_the_for_loop() {
    assert_canonically_equal(
        "function f(grid: number[][], n: number) { let trace = 0; let i = 0; while (i < n) { trace += grid[i][i]; i++; } return trace; }",
        "function f(grid: number[][], n: number) { let trace = 0; for (let i = 0; i < n; i++) { trace += grid[i][i]; } return trace; }",
    );
    // …and through it, the loop over the elements.
    assert_canonically_equal(
        "function f(xs: number[], use: (x: number) => void) { let i = 0; while (i < xs.length) { const x = xs[i]; use(x); i += 1; } }",
        "function f(xs: number[], use: (x: number) => void) { for (const x of xs) { use(x); } }",
    );
    // A `continue` would skip the step.
    assert_canonically_distinct(
        "function f(xs: number[], use: (x: number) => void) { let i = 0; while (i < xs.length) { if (xs[i] < 0) { continue; } use(xs[i]); i++; } }",
        "function f(xs: number[], use: (x: number) => void) { for (let i = 0; i < xs.length; i++) { if (xs[i] < 0) { continue; } use(xs[i]); } }",
    );
}

#[test]
fn a_loop_that_checks_last_is_do_while() {
    assert_canonically_equal(
        "function f(read: () => string | null, out: string[]) { let line; do { line = read(); out.push(String(line)); } while (line !== null); }",
        "function f(read: () => string | null, out: string[]) { let line; while (true) { line = read(); out.push(String(line)); if (line === null) break; } }",
    );
    // The body of `while` may not run at all.
    assert_canonically_distinct(
        "function f(read: () => string | null, out: string[]) { let line = null; do { line = read(); out.push(String(line)); } while (line !== null); }",
        "function f(read: () => string | null, out: string[]) { let line = null; while (line !== null) { line = read(); out.push(String(line)); } }",
    );
}

#[test]
fn exclusive_cases_have_no_order() {
    assert_canonically_equal(
        "function f(kind: string) { switch (kind) { case 'small': return 1; case 'medium': return 5; case 'large': return 10; default: return 0; } }",
        "function f(kind: string) { switch (kind) { case 'large': return 10; case 'small': return 1; case 'medium': return 5; default: return 0; } }",
    );
    assert_canonically_equal(
        "function f(code: number) { if (code === 404) { return 'missing'; } if (code === 500) { return 'broken'; } return 'ok'; }",
        "function f(code: number) { if (code === 500) { return 'broken'; } if (code === 404) { return 'missing'; } return 'ok'; }",
    );
    // Tests that are no comparison of one value with literals run in
    // order.
    assert_canonically_distinct(
        "function f(a: number, b: number) { if (a > 0) { return 'a'; } if (b > 0) { return 'b'; } return 'none'; }",
        "function f(a: number, b: number) { if (b > 0) { return 'b'; } if (a > 0) { return 'a'; } return 'none'; }",
    );
}

#[test]
fn a_computation_used_once_is_the_computation_in_place() {
    assert_canonically_equal(
        "function f(price: number, qty: number, rate: number) { const subtotal = price * qty; const tax = subtotal * rate; const total = subtotal + tax; return total; }",
        "function f(price: number, qty: number, rate: number) { const subtotal = price * qty; return subtotal + subtotal * rate; }",
    );
    // A call runs where it is written.
    assert_canonically_distinct(
        "function f(next: () => number, log: (n: number) => void) { const a = next(); log(1); return a + 1; }",
        "function f(next: () => number, log: (n: number) => void) { log(1); return next() + 1; }",
    );
    // A value read before a loop is not the value read inside it.
    assert_canonically_distinct(
        "function f(n: number, xs: number[]) { const limit = n * 2; let hits = 0; for (const x of xs) { n += 1; if (x < limit) { hits += 1; } } return hits; }",
        "function f(n: number, xs: number[]) { let hits = 0; for (const x of xs) { n += 1; if (x < n * 2) { hits += 1; } } return hits; }",
    );
}

#[test]
fn a_sequence_statement_is_its_statements() {
    assert_canonically_equal(
        "function f(a: () => void, b: () => void) { a(), b(); }",
        "function f(a: () => void, b: () => void) { a(); b(); }",
    );
}

// ---------------------------------------------------------------------
// Rewrites that move code must not move it past what changes its value.
// ---------------------------------------------------------------------

#[test]
fn a_test_nested_in_a_test_is_converted_once() {
    // The complement of a test used to be converted from the source next
    // to the test itself, at every level: sixty levels took 2^60 steps.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut test = String::from("x");
        for _ in 0..60 {
            test = format!("({test} ? a : b)");
        }
        let source = format!("function f(x: any, a: any, b: any) {{ return {test} ? 1 : 2; }}");
        let _ = sender.send(canonical_tree(&source).subtree_size());
    });
    let size = receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("a nested test is converted in time linear in its depth");
    assert!(size < 1_000, "{size} nodes for sixty nested tests");
}

#[test]
fn a_result_is_not_returned_past_a_write_to_what_it_reads() {
    // The initial value is read before the write.
    assert_canonically_distinct(
        "function f(x: number, c: boolean) { let result = x; x = 2; if (c) { result = 3; } return result; }",
        "function f(x: number, c: boolean) { x = 2; if (c) { return 3; } return x; }",
    );
    // A call in between can change a property.
    assert_canonically_distinct(
        "function f(list: number[], item: number, c: boolean) { let size = list.length; list.push(item); if (c) { size = 0; } return size; }",
        "function f(list: number[], item: number, c: boolean) { list.push(item); if (c) { return 0; } return list.length; }",
    );
    // So can the test itself, and it can step a local.
    assert_canonically_distinct(
        "function f(queue: Queue) { let size = queue.size; if (queue.flush()) { size = 0; } return size; }",
        "function f(queue: Queue) { if (queue.flush()) { return 0; } return queue.size; }",
    );
    assert_canonically_distinct(
        "function f(x: number) { let result = x; if (x++ > 3) { result = 0; } return result; }",
        "function f(x: number) { if (x++ > 3) { return 0; } return x; }",
    );
    // A call can run a function that assigns to the local.
    assert_canonically_distinct(
        "function f(c: boolean) { let seen = 0; const bump = () => { seen += 1; }; let result = seen; bump(); if (c) { result = -1; } return result; }",
        "function f(c: boolean) { let seen = 0; const bump = () => { seen += 1; }; bump(); if (c) { return -1; } return seen; }",
    );
    assert_canonically_distinct(
        "function f(c: boolean) { let seen = 0; class Counter { count = (seen += 1); } let result = seen; new Counter(); if (c) { result = -1; } return result; }",
        "function f(c: boolean) { let seen = 0; class Counter { count = (seen += 1); } new Counter(); if (c) { return -1; } return seen; }",
    );
    // A loop head without a declaration assigns to its variable.
    assert_canonically_distinct(
        "function f(x: number, xs: number[], c: boolean) { let result = x; for (x of xs) {} if (c) { result = 3; } return result; }",
        "function f(x: number, xs: number[], c: boolean) { for (x of xs) {} if (c) { return 3; } return x; }",
    );
    // A `delete` is a write as well.
    assert_canonically_distinct(
        "function f(user: User, c: boolean) { let name = user.name; delete user.name; if (c) { name = ''; } return name; }",
        "function f(user: User, c: boolean) { delete user.name; if (c) { return ''; } return user.name; }",
    );
}

#[test]
fn a_result_is_returned_past_what_cannot_change_it() {
    // A literal, whatever runs in between.
    assert_canonically_equal(
        "function f(user: User) { let label = 'guest'; audit(user); if (isAdmin(user)) { label = 'admin'; } return label; }",
        "function f(user: User) { audit(user); if (isAdmin(user)) { return 'admin'; } return 'guest'; }",
    );
    // A local that only this function assigns to, and not in between.
    assert_canonically_equal(
        "function f(base: number, user: User) { let fee = base; if (isVip(user)) { fee = 0; } return fee; }",
        "function f(base: number, user: User) { if (isVip(user)) { return 0; } return base; }",
    );
    assert_canonically_equal(
        "function f(items: Item[], user: User) { let total = 0; for (const item of items) { total += item.price; } let due = total; if (isVip(user)) { due = 0; } return due; }",
        "function f(items: Item[], user: User) { let total = 0; for (const item of items) { total += item.price; } if (isVip(user)) { return 0; } return total; }",
    );
    // A property, past tests that change nothing.
    assert_canonically_equal(
        "function f(user: User) { let label = user.name; if (user.nick) { label = user.nick; } return label; }",
        "function f(user: User) { if (user.nick) { return user.nick; } return user.name; }",
    );
}

#[test]
fn a_comparison_is_not_mirrored_past_a_write_to_its_operand() {
    assert_canonically_distinct(
        "function f(x: number) { return x > (x = 2); }",
        "function f(x: number) { return (x = 2) < x; }",
    );
    assert_canonically_distinct(
        "function f(x: number) { return x++ >= x; }",
        "function f(x: number) { return x <= x++; }",
    );
    // A call can change a property, and a variable of the module.
    assert_canonically_distinct(
        "function f(queue: Queue) { return queue.flush() > queue.size; }",
        "function f(queue: Queue) { return queue.size < queue.flush(); }",
    );
    assert_canonically_distinct(
        "function f() { return nextId() > lastId; }",
        "function f() { return lastId < nextId(); }",
    );
    // And a local that a function of this one assigns to.
    assert_canonically_distinct(
        "function f() { let seen = 0; const bump = () => { seen += 1; return seen; }; return bump() > seen; }",
        "function f() { let seen = 0; const bump = () => { seen += 1; return seen; }; return seen < bump(); }",
    );
}

#[test]
fn a_comparison_is_mirrored_when_no_operand_can_notice() {
    assert_canonically_equal(
        "function f(xs: number[]) { return count(xs) > 0; }",
        "function f(xs: number[]) { return 0 < count(xs); }",
    );
    assert_canonically_equal(
        "function f(deadline: number) { return now() >= deadline; }",
        "function f(deadline: number) { return deadline <= now(); }",
    );
    assert_canonically_equal(
        "function f(a: Box, c: number) { return a.size > c + 1; }",
        "function f(a: Box, c: number) { return c + 1 < a.size; }",
    );
    assert_canonically_equal(
        "function f(a: Box, b: Box) { return a.size >= b.size; }",
        "function f(a: Box, b: Box) { return b.size <= a.size; }",
    );
    // A local this function assigns to elsewhere: the call cannot.
    assert_canonically_equal(
        "function f(xs: number[]) { let limit = 0; for (const x of xs) { limit += x; } return measure(xs) > limit; }",
        "function f(xs: number[]) { let limit = 0; for (const x of xs) { limit += x; } return limit < measure(xs); }",
    );
}

#[test]
fn an_element_read_in_a_function_keeps_the_index_loop() {
    // `() => xs[i]` reads what the array holds when it is called; `() =>
    // x` holds the element of the pass that made it.
    assert_canonically_distinct(
        "function f(xs: number[], callbacks: Array<() => number>) { for (let i = 0; i < xs.length; i++) { callbacks.push(() => xs[i]); } }",
        "function f(xs: number[], callbacks: Array<() => number>) { for (const x of xs) { callbacks.push(() => x); } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[], out: Reader[]) { for (let i = 0; i < xs.length; i++) { use(xs[i]); out.push({ read() { return xs[i]; } }); } }",
        "function f(xs: number[], out: Reader[]) { for (const x of xs) { use(x); out.push({ read() { return x; } }); } }",
    );
    // A function that does not mention the index changes nothing.
    assert_canonically_equal(
        "function f(xs: number[], log: Log) { for (let i = 0; i < xs.length; i++) { log.later(() => log.flush()); use(xs[i]); } }",
        "function f(xs: number[], log: Log) { for (const x of xs) { log.later(() => log.flush()); use(x); } }",
    );
}

// ---------------------------------------------------------------------
// Spellings that are one thing only where they stand.
// ---------------------------------------------------------------------

#[test]
fn a_builtin_alias_is_a_read() {
    assert_canonically_equal(
        "function f(s: string) { return Number.parseInt(s, 10); }",
        "function f(s: string) { return parseInt(s, 10); }",
    );
    // Assigned to, one is a property of `Number` and the other the global.
    assert_canonically_distinct(
        "function f(g: typeof parseInt) { Number.parseInt = g; }",
        "function f(g: typeof parseInt) { parseInt = g; }",
    );
}

#[test]
fn math_pow_of_bigints_stays_a_call() {
    // `Math.pow(2n, 3n)` throws.
    assert_canonically_distinct(
        "function f() { return Math.pow(2n, 3n); }",
        "function f() { return 2n ** 3n; }",
    );
    assert_canonically_equal(
        "function f(a: number) { return Math.pow(a, 2); }",
        "function f(a: number) { return a ** 2; }",
    );
}

#[test]
fn a_computed_proto_key_is_a_property() {
    assert_canonically_distinct(
        "function f(p: object) { return { __proto__: p }; }",
        r#"function f(p: object) { return { ["__proto__"]: p }; }"#,
    );
    // Quoted without brackets, it sets the prototype like the plain key.
    assert_canonically_equal(
        "function f(p: object) { return { __proto__: p }; }",
        r#"function f(p: object) { return { "__proto__": p }; }"#,
    );
    assert_canonically_equal(
        r#"function f(v: number) { return { ["id"]: v }; }"#,
        "function f(v: number) { return { id: v }; }",
    );
}

#[test]
fn an_index_loop_that_reads_no_element_or_writes_one_keeps_its_index() {
    // Counting to the length is not visiting the elements: a string has
    // more code units than characters.
    assert_canonically_distinct(
        "function f(s: string) { for (let i = 0; i < s.length; i++) { tick(); } }",
        "function f(s: string) { for (const c of s) { tick(); } }",
    );
    // The loop variable holds the element from before the write.
    assert_canonically_distinct(
        "function f(xs: number[]) { for (let i = 0; i < xs.length; i++) { xs[0] = 9; use(xs[i]); } }",
        "function f(xs: number[]) { for (const x of xs) { xs[0] = 9; use(x); } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[]) { for (let i = 0; i < xs.length; i++) { use(xs[i]); xs.length = 0; } }",
        "function f(xs: number[]) { for (const x of xs) { use(x); xs.length = 0; } }",
    );
    // A write into what an element holds is no write into the list.
    assert_canonically_equal(
        "function f(xs: Item[]) { for (let i = 0; i < xs.length; i++) { xs[i].seen = true; } }",
        "function f(xs: Item[]) { for (const x of xs) { x.seen = true; } }",
    );
}

#[test]
fn a_value_is_not_inlined_past_a_call_that_can_change_it() {
    assert_canonically_distinct(
        "function f() { let x = 1; const bump = () => { x++; }; const y = x + 1; return [bump(), y]; }",
        "function f() { let x = 1; const bump = () => { x++; }; return [bump(), x + 1]; }",
    );
    assert_canonically_equal(
        "function f(x: number) { const y = x + 1; return [log(), y]; }",
        "function f(x: number) { return [log(), x + 1]; }",
    );
    // The callback of a `forEach` runs during that call and never after
    // it: the loop it is shown as and the loop as written stay one.
    assert_canonically_equal(
        "function f(items: Item[], rate: number) { let total = 0; items.forEach((item) => { total += item.price; }); const due = total * rate; return format(due); }",
        "function f(items: Item[], rate: number) { let total = 0; for (const item of items) { total += item.price; } return format(total * rate); }",
    );
    assert_canonically_equal(
        "function f(items: Item[]) { let total = 0; items.forEach((item) => { total += item.price; }); return limit() > total; }",
        "function f(items: Item[]) { let total = 0; for (const item of items) { total += item.price; } return total < limit(); }",
    );
}

#[test]
fn a_captured_counter_stays_outside_the_loop() {
    // The `while` has one `i` for every function made in it, `for (let i
    // …)` one per pass.
    assert_canonically_distinct(
        "function f(n: number) { let i = 0; while (i < n) { save(() => i); i++; } }",
        "function f(n: number) { for (let i = 0; i < n; i++) { save(() => i); } }",
    );
    assert_canonically_equal(
        "function f(n: number) { let i = 0; while (i < n) { save(i); i++; } }",
        "function f(n: number) { for (let i = 0; i < n; i++) { save(i); } }",
    );
}

#[test]
fn a_boolean_assignment_finds_its_object_before_the_value() {
    // `test()` may replace `state.current`: the `if` writes to the new
    // object, the assignment to the one it found first.
    assert_canonically_distinct(
        "function f(state: State) { if (test()) { state.current.flag = true; } else { state.current.flag = false; } }",
        "function f(state: State) { state.current.flag = Boolean(test()); }",
    );
    // A local, `this`, or a test that changes nothing.
    assert_canonically_equal(
        "function f(state: State) { if (test()) { state.flag = true; } else { state.flag = false; } }",
        "function f(state: State) { state.flag = Boolean(test()); }",
    );
    assert_canonically_equal(
        "function f(this: Box) { if (test()) { this.ready = true; } else { this.ready = false; } }",
        "function f(this: Box) { this.ready = Boolean(test()); }",
    );
    assert_canonically_equal(
        "function f(state: State, ok: unknown) { if (ok) { state.current.flag = true; } else { state.current.flag = false; } }",
        "function f(state: State, ok: unknown) { state.current.flag = Boolean(ok); }",
    );
}

#[test]
fn a_var_that_a_let_could_not_stand_for_keeps_its_keyword() {
    // Read above its declaration.
    assert_canonically_distinct(
        "function f() { use(x); var x = 1; }",
        "function f() { use(x); let x = 1; }",
    );
    // One variable for every pass of the loop.
    assert_canonically_distinct(
        "function f(n: number) { for (var i = 0; i < n; i++) { later(() => use(i)); } }",
        "function f(n: number) { for (let i = 0; i < n; i++) { later(() => use(i)); } }",
    );
    assert_canonically_distinct(
        "function f(xs: number[]) { for (const x of xs) { var y = x * 2; later(() => use(y)); } }",
        "function f(xs: number[]) { for (const x of xs) { const y = x * 2; later(() => use(y)); } }",
    );
    // Without an initializer it keeps the value of the pass before.
    assert_canonically_distinct(
        "function f(xs: number[]) { for (const x of xs) { var seen; if (seen) { use(x); } seen = true; } }",
        "function f(xs: number[]) { for (const x of xs) { let seen; if (seen) { use(x); } seen = true; } }",
    );
    // Any other `var` is the `let` or `const` it could be.
    assert_canonically_equal(
        "function f(xs: number[]) { for (var x of xs) { var y = x * 2; use(y); } }",
        "function f(xs: number[]) { for (const x of xs) { const y = x * 2; use(y); } }",
    );
    assert_canonically_equal(
        "function f(xs: number[]) { for (const x of xs) { var y = undefined; if (x) { y = x; } use(y); } }",
        "function f(xs: number[]) { for (const x of xs) { let y; if (x) { y = x; } use(y); } }",
    );
    assert_canonically_equal(
        "function f(xs: number[]) { var total = 0; for (var i = 0; i < xs.length; i += 2) { total += xs[i]; } return total; }",
        "function f(xs: number[]) { let total = 0; for (let i = 0; i < xs.length; i += 2) { total += xs[i]; } return total; }",
    );
    assert_canonically_equal(
        "function f(a: number) { var b = a * 2; return () => b; }",
        "function f(a: number) { const b = a * 2; return () => b; }",
    );
    // `var x = undefined` assigns: to a parameter here.
    assert_canonically_distinct(
        "function f(x: number) { var x = undefined; return x; }",
        "function f(x: number) { var x; return x; }",
    );
    assert_canonically_equal(
        "function f() { let x = undefined; x = g(); return x; }",
        "function f() { let x; x = g(); return x; }",
    );
}

#[test]
fn a_using_declaration_is_no_let_with_two_assignments() {
    assert_canonically_distinct(
        "function f(c: boolean) { using a = open(), b = c ? openA() : openB(); use(a, b); }",
        "function f(c: boolean) { using a = open(); let b; if (c) { b = openA(); } else { b = openB(); } use(a, b); }",
    );
    assert_canonically_distinct(
        "function f(c: boolean) { using b = c ? openA() : openB(); use(b); }",
        "function f(c: boolean) { let b; if (c) { b = openA(); } else { b = openB(); } use(b); }",
    );
}

#[test]
fn the_base_of_a_class_is_part_of_the_code() {
    // A mixin is all about what the class it returns extends.
    assert_canonically_distinct(
        "const Timed = (Base) => class extends Base { at = clock.now(); };",
        "const Timed = (Base) => class { at = clock.now(); };",
    );
    assert_canonically_distinct(
        "function f(run) { class Job extends Task {} return run(Job); }",
        "function f(run) { class Job extends Batch {} return run(Job); }",
    );
    assert_canonically_equal(
        "const Timed = (Base) => class extends Base { at = clock.now(); };",
        "const Stamped = (Parent) => class extends Parent { at = clock.now(); };",
    );
}

#[test]
fn a_constant_that_changes_keeps_its_place_among_the_others() {
    let function = |constants: [&str; 4]| {
        format!(
            "function f(o: Options) {{ {} open(name, size, ends, edge); close(name, size, ends, edge); }}",
            constants.join(" ")
        )
    };
    let [name, size, ends, edge] = [
        "const name = o.name;",
        "const size = o.width - o.left;",
        "const ends = [1, 2];",
        "const edge = { top: 1 };",
    ];
    let original = function([name, size, ends, edge]);
    for order in [[edge, ends, size, name], [size, name, edge, ends]] {
        assert_canonically_equal(&original, &function(order));
    }
    // In a copy that holds other data or reads another property, the change
    // is all there is: nothing else is in another place.
    for (constants, cost) in [
        ([name, size, "const ends = [9, 2];", edge], 0.6),
        (["const name = o.title;", size, ends, edge], 0.3),
        ([edge, ends, "const size = o.height - o.left;", name], 0.3),
    ] {
        let distance = compute_edit_distance(
            &canonical_tree(&original),
            &canonical_tree(&function(constants)),
            &structural_options(),
        );
        assert!((distance - cost).abs() < 1e-9, "{constants:?}: {distance}");
    }
}
