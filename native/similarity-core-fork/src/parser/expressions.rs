use oxc_ast::ast::{
    Argument, ArrayAssignmentTarget, ArrayExpressionElement, AssignmentOperator, AssignmentTarget,
    AssignmentTargetMaybeDefault, AssignmentTargetProperty, BinaryExpression, BinaryOperator,
    CallExpression, ChainElement, ComputedMemberExpression, ConditionalExpression, Expression,
    LogicalOperator, ObjectAssignmentTarget, ObjectPropertyKind, PrivateFieldExpression,
    PropertyKey, SimpleAssignmentTarget, Statement, StaticMemberExpression, UnaryOperator,
    UpdateOperator,
};
use oxc_span::GetSpan;
use oxc_syntax::identifier::is_identifier_name;
use std::rc::Rc;

use super::jsx::{jsx_element_to_tree_node, jsx_fragment_to_tree_node};
use super::lowering::{canonical_return_nodes, normalize_ternary};
use super::patterns::formal_parameters_to_tree_nodes;
use super::peephole::{as_boolean_value, value_outlasts};
use super::predicates::{
    boolean_call_argument, classify_nullish_test, classify_predicate, function_uses_own_receiver,
    is_literal_operand, is_side_effect_free, match_boolean_call, pure_expressions_equal,
    typeof_undefined_operand, NullishTest, Predicate,
};
use super::statements::{class_declaration_to_tree_node, function_body_to_tree_node};
use super::{leaf, make_node, stamp, strip_parentheses, ConversionContext};
use crate::tree::TreeNode;

pub(super) fn statement_value_expression_to_tree_node(
    expr: &Expression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    if cx.canonical {
        if let Expression::UpdateExpression(update) = strip_parentheses(expr) {
            let operator_label = match update.operator {
                UpdateOperator::Increment => "Addition",
                UpdateOperator::Decrement => "Subtraction",
            };
            let mut assign = make_node(operator_label, "AssignmentExpression");
            if let Some(target) = simple_assignment_target_to_tree_node(&update.argument, cx) {
                assign.add_child(target);
            }
            assign.add_child(leaf("1", "NumericLiteral"));
            return Some(Rc::new(assign));
        }
    }
    expression_to_tree_node(expr, cx)
}

pub(super) fn assignment_target_matches_expression(
    target: &AssignmentTarget,
    expr: &Expression,
) -> bool {
    match (target, strip_parentheses(expr)) {
        (
            AssignmentTarget::AssignmentTargetIdentifier(ident),
            Expression::Identifier(expr_ident),
        ) => ident.name == expr_ident.name,
        (
            AssignmentTarget::StaticMemberExpression(member),
            Expression::StaticMemberExpression(expr_member),
        ) => {
            !member.optional
                && !expr_member.optional
                && member.property.name == expr_member.property.name
                && is_side_effect_free(&member.object)
                && pure_expressions_equal(&member.object, &expr_member.object)
        }
        _ => false,
    }
}

pub(super) fn logical_assignment_node(
    operator: LogicalOperator,
    target: &AssignmentTarget,
    value: &Expression,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    let operator = match operator {
        LogicalOperator::Or => AssignmentOperator::LogicalOr,
        LogicalOperator::And => AssignmentOperator::LogicalAnd,
        LogicalOperator::Coalesce => AssignmentOperator::LogicalNullish,
    };
    let mut node = TreeNode::new(format!("{operator:?}"), "AssignmentExpression");
    if let Some(target) = assignment_target_to_tree_node(target, cx) {
        node.add_child(target);
    }
    if let Some(value) = expression_to_tree_node(value, cx) {
        node.add_child(value);
    }
    Rc::new(node)
}

pub(super) fn lower_object_assign_to_spread(
    call_expr: &CallExpression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    if call_expr.optional || call_expr.arguments.len() < 2 {
        return None;
    }
    let Expression::StaticMemberExpression(member) = strip_parentheses(&call_expr.callee) else {
        return None;
    };
    if member.optional || member.property.name.as_str() != "assign" {
        return None;
    }
    let Expression::Identifier(object_ident) = strip_parentheses(&member.object) else {
        return None;
    };
    if object_ident.name.as_str() != "Object" || cx.is_locally_bound(object_ident.span) {
        return None;
    }
    let first = call_expr.arguments[0].as_expression().map(strip_parentheses)?;
    let Expression::ObjectExpression(target) = first else {
        return None;
    };
    if !target.properties.is_empty() {
        return None;
    }

    let mut node = make_node("ObjectExpression", "ObjectExpression");
    for argument in call_expr.arguments.iter().skip(1) {
        match argument.as_expression().map(strip_parentheses) {
            Some(Expression::ObjectExpression(obj)) => {
                for prop in &obj.properties {
                    if let Some(child) = object_property_to_tree_node(prop, cx) {
                        node.add_child(child);
                    }
                }
            }
            Some(expr) => {
                let mut spread = make_node("SpreadProperty", "SpreadProperty");
                if let Some(child) = expression_to_tree_node(expr, cx) {
                    spread.add_child(child);
                }
                node.add_child(Rc::new(spread));
            }
            None => return None,
        }
    }
    Some(Rc::new(node))
}

pub(super) fn nullish_comparison_node(
    subject: &Expression,
    equal: bool,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    let label = if equal { "Equality" } else { "Inequality" };
    let mut node = make_node(label, "BinaryExpression");
    node.add_child(expression_to_tree_node(subject, cx)?);
    node.add_child(leaf("null", "NullLiteral"));
    Some(Rc::new(node))
}

pub(super) fn negated_expression_to_tree_node(
    expr: &Expression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    negated_test_to_tree_node(expr, cx).map(as_boolean_value)
}

