//! Statement-list peepholes (tree level).
//!
//! These run over already-converted statement lists, where earlier
//! lowerings (`forEach` → `for-of`, `i++` → `i += 1`, ternaries → `if`/`else`)
//! have normalized their inputs — so one pattern here covers every source
//! spelling of the idiom.

use std::rc::Rc;

use super::{leaf, make_node, ConversionContext};
use crate::tree::TreeNode;

pub(super) fn tree_mentions_identifier(node: &TreeNode, label: &str) -> bool {
    if (node.kind == "Identifier" || node.kind == "BindingIdentifier") && node.label == label {
        return true;
    }
    node.children.iter().any(|child| tree_mentions_identifier(child, label))
}

/// The single binding introduced by a `<Kind>Declaration [VariableDeclarator
/// [BindingIdentifier …]]` node, together with its initializer (if any).
pub(super) fn single_declarator(node: &TreeNode) -> Option<(&Rc<TreeNode>, Option<&Rc<TreeNode>>)> {
    if node.kind != "VariableDeclaration" || node.children.len() != 1 {
        return None;
    }
    let declarator = &node.children[0];
    if declarator.kind != "VariableDeclarator" || declarator.children.is_empty() {
        return None;
    }
    let binding = &declarator.children[0];
    if binding.kind != "BindingIdentifier" {
        return None;
    }
    Some((binding, declarator.children.get(1)))
}

/// Rewrite `for (let i = 0; i < xs.length; i += 1) { const x = xs[i]; … }`
/// (with `i` unused elsewhere) into `for (const x of xs) { … }`. All the
/// index-stepping spellings (`i++`, `++i`, `i += 1`, `i = i + 1`) already
/// canonicalized onto the compound form before this runs.
pub(super) fn rewrite_index_loop(node: &Rc<TreeNode>) -> Option<Rc<TreeNode>> {
    if node.label != "ForStatement" || node.children.len() != 4 {
        return None;
    }
    let (init, test, update, body) =
        (&node.children[0], &node.children[1], &node.children[2], &node.children[3]);

    let (index_binding, index_init) = single_declarator(init)?;
    if index_init?.label != "0" {
        return None;
    }
    let index_label = index_binding.label.clone();

    if test.label != "LessThan" || test.children.len() != 2 {
        return None;
    }
    if test.children[0].label != index_label || test.children[0].kind != "Identifier" {
        return None;
    }
    let length_access = &test.children[1];
    if length_access.label != "." || length_access.children.len() != 2 {
        return None;
    }
    if length_access.children[1].label != "length" {
        return None;
    }
    let iterated = &length_access.children[0];
    if tree_mentions_identifier(iterated, &index_label) {
        return None;
    }

    if update.kind != "AssignmentExpression"
        || update.label != "Addition"
        || update.children.len() != 2
        || update.children[0].label != index_label
        || update.children[1].label != "1"
    {
        return None;
    }

    if body.kind != "BlockStatement" || body.children.is_empty() {
        return None;
    }
    let first = &body.children[0];
    let (element_binding, element_init) = single_declarator(first)?;
    let element_init = element_init?;
    if element_init.label != "[]"
        || element_init.children.len() != 2
        || !element_init.children[0].structurally_equals(iterated)
        || element_init.children[1].label != index_label
        || element_init.children[1].kind != "Identifier"
    {
        return None;
    }
    if body.children[1..].iter().any(|stmt| tree_mentions_identifier(stmt, &index_label)) {
        return None;
    }

    let mut for_node = make_node("ForOfStatement", "ForOfStatement");
    // The loop variable is declared the way the element was: a body that
    // reassigns it still does.
    let mut decl = make_node(&first.label, "VariableDeclaration");
    let mut declarator = make_node("VariableDeclarator", "VariableDeclarator");
    declarator.add_child(Rc::clone(element_binding));
    decl.add_child(Rc::new(declarator));
    for_node.add_child(Rc::new(decl));
    for_node.add_child(Rc::clone(iterated));
    let mut block = make_node("BlockStatement", "BlockStatement");
    for stmt in &body.children[1..] {
        block.add_child(Rc::clone(stmt));
    }
    for_node.add_child(Rc::new(block));
    Some(Rc::new(for_node))
}

