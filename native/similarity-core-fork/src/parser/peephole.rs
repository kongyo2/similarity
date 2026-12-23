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
/// (with `i` unused elsewhere) into `for (const x of xs) { … }` — and the
/// loop whose index does nothing but read the element (`use(xs[i])`) into
/// the same loop over the elements (`prefer-for-of`). All the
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
    let is_element_read = |access: &TreeNode| {
        access.label == "[]"
            && access.children.len() == 2
            && access.children[0].structurally_equals(iterated)
            && access.children[1].label == index_label
            && access.children[1].kind == "Identifier"
    };
    let for_of = |declaration_label: &str, binding: Rc<TreeNode>, statements: Vec<Rc<TreeNode>>| {
        let mut for_node = make_node("ForOfStatement", "ForOfStatement");
        let mut decl = make_node(declaration_label, "VariableDeclaration");
        let mut declarator = make_node("VariableDeclarator", "VariableDeclarator");
        declarator.add_child(binding);
        decl.add_child(Rc::new(declarator));
        for_node.add_child(Rc::new(decl));
        for_node.add_child(Rc::clone(iterated));
        for_node.add_child(block_node(statements));
        Rc::new(for_node)
    };

    // The element has a name: it becomes the loop variable, declared the
    // way the element was — a body that reassigns it still does.
    let first = &body.children[0];
    if let Some((element_binding, Some(element_init))) = single_declarator(first) {
        if is_element_read(element_init)
            && !body.children[1..].iter().any(|stmt| tree_mentions_identifier(stmt, &index_label))
        {
            return Some(for_of(
                &first.label,
                Rc::clone(element_binding),
                body.children[1..].to_vec(),
            ));
        }
    }

    // The element has no name: the index takes its place wherever it
    // reads the element, which must be all it does — and it must do that:
    // a loop that never reads the element counts, and what it counts is
    // not what `for…of` yields for a string or a list that is no iterable.
    // The body may not write into the list either (`xs[0] = 9; use(xs[i])`
    // reads what was written, where the loop variable holds the element
    // from before).
    let reads_the_element =
        body.children.iter().any(|stmt| tree_mentions_identifier(stmt, &index_label));
    if !reads_the_element || body.children.iter().any(|stmt| writes_into(stmt, iterated)) {
        return None;
    }
    let element = leaf(&index_label, "Identifier");
    let statements: Option<Vec<Rc<TreeNode>>> = body
        .children
        .iter()
        .map(|stmt| element_reads_replaced(stmt, &is_element_read, &index_label, &element))
        .collect();
    Some(for_of("ConstDeclaration", leaf(&index_label, "BindingIdentifier"), statements?))
}

/// Whether `node` assigns to `list` or to a slot or property of it:
/// `xs = ys`, `xs[0] = v`, `xs.length = 0`, `delete xs[0]`, also as one
/// target of a destructuring or as the head of a loop.
fn writes_into(node: &TreeNode, list: &TreeNode) -> bool {
    let is_part = |target: &Rc<TreeNode>| {
        target.structurally_equals(list)
            || (matches!(target.label.as_str(), "." | "[]")
                && target.children.first().is_some_and(|object| object.structurally_equals(list)))
    };
    let written = match node.kind {
        "AssignmentExpression"
        | "UpdateExpression"
        | "AssignmentPattern"
        | "ForOfStatement"
        | "ForInStatement" => node.children.first().is_some_and(is_part),
        "UnaryExpression" if node.label == "Delete" => node.children.first().is_some_and(is_part),
        "ArrayAssignmentTarget"
        | "ObjectAssignmentTarget"
        | "AssignmentTargetProperty"
        | "RestElement" => node.children.iter().any(is_part),
        _ => false,
    };
    written || node.children.iter().any(|child| writes_into(child, list))
}