pub(super) fn negated_test_to_tree_node(
    expr: &Expression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    let expr = strip_parentheses(expr);
    match classify_nullish_test(expr, cx) {
        Some(NullishTest::IsNullish(subject)) => {
            return nullish_comparison_node(subject, false, cx)
        }
        Some(NullishTest::NotNullish(subject)) => {
            return nullish_comparison_node(subject, true, cx)
        }
        None => {}
    }
    if let Some(test) = classify_predicate(expr) {
        let (answer, _) = predicate_answer(&test.predicate, cx)?;
        return Some(if test.negated { answer } else { logical_not(answer) });
    }
    if let Expression::BinaryExpression(bin) = expr {
        if let Some(node) = equality_comparison_node(bin, true, cx) {
            return Some(node);
        }
    }
    if let Expression::LogicalExpression(log) = expr {
        let distributed = match log.operator {
            LogicalOperator::And => Some("Or"),
            LogicalOperator::Or => Some("And"),
            LogicalOperator::Coalesce => None,
        };
        if let Some(label) = distributed {
            let mut node = make_node(label, "LogicalExpression");
            if let Some(child) = negated_test_to_tree_node(&log.left, cx) {
                node.add_child(child);
            }
            if let Some(child) = negated_test_to_tree_node(&log.right, cx) {
                node.add_child(child);
            }
            return Some(Rc::new(node));
        }
    }
    if let Expression::UnaryExpression(unary) = expr {
        if unary.operator == UnaryOperator::LogicalNot {
            return test_expression_to_tree_node(&unary.argument, cx);
        }
    }
    if let Some(inner) = match_boolean_call(expr, cx) {
        return negated_test_to_tree_node(inner, cx);
    }
    expression_to_tree_node(expr, cx).map(logical_not)
}

fn logical_not(operand: Rc<TreeNode>) -> Rc<TreeNode> {
    let mut node = make_node("LogicalNot", "UnaryExpression");
    node.add_child(operand);
    Rc::new(node)
}

fn predicate_answer(predicate: &Predicate, cx: &ConversionContext) -> Option<(Rc<TreeNode>, bool)> {
    match predicate {
        Predicate::Length(length) => Some((expression_to_tree_node(length, cx)?, false)),
        Predicate::Includes { object, value } => {
            let mut member = make_node(".", "StaticMemberExpression");
            member.add_child(expression_to_tree_node(object, cx)?);
            member.add_child(leaf("includes", "Identifier"));
            let mut call = make_node("CallExpression", "CallExpression");
            call.add_child(Rc::new(member));
            call.add_child(expression_to_tree_node(value, cx)?);
            Some((Rc::new(call), true))
        }
    }
}

fn equality_comparison_node(
    bin: &BinaryExpression,
    negate: bool,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    let (equal, mut strict) = match bin.operator {
        BinaryOperator::StrictEquality => (true, true),
        BinaryOperator::StrictInequality => (false, true),
        BinaryOperator::Equality => (true, false),
        BinaryOperator::Inequality => (false, false),
        _ => return None,
    };
    let typeof_operand = if cx.canonical { typeof_undefined_operand(bin, cx) } else { None };
    let (first, second) = if let Some(operand) = typeof_operand {
        strict = true;
        (expression_to_tree_node(operand, cx), Some(leaf("undefined", "Identifier")))
    } else {
        let (first, second) = if cx.canonical {
            equality_operand_order(&bin.left, &bin.right, cx)
        } else {
            (&bin.left, &bin.right)
        };
        (expression_to_tree_node(first, cx), expression_to_tree_node(second, cx))
    };
    let label = match (equal != negate, strict) {
        (true, true) => "StrictEquality",
        (false, true) => "StrictInequality",
        (true, false) => "Equality",
        (false, false) => "Inequality",
    };
    let mut node = make_node(label, "BinaryExpression");
    node.add_child(first?);
    node.add_child(second?);
    Some(Rc::new(node))
}

pub(super) fn boolean_value_to_tree_node(
    expr: &Expression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    test_expression_to_tree_node(expr, cx).map(as_boolean_value)
}

pub(super) fn equality_operand_order<'a, 'b>(
    left: &'b Expression<'a>,
    right: &'b Expression<'a>,
    cx: &ConversionContext,
) -> (&'b Expression<'a>, &'b Expression<'a>) {
    if is_literal_operand(left, cx) && !is_literal_operand(right, cx) {
        (right, left)
    } else {
        (left, right)
    }
}

pub(super) fn test_expression_to_tree_node(
    expr: &Expression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    if !cx.canonical {
        return expression_to_tree_node(expr, cx);
    }
    let expr = strip_parentheses(expr);
    match expr {
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
            negated_test_to_tree_node(&unary.argument, cx)
        }
        Expression::LogicalExpression(log) if log.operator != LogicalOperator::Coalesce => {
            match classify_nullish_test(expr, cx) {
                Some(NullishTest::IsNullish(subject)) => {
                    return nullish_comparison_node(subject, true, cx);
                }
                Some(NullishTest::NotNullish(subject)) => {
                    return nullish_comparison_node(subject, false, cx);
                }
                None => {}
            }
            let mut node = TreeNode::new(format!("{:?}", log.operator), "LogicalExpression");
            if let Some(left) = test_expression_to_tree_node(&log.left, cx) {
                node.add_child(left);
            }
            if let Some(right) = test_expression_to_tree_node(&log.right, cx) {
                node.add_child(right);
            }
            Some(stamp(Rc::new(node), expr.span()))
        }
        _ => {
            if let Some(test) = classify_predicate(expr) {
                let (answer, _) = predicate_answer(&test.predicate, cx)?;
                return Some(if test.negated { logical_not(answer) } else { answer });
            }
            match match_boolean_call(expr, cx) {
                Some(inner) => test_expression_to_tree_node(inner, cx),
                None => expression_to_tree_node(expr, cx),
            }
        }
    }
}

pub(super) fn expression_to_tree_node(
    expr: &Expression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    convert_expression(expr, cx).map(|node| stamp(node, expr.span()))
}