/// Rewrite the accumulate-into-array idiom onto its method form:
///
/// ```text
/// const out = [];                       const out = xs.map((x) => E);
/// for (const x of xs) {          ⇒
///   out.push(E);
/// }
/// ```
///
/// and the guarded push of the element itself onto `.filter`. Runs after
/// forEach→for-of lowering, so both loop spellings participate.
pub(super) fn rewrite_push_loop(
    declaration: &Rc<TreeNode>,
    loop_node: &Rc<TreeNode>,
) -> Option<Rc<TreeNode>> {
    let (accumulator_binding, accumulator_init) = single_declarator(declaration)?;
    let accumulator_init = accumulator_init?;
    if accumulator_init.kind != "ArrayExpression" || !accumulator_init.children.is_empty() {
        return None;
    }
    let accumulator = accumulator_binding.label.clone();

    if loop_node.label != "ForOfStatement" || loop_node.children.len() != 3 {
        return None;
    }
    let (left, iterated, body) =
        (&loop_node.children[0], &loop_node.children[1], &loop_node.children[2]);
    let (element_binding, element_init) = single_declarator(left)?;
    if element_init.is_some() {
        return None;
    }
    if tree_mentions_identifier(iterated, &accumulator) {
        return None;
    }
    if body.kind != "BlockStatement" || body.children.is_empty() {
        return None;
    }

    let push_argument_of = |stmt: &Rc<TreeNode>| -> Option<Rc<TreeNode>> {
        if stmt.kind != "ExpressionStatement" || stmt.children.len() != 1 {
            return None;
        }
        let call = &stmt.children[0];
        if call.label != "CallExpression" || call.children.len() != 2 {
            return None;
        }
        let callee = &call.children[0];
        if callee.label != "."
            || callee.children.len() != 2
            || callee.children[0].label != accumulator
            || callee.children[0].kind != "Identifier"
            || callee.children[1].label != "push"
        {
            return None;
        }
        Some(Rc::clone(&call.children[1]))
    };

    let (method, callback_body_expr) = match body.children.as_slice() {
        // out.push(E)
        [statement] => {
            let argument = push_argument_of(statement)?;
            if tree_mentions_identifier(&argument, &accumulator) {
                return None;
            }
            ("map", argument)
        }
        // if (!COND) { continue; }  out.push(x)  — the element itself,
        // pushed when the condition holds. (This is the shape a loop body
        // `if (COND) { out.push(x) }` takes: see `normalize_control_flow`.)
        [guard, statement] => {
            let skips = guard.kind == "IfStatement"
                && guard.children.len() == 2
                && matches!(
                    guard.children[1].children.as_slice(),
                    [only] if is_bare_exit(only, "ContinueStatement")
                );
            if !skips {
                return None;
            }
            let argument = push_argument_of(statement)?;
            if argument.kind != "Identifier" || argument.label != element_binding.label {
                return None;
            }
            let condition = negate_test_node(&guard.children[0]);
            if tree_mentions_identifier(&condition, &accumulator) {
                return None;
            }
            ("filter", condition)
        }
        _ => return None,
    };

    // const out = xs.<method>((x) => { return E; });
    let mut arrow = make_node("ArrowFunction", "ArrowFunctionExpression");
    let mut parameter = make_node("Parameter", "Parameter");
    parameter.add_child(Rc::clone(element_binding));
    arrow.add_child(Rc::new(parameter));
    let mut arrow_block = make_node("BlockStatement", "BlockStatement");
    let mut return_node = make_node("ReturnStatement", "ReturnStatement");
    return_node.add_child(callback_body_expr);
    arrow_block.add_child(Rc::new(return_node));
    arrow.add_child(Rc::new(arrow_block));

    let mut member = make_node(".", "StaticMemberExpression");
    member.add_child(Rc::clone(iterated));
    member.add_child(leaf(method, "Identifier"));

    let mut call = make_node("CallExpression", "CallExpression");
    call.add_child(Rc::new(member));
    call.add_child(Rc::new(arrow));

    let mut declarator = make_node("VariableDeclarator", "VariableDeclarator");
    declarator.add_child(Rc::clone(accumulator_binding));
    declarator.add_child(Rc::new(call));
    let mut decl = make_node(&declaration.label, "VariableDeclaration");
    decl.add_child(Rc::new(declarator));
    Some(Rc::new(decl))
}

/// Whether a converted expression is a boolean whatever its operands are:
/// a comparison, a negation, a boolean literal, or `&&`/`||` of such.
pub(super) fn node_is_boolean(node: &TreeNode) -> bool {
    match node.kind {
        "BinaryExpression" => matches!(
            node.label.as_str(),
            "StrictEquality"
                | "StrictInequality"
                | "Equality"
                | "Inequality"
                | "LessThan"
                | "LessEqualThan"
                | "GreaterThan"
                | "GreaterEqualThan"
                | "In"
                | "Instanceof"
        ),
        "UnaryExpression" => node.label == "LogicalNot",
        "BooleanLiteral" | "PrivateInExpression" => true,
        "LogicalExpression" => {
            matches!(node.label.as_str(), "And" | "Or")
                && node.children.iter().all(|child| node_is_boolean(child))
        }
        _ => false,
    }
}

/// The boolean that says whether the converted test `node` holds: the test
/// itself where it is a boolean already, `!!test` otherwise.
pub(super) fn as_boolean_value(node: Rc<TreeNode>) -> Rc<TreeNode> {
    if node_is_boolean(&node) {
        return node;
    }
    let mut inner = make_node("LogicalNot", "UnaryExpression");
    inner.add_child(node);
    let mut outer = make_node("LogicalNot", "UnaryExpression");
    outer.add_child(Rc::new(inner));
    Rc::new(outer)
}

/// TreeNode-level "control cannot continue" check, mirroring
/// [`statement_always_terminates`] for already-converted nodes.
pub(super) fn node_always_terminates(node: &TreeNode) -> bool {
    match node.kind {
        "ReturnStatement" | "ThrowStatement" | "BreakStatement" | "ContinueStatement" => true,
        "BlockStatement" => node.children.last().is_some_and(|last| node_always_terminates(last)),
        "IfStatement" => {
            node.children.len() == 3
                && node_always_terminates(&node.children[1])
                && node_always_terminates(&node.children[2])
        }
        _ => false,
    }
}