/// `node` with every read of the iterated element (`xs[i]`, as told by
/// `is_element_read`) replaced by `element` — or `None` when the index is
/// used for anything else: on its own, to write the element (`xs[i] = v`,
/// `xs[i]++`, `delete xs[i]`), or in a function, which reads `xs[i]` when
/// it is called — what the array holds by then — where the loop variable
/// would hold the element of the pass that made the function.
fn element_reads_replaced(
    node: &Rc<TreeNode>,
    is_element_read: &dyn Fn(&TreeNode) -> bool,
    index_label: &str,
    element: &Rc<TreeNode>,
) -> Option<Rc<TreeNode>> {
    if is_element_read(node) {
        return Some(Rc::clone(element));
    }
    if runs_later(node) && tree_mentions_identifier(node, index_label) {
        return None;
    }
    if (node.kind == "Identifier" || node.kind == "BindingIdentifier") && node.label == index_label
    {
        return None;
    }
    if node.children.is_empty() {
        return Some(Rc::clone(node));
    }
    // What a node writes to is not read: its first child, for an
    // assignment, a step, a target with a default or the head of a loop
    // (`for (xs[i] of …)`); anything, for a `delete` or a destructuring.
    let writes_first = matches!(
        node.kind,
        "AssignmentExpression"
            | "UpdateExpression"
            | "AssignmentPattern"
            | "ForOfStatement"
            | "ForInStatement"
    );
    let writes_any = (node.kind == "UnaryExpression" && node.label == "Delete")
        || matches!(
            node.kind,
            "ArrayAssignmentTarget"
                | "ObjectAssignmentTarget"
                | "AssignmentTargetProperty"
                | "RestElement"
        );
    let mut fresh = make_node(&node.label, node.kind);
    fresh.source_span = node.source_span;
    for (position, child) in node.children.iter().enumerate() {
        if (writes_any || (writes_first && position == 0)) && is_element_read(child) {
            return None;
        }
        fresh.add_child(element_reads_replaced(child, is_element_read, index_label, element)?);
    }
    Some(Rc::new(fresh))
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

    let [statement] = body.children.as_slice() else {
        return None;
    };
    let (method, callback_body_expr) = if let Some(argument) = push_argument_of(statement) {
        if tree_mentions_identifier(&argument, &accumulator) {
            return None;
        }
        ("map", argument)
    } else if statement.kind == "IfStatement" && statement.children.len() == 2 {
        // if (COND) { out.push(x) }  — pushing the element itself.
        let condition = &statement.children[0];
        let then_block = &statement.children[1];
        if then_block.kind != "BlockStatement" || then_block.children.len() != 1 {
            return None;
        }
        let argument = push_argument_of(&then_block.children[0])?;
        if argument.kind != "Identifier" || argument.label != element_binding.label {
            return None;
        }
        if tree_mentions_identifier(condition, &accumulator) {
            return None;
        }
        ("filter", Rc::clone(condition))
    } else {
        return None;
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

/// A branch that only bails out: `{ throw e; }`, `{ return; }`,
/// `{ continue; }`, `{ break; }` — one jump that hands no value on. (A
/// `return` of a value is a result like any other: which of two results
/// comes first is decided by the test, not by their size, so two copies of
/// a function do not part ways when a branch of one grows a statement.)
fn is_bail_out(statements: &[Rc<TreeNode>]) -> bool {
    matches!(
        statements,
        [only] if matches!(only.kind, "ThrowStatement" | "BreakStatement" | "ContinueStatement")
            || (only.kind == "ReturnStatement" && only.children.is_empty())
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
/// **Leaving with a value** (`return x`, `throw`, `break`). A branch that
/// leaves needs no `else`: what follows it is the other branch. So every
/// two-way choice with such a branch is a *guard* followed by the rest,
/// and the only question is which branch is the guard:
///
///   * the one that only bails out — a `throw`, a `break` — when the
///     other does more (`if (x === null) { throw …; } work(x); return y;`,
///     never `if (x !== null) { work(x); return y; } throw …;`): the rest
///     stays at the level it is at;
///   * otherwise the one whose test is the positive form (see
///     [`negation_weight`]): `if (a === b) { return X; } return Y;` for
///     `if (a !== b) { return Y; } return X;`.
///
/// **Leaving without one.** At the end of a function body, `return;` is
/// what happens anyway, and at the end of a loop body, `continue;` is. A
/// jump that only says so is no statement of its own: the code it skips
/// is code that runs when the test fails.
///
/// ```text
/// if (!c) { return; }  A; B;     ⇔    if (c) { A; B; }
/// if (c) { A; return; }  B;      ⇔    if (c) { A; } else { B; }
/// A; return;                     ⇔    A;
/// ```
///
/// This is "replace nested conditional with guard clauses" read as an
/// equivalence, shown on the nested side — the side that says what the
/// code depends on. (Copies that differ by such a condition altogether —
/// one has the guard, the other does not — are told apart by the
/// distance, which can match a list of statements with the same list
/// inside an `if`.)
pub(super) fn normalize_control_flow(nodes: &mut Vec<Rc<TreeNode>>, fallthrough: Fallthrough) {
    // Every rewrite below either removes a statement or a jump, or moves a
    // test towards its positive form, so the loop ends; the bound is a
    // guard against a mistake in that argument.
    for _ in 0..64 {
        let mut changed = flatten_leaving_branches(nodes);
        changed |= structure_bare_exits(nodes, fallthrough);
        changed |= merge_equal_guards(nodes);
        changed |= orient_guards(nodes);
        if !changed {
            break;
        }
    }
}

/// Turn an `if`/`else` one of whose branches leaves into a guard followed
/// by the other branch.
fn flatten_leaving_branches(nodes: &mut Vec<Rc<TreeNode>>) -> bool {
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
        let replacement: Vec<Rc<TreeNode>> = if node_always_terminates(consequent) {
            let mut flat = vec![if_node(Rc::clone(test), Rc::clone(consequent), None)];
            flat.extend(branch_statements(alternate));
            flat
        } else if node_always_terminates(alternate) {
            let guard = block_node(branch_statements(alternate));
            let mut flat = vec![if_node(negate_test_node(test), guard, None)];
            flat.extend(branch_statements(consequent));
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

/// `if (test) { consequent } else { alternate }` on the positive form of
/// its test, an `else` that is nothing but an `if` hanging on as
/// `else if`, and an `if` around nothing but an `if` folded into it.
fn structured_if(
    test: &Rc<TreeNode>,
    consequent: Vec<Rc<TreeNode>>,
    alternate: Vec<Rc<TreeNode>>,
) -> Rc<TreeNode> {
    let branch = |statements: Vec<Rc<TreeNode>>| match statements.as_slice() {
        [only] if only.kind == "IfStatement" => Rc::clone(only),
        _ => block_node(statements),
    };
    let node = if alternate.is_empty() {
        if_node(Rc::clone(test), block_node(consequent), None)
    } else if consequent.is_empty()
        || negation_weight(&negate_test_node(test)) < negation_weight(test)
    {
        // Nothing to do when the test holds, or a test that reads better
        // the other way round: the branches change places.
        let consequent = (!consequent.is_empty()).then(|| branch(consequent));
        if_node(negate_test_node(test), block_node(alternate), consequent)
    } else {
        if_node(Rc::clone(test), block_node(consequent), Some(branch(alternate)))
    };
    collapse_nested_ifs(&node).unwrap_or(node)
}

/// Remove the jumps that only say what happens anyway (see
/// [`normalize_control_flow`]): at the end of the list, and at the end of
/// a branch, where what follows the `if` becomes its `else`.
fn structure_bare_exits(nodes: &mut Vec<Rc<TreeNode>>, fallthrough: Fallthrough) -> bool {
    let Some(exit_kind) = fallthrough.exit_kind() else {
        return false;
    };
    let before = nodes.len();
    while nodes.last().is_some_and(|last| is_bare_exit(last, exit_kind)) {
        nodes.pop();
    }
    let mut changed = nodes.len() != before;

    // The first `if` whose branch ends by leaving this way: everything
    // after it runs only when its test fails.
    let leaves = |node: &TreeNode| {
        node.kind == "IfStatement"
            && node.children.len() == 2
            && node.children[1].kind == "BlockStatement"
            && node.children[1].children.last().is_some_and(|last| is_bare_exit(last, exit_kind))
    };
    if let Some(index) = nodes.iter().position(|node| leaves(node)) {
        let guard = Rc::clone(&nodes[index]);
        let mut consequent = guard.children[1].children.clone();
        consequent.pop();
        let mut rest: Vec<Rc<TreeNode>> = nodes.split_off(index + 1);
        nodes.pop();
        // Both now end where the list ends.
        normalize_control_flow(&mut consequent, fallthrough);
        normalize_control_flow(&mut rest, fallthrough);
        if consequent.is_empty() && rest.is_empty() {
            // `if (test) { return; }` as the last statement: only the
            // test is left of it.
            nodes.push(if_node(Rc::clone(&guard.children[0]), block_node([]), None));
        } else {
            nodes.push(structured_if(&guard.children[0], consequent, rest));
        }
        return true;
    }

    // The branches of an `if` that ends the list end where the list ends.
    if let Some(last) = nodes.last() {
        if let Some(restructured) = structure_tail_branches(last, fallthrough) {
            *nodes.last_mut().expect("the list has a last statement") = restructured;
            changed = true;
        }
    }
    changed
}

/// The `if` statement `node` with each of its branches normalized as a
/// list that falls through the way the list around the statement does;
/// `None` when nothing changes.
fn structure_tail_branches(node: &Rc<TreeNode>, fallthrough: Fallthrough) -> Option<Rc<TreeNode>> {
    if node.kind != "IfStatement" || node.children.len() < 2 {
        return None;
    }
    let restructure = |branch: &Rc<TreeNode>| -> Option<Rc<TreeNode>> {
        if branch.kind == "IfStatement" {
            return structure_tail_branches(branch, fallthrough);
        }
        if branch.kind != "BlockStatement" {
            return None;
        }
        let mut statements = branch.children.clone();
        normalize_control_flow(&mut statements, fallthrough);
        let unchanged = statements.len() == branch.children.len()
            && statements.iter().zip(&branch.children).all(|(a, b)| Rc::ptr_eq(a, b));
        (!unchanged).then(|| block_node(statements))
    };
    let consequent = restructure(&node.children[1]);
    let alternate = node.children.get(2).and_then(restructure);
    if consequent.is_none() && alternate.is_none() {
        return None;
    }
    let rebuilt = if_node(
        Rc::clone(&node.children[0]),
        consequent.unwrap_or_else(|| Rc::clone(&node.children[1])),
        alternate.or_else(|| node.children.get(2).cloned()),
    );
    Some(collapse_nested_ifs(&rebuilt).unwrap_or(rebuilt))
}

/// Decide, for each guard whose branch and whose rest both leave, which
/// of the two is the guard (see [`normalize_control_flow`]). Guards are
/// visited from the last one back, so what follows a guard has its final
/// shape when the guard is judged. Returns after the first guard that
/// changes.
fn orient_guards(nodes: &mut Vec<Rc<TreeNode>>) -> bool {
    for index in (0..nodes.len()).rev() {
        let guard = &nodes[index];
        if guard.kind != "IfStatement" || guard.children.len() != 2 {
            continue;
        }
        let (test, consequent) = (&guard.children[0], &guard.children[1]);
        let tail = &nodes[index + 1..];
        if consequent.kind != "BlockStatement"
            || !node_always_terminates(consequent)
            || !statements_terminate(tail)
        {
            continue;
        }
        let flip = match (is_bail_out(&consequent.children), is_bail_out(tail)) {
            (true, false) => false,
            (false, true) => true,
            _ => negation_weight(&negate_test_node(test)) < negation_weight(test),
        };
        if !flip {
            continue;
        }
        // The rest becomes the guarded branch; the old branch follows the
        // guard.
        let mut guarded: Vec<Rc<TreeNode>> = tail.to_vec();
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

/// Whether a computation reads nothing but what the fragment itself
/// holds in variables: its locals and literals, combined by operators. No
/// call elsewhere can change what it yields.
fn node_reads_locals_only(node: &TreeNode) -> bool {
    match node.kind {
        "Identifier" => node.label.starts_with('§'),
        "StringLiteral" | "NumericLiteral" | "BooleanLiteral" | "NullLiteral" | "BigIntLiteral" => {
            true
        }
        "BinaryExpression" | "LogicalExpression" | "UnaryExpression" | "ConditionalExpression" => {
            node.children.iter().all(|child| node_reads_locals_only(child))
        }
        _ => false,
    }
}

/// Whether `node` assigns to — or steps, or loops over (`for (x of xs)`
/// with a variable declared before) — one of the variables `value` reads.
fn node_writes_operand_of(node: &TreeNode, value: &TreeNode) -> bool {
    let writes = matches!(
        node.kind,
        "AssignmentExpression" | "UpdateExpression" | "ForOfStatement" | "ForInStatement"
    ) && node.children.first().is_some_and(|target| {
        target.kind == "Identifier" && tree_mentions_identifier(value, &target.label)
    });
    writes
        || matches!(node.kind, "ArrayAssignmentTarget" | "ObjectAssignmentTarget")
        || node.children.iter().any(|child| node_writes_operand_of(child, value))
}

/// Whether `value` is worth the same after `passed` has run as before it:
/// `passed` changes nothing at all, or `value` is made of locals and
/// literals alone and `passed` neither assigns to one of those locals nor
/// can call a function that does.
pub(super) fn value_outlasts<'a>(
    value: &TreeNode,
    passed: impl IntoIterator<Item = &'a Rc<TreeNode>>,
    cx: &ConversionContext,
) -> bool {
    fn a_call_may_write(value: &TreeNode, cx: &ConversionContext) -> bool {
        (value.kind == "Identifier" && cx.call_may_write(&value.label))
            || value.children.iter().any(|child| a_call_may_write(child, cx))
    }
    let mut passed = passed.into_iter().filter(|node| !node_is_reorderable_init(node)).peekable();
    passed.peek().is_none()
        || (node_reads_locals_only(value)
            && !a_call_may_write(value, cx)
            && !passed.any(|node| node_writes_operand_of(node, value)))
}

/// Whether `node` is code that runs when it is called, not where it
/// stands: a function or a class.
fn runs_later(node: &TreeNode) -> bool {
    matches!(
        node.kind,
        "FunctionDeclaration"
            | "FunctionExpression"
            | "ArrowFunctionExpression"
            | "MethodDefinition"
            | "ClassDeclaration"
    )
}

/// Whether a function or class in `node` mentions the variable `label`.
fn captures(node: &TreeNode, label: &str) -> bool {
    if runs_later(node) {
        return tree_mentions_identifier(node, label);
    }
    node.children.iter().any(|child| captures(child, label))
}

/// Whether the one use of `label` in `node` is evaluated when `node` is,
/// and once: not inside a function, which runs later, nor inside a loop.
fn use_is_evaluated_in_place(node: &TreeNode, label: &str) -> bool {
    if node.kind == "Identifier" && node.label == label {
        return true;
    }
    let deferred = runs_later(node)
        || matches!(
            node.kind,
            "ForStatement"
                | "ForOfStatement"
                | "ForInStatement"
                | "WhileStatement"
                | "DoWhileStatement"
        );
    !deferred && node.children.iter().any(|child| use_is_evaluated_in_place(child, label))
}

/// Inline constants that are used once:
///
/// ```text
/// const id = payload.member_id;      return { id: payload.member_id };
/// return { id };                ⇒
///
/// const tax = subtotal * rate;       const total = subtotal + subtotal * rate;
/// const total = subtotal + tax; ⇒
/// ```
///
/// "Extract variable" and "inline variable" are the same code. Only fires
/// for canonical `§`-renamed constants that are referenced exactly once
/// afterwards, with nothing but other such constants declared in between,
/// and whose value is the same at the use as at the declaration:
///
///   * a pure chain (identifier / literal / `this` / static member
///     access) — modulo getters, an accepted caveat shared with the
///     destructuring lowering that feeds this pass;
///   * a computation over locals and literals (no property read, no
///     call), used where the statement that holds it is evaluated — not
///     in a loop or a function of that statement — and not after that
///     statement assigns to one of the locals.
///
/// A value that reads a local which a nested function assigns to stays
/// where it is unless the using statement calls nothing: `const y = x + 1;
/// return (bump(), y);` is not `return (bump(), x + 1);` when `bump` steps
/// `x`.
pub(super) fn inline_single_use_constants(nodes: &mut Vec<Rc<TreeNode>>, cx: &ConversionContext) {
    fn reads_what_a_call_may_change(value: &TreeNode, cx: &ConversionContext) -> bool {
        (value.kind == "Identifier" && cx.closure_writes(&value.label))
            || value.children.iter().any(|child| reads_what_a_call_may_change(child, cx))
    }
    let movable = |value: &TreeNode| node_is_pure_chain(value) || node_reads_locals_only(value);
    let mut index = 0;
    while index < nodes.len() {
        let Some((binding, Some(init))) = single_declarator(&nodes[index]) else {
            index += 1;
            continue;
        };
        if nodes[index].label != "ConstDeclaration"
            || !binding.label.starts_with('§')
            || !movable(init)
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
        // Moving the value to the use site is only order-safe when
        // nothing in between can change what it reads: every intervening
        // statement must itself be a constant of this kind.
        let gap_is_pure = nodes[index + 1..index + 1 + use_offset].iter().all(|stmt| {
            matches!(single_declarator(stmt), Some((_, Some(init)))
                if stmt.label == "ConstDeclaration" && movable(init))
        });
        let user = &nodes[index + 1 + use_offset];
        let use_is_safe = node_is_pure_chain(init)
            || (use_is_evaluated_in_place(user, &label) && !node_writes_operand_of(user, init));
        // A local that a nested function assigns to may change under any
        // call the using statement makes before it reads the value.
        let outlasts_calls =
            !reads_what_a_call_may_change(init, cx) || node_is_reorderable_init(user);
        if !gap_is_pure || !use_is_safe || !outlasts_calls {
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
/// other, so declaration order between them is style, not behavior. Told
/// of a statement, it says that running the statement changes nothing.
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
        "UnaryExpression" if node.label == "Delete" => false,
        // `for await` awaits, and a head without a declaration (`for (x
        // of xs)`) assigns on every pass.
        "ForOfStatement" | "ForInStatement"
            if node.label == "ForAwaitOfStatement"
                || node.children.first().is_some_and(|head| head.kind != "VariableDeclaration") =>
        {
            false
        }
        _ => node.children.iter().all(|child| node_is_reorderable_init(child)),
    }
}

/// Whether the statement is a `const` whose value is a pure computation:
/// where among others of its kind it stands is style.
pub(crate) fn is_reorderable_declaration(node: &TreeNode) -> bool {
    node.label == "ConstDeclaration" && node_is_reorderable_init(node)
}

/// What orders a declaration among independent ones: its initializer, by
/// what a copy is least likely to change first. Two near-identical runs are
/// in near-identical order then: a constant that holds another number in the
/// copy, or reads another property, stays where it was, or close.
#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct InitializerOrder {
    /// The kind of every node, and how many children it has.
    shape: Vec<(&'static str, usize)>,
    /// Names, operators and the like.
    names: Vec<String>,
    /// The data.
    literals: Vec<String>,
    /// The ordinals of the locals it reads, which only tell `types[i]` from
    /// `values[i]`. A copy that declares one local more before them has all
    /// of them one higher, in the same order.
    locals: Vec<u32>,
}

impl InitializerOrder {
    fn of(initializer: &TreeNode) -> Self {
        let mut order = Self::default();
        order.read(initializer);
        order
    }

    fn read(&mut self, node: &TreeNode) {
        self.shape.push((node.kind, node.children.len()));
        match node.local() {
            Some((prefix, ordinal)) => {
                self.names.push(prefix.to_string());
                self.locals.push(ordinal);
            }
            None if node.kind.ends_with("Literal") => self.literals.push(node.label.clone()),
            None => self.names.push(node.label.clone()),
        }
        for child in &node.children {
            self.read(child);
        }
    }
}

/// Order-canonicalize runs of consecutive, mutually independent, pure
/// `const` declarations by the structure of their initializers.
/// `const a = o.x; const b = o.y;` and `const b = o.y; const a = o.x;`
/// are the same code — sorting removes the incidental order (which the
/// destructuring lowering and hand-written spellings frequently disagree
/// on) so it stops costing tree distance. Binding names take no part: they
/// carry pre-relabel ordinals that differ by construction.
pub(super) fn sort_reorderable_declarations(nodes: &mut [Rc<TreeNode>]) {
    fn initializer(node: &TreeNode) -> Option<&TreeNode> {
        let (_, init) = single_declarator(node)?;
        init.filter(|_| is_reorderable_declaration(node)).map(Rc::as_ref)
    }

    let mut index = 0;
    while index < nodes.len() {
        // Grow a run of sortable const declarations.
        let mut end = index;
        while end < nodes.len() && initializer(&nodes[end]).is_some() {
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
                nodes[index..end]
                    .sort_by_cached_key(|node| initializer(node).map(InitializerOrder::of));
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
///
/// An assignment finds the object it writes to before it evaluates the
/// value, the `if` after its test: for `state.current.flag`, a test that
/// can replace `state.current` makes the two write to different objects.
fn rewrite_boolean_assignment(node: &Rc<TreeNode>, cx: &ConversionContext) -> Option<Rc<TreeNode>> {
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
    let holder_is_found_alike = match target.children.first() {
        Some(holder) if holder.kind != "ThisExpression" => {
            value_outlasts(holder, [&node.children[0]], cx)
        }
        _ => true,
    };
    if !holder_is_found_alike {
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

/// The block `branch` with its last statement — an assignment to `label`,
/// the only mention of it — turned into the `return` of the value.
fn block_returning_assignment(branch: &Rc<TreeNode>, label: &str) -> Option<Rc<TreeNode>> {
    if branch.kind != "BlockStatement" {
        return None;
    }
    let (last, rest) = branch.children.split_last()?;
    let value = plain_assignment_to(last, label)?;
    if rest.iter().any(|statement| tree_mentions_identifier(statement, label)) {
        return None;
    }
    let mut returned = make_node("ReturnStatement", "ReturnStatement");
    returned.add_child(Rc::clone(value));
    Some(block_node(rest.iter().cloned().chain(std::iter::once(Rc::new(returned)))))
}

/// An `if` chain each of whose branches ends by assigning `label`, with
/// every such assignment turned into a `return`; and whether the chain
/// ends in an `else`, so that one of its branches always runs.
fn chain_returning_assignments(chain: &Rc<TreeNode>, label: &str) -> Option<(Rc<TreeNode>, bool)> {
    if chain.kind != "IfStatement" || chain.children.len() < 2 {
        return None;
    }
    let test = &chain.children[0];
    if tree_mentions_identifier(test, label) {
        return None;
    }
    let consequent = block_returning_assignment(&chain.children[1], label)?;
    let (alternate, total) = match chain.children.get(2) {
        None => (None, false),
        Some(alternate) if alternate.kind == "IfStatement" => {
            let (alternate, total) = chain_returning_assignments(alternate, label)?;
            (Some(alternate), total)
        }
        Some(alternate) => (Some(block_returning_assignment(alternate, label)?), true),
    };
    Some((if_node(Rc::clone(test), consequent, alternate), total))
}

/// A result collected in a variable and returned at the end is the result
/// returned where it is known:
///
/// ```text
/// let fee;                               if (vip) { return 0; }
/// if (vip) { fee = 0; }            ⇔     return base;
/// else { fee = base; }
/// return fee;
///
/// let label = user.name;                 if (user.nick) { return user.nick; }
/// if (user.nick) { label = user.nick; }  ⇔     return user.name;
/// return label;
/// ```
///
/// The second form needs an initial value that can be computed after the
/// tests as well as before them: one without calls or assignments, that
/// nothing between the declaration and the last test can change (`let
/// size = list.length; list.push(item); …` returns the length from before
/// the push).
fn sink_result_returns(nodes: &mut Vec<Rc<TreeNode>>, cx: &ConversionContext) {
    let count = nodes.len();
    if count < 3 {
        return;
    }
    let returned = &nodes[count - 1];
    let result = match (returned.kind, returned.children.as_slice()) {
        ("ReturnStatement", [result])
            if result.kind == "Identifier" && result.label.starts_with('§') =>
        {
            result
        }
        _ => return,
    };
    let label = result.label.as_str();
    let Some((chain, total)) = chain_returning_assignments(&nodes[count - 2], label) else {
        return;
    };
    // The declaration is the last mention of the variable before the chain.
    let Some(declared_at) =
        (0..count - 2).rev().find(|&index| tree_mentions_identifier(&nodes[index], label))
    else {
        return;
    };
    let Some((binding, initial)) = single_declarator(&nodes[declared_at]) else {
        return;
    };
    if binding.label != label {
        return;
    }
    let movable = |value: &Rc<TreeNode>| {
        node_is_reorderable_init(value) && !tree_mentions_identifier(value, label)
    };
    let fallback = match initial {
        // Overwritten on every path: only its evaluation could matter.
        Some(initial) if total => {
            if !movable(initial) {
                return;
            }
            None
        }
        // Returned after everything that ran since the declaration: the
        // statements in between, and every test of the chain.
        Some(initial) => {
            let mut tests = Vec::new();
            let mut link = Some(&nodes[count - 2]);
            while let Some(branch) = link.filter(|branch| branch.kind == "IfStatement") {
                tests.extend(branch.children.first());
                link = branch.children.get(2);
            }
            let passed = nodes[declared_at + 1..count - 2].iter().chain(tests);
            if !movable(initial) || !value_outlasts(initial, passed, cx) {
                return;
            }
            let mut returned = make_node("ReturnStatement", "ReturnStatement");
            returned.add_child(Rc::clone(initial));
            Some(Rc::new(returned))
        }
        None if total => None,
        // Some path returns the variable unassigned.
        None => return,
    };
    let mut rebuilt: Vec<Rc<TreeNode>> = Vec::with_capacity(count);
    rebuilt.extend(nodes[..declared_at].iter().cloned());
    rebuilt.extend(nodes[declared_at + 1..count - 2].iter().cloned());
    rebuilt.push(chain);
    rebuilt.extend(fallback);
    *nodes = rebuilt;
}

/// Whether a loop body holds a `continue` that resumes the loop itself: an
/// unlabeled one outside any loop nested in the body, or a labeled one
/// anywhere (which loop a label names is not looked up).
fn body_continues_loop(node: &TreeNode) -> bool {
    match node.kind {
        "ContinueStatement" => true,
        "FunctionDeclaration"
        | "FunctionExpression"
        | "ArrowFunctionExpression"
        | "MethodDefinition"
        | "ClassDeclaration" => false,
        "ForStatement" | "ForOfStatement" | "ForInStatement" | "WhileStatement"
        | "DoWhileStatement" => node.children.iter().any(|child| has_labeled_continue(child)),
        _ => node.children.iter().any(|child| body_continues_loop(child)),
    }
}

fn has_labeled_continue(node: &TreeNode) -> bool {
    (node.kind == "ContinueStatement" && node.label != node.kind)
        || node.children.iter().any(|child| has_labeled_continue(child))
}

/// The variable an expression statement assigns to or steps, when the
/// statement is nothing else: `i += 1;`, `node = node.next;`.
fn assigned_variable(statement: &TreeNode) -> Option<&str> {
    if statement.kind != "ExpressionStatement" || statement.children.len() != 1 {
        return None;
    }
    let assignment = &statement.children[0];
    if assignment.kind != "AssignmentExpression" {
        return None;
    }
    let target = assignment.children.first()?;
    (target.kind == "Identifier" && target.label.starts_with('§')).then_some(target.label.as_str())
}

/// A `while` loop that steps the variable its test reads as the last thing
/// it does is the `for` loop with that step:
///
/// ```text
/// let i = 0;                         for (let i = 0; i < n; i += 1) {
/// while (i < n) {              ⇔         use(i);
///   use(i);                          }
///   i += 1;
/// }
/// ```
///
/// (`for`-to-`while` is the conversion every catalogue of
/// semantics-preserving transformations lists first.) A `continue` in the
/// body would skip the step in the `while` and not in the `for`, so such a
/// loop stays as it is.
fn rewrite_counting_while(nodes: &mut Vec<Rc<TreeNode>>) {
    let mut index = 0;
    while index < nodes.len() {
        let node = &nodes[index];
        let stepped = (node.kind == "WhileStatement" && node.children.len() == 2)
            .then(|| {
                let (test, body) = (&node.children[0], &node.children[1]);
                let (step, rest) = body.children.split_last()?;
                let variable = assigned_variable(step)?;
                (body.kind == "BlockStatement"
                    && tree_mentions_identifier(test, variable)
                    && !rest.iter().any(|statement| body_continues_loop(statement)))
                .then(|| {
                    (
                        Rc::clone(test),
                        Rc::clone(&step.children[0]),
                        rest.to_vec(),
                        variable.to_string(),
                    )
                })
            })
            .flatten();
        let Some((test, step, mut body, variable)) = stepped else {
            index += 1;
            continue;
        };
        // The body ends where the step began.
        normalize_control_flow(&mut body, Fallthrough::Continue);
        let mut for_node = make_node("ForStatement", "ForStatement");
        for_node.source_span = nodes[index].source_span;
        // `let i = 0;` right before the loop is its initializer — unless
        // a function made in the loop holds on to the variable: the
        // `while` has one `i` for all of them, `for (let i …)` one per
        // pass.
        let declares_variable = |statement: &TreeNode| matches!(single_declarator(statement), Some((binding, Some(_))) if binding.label == variable);
        let captured = body.iter().chain([&test, &step]).any(|part| captures(part, &variable));
        let absorbed = index > 0 && declares_variable(&nodes[index - 1]) && !captured;
        if absorbed {
            for_node.add_child(Rc::clone(&nodes[index - 1]));
        }
        for_node.add_child(test);
        for_node.add_child(step);
        for_node.add_child(block_node(body));
        nodes[index] = Rc::new(for_node);
        if absorbed {
            nodes.remove(index - 1);
        } else {
            index += 1;
        }
    }
}

/// `while (true) { …; if (!c) break; }` is `do { … } while (c);`: the body
/// runs, then the test decides whether it runs again.
fn rewrite_do_while(node: &Rc<TreeNode>) -> Option<Rc<TreeNode>> {
    if node.kind != "WhileStatement" || node.children.len() != 2 {
        return None;
    }
    let (test, body) = (&node.children[0], &node.children[1]);
    if boolean_literal(test) != Some(true) || body.kind != "BlockStatement" {
        return None;
    }
    let (check, rest) = body.children.split_last()?;
    let stops = check.kind == "IfStatement"
        && check.children.len() == 2
        && matches!(
            check.children[1].children.as_slice(),
            [only] if only.kind == "BreakStatement" && only.label == only.kind
        );
    // A `continue` in the body would skip the check here and reach it in
    // a `do`-`while`.
    if !stops || rest.iter().any(|statement| body_continues_loop(statement)) {
        return None;
    }
    let mut rest = rest.to_vec();
    normalize_control_flow(&mut rest, Fallthrough::Continue);
    let mut loop_node = make_node("DoWhileStatement", "DoWhileStatement");
    loop_node.source_span = node.source_span;
    loop_node.add_child(block_node(rest));
    loop_node.add_child(negate_test_node(&check.children[0]));
    Some(Rc::new(loop_node))
}

/// `subject === <literal>` on a side-effect-free subject: the subject and
/// the literal.
fn literal_equality(test: &TreeNode) -> Option<(&Rc<TreeNode>, &Rc<TreeNode>)> {
    if test.kind != "BinaryExpression" || test.label != "StrictEquality" || test.children.len() != 2
    {
        return None;
    }
    let (subject, literal) = (&test.children[0], &test.children[1]);
    let is_literal = matches!(
        literal.kind,
        "StringLiteral" | "NumericLiteral" | "BooleanLiteral" | "NullLiteral" | "BigIntLiteral"
    );
    (is_literal && node_is_pure_chain(subject)).then_some((subject, literal))
}

/// Guards that test one value against different literals exclude each
/// other, so the order they are written in is the order of the cases in a
/// `switch` — style. A run of them is put in the order of its literals:
///
/// ```text
/// if (kind === "small") { return 1; }        if (kind === "large") { return 10; }
/// if (kind === "large") { return 10; }   ⇔   if (kind === "small") { return 1; }
/// ```
fn sort_exclusive_guards(nodes: &mut [Rc<TreeNode>]) {
    let guard_literal = |node: &Rc<TreeNode>| -> Option<(Rc<TreeNode>, (&'static str, String))> {
        if node.kind != "IfStatement"
            || node.children.len() != 2
            || !node_always_terminates(&node.children[1])
        {
            return None;
        }
        let (subject, literal) = literal_equality(&node.children[0])?;
        Some((Rc::clone(subject), (literal.kind, literal.label.clone())))
    };
    let mut start = 0;
    while start < nodes.len() {
        let Some((subject, first)) = guard_literal(&nodes[start]) else {
            start += 1;
            continue;
        };
        let mut literals = vec![first];
        let mut end = start + 1;
        while end < nodes.len() {
            match guard_literal(&nodes[end]) {
                Some((other, literal))
                    if other.structurally_equals(&subject) && !literals.contains(&literal) =>
                {
                    literals.push(literal);
                    end += 1;
                }
                _ => break,
            }
        }
        if end - start >= 2 {
            let mut run: Vec<(_, Rc<TreeNode>)> =
                literals.into_iter().zip(nodes[start..end].iter().cloned()).collect();
            run.sort_by(|a, b| a.0.cmp(&b.0));
            for (slot, (_, guard)) in nodes[start..end].iter_mut().zip(run) {
                *slot = guard;
            }
        }
        start = end;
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
    rewrite_counting_while(nodes);
    for slot in nodes.iter_mut() {
        if let Some(rewritten) = rewrite_index_loop(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = rewrite_do_while(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = collapse_nested_ifs(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = merge_equal_arms(slot) {
            *slot = rewritten;
        }
        if let Some(rewritten) = rewrite_boolean_assignment(slot, cx) {
            *slot = rewritten;
        }
    }
    merge_split_declarations(nodes, cx);
    inline_single_use_constants(nodes, cx);
    let mut index = 0;
    while index + 1 < nodes.len() {
        let method_call = rewrite_push_loop(&nodes[index], &nodes[index + 1]);
        if method_call.is_some() {
            cx.met_array_loop.set(true);
        }
        match method_call {
            Some(replacement) if cx.array_methods.get() => {
                nodes[index] = replacement;
                nodes.remove(index + 1);
            }
            _ => index += 1,
        }
    }
    sort_reorderable_declarations(nodes);
    sink_result_returns(nodes, cx);
    rewrite_temp_return(nodes);
    rewrite_boolean_returns(nodes);
    normalize_control_flow(nodes, fallthrough);
    sort_exclusive_guards(nodes);
}