fn convert_expression(expr: &Expression, cx: &ConversionContext) -> Option<Rc<TreeNode>> {
    match expr {
        Expression::Identifier(ident) => {
            Some(leaf(&cx.identifier_label(ident.span, &ident.name), "Identifier"))
        }
        Expression::StringLiteral(str_lit) => {
            let label = format!("\"{}\"", str_lit.value.as_str());
            Some(leaf(&label, "StringLiteral"))
        }
        Expression::NumericLiteral(num_lit) => {
            let label = num_lit.value.to_string();
            Some(leaf(&label, "NumericLiteral"))
        }
        Expression::BooleanLiteral(bool_lit) => {
            let label = bool_lit.value.to_string();
            Some(leaf(&label, "BooleanLiteral"))
        }
        Expression::NullLiteral(_) => Some(leaf("null", "NullLiteral")),
        Expression::BigIntLiteral(big) => Some(leaf(big.value.as_str(), "BigIntLiteral")),
        Expression::RegExpLiteral(re) => {
            let label = format!("/{}/{}", re.regex.pattern.text.as_str(), re.regex.flags);
            Some(leaf(&label, "RegExpLiteral"))
        }
        Expression::TemplateLiteral(tpl) => {
            if cx.canonical {
                let first_quasi_empty = tpl
                    .quasis
                    .first()
                    .is_none_or(|q| q.value.cooked.as_deref().unwrap_or("").is_empty());
                let second_quasi_empty = tpl
                    .quasis
                    .get(1)
                    .is_none_or(|q| q.value.cooked.as_deref().unwrap_or("").is_empty());
                let needs_empty_head =
                    first_quasi_empty && !tpl.expressions.is_empty() && second_quasi_empty;

                let mut operands: Vec<Rc<TreeNode>> = Vec::new();
                if needs_empty_head {
                    operands.push(leaf("\"\"", "StringLiteral"));
                }
                for (index, quasi) in tpl.quasis.iter().enumerate() {
                    let cooked: &str = quasi.value.cooked.as_deref().unwrap_or("");
                    if !cooked.is_empty() {
                        operands.push(leaf(&format!("\"{cooked}\""), "StringLiteral"));
                    }
                    if let Some(inner_expr) = tpl.expressions.get(index) {
                        if let Some(child) = expression_to_tree_node(inner_expr, cx) {
                            operands.push(child);
                        }
                    }
                }
                return match operands.len() {
                    0 => Some(leaf("\"\"", "StringLiteral")),
                    1 => operands.pop(),
                    _ => {
                        let mut iter = operands.into_iter();
                        let mut chain = iter.next().expect("len checked above");
                        for operand in iter {
                            let mut add = make_node("Addition", "BinaryExpression");
                            add.add_child(chain);
                            add.add_child(operand);
                            chain = Rc::new(add);
                        }
                        Some(chain)
                    }
                };
            }
            let mut node = make_node("TemplateLiteral", "TemplateLiteral");
            for q in &tpl.quasis {
                let cooked: &str = q.value.cooked.as_deref().unwrap_or("");
                let label = format!("`{}`", cooked);
                node.add_child(leaf(&label, "TemplateElement"));
            }
            for inner_expr in &tpl.expressions {
                if let Some(child) = expression_to_tree_node(inner_expr, cx) {
                    node.add_child(child);
                }
            }
            Some(Rc::new(node))
        }
        Expression::TaggedTemplateExpression(tag) => {
            let mut node = make_node("TaggedTemplateExpression", "TaggedTemplateExpression");
            if let Some(callee) = expression_to_tree_node(&tag.tag, cx) {
                node.add_child(callee);
            }
            let mut tpl_node = make_node("TemplateLiteral", "TemplateLiteral");
            for q in &tag.quasi.quasis {
                let cooked: &str = q.value.cooked.as_deref().unwrap_or("");
                let label = format!("`{}`", cooked);
                tpl_node.add_child(leaf(&label, "TemplateElement"));
            }
            for inner_expr in &tag.quasi.expressions {
                if let Some(child) = expression_to_tree_node(inner_expr, cx) {
                    tpl_node.add_child(child);
                }
            }
            node.add_child(Rc::new(tpl_node));
            Some(Rc::new(node))
        }
        Expression::BinaryExpression(bin_expr) => {
            if cx.canonical {
                match classify_nullish_test(expr, cx) {
                    Some(NullishTest::IsNullish(subject)) => {
                        return nullish_comparison_node(subject, true, cx);
                    }
                    Some(NullishTest::NotNullish(subject)) => {
                        return nullish_comparison_node(subject, false, cx);
                    }
                    None => {}
                }
                if let Some(test) = classify_predicate(expr) {
                    let (answer, is_boolean) = predicate_answer(&test.predicate, cx)?;
                    return Some(if test.negated {
                        logical_not(answer)
                    } else if is_boolean {
                        answer
                    } else {
                        as_boolean_value(answer)
                    });
                }
            }
            if let Some(node) = equality_comparison_node(bin_expr, false, cx) {
                return Some(node);
            }
            let left = expression_to_tree_node(&bin_expr.left, cx);
            let right = expression_to_tree_node(&bin_expr.right, cx);
            type Operand = Option<Rc<TreeNode>>;
            let unnoticed = |quiet: &Expression, value: &Operand, other: &Operand| {
                is_side_effect_free(quiet)
                    && value.as_ref().is_some_and(|value| value_outlasts(value, other, cx))
            };
            let mirrored = match bin_expr.operator {
                BinaryOperator::GreaterThan => Some("LessThan"),
                BinaryOperator::GreaterEqualThan => Some("LessEqualThan"),
                _ => None,
            }
            .filter(|_| {
                cx.canonical
                    && (unnoticed(&bin_expr.left, &left, &right)
                        || unnoticed(&bin_expr.right, &right, &left))
            });
            let (label, first, second) = match mirrored {
                Some(label) => (label.to_string(), right, left),
                None => (format!("{:?}", bin_expr.operator), left, right),
            };
            let mut node = TreeNode::new(label, "BinaryExpression");
            for operand in [first, second].into_iter().flatten() {
                node.add_child(operand);
            }
            Some(Rc::new(node))
        }
        Expression::LogicalExpression(log_expr) => {
            if cx.canonical {
                match classify_nullish_test(expr, cx) {
                    Some(NullishTest::IsNullish(subject)) => {
                        return nullish_comparison_node(subject, true, cx);
                    }
                    Some(NullishTest::NotNullish(subject)) => {
                        return nullish_comparison_node(subject, false, cx);
                    }
                    None => {}
                }
            }
            let mut node = TreeNode::new(format!("{:?}", log_expr.operator), "LogicalExpression");
            if let Some(left_node) = expression_to_tree_node(&log_expr.left, cx) {
                node.add_child(left_node);
            }
            if let Some(right_node) = expression_to_tree_node(&log_expr.right, cx) {
                node.add_child(right_node);
            }
            Some(Rc::new(node))
        }
        Expression::AssignmentExpression(assign) => {
            if cx.canonical && assign.operator == AssignmentOperator::Assign {
                if let Expression::BinaryExpression(binary) = strip_parentheses(&assign.right) {
                    let operator_label = format!("{:?}", binary.operator);
                    let is_contractible = matches!(
                        operator_label.as_str(),
                        "Addition"
                            | "Subtraction"
                            | "Multiplication"
                            | "Division"
                            | "Remainder"
                            | "Exponential"
                            | "ShiftLeft"
                            | "ShiftRight"
                            | "ShiftRightZeroFill"
                            | "BitwiseOR"
                            | "BitwiseXOR"
                            | "BitwiseAnd"
                    );
                    if is_contractible
                        && assignment_target_matches_expression(&assign.left, &binary.left)
                    {
                        let mut node = TreeNode::new(operator_label, "AssignmentExpression");
                        if let Some(left_node) = assignment_target_to_tree_node(&assign.left, cx) {
                            node.add_child(left_node);
                        }
                        if let Some(right_node) = expression_to_tree_node(&binary.right, cx) {
                            node.add_child(right_node);
                        }
                        return Some(Rc::new(node));
                    }
                }
            }
            if cx.canonical && assign.operator == AssignmentOperator::Assign {
                if let Expression::LogicalExpression(logical) = strip_parentheses(&assign.right) {
                    if assignment_target_matches_expression(&assign.left, &logical.left) {
                        return Some(logical_assignment_node(
                            logical.operator,
                            &assign.left,
                            &logical.right,
                            cx,
                        ));
                    }
                }
            }
            let mut node = TreeNode::new(format!("{:?}", assign.operator), "AssignmentExpression");
            if let Some(left_node) = assignment_target_to_tree_node(&assign.left, cx) {
                node.add_child(left_node);
            }
            if let Some(right_node) = expression_to_tree_node(&assign.right, cx) {
                node.add_child(right_node);
            }
            Some(Rc::new(node))
        }
        Expression::UnaryExpression(unary) => {
            if cx.canonical {
                if unary.operator == UnaryOperator::LogicalNot {
                    return negated_expression_to_tree_node(&unary.argument, cx);
                }
                if unary.operator == UnaryOperator::Void && is_side_effect_free(&unary.argument) {
                    return Some(leaf("undefined", "Identifier"));
                }
            }
            let mut node = TreeNode::new(format!("{:?}", unary.operator), "UnaryExpression");
            if let Some(arg_node) = expression_to_tree_node(&unary.argument, cx) {
                node.add_child(arg_node);
            }
            Some(Rc::new(node))
        }
        Expression::UpdateExpression(update) => {
            let prefix_marker = if update.prefix { "prefix" } else { "postfix" };
            let label = format!("{:?}-{}", update.operator, prefix_marker);
            let mut node = TreeNode::new(label, "UpdateExpression");
            if let Some(arg_node) = simple_assignment_target_to_tree_node(&update.argument, cx) {
                node.add_child(arg_node);
            }
            Some(Rc::new(node))
        }
        Expression::ConditionalExpression(cond) => {
            if cx.canonical {
                let test = strip_parentheses(&cond.test);
                let consequent = strip_parentheses(&cond.consequent);
                let alternate = strip_parentheses(&cond.alternate);
                match boolean_literal_branches(cond) {
                    Some((true, false)) => return boolean_value_to_tree_node(test, cx),
                    Some((false, true)) => return negated_expression_to_tree_node(test, cx),
                    _ => {}
                }
                match classify_nullish_test(test, cx) {
                    Some(NullishTest::IsNullish(subject))
                        if pure_expressions_equal(subject, alternate) =>
                    {
                        let mut node = make_node("Coalesce", "LogicalExpression");
                        if let Some(child) = expression_to_tree_node(alternate, cx) {
                            node.add_child(child);
                        }
                        if let Some(child) = expression_to_tree_node(consequent, cx) {
                            node.add_child(child);
                        }
                        return Some(Rc::new(node));
                    }
                    Some(NullishTest::NotNullish(subject))
                        if pure_expressions_equal(subject, consequent) =>
                    {
                        let mut node = make_node("Coalesce", "LogicalExpression");
                        if let Some(child) = expression_to_tree_node(consequent, cx) {
                            node.add_child(child);
                        }
                        if let Some(child) = expression_to_tree_node(alternate, cx) {
                            node.add_child(child);
                        }
                        return Some(Rc::new(node));
                    }
                    _ => {}
                }
                if is_side_effect_free(test) {
                    let logical = if pure_expressions_equal(test, consequent) {
                        Some(("Or", alternate))
                    } else if pure_expressions_equal(test, alternate) {
                        Some(("And", consequent))
                    } else {
                        None
                    };
                    if let Some((label, other)) = logical {
                        let mut node = make_node(label, "LogicalExpression");
                        if let Some(child) = expression_to_tree_node(test, cx) {
                            node.add_child(child);
                        }
                        if let Some(child) = expression_to_tree_node(other, cx) {
                            node.add_child(child);
                        }
                        return Some(Rc::new(node));
                    }
                }
            }
            let mut node = make_node("ConditionalExpression", "ConditionalExpression");
            if cx.canonical {
                let normalized = normalize_ternary(cond, cx);
                if let Some(test_node) = normalized.render_test() {
                    node.add_child(test_node);
                }
                if let Some(cons_node) = expression_to_tree_node(normalized.consequent, cx) {
                    node.add_child(cons_node);
                }
                if let Some(alt_node) = expression_to_tree_node(normalized.alternate, cx) {
                    node.add_child(alt_node);
                }
                return Some(Rc::new(node));
            }
            if let Some(test_node) = expression_to_tree_node(&cond.test, cx) {
                node.add_child(test_node);
            }
            if let Some(cons_node) = expression_to_tree_node(&cond.consequent, cx) {
                node.add_child(cons_node);
            }
            if let Some(alt_node) = expression_to_tree_node(&cond.alternate, cx) {
                node.add_child(alt_node);
            }
            Some(Rc::new(node))
        }
        Expression::SequenceExpression(seq) => {
            let mut node = make_node("SequenceExpression", "SequenceExpression");
            for e in &seq.expressions {
                if let Some(child) = expression_to_tree_node(e, cx) {
                    node.add_child(child);
                }
            }
            Some(Rc::new(node))
        }
        Expression::ParenthesizedExpression(paren) => {
            expression_to_tree_node(&paren.expression, cx)
        }
        Expression::StaticMemberExpression(mem) => Some(static_member_node(mem, cx)),
        Expression::ComputedMemberExpression(mem) => Some(computed_member_node(mem, cx)),
        Expression::PrivateFieldExpression(mem) => Some(private_field_node(mem, cx)),
        Expression::CallExpression(call_expr) => Some(call_expression_node(call_expr, cx)),
        Expression::PrivateInExpression(private_in) => {
            let mut node = make_node("PrivateInExpression", "PrivateInExpression");
            node.add_child(leaf(
                &format!("#{}", private_in.left.name.as_str()),
                "PrivateIdentifier",
            ));
            if let Some(right_node) = expression_to_tree_node(&private_in.right, cx) {
                node.add_child(right_node);
            }
            Some(Rc::new(node))
        }
        Expression::JSXElement(element) => Some(jsx_element_to_tree_node(element, cx)),
        Expression::JSXFragment(fragment) => Some(jsx_fragment_to_tree_node(fragment, cx)),
        Expression::NewExpression(new_expr) => {
            let mut node = make_node("NewExpression", "NewExpression");
            if let Some(callee_node) = expression_to_tree_node(&new_expr.callee, cx) {
                node.add_child(callee_node);
            }
            for arg in &new_expr.arguments {
                if let Some(arg_node) = argument_to_tree_node(arg, cx) {
                    node.add_child(arg_node);
                }
            }
            Some(Rc::new(node))
        }
        Expression::AwaitExpression(await_expr) => {
            let mut node = make_node("AwaitExpression", "AwaitExpression");
            if let Some(arg_node) = expression_to_tree_node(&await_expr.argument, cx) {
                node.add_child(arg_node);
            }
            Some(Rc::new(node))
        }
        Expression::YieldExpression(yield_expr) => {
            let label =
                if yield_expr.delegate { "YieldDelegateExpression" } else { "YieldExpression" };
            let mut node = make_node(label, "YieldExpression");
            if let Some(arg) = &yield_expr.argument {
                if let Some(arg_node) = expression_to_tree_node(arg, cx) {
                    node.add_child(arg_node);
                }
            }
            Some(Rc::new(node))
        }
        Expression::ObjectExpression(obj) => {
            let mut node = make_node("ObjectExpression", "ObjectExpression");
            for prop in &obj.properties {
                if let Some(child) = object_property_to_tree_node(prop, cx) {
                    node.add_child(child);
                }
            }
            Some(Rc::new(node))
        }
        Expression::ArrayExpression(arr) => {
            let mut node = make_node("ArrayExpression", "ArrayExpression");
            for elem in &arr.elements {
                if let Some(child) = array_element_to_tree_node(elem, cx) {
                    node.add_child(child);
                }
            }
            Some(Rc::new(node))
        }
        Expression::ThisExpression(_) => Some(leaf("ThisExpression", "ThisExpression")),
        Expression::Super(_) => Some(leaf("Super", "Super")),
        Expression::MetaProperty(meta) => {
            let label = format!("{}.{}", meta.meta.name.as_str(), meta.property.name.as_str());
            Some(leaf(&label, "MetaProperty"))
        }
        Expression::ImportExpression(import_expr) => {
            let mut node = make_node("ImportExpression", "ImportExpression");
            if let Some(child) = expression_to_tree_node(&import_expr.source, cx) {
                node.add_child(child);
            }
            Some(Rc::new(node))
        }
        Expression::ChainExpression(chain) => {
            let mut node = make_node("ChainExpression", "ChainExpression");
            if let Some(child) = chain_element_to_tree_node(&chain.expression, cx) {
                node.add_child(child);
            }
            Some(Rc::new(node))
        }
        Expression::ArrowFunctionExpression(arrow) => {
            let label = if arrow.r#async { "AsyncArrowFunction" } else { "ArrowFunction" };
            let mut node = make_node(label, "ArrowFunctionExpression");

            for parameter in formal_parameters_to_tree_nodes(&arrow.params, cx) {
                node.add_child(parameter);
            }

            if arrow.expression {
                if let Some(Statement::ExpressionStatement(expr_stmt)) =
                    arrow.body.statements.first()
                {
                    if cx.canonical {
                        let mut block = make_node("BlockStatement", "BlockStatement");
                        for child in canonical_return_nodes(Some(&expr_stmt.expression), cx) {
                            block.add_child(child);
                        }
                        node.add_child(Rc::new(block));
                    } else if let Some(expr_node) =
                        expression_to_tree_node(&expr_stmt.expression, cx)
                    {
                        node.add_child(expr_node);
                    }
                }
            } else {
                if let Some(body_node) = function_body_to_tree_node(&arrow.body, cx) {
                    node.add_child(body_node);
                }
            }

            Some(Rc::new(node))
        }
        Expression::FunctionExpression(func) => {
            if cx.canonical
                && !func.generator
                && func.id.is_none()
                && !function_uses_own_receiver(func)
            {
                let label = if func.r#async { "AsyncArrowFunction" } else { "ArrowFunction" };
                let mut node = make_node(label, "ArrowFunctionExpression");
                for parameter in formal_parameters_to_tree_nodes(&func.params, cx) {
                    node.add_child(parameter);
                }
                if let Some(body) =
                    func.body.as_ref().and_then(|b| function_body_to_tree_node(b, cx))
                {
                    node.add_child(body);
                }
                return Some(Rc::new(node));
            }
            let label = if func.r#async {
                if func.generator {
                    "AsyncGeneratorFunctionExpression"
                } else {
                    "AsyncFunctionExpression"
                }
            } else if func.generator {
                "GeneratorFunctionExpression"
            } else {
                "FunctionExpression"
            };
            let mut node = make_node(label, "FunctionExpression");
            for parameter in formal_parameters_to_tree_nodes(&func.params, cx) {
                node.add_child(parameter);
            }
            if let Some(body) = &func.body {
                if let Some(b) = function_body_to_tree_node(body, cx) {
                    node.add_child(b);
                }
            }
            Some(Rc::new(node))
        }
        Expression::ClassExpression(class) => {
            class_declaration_to_tree_node(class, cx, "ClassExpression")
        }
        Expression::TSAsExpression(ts) => expression_to_tree_node(&ts.expression, cx),
        Expression::TSSatisfiesExpression(ts) => expression_to_tree_node(&ts.expression, cx),
        Expression::TSNonNullExpression(ts) => expression_to_tree_node(&ts.expression, cx),
        Expression::TSTypeAssertion(ts) => expression_to_tree_node(&ts.expression, cx),
        Expression::TSInstantiationExpression(ts) => expression_to_tree_node(&ts.expression, cx),
        _ => Some(leaf("Expression", "Expression")),
    }
}