/// What happens when control reaches the end of a statement list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fallthrough {
    /// The list is a block inside something else: what follows the block
    /// runs next.
    Next,
    /// The list is a function body: the function returns.
    Return,
    /// The list is a loop body: the next iteration begins.
    Continue,
}

impl Fallthrough {
    /// The kind — and label — of the bare jump that spells the fallthrough
    /// out: `return;` at the end of a function, `continue;` at the end of
    /// a loop body.
    fn exit_kind(self) -> Option<&'static str> {
        match self {
            Fallthrough::Next => None,
            Fallthrough::Return => Some("ReturnStatement"),
            Fallthrough::Continue => Some("ContinueStatement"),
        }
    }
}

/// `return;` or `continue;` — no value, no label.
fn is_bare_exit(node: &TreeNode, exit_kind: &str) -> bool {
    node.kind == exit_kind && node.label == exit_kind && node.children.is_empty()
}

fn block_node(statements: impl IntoIterator<Item = Rc<TreeNode>>) -> Rc<TreeNode> {
    let mut block = make_node("BlockStatement", "BlockStatement");
    for statement in statements {
        block.add_child(statement);
    }
    Rc::new(block)
}

/// `if (test) { consequent }`, with an `else` when `alternate` is given.
fn if_node(
    test: Rc<TreeNode>,
    consequent: Rc<TreeNode>,
    alternate: Option<Rc<TreeNode>>,
) -> Rc<TreeNode> {
    let mut node = make_node("IfStatement", "IfStatement");
    node.add_child(test);
    node.add_child(consequent);
    if let Some(alternate) = alternate {
        node.add_child(alternate);
    }
    Rc::new(node)
}

/// `left <operator> right`, as the parser nests a chain of one operator:
/// to the left.
fn logical_chain(label: &'static str, left: Rc<TreeNode>, right: &Rc<TreeNode>) -> Rc<TreeNode> {
    if right.kind == "LogicalExpression" && right.label == label && right.children.len() == 2 {
        let inner = logical_chain(label, left, &right.children[0]);
        return logical_chain(label, inner, &right.children[1]);
    }
    let mut node = make_node(label, "LogicalExpression");
    node.add_child(left);
    node.add_child(Rc::clone(right));
    Rc::new(node)
}

/// A converted test that holds exactly when `test` does not: the tree
/// counterpart of `negated_test_to_tree_node`, with the same normal forms
/// — equality operators flip, `&&`/`||` distribute, `!x` cancels.
pub(super) fn negate_test_node(test: &Rc<TreeNode>) -> Rc<TreeNode> {
    let relabeled = |label: &str| {
        let mut node = make_node(label, test.kind);
        node.source_span = test.source_span;
        for child in &test.children {
            node.add_child(Rc::clone(child));
        }
        Rc::new(node)
    };
    match (test.kind, test.label.as_str()) {
        ("BinaryExpression", "StrictEquality") => relabeled("StrictInequality"),
        ("BinaryExpression", "StrictInequality") => relabeled("StrictEquality"),
        ("BinaryExpression", "Equality") => relabeled("Inequality"),
        ("BinaryExpression", "Inequality") => relabeled("Equality"),
        ("LogicalExpression", "And" | "Or") if test.children.len() == 2 => {
            let label = if test.label == "And" { "Or" } else { "And" };
            let mut node = make_node(label, "LogicalExpression");
            node.add_child(negate_test_node(&test.children[0]));
            node.add_child(negate_test_node(&test.children[1]));
            Rc::new(node)
        }
        ("UnaryExpression", "LogicalNot") if test.children.len() == 1 => {
            Rc::clone(&test.children[0])
        }
        _ => {
            let mut node = make_node("LogicalNot", "UnaryExpression");
            node.add_child(Rc::clone(test));
            Rc::new(node)
        }
    }
}

/// How much of a converted test is spelled as a negation: its `!`, `!==`
/// and `!=` nodes, through `&&` and `||`. Of a test and its complement,
/// the one that weighs less is the positive form.
pub(super) fn negation_weight(test: &TreeNode) -> usize {
    match (test.kind, test.label.as_str()) {
        ("LogicalExpression", "And" | "Or") => {
            test.children.iter().map(|child| negation_weight(child)).sum()
        }
        ("UnaryExpression", "LogicalNot")
        | ("BinaryExpression", "StrictInequality" | "Inequality") => 1,
        _ => 0,
    }
}

/// A block that is one jump and nothing else: `{ return x; }`,
/// `{ throw e; }`, `{ continue; }`.
fn is_single_jump(statements: &[Rc<TreeNode>]) -> bool {
    matches!(
        statements,
        [only] if matches!(
            only.kind,
            "ReturnStatement" | "ThrowStatement" | "BreakStatement" | "ContinueStatement"
        )
    )
}

fn statements_terminate(statements: &[Rc<TreeNode>]) -> bool {
    statements.last().is_some_and(|last| node_always_terminates(last))
}