pub(super) fn static_member_node(
    mem: &StaticMemberExpression,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    if cx.canonical && !mem.optional && is_global(&mem.object, "Number", cx) {
        if let name @ ("parseInt" | "parseFloat") = mem.property.name.as_str() {
            return leaf(name, "Identifier");
        }
    }
    static_member_target_node(mem, cx)
}

pub(super) fn static_member_target_node(
    mem: &StaticMemberExpression,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    let mut node = make_node(if mem.optional { "?." } else { "." }, "StaticMemberExpression");
    if let Some(obj_node) = expression_to_tree_node(&mem.object, cx) {
        node.add_child(obj_node);
    }
    node.add_child(leaf(mem.property.name.as_str(), "Identifier"));
    Rc::new(node)
}

pub(super) fn computed_member_node(
    mem: &ComputedMemberExpression,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    if let Some(at_call) = last_element_as_at_call(mem, cx) {
        return at_call;
    }
    element_access_node(mem, cx)
}

pub(super) fn element_access_node(
    mem: &ComputedMemberExpression,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    let mut node = make_node(if mem.optional { "?.[]" } else { "[]" }, "ComputedMemberExpression");
    if let Some(obj_node) = expression_to_tree_node(&mem.object, cx) {
        node.add_child(obj_node);
    }
    if let Some(prop_node) = expression_to_tree_node(&mem.expression, cx) {
        node.add_child(prop_node);
    }
    Rc::new(node)
}

pub(super) fn private_field_node(
    mem: &PrivateFieldExpression,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    let mut node = make_node(if mem.optional { "?.#" } else { ".#" }, "PrivateFieldExpression");
    if let Some(obj_node) = expression_to_tree_node(&mem.object, cx) {
        node.add_child(obj_node);
    }
    node.add_child(leaf(&format!("#{}", mem.field.name.as_str()), "PrivateIdentifier"));
    Rc::new(node)
}

fn last_element_as_at_call(
    mem: &ComputedMemberExpression,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    if !cx.canonical || mem.optional || !is_side_effect_free(&mem.object) {
        return None;
    }
    let Expression::BinaryExpression(bin) = strip_parentheses(&mem.expression) else {
        return None;
    };
    let (Expression::StaticMemberExpression(length_member), Expression::NumericLiteral(one)) =
        (strip_parentheses(&bin.left), strip_parentheses(&bin.right))
    else {
        return None;
    };
    let is_last_index = bin.operator == BinaryOperator::Subtraction
        && (one.value - 1.0).abs() < f64::EPSILON
        && !length_member.optional
        && length_member.property.name.as_str() == "length"
        && pure_expressions_equal(&mem.object, &length_member.object);
    if !is_last_index {
        return None;
    }

    let mut member = make_node(".", "StaticMemberExpression");
    if let Some(object) = expression_to_tree_node(&mem.object, cx) {
        member.add_child(object);
    }
    member.add_child(leaf("at", "Identifier"));
    let mut minus_one = make_node("UnaryNegation", "UnaryExpression");
    minus_one.add_child(leaf("1", "NumericLiteral"));
    let mut call = make_node("CallExpression", "CallExpression");
    call.add_child(Rc::new(member));
    call.add_child(Rc::new(minus_one));
    Some(Rc::new(call))
}