/// The statements of an `if`'s branch: those of a block, or the statement
/// itself (an `else if`).
fn branch_statements(branch: &Rc<TreeNode>) -> Vec<Rc<TreeNode>> {
    if branch.kind == "BlockStatement" {
        branch.children.clone()
    } else {
        vec![Rc::clone(branch)]
    }
}

/// Merge neighbouring guards that do the same thing:
///
/// ```text
/// if (a) { return x; }
/// if (b) { return x; }       ⇔    if (a || b) { return x; }
/// ```
///
/// The second test is only reached when the first fails, which is how `||`
/// evaluates its operands.
fn merge_equal_guards(nodes: &mut Vec<Rc<TreeNode>>) -> bool {
    let is_guard = |node: &TreeNode| {
        node.kind == "IfStatement"
            && node.children.len() == 2
            && node_always_terminates(&node.children[1])
    };
    let mut changed = false;
    let mut index = 0;
    while index + 1 < nodes.len() {
        let (first, second) = (&nodes[index], &nodes[index + 1]);
        if is_guard(first)
            && is_guard(second)
            && first.children[1].structurally_equals(&second.children[1])
        {
            let test = logical_chain("Or", Rc::clone(&first.children[0]), &second.children[0]);
            nodes[index] = if_node(test, Rc::clone(&first.children[1]), None);
            nodes.remove(index + 1);
            changed = true;
        } else {
            index += 1;
        }
    }
    changed
}

/// Bring the control flow of a statement list into one shape, whichever
/// way its branches were spelled. `fallthrough` says what reaching the end
/// of the list means.
///
/// A branch that leaves — returns, throws, breaks, continues — needs no
/// `else`: what follows it is the other branch. So every two-way choice
/// with a leaving branch is a *guard* followed by the rest, and the only
/// question is which branch is the guard:
///
///   * the one that is a single jump, when the other is not
///     (`if (!ok) { return; } work(); more();`, never
///     `if (ok) { work(); more(); return; } return;`): the rest stays at
///     the level it is at, where it lines up with the rest of a function
///     that lacks the guard;
///   * otherwise the one whose test is the positive form (see
///     [`negation_weight`]): `if (a === b) { return X; } return Y;` for
///     `if (a !== b) { return Y; } return X;`.
///
/// At the end of a function body or a loop body, falling through *is*
/// leaving, so there the rule also covers the spellings without a jump:
///
/// ```text
/// if (c) { A; B; }          ⇔    if (!c) { return; }  A; B;
/// if (c) { A; } else { B; } ⇔    if (c) { A; return; }  B;
/// A; return;                ⇔    A;
/// ```
///
/// This is the "replace nested conditional with guard clauses" refactoring
/// read as an equivalence. The flat side is the canonical one because the
/// tree distance aligns statements level by level: a body wrapped in a
/// condition shares no statement with the same body unwrapped.
pub(super) fn normalize_control_flow(nodes: &mut Vec<Rc<TreeNode>>, fallthrough: Fallthrough) {
    // Every rewrite below either removes a statement, removes a level of
    // nesting, or moves a test towards its positive form, so the loop
    // ends; the bound is a guard against a mistake in that argument.
    for _ in 0..64 {
        let mut changed = strip_trailing_exits(nodes, fallthrough);
        changed |= flatten_last_branch(nodes, fallthrough);
        changed |= merge_equal_guards(nodes);
        changed |= orient_guards(nodes, fallthrough);
        if !changed {
            break;
        }
    }
}

/// `A; return;` at the end of a function, `A; continue;` at the end of a
/// loop body: the jump says what happens anyway.
fn strip_trailing_exits(nodes: &mut Vec<Rc<TreeNode>>, fallthrough: Fallthrough) -> bool {
    let Some(exit_kind) = fallthrough.exit_kind() else {
        return false;
    };
    let before = nodes.len();
    while nodes.last().is_some_and(|last| is_bare_exit(last, exit_kind)) {
        nodes.pop();
    }
    nodes.len() != before
}

/// Turn an `if`/`else` one of whose branches leaves into a guard followed
/// by the other branch. At the end of a list that falls through to an
/// exit, both branches leave.
fn flatten_last_branch(nodes: &mut Vec<Rc<TreeNode>>, fallthrough: Fallthrough) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index < nodes.len() {
        let node = &nodes[index];
        if node.kind != "IfStatement" || node.children.len() != 3 {
            index += 1;
            continue;
        }
        let (test, consequent, alternate) =
            (&node.children[0], &node.children[1], &node.children[2]);
        let is_last = index + 1 == nodes.len();
        let implicit_exit = if is_last { fallthrough.exit_kind() } else { None };
        let replacement: Vec<Rc<TreeNode>> = if node_always_terminates(consequent) {
            let mut flat = vec![if_node(Rc::clone(test), Rc::clone(consequent), None)];
            flat.extend(branch_statements(alternate));
            flat
        } else if node_always_terminates(alternate) {
            let guard = block_node(branch_statements(alternate));
            let mut flat = vec![if_node(negate_test_node(test), guard, None)];
            flat.extend(branch_statements(consequent));
            flat
        } else if let Some(exit_kind) = implicit_exit {
            let mut guard = branch_statements(consequent);
            guard.push(leaf(exit_kind, exit_kind));
            normalize_control_flow(&mut guard, Fallthrough::Next);
            let mut flat = vec![if_node(Rc::clone(test), block_node(guard), None)];
            flat.extend(branch_statements(alternate));
            flat
        } else {
            index += 1;
            continue;
        };
        nodes.splice(index..=index, replacement);
        changed = true;
        // The statements spliced in are looked at next.
    }
    changed
}

/// Decide, for each guard, which of its two branches is the guard (see
/// [`normalize_control_flow`]). Guards are visited from the last one
/// back, so what follows a guard has its final shape when the guard is
/// judged. Returns after the first guard that changes.
fn orient_guards(nodes: &mut Vec<Rc<TreeNode>>, fallthrough: Fallthrough) -> bool {
    let exit_kind = fallthrough.exit_kind();
    for index in (0..nodes.len()).rev() {
        let guard = &nodes[index];
        if guard.kind != "IfStatement" || guard.children.len() != 2 {
            continue;
        }
        let (test, consequent) = (&guard.children[0], &guard.children[1]);
        if consequent.kind != "BlockStatement" {
            continue;
        }
        let tail = &nodes[index + 1..];

        if !node_always_terminates(consequent) {
            // A branch that falls through into a bare jump — `if (c) { A }
            // return;`, or `if (c) { A }` at the very end of a function or
            // loop body — skips to that jump when the test fails: the jump
            // is the guard. (An empty branch is no branch at all.)
            let jump = match tail {
                [] => exit_kind.map(|kind| leaf(kind, kind)),
                [only]
                    if is_bare_exit(only, "ReturnStatement")
                        || is_bare_exit(only, "ContinueStatement") =>
                {
                    Some(Rc::clone(only))
                }
                _ => None,
            };
            let Some(jump) = jump.filter(|_| !consequent.children.is_empty()) else {
                continue;
            };
            let flipped = if_node(negate_test_node(test), block_node([jump]), None);
            let released = consequent.children.clone();
            nodes.splice(index..=index, std::iter::once(flipped).chain(released));
            return true;
        }

        // Both branches leave: the tail by a jump of its own, or by
        // reaching the end of a function or loop body.
        if !(statements_terminate(tail) || exit_kind.is_some()) {
            continue;
        }
        let tail_is_jump = tail.is_empty() || is_single_jump(tail);
        let flip = match (is_single_jump(&consequent.children), tail_is_jump) {
            (true, false) => false,
            (false, true) => true,
            _ => negation_weight(&negate_test_node(test)) < negation_weight(test),
        };
        if !flip {
            continue;
        }
        // The rest becomes the guarded branch, ending in the jump it used
        // to reach by falling through; the old branch follows the guard.
        let mut guarded: Vec<Rc<TreeNode>> = tail.to_vec();
        if !statements_terminate(&guarded) {
            if let Some(exit_kind) = exit_kind {
                guarded.push(leaf(exit_kind, exit_kind));
            }
        }
        normalize_control_flow(&mut guarded, Fallthrough::Next);
        let flipped = if_node(negate_test_node(test), block_node(guarded), None);
        let released = consequent.children.clone();
        nodes.truncate(index);
        nodes.push(flipped);
        nodes.extend(released);
        return true;
    }
    false
}

/// TreeNode-level purity: labels/kinds that are safe to move across
/// adjacent statements (identifiers, literals, `this`, and static member
/// chains of those). Mirrors [`is_side_effect_free`] for converted nodes.
pub(super) fn node_is_pure_chain(node: &TreeNode) -> bool {
    match node.kind {
        "Identifier" | "BindingIdentifier" | "ThisExpression" | "StringLiteral"
        | "NumericLiteral" | "BooleanLiteral" | "NullLiteral" | "BigIntLiteral" => true,
        "StaticMemberExpression" if node.label == "." => {
            node.children.first().is_some_and(|object| node_is_pure_chain(object))
        }
        _ => false,
    }
}

pub(super) fn count_identifier_uses(node: &TreeNode, label: &str) -> usize {
    let own = usize::from(node.kind == "Identifier" && node.label == label);
    own + node.children.iter().map(|child| count_identifier_uses(child, label)).sum::<usize>()
}

/// Clone `node` with the single `Identifier` leaf labeled `label`
/// replaced by `replacement`. `replaced` flips when the substitution
/// happens so only the first occurrence is rewritten.
pub(super) fn substitute_identifier(
    node: &Rc<TreeNode>,
    label: &str,
    replacement: &Rc<TreeNode>,
    replaced: &mut bool,
) -> Rc<TreeNode> {
    if !*replaced && node.kind == "Identifier" && node.label == label {
        *replaced = true;
        return Rc::clone(replacement);
    }
    if node.children.is_empty() {
        return Rc::clone(node);
    }
    let mut fresh = make_node(&node.label, node.kind);
    fresh.source_span = node.source_span;
    for child in &node.children {
        fresh.add_child(substitute_identifier(child, label, replacement, replaced));
    }
    Rc::new(fresh)
}