pub(super) fn call_expression_node(call: &CallExpression, cx: &ConversionContext) -> Rc<TreeNode> {
    if cx.canonical {
        if let Some(node) = lower_object_assign_to_spread(call, cx) {
            return node;
        }
        if let Some(argument) = boolean_call_argument(call, cx) {
            if let Some(node) = boolean_value_to_tree_node(argument, cx) {
                return node;
            }
        }
        if let Some(node) = lower_builtin_call(call, cx) {
            return node;
        }
    }
    let mut node =
        make_node(if call.optional { "?.()" } else { "CallExpression" }, "CallExpression");
    if let Some(callee_node) = expression_to_tree_node(&call.callee, cx) {
        node.add_child(callee_node);
    }
    for arg in &call.arguments {
        if let Some(arg_node) = argument_to_tree_node(arg, cx) {
            node.add_child(arg_node);
        }
    }
    Rc::new(node)
}

fn is_global(expr: &Expression, name: &str, cx: &ConversionContext) -> bool {
    matches!(
        strip_parentheses(expr),
        Expression::Identifier(ident) if ident.name == name && !cx.is_locally_bound(ident.span)
    )
}

fn lower_builtin_call(call: &CallExpression, cx: &ConversionContext) -> Option<Rc<TreeNode>> {
    if call.optional {
        return None;
    }
    let Expression::StaticMemberExpression(callee) = strip_parentheses(&call.callee) else {
        return None;
    };
    if callee.optional {
        return None;
    }
    let plain_arguments = |count: usize| -> Option<Vec<&Expression>> {
        (call.arguments.len() == count)
            .then(|| call.arguments.iter().map(Argument::as_expression).collect())
            .flatten()
    };
    match callee.property.name.as_str() {
        "pow" if is_global(&callee.object, "Math", cx) => {
            let arguments = plain_arguments(2)?;
            let is_bigint = |argument: &&Expression| {
                matches!(strip_parentheses(argument), Expression::BigIntLiteral(_))
            };
            if arguments.iter().any(is_bigint) {
                return None;
            }
            let mut node = make_node("Exponential", "BinaryExpression");
            node.add_child(expression_to_tree_node(arguments[0], cx)?);
            node.add_child(expression_to_tree_node(arguments[1], cx)?);
            Some(Rc::new(node))
        }
        "call" => {
            let Expression::StaticMemberExpression(method) = strip_parentheses(&callee.object)
            else {
                return None;
            };
            if method.optional || method.property.name.as_str() != "hasOwnProperty" {
                return None;
            }
            let holds_the_method = match strip_parentheses(&method.object) {
                Expression::ObjectExpression(object) => object.properties.is_empty(),
                Expression::StaticMemberExpression(prototype) => {
                    !prototype.optional
                        && prototype.property.name.as_str() == "prototype"
                        && is_global(&prototype.object, "Object", cx)
                }
                holder => is_global(holder, "Object", cx),
            };
            if !holds_the_method {
                return None;
            }
            let arguments = plain_arguments(2)?;
            let mut member = make_node(".", "StaticMemberExpression");
            member.add_child(leaf("Object", "Identifier"));
            member.add_child(leaf("hasOwn", "Identifier"));
            let mut node = make_node("CallExpression", "CallExpression");
            node.add_child(Rc::new(member));
            node.add_child(expression_to_tree_node(arguments[0], cx)?);
            node.add_child(expression_to_tree_node(arguments[1], cx)?);
            Some(Rc::new(node))
        }
        _ => None,
    }
}