/// Inline single-use pure-chain constants:
///
/// ```text
/// const id = payload.member_id;      return { id: payload.member_id };
/// return { id };                ⇒
/// ```
///
/// Only fires for canonical `§`-renamed locals whose initializer is a
/// pure chain (identifier / literal / `this` / static member access) and
/// that are referenced exactly once afterwards — then moving the read to
/// the use site cannot change behavior (modulo getters, an accepted
/// caveat shared with the destructuring lowering that feeds this pass).
pub(super) fn inline_single_use_constants(nodes: &mut Vec<Rc<TreeNode>>) {
    let mut index = 0;
    while index < nodes.len() {
        let Some((binding, Some(init))) = single_declarator(&nodes[index]) else {
            index += 1;
            continue;
        };
        if nodes[index].label != "ConstDeclaration"
            || !binding.label.starts_with('§')
            || !node_is_pure_chain(init)
        {
            index += 1;
            continue;
        }
        let label = binding.label.clone();
        let uses: usize =
            nodes[index + 1..].iter().map(|stmt| count_identifier_uses(stmt, &label)).sum();
        if uses != 1 {
            index += 1;
            continue;
        }
        let Some(use_offset) =
            nodes[index + 1..].iter().position(|stmt| count_identifier_uses(stmt, &label) > 0)
        else {
            index += 1;
            continue;
        };
        // Moving the read to the use site is only order-safe when nothing
        // in between can mutate what the chain reads: every intervening
        // statement must itself be a pure-chain const declaration (the
        // destructuring-lowering shape this pass exists for).
        let gap_is_pure = nodes[index + 1..index + 1 + use_offset].iter().all(|stmt| {
            matches!(single_declarator(stmt), Some((_, Some(init)))
                if stmt.label == "ConstDeclaration" && node_is_pure_chain(init))
        });
        if !gap_is_pure {
            index += 1;
            continue;
        }
        let init = Rc::clone(init);
        let mut replaced = false;
        let slot = &mut nodes[index + 1 + use_offset];
        *slot = substitute_identifier(slot, &label, &init, &mut replaced);
        nodes.remove(index);
        // Re-check the same index — the next statement may now qualify.
    }
}

/// Whether an initializer is a pure computation (no calls, construction,
/// awaits, or mutation anywhere) — such initializers commute with each
/// other, so declaration order between them is style, not behavior.
pub(super) fn node_is_reorderable_init(node: &TreeNode) -> bool {
    match node.kind {
        "CallExpression"
        | "NewExpression"
        | "AwaitExpression"
        | "YieldExpression"
        | "AssignmentExpression"
        | "UpdateExpression"
        | "TaggedTemplateExpression"
        | "ImportExpression" => false,
        _ => node.children.iter().all(|child| node_is_reorderable_init(child)),
    }
}

/// Order-canonicalize runs of consecutive, mutually independent, pure
/// `const` declarations by the structure of their initializers.
/// `const a = o.x; const b = o.y;` and `const b = o.y; const a = o.x;`
/// are the same code — sorting removes the incidental order (which the
/// destructuring lowering and hand-written spellings frequently disagree
/// on) so it stops costing tree distance. Binding names are excluded
/// from the sort key: they carry pre-relabel ordinals that differ by
/// construction.
pub(super) fn sort_reorderable_declarations(nodes: &mut [Rc<TreeNode>]) {
    fn init_sort_key(node: &TreeNode) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let (_, Some(init)) = single_declarator(node)? else {
            return None;
        };
        if node.label != "ConstDeclaration" || !node_is_reorderable_init(init) {
            return None;
        }
        fn walk(node: &TreeNode, hasher: &mut impl Hasher) {
            node.label.hash(hasher);
            node.kind.hash(hasher);
            node.children.len().hash(hasher);
            for child in &node.children {
                walk(child, hasher);
            }
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        walk(init, &mut hasher);
        Some(hasher.finish())
    }

    let mut index = 0;
    while index < nodes.len() {
        // Grow a run of sortable const declarations.
        let mut end = index;
        while end < nodes.len() && init_sort_key(&nodes[end]).is_some() {
            end += 1;
        }
        if end - index >= 2 {
            // Independence: no init may mention a binding declared inside
            // the run (that would be a real data dependency).
            let bindings: Vec<String> = nodes[index..end]
                .iter()
                .filter_map(|node| single_declarator(node).map(|(b, _)| b.label.clone()))
                .collect();
            let independent = nodes[index..end].iter().all(|node| {
                single_declarator(node).and_then(|(_, init)| init).is_some_and(|init| {
                    bindings.iter().all(|binding| !tree_mentions_identifier(init, binding))
                })
            });
            if independent {
                nodes[index..end].sort_by_key(|node| init_sort_key(node).unwrap_or(u64::MAX));
            }
        }
        index = end.max(index + 1);
    }
}