pub(super) fn boolean_literal_branches(cond: &ConditionalExpression) -> Option<(bool, bool)> {
    let literal = |expr: &Expression| match strip_parentheses(expr) {
        Expression::BooleanLiteral(literal) => Some(literal.value),
        _ => None,
    };
    Some((literal(&cond.consequent)?, literal(&cond.alternate)?))
}

pub(super) fn argument_to_tree_node(
    arg: &Argument,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    match arg {
        Argument::SpreadElement(spread) => {
            let mut node = make_node("SpreadElement", "SpreadElement");
            if let Some(child) = expression_to_tree_node(&spread.argument, cx) {
                node.add_child(child);
            }
            Some(Rc::new(node))
        }
        _ => arg.as_expression().and_then(|expr| expression_to_tree_node(expr, cx)),
    }
}

pub(super) fn array_element_to_tree_node(
    elem: &ArrayExpressionElement,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    match elem {
        ArrayExpressionElement::SpreadElement(spread) => {
            let mut node = make_node("SpreadElement", "SpreadElement");
            if let Some(child) = expression_to_tree_node(&spread.argument, cx) {
                node.add_child(child);
            }
            Some(Rc::new(node))
        }
        ArrayExpressionElement::Elision(_) => Some(leaf("Elision", "Elision")),
        _ => elem.as_expression().and_then(|expr| expression_to_tree_node(expr, cx)),
    }
}

pub(super) fn object_property_to_tree_node(
    prop: &ObjectPropertyKind,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    match prop {
        ObjectPropertyKind::ObjectProperty(p) => {
            let label = member_label("ObjectProperty", &p.key, p.computed);
            let mut node = make_node(label, "ObjectProperty");
            if let Some(key_node) = property_key_to_tree_node(&p.key, cx) {
                node.add_child(key_node);
            }
            if let Some(val_node) = expression_to_tree_node(&p.value, cx) {
                node.add_child(val_node);
            }
            Some(stamp(Rc::new(node), p.span))
        }
        ObjectPropertyKind::SpreadProperty(spread) => {
            let mut node = make_node("SpreadProperty", "SpreadProperty");
            if let Some(child) = expression_to_tree_node(&spread.argument, cx) {
                node.add_child(child);
            }
            Some(stamp(Rc::new(node), spread.span))
        }
    }
}

pub(super) fn member_label(
    static_label: &'static str,
    key: &PropertyKey,
    computed: bool,
) -> &'static str {
    let is_literal_key = match key {
        PropertyKey::StringLiteral(text) => text.value != "__proto__",
        PropertyKey::NumericLiteral(_) | PropertyKey::BigIntLiteral(_) => true,
        _ => false,
    };
    if computed && !is_literal_key {
        "ComputedProperty"
    } else {
        static_label
    }
}