/// `const t = E; return t;` at the end of a block ⇔ `return E;`.
pub(super) fn rewrite_temp_return(nodes: &mut Vec<Rc<TreeNode>>) {
    let count = nodes.len();
    if count < 2 {
        return;
    }
    let Some((binding, Some(init))) = single_declarator(&nodes[count - 2]) else {
        return;
    };
    let return_node = &nodes[count - 1];
    if return_node.label != "ReturnStatement"
        || return_node.children.len() != 1
        || return_node.children[0].kind != "Identifier"
        || return_node.children[0].label != binding.label
    {
        return;
    }
    let mut replacement = make_node("ReturnStatement", "ReturnStatement");
    replacement.add_child(Rc::clone(init));
    nodes.truncate(count - 2);
    nodes.push(Rc::new(replacement));
}

/// `x = value;` as a statement, when `value` does not read `x`: the value.
fn plain_assignment_to<'a>(statement: &'a TreeNode, label: &str) -> Option<&'a Rc<TreeNode>> {
    if statement.kind != "ExpressionStatement" || statement.children.len() != 1 {
        return None;
    }
    let assignment = &statement.children[0];
    if assignment.kind != "AssignmentExpression"
        || assignment.label != "Assign"
        || assignment.children.len() != 2
    {
        return None;
    }
    let (target, value) = (&assignment.children[0], &assignment.children[1]);
    (target.kind == "Identifier"
        && target.label == label
        && !tree_mentions_identifier(value, label))
    .then_some(value)
}

fn declaration_of(label: &str, binding: &Rc<TreeNode>, value: &Rc<TreeNode>) -> Rc<TreeNode> {
    let mut declarator = make_node("VariableDeclarator", "VariableDeclarator");
    declarator.add_child(Rc::clone(binding));
    declarator.add_child(Rc::clone(value));
    let mut declaration = make_node(label, "VariableDeclaration");
    declaration.add_child(Rc::new(declarator));
    Rc::new(declaration)
}

/// Join a declaration with the assignment that initializes it:
///
/// ```text
/// let total;
/// …                     ⇒    …
/// total = 0;                 let total = 0;
/// ```
///
/// when nothing in between mentions the variable. A variable that is
/// assigned nowhere else was a constant all along.
fn merge_split_declarations(nodes: &mut Vec<Rc<TreeNode>>, cx: &ConversionContext) {
    let mut index = 0;
    while index < nodes.len() {
        let Some((binding, None)) = single_declarator(&nodes[index]) else {
            index += 1;
            continue;
        };
        let is_plain = matches!(nodes[index].label.as_str(), "LetDeclaration" | "ConstDeclaration");
        if !is_plain || !binding.label.starts_with('§') {
            index += 1;
            continue;
        }
        let label = binding.label.clone();
        let first_mention =
            nodes[index + 1..].iter().position(|stmt| tree_mentions_identifier(stmt, &label));
        let Some(use_index) = first_mention.map(|offset| index + 1 + offset) else {
            index += 1;
            continue;
        };
        let Some(value) = plain_assignment_to(&nodes[use_index], &label) else {
            index += 1;
            continue;
        };
        let kind = if cx.write_count(&label) == 1 { "ConstDeclaration" } else { "LetDeclaration" };
        let mut merged = (*declaration_of(kind, binding, value)).clone();
        merged.source_span = nodes[use_index].source_span;
        nodes[use_index] = Rc::new(merged);
        nodes.remove(index);
        // The statement now at `index` is looked at next.
    }
}

/// `if (a) { if (b) { … } }` ⇔ `if (a && b) { … }`, for an `if` without
/// `else` around nothing but another one — in the head of the statement
/// and in each of its `else if` arms.
fn collapse_nested_ifs(node: &Rc<TreeNode>) -> Option<Rc<TreeNode>> {
    if node.kind != "IfStatement" || node.children.len() < 2 {
        return None;
    }
    let mut changed = false;
    let mut test = Rc::clone(&node.children[0]);
    let mut consequent = Rc::clone(&node.children[1]);
    let alternate = node.children.get(2);
    if alternate.is_none() {
        while consequent.kind == "BlockStatement" && consequent.children.len() == 1 {
            let inner = &consequent.children[0];
            if inner.kind != "IfStatement" || inner.children.len() != 2 {
                break;
            }
            test = logical_chain("And", test, &inner.children[0]);
            consequent = Rc::clone(&inner.children[1]);
            changed = true;
        }
    }
    let collapsed_alternate =
        alternate.filter(|alt| alt.kind == "IfStatement").and_then(collapse_nested_ifs);
    if !changed && collapsed_alternate.is_none() {
        return None;
    }
    Some(if_node(test, consequent, collapsed_alternate.or_else(|| alternate.cloned())))
}

/// `if (a) { S } else if (b) { S } …` ⇔ `if (a || b) { S } …`: arms that
/// do the same thing are one arm.
fn merge_equal_arms(node: &Rc<TreeNode>) -> Option<Rc<TreeNode>> {
    if node.kind != "IfStatement" || node.children.len() != 3 {
        return None;
    }
    let (test, consequent, alternate) = (&node.children[0], &node.children[1], &node.children[2]);
    if alternate.kind != "IfStatement" {
        return None;
    }
    let alternate = merge_equal_arms(alternate).unwrap_or_else(|| Rc::clone(alternate));
    if alternate.children.len() >= 2 && consequent.structurally_equals(&alternate.children[1]) {
        let test = logical_chain("Or", Rc::clone(test), &alternate.children[0]);
        return Some(if_node(test, Rc::clone(consequent), alternate.children.get(2).cloned()));
    }
    (!Rc::ptr_eq(&alternate, &node.children[2]))
        .then(|| if_node(Rc::clone(test), Rc::clone(consequent), Some(alternate)))
}

/// `true` or `false`, as a converted literal.
fn boolean_literal(node: &TreeNode) -> Option<bool> {
    match (node.kind, node.label.as_str()) {
        ("BooleanLiteral", "true") => Some(true),
        ("BooleanLiteral", "false") => Some(false),
        _ => None,
    }
}

/// The boolean a test stands for, when the code spells it out as two
/// branches that hold `true` and `false`: the test, or its negation.
fn spelled_out_boolean(
    test: &Rc<TreeNode>,
    when_true: bool,
    otherwise: bool,
) -> Option<Rc<TreeNode>> {
    match (when_true, otherwise) {
        (true, false) => Some(as_boolean_value(Rc::clone(test))),
        (false, true) => Some(as_boolean_value(negate_test_node(test))),
        _ => None,
    }
}

/// `if (c) { x = true; } else { x = false; }` ⇔ `x = c;` (as a boolean).
fn rewrite_boolean_assignment(node: &Rc<TreeNode>) -> Option<Rc<TreeNode>> {
    if node.kind != "IfStatement" || node.children.len() != 3 {
        return None;
    }
    let assignment_of = |branch: &Rc<TreeNode>| -> Option<(Rc<TreeNode>, bool)> {
        if branch.kind != "BlockStatement" || branch.children.len() != 1 {
            return None;
        }
        let statement = &branch.children[0];
        if statement.kind != "ExpressionStatement" || statement.children.len() != 1 {
            return None;
        }
        let assignment = &statement.children[0];
        if assignment.kind != "AssignmentExpression"
            || assignment.label != "Assign"
            || assignment.children.len() != 2
        {
            return None;
        }
        Some((Rc::clone(&assignment.children[0]), boolean_literal(&assignment.children[1])?))
    };
    let (target, when_true) = assignment_of(&node.children[1])?;
    let (other_target, otherwise) = assignment_of(&node.children[2])?;
    if !target.structurally_equals(&other_target) || !node_is_pure_chain(&target) {
        return None;
    }
    let value = spelled_out_boolean(&node.children[0], when_true, otherwise)?;
    let mut assignment = make_node("Assign", "AssignmentExpression");
    assignment.add_child(target);
    assignment.add_child(value);
    let mut statement = make_node("ExpressionStatement", "ExpressionStatement");
    statement.add_child(Rc::new(assignment));
    Some(Rc::new(statement))
}

/// `if (c) { return true; } return false;` ⇔ `return c;` (as a boolean).
fn rewrite_boolean_returns(nodes: &mut Vec<Rc<TreeNode>>) {
    let returned_literal = |statement: &TreeNode| -> Option<bool> {
        (statement.kind == "ReturnStatement" && statement.children.len() == 1)
            .then(|| boolean_literal(&statement.children[0]))
            .flatten()
    };
    let mut index = 0;
    while index + 1 < nodes.len() {
        let guard = &nodes[index];
        let value = (guard.kind == "IfStatement"
            && guard.children.len() == 2
            && guard.children[1].kind == "BlockStatement"
            && guard.children[1].children.len() == 1)
            .then(|| {
                let when_true = returned_literal(&guard.children[1].children[0])?;
                let otherwise = returned_literal(&nodes[index + 1])?;
                spelled_out_boolean(&guard.children[0], when_true, otherwise)
            })
            .flatten();
        if let Some(value) = value {
            let mut statement = make_node("ReturnStatement", "ReturnStatement");
            statement.add_child(value);
            nodes[index] = Rc::new(statement);
            // Nothing runs after a `return`.
            nodes.truncate(index + 1);
        }
        index += 1;
    }
}

/// Run the statement-list peepholes over a freshly built block body, whose
/// end `fallthrough` describes.
pub(super) fn normalize_statement_nodes(
    nodes: &mut Vec<Rc<TreeNode>>,
    cx: &ConversionContext,
    fallthrough: Fallthrough,
) {
    if !cx.canonical {
        return;
    }
    for slot in nodes.iter_mut() {
        if let Some(rewritten) = rewrite_index_loop(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = collapse_nested_ifs(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = merge_equal_arms(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = rewrite_boolean_assignment(slot) {
            *slot = rewritten;
        }
    }
    merge_split_declarations(nodes, cx);
    inline_single_use_constants(nodes);
    let mut index = 0;
    while index + 1 < nodes.len() {
        if let Some(replacement) = rewrite_push_loop(&nodes[index], &nodes[index + 1]) {
            nodes[index] = replacement;
            nodes.remove(index + 1);
        } else {
            index += 1;
        }
    }
    sort_reorderable_declarations(nodes);
    rewrite_temp_return(nodes);
    rewrite_boolean_returns(nodes);
    normalize_control_flow(nodes, fallthrough);
}