pub(super) fn property_key_to_tree_node(
    key: &PropertyKey,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    match key {
        PropertyKey::StaticIdentifier(ident) => Some(leaf(ident.name.as_str(), "Identifier")),
        PropertyKey::StringLiteral(text)
            if cx.canonical && is_identifier_name(text.value.as_str()) =>
        {
            Some(leaf(text.value.as_str(), "Identifier"))
        }
        PropertyKey::PrivateIdentifier(ident) => {
            Some(leaf(&format!("#{}", ident.name.as_str()), "PrivateIdentifier"))
        }
        _ => key.as_expression().and_then(|expr| expression_to_tree_node(expr, cx)),
    }
}

pub(super) fn assignment_target_to_tree_node(
    target: &AssignmentTarget,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    Some(match target {
        AssignmentTarget::AssignmentTargetIdentifier(ident) => {
            leaf(&cx.identifier_label(ident.span, &ident.name), "Identifier")
        }
        AssignmentTarget::ArrayAssignmentTarget(array) => array_assignment_target_node(array, cx),
        AssignmentTarget::ObjectAssignmentTarget(object) => {
            object_assignment_target_node(object, cx)
        }
        AssignmentTarget::StaticMemberExpression(mem) => static_member_target_node(mem, cx),
        AssignmentTarget::ComputedMemberExpression(mem) => element_access_node(mem, cx),
        AssignmentTarget::PrivateFieldExpression(mem) => private_field_node(mem, cx),
        _ => leaf("AssignmentTarget", "AssignmentTarget"),
    })
}

pub(super) fn array_assignment_target_node(
    array: &ArrayAssignmentTarget,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    let mut node = make_node("ArrayAssignmentTarget", "ArrayAssignmentTarget");
    for element in &array.elements {
        match element {
            Some(element) => {
                if let Some(child) = assignment_target_maybe_default_node(element, cx) {
                    node.add_child(child);
                }
            }
            None => node.add_child(leaf("Elision", "Elision")),
        }
    }
    if let Some(rest) = &array.rest {
        node.add_child(assignment_rest_node(&rest.target, cx));
    }
    Rc::new(node)
}

pub(super) fn object_assignment_target_node(
    object: &ObjectAssignmentTarget,
    cx: &ConversionContext,
) -> Rc<TreeNode> {
    let mut node = make_node("ObjectAssignmentTarget", "ObjectAssignmentTarget");
    for property in &object.properties {
        let property_node = match property {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(shorthand) => {
                let mut property_node =
                    make_node("AssignmentTargetProperty", "AssignmentTargetProperty");
                let binding = &shorthand.binding;
                property_node.add_child(leaf(binding.name.as_str(), "Identifier"));
                let target = leaf(&cx.identifier_label(binding.span, &binding.name), "Identifier");
                let default =
                    shorthand.init.as_ref().and_then(|init| expression_to_tree_node(init, cx));
                property_node.add_child(with_default(target, default));
                property_node
            }
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(pair) => {
                let label = member_label("AssignmentTargetProperty", &pair.name, pair.computed);
                let mut property_node = make_node(label, "AssignmentTargetProperty");
                if let Some(key) = property_key_to_tree_node(&pair.name, cx) {
                    property_node.add_child(key);
                }
                if let Some(target) = assignment_target_maybe_default_node(&pair.binding, cx) {
                    property_node.add_child(target);
                }
                property_node
            }
        };
        node.add_child(Rc::new(property_node));
    }
    if let Some(rest) = &object.rest {
        node.add_child(assignment_rest_node(&rest.target, cx));
    }
    Rc::new(node)
}

fn assignment_target_maybe_default_node(
    target: &AssignmentTargetMaybeDefault,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    match target {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(defaulted) => {
            let binding = assignment_target_to_tree_node(&defaulted.binding, cx)?;
            Some(with_default(binding, expression_to_tree_node(&defaulted.init, cx)))
        }
        _ => target
            .as_assignment_target()
            .and_then(|target| assignment_target_to_tree_node(target, cx)),
    }
}

fn with_default(target: Rc<TreeNode>, default: Option<Rc<TreeNode>>) -> Rc<TreeNode> {
    let Some(default) = default else {
        return target;
    };
    let mut node = make_node("AssignmentPattern", "AssignmentPattern");
    node.add_child(target);
    node.add_child(default);
    Rc::new(node)
}

fn assignment_rest_node(target: &AssignmentTarget, cx: &ConversionContext) -> Rc<TreeNode> {
    let mut node = make_node("RestElement", "RestElement");
    if let Some(target) = assignment_target_to_tree_node(target, cx) {
        node.add_child(target);
    }
    Rc::new(node)
}

pub(super) fn simple_assignment_target_to_tree_node(
    target: &SimpleAssignmentTarget,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    Some(match target {
        SimpleAssignmentTarget::AssignmentTargetIdentifier(ident) => {
            leaf(&cx.identifier_label(ident.span, &ident.name), "Identifier")
        }
        SimpleAssignmentTarget::StaticMemberExpression(mem) => static_member_target_node(mem, cx),
        SimpleAssignmentTarget::ComputedMemberExpression(mem) => element_access_node(mem, cx),
        SimpleAssignmentTarget::PrivateFieldExpression(mem) => private_field_node(mem, cx),
        _ => leaf("SimpleAssignmentTarget", "SimpleAssignmentTarget"),
    })
}

pub(super) fn chain_element_to_tree_node(
    elem: &ChainElement,
    cx: &ConversionContext,
) -> Option<Rc<TreeNode>> {
    match elem {
        ChainElement::CallExpression(call) => Some(call_expression_node(call, cx)),
        ChainElement::StaticMemberExpression(mem) => Some(static_member_node(mem, cx)),
        ChainElement::ComputedMemberExpression(mem) => Some(computed_member_node(mem, cx)),
        ChainElement::PrivateFieldExpression(mem) => Some(private_field_node(mem, cx)),
        ChainElement::TSNonNullExpression(ts) => expression_to_tree_node(&ts.expression, cx),
    }
}
