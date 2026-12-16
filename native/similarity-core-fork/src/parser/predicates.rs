//! Predicates over the AST shared by the value-preserving
//! canonicalizations.

use oxc_ast::ast::{
    BinaryExpression, BinaryOperator, CallExpression, Class, Expression, Function,
    IdentifierReference, LogicalOperator, MetaProperty, Statement, Super, ThisExpression,
    UnaryOperator,
};
use oxc_ast_visit::{walk, Visit};
use oxc_semantic::ScopeFlags;

use super::{strip_parentheses, ConversionContext};

/// Whether a `function` refers to what only a `function` has: its own
/// `this`, `arguments`, `super` or `new.target`. Such a function is not
/// the arrow, nor the loop body, it otherwise could be written as. What a
/// nested `function` or class refers to is its own business; a nested
/// arrow shares the receiver of the function around it.
pub(super) fn function_uses_own_receiver(function: &Function) -> bool {
    struct ReceiverProbe {
        found: bool,
    }
    impl<'a> Visit<'a> for ReceiverProbe {
        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.found = true;
        }
        fn visit_super(&mut self, _: &Super) {
            self.found = true;
        }
        fn visit_meta_property(&mut self, it: &MetaProperty<'a>) {
            self.found |= it.meta.name == "new";
        }
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            self.found |= it.name == "arguments";
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }

    if function.this_param.is_some() {
        return true;
    }
    let mut probe = ReceiverProbe { found: false };
    walk::walk_formal_parameters(&mut probe, &function.params);
    if let Some(body) = &function.body {
        walk::walk_function_body(&mut probe, body);
    }
    probe.found
}

/// Side-effect-free expressions the canonicalizations may duplicate or
/// merge: literals, identifiers, `this`, and non-optional static member
/// chains of those. Property getters can technically observe reads — that
/// caveat is accepted by design, mirroring the common lint rewrites these
/// canonicalizations model.
pub(super) fn is_side_effect_free(expr: &Expression) -> bool {
    match strip_parentheses(expr) {
        Expression::Identifier(_)
        | Expression::ThisExpression(_)
        | Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_) => true,
        Expression::StaticMemberExpression(member) => {
            !member.optional && is_side_effect_free(&member.object)
        }
        _ => false,
    }
}

/// Structural equality of two side-effect-free expressions: identifiers
/// by name, literals by value, static member chains memberwise. Used to
/// recognize `x ? x : y`, `arr[arr.length - 1]`, and the null-test pairs.
pub(super) fn pure_expressions_equal(a: &Expression, b: &Expression) -> bool {
    use Expression as E;
    match (strip_parentheses(a), strip_parentheses(b)) {
        (E::Identifier(x), E::Identifier(y)) => x.name == y.name,
        (E::ThisExpression(_), E::ThisExpression(_)) => true,
        (E::NullLiteral(_), E::NullLiteral(_)) => true,
        (E::StringLiteral(x), E::StringLiteral(y)) => x.value == y.value,
        (E::NumericLiteral(x), E::NumericLiteral(y)) => x.value == y.value,
        (E::BooleanLiteral(x), E::BooleanLiteral(y)) => x.value == y.value,
        (E::StaticMemberExpression(x), E::StaticMemberExpression(y)) => {
            !x.optional
                && !y.optional
                && x.property.name == y.property.name
                && pure_expressions_equal(&x.object, &y.object)
        }
        _ => false,
    }
}

/// `undefined` (as the global) or `void <pure>` — the two spellings of
/// the undefined value.
pub(super) fn is_undefined_expr(expr: &Expression, cx: &ConversionContext) -> bool {
    match strip_parentheses(expr) {
        Expression::Identifier(ident) => {
            ident.name == "undefined" && !cx.is_locally_bound(ident.span)
        }
        Expression::UnaryExpression(unary) => {
            unary.operator == UnaryOperator::Void && is_side_effect_free(&unary.argument)
        }
        _ => false,
    }
}

pub(super) fn is_null_expr(expr: &Expression) -> bool {
    matches!(strip_parentheses(expr), Expression::NullLiteral(_))
}

/// Literals eligible for the Yoda-order flip on symmetric equality
/// operators (`5 === x` ⇔ `x === 5`).
pub(super) fn is_literal_operand(expr: &Expression, cx: &ConversionContext) -> bool {
    matches!(
        strip_parentheses(expr),
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_)
    ) || is_undefined_expr(expr, cx)
}

/// The operand of `typeof <operand> === "undefined"` (any equality
/// operator, either operand order) when the comparison is the same test as
/// `<operand> === undefined`: always, but for an identifier that might not
/// be declared — `typeof window === "undefined"` asks whether there is a
/// `window` at all, and `window === undefined` would throw where there is
/// none. An identifier the fragment declares is.
pub(super) fn typeof_undefined_operand<'a, 'b>(
    bin: &'b BinaryExpression<'a>,
    cx: &ConversionContext,
) -> Option<&'b Expression<'a>> {
    let is_undefined_text = |expr: &Expression| matches!(strip_parentheses(expr), Expression::StringLiteral(text) if text.value == "undefined");
    let side = if is_undefined_text(&bin.right) {
        &bin.left
    } else if is_undefined_text(&bin.left) {
        &bin.right
    } else {
        return None;
    };
    let Expression::UnaryExpression(unary) = strip_parentheses(side) else {
        return None;
    };
    if unary.operator != UnaryOperator::Typeof {
        return None;
    }
    let operand = strip_parentheses(&unary.argument);
    match operand {
        Expression::Identifier(ident) if !cx.is_locally_bound(ident.span) => None,
        _ => Some(operand),
    }
}

/// `subject === null` / `subject === undefined` (or the `!==` forms when
/// `expect_equal` is false), in either operand order, with a
/// side-effect-free subject. Returns the subject and whether the literal
/// side was `null` (vs `undefined`). `typeof subject === "undefined"`
/// counts as the comparison with `undefined` it is (see
/// [`typeof_undefined_operand`]).
pub(super) fn strict_null_comparison<'a, 'b>(
    expr: &'b Expression<'a>,
    expect_equal: bool,
    cx: &ConversionContext,
) -> Option<(&'b Expression<'a>, bool)> {
    let Expression::BinaryExpression(bin) = strip_parentheses(expr) else {
        return None;
    };
    if let Some(operand) = typeof_undefined_operand(bin, cx) {
        let equal = match bin.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => true,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => false,
            _ => return None,
        };
        return (equal == expect_equal && is_side_effect_free(operand)).then_some((operand, false));
    }
    let wanted = if expect_equal {
        BinaryOperator::StrictEquality
    } else {
        BinaryOperator::StrictInequality
    };
    if bin.operator != wanted {
        return None;
    }
    let (subject, literal) = if is_null_expr(&bin.right) || is_undefined_expr(&bin.right, cx) {
        (&bin.left, &bin.right)
    } else if is_null_expr(&bin.left) || is_undefined_expr(&bin.left, cx) {
        (&bin.right, &bin.left)
    } else {
        return None;
    };
    if !is_side_effect_free(subject) {
        return None;
    }
    Some((subject, is_null_expr(literal)))
}

/// A boolean expression that tests "subject is (not) null-or-undefined":
/// the loose forms `x == null` / `x != null` (also spelled against
/// `undefined` — loose equality makes them interchangeable) and the
/// strict pairs `x === null || x === undefined` / `x !== null && x !==
/// undefined`.
pub(super) enum NullishTest<'a, 'b> {
    IsNullish(&'b Expression<'a>),
    NotNullish(&'b Expression<'a>),
}

pub(super) fn classify_nullish_test<'a, 'b>(
    expr: &'b Expression<'a>,
    cx: &ConversionContext,
) -> Option<NullishTest<'a, 'b>> {
    let expr = strip_parentheses(expr);
    if let Expression::BinaryExpression(bin) = expr {
        let equal = match bin.operator {
            BinaryOperator::Equality => true,
            BinaryOperator::Inequality => false,
            _ => return None,
        };
        let subject = if is_null_expr(&bin.right) || is_undefined_expr(&bin.right, cx) {
            &bin.left
        } else if is_null_expr(&bin.left) || is_undefined_expr(&bin.left, cx) {
            &bin.right
        } else {
            return None;
        };
        if !is_side_effect_free(subject) {
            return None;
        }
        return Some(if equal {
            NullishTest::IsNullish(subject)
        } else {
            NullishTest::NotNullish(subject)
        });
    }
    if let Expression::LogicalExpression(log) = expr {
        match log.operator {
            LogicalOperator::Or => {
                let (left_subject, left_is_null) = strict_null_comparison(&log.left, true, cx)?;
                let (right_subject, right_is_null) = strict_null_comparison(&log.right, true, cx)?;
                if left_is_null != right_is_null
                    && pure_expressions_equal(left_subject, right_subject)
                {
                    return Some(NullishTest::IsNullish(left_subject));
                }
            }
            LogicalOperator::And => {
                let (left_subject, left_is_null) = strict_null_comparison(&log.left, false, cx)?;
                let (right_subject, right_is_null) = strict_null_comparison(&log.right, false, cx)?;
                if left_is_null != right_is_null
                    && pure_expressions_equal(left_subject, right_subject)
                {
                    return Some(NullishTest::NotNullish(left_subject));
                }
            }
            LogicalOperator::Coalesce => {}
        }
    }
    None
}

/// A comparison that asks a yes/no question some other expression answers
/// directly.
pub(super) enum Predicate<'a, 'b> {
    /// `xs.length === 0`, `xs.length > 0`, `xs.size !== 0`, …: whether a
    /// length is zero. The length itself answers by its truthiness.
    Length(&'b Expression<'a>),
    /// `xs.indexOf(x) !== -1`, `xs.indexOf(x) >= 0`, …: whether a search
    /// finds its value — `xs.includes(x)`.
    Includes { object: &'b Expression<'a>, value: &'b Expression<'a> },
}

/// How a comparison relates to the question it asks.
pub(super) struct PredicateTest<'a, 'b> {
    pub(super) predicate: Predicate<'a, 'b>,
    /// Whether the comparison holds when the answer is *no*:
    /// `xs.length === 0`, `xs.indexOf(x) === -1`.
    pub(super) negated: bool,
}

/// A number literal, possibly negated: `0`, `1`, `-1`.
fn small_integer(expr: &Expression) -> Option<i32> {
    #[allow(clippy::cast_possible_truncation)]
    let integer =
        |value: f64| (value.fract() == 0.0 && value.abs() < 1000.0).then_some(value as i32);
    match strip_parentheses(expr) {
        Expression::NumericLiteral(number) => integer(number.value),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryNegation => {
            match strip_parentheses(&unary.argument) {
                Expression::NumericLiteral(number) => integer(number.value).map(|value| -value),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Recognize the comparisons of [`Predicate`]:
///
///   * a `.length` or `.size` — never negative — against zero:
///     `=== 0`, `== 0`, `< 1`, `<= 0` say it is zero; `!== 0`, `!= 0`,
///     `> 0`, `>= 1` say it is not. (`explicit-length-check` treats the
///     comparison and the truthiness test as one.)
///   * `.indexOf(value)` against "not found": `=== -1`, `== -1`, `< 0`
///     say the value is absent; `!== -1`, `!= -1`, `>= 0`, `> -1` say it
///     is there. (`prefer-includes`. The two disagree on `NaN`, which
///     `indexOf` never finds, and on `undefined` in an array with holes,
///     which `indexOf` skips: what the lint rule accepts is accepted
///     here, since neither the value nor the array is known.)
///
/// The literal may stand on either side.
pub(super) fn classify_predicate<'a, 'b>(
    expr: &'b Expression<'a>,
) -> Option<PredicateTest<'a, 'b>> {
    use BinaryOperator as Op;
    let Expression::BinaryExpression(bin) = strip_parentheses(expr) else {
        return None;
    };
    // Read the comparison as `subject <operator> literal`.
    let (subject, operator, literal) = if let Some(literal) = small_integer(&bin.right) {
        (strip_parentheses(&bin.left), bin.operator, literal)
    } else {
        let literal = small_integer(&bin.left)?;
        let mirrored = match bin.operator {
            Op::LessThan => Op::GreaterThan,
            Op::LessEqualThan => Op::GreaterEqualThan,
            Op::GreaterThan => Op::LessThan,
            Op::GreaterEqualThan => Op::LessEqualThan,
            other => other,
        };
        (strip_parentheses(&bin.right), mirrored, literal)
    };

    match subject {
        Expression::StaticMemberExpression(member)
            if !member.optional && matches!(member.property.name.as_str(), "length" | "size") =>
        {
            let negated = match (operator, literal) {
                (Op::StrictEquality | Op::Equality | Op::LessEqualThan, 0) | (Op::LessThan, 1) => {
                    true
                }
                (Op::StrictInequality | Op::Inequality | Op::GreaterThan, 0)
                | (Op::GreaterEqualThan, 1) => false,
                _ => return None,
            };
            Some(PredicateTest { predicate: Predicate::Length(subject), negated })
        }
        Expression::CallExpression(call) if !call.optional && call.arguments.len() == 1 => {
            let Expression::StaticMemberExpression(callee) = strip_parentheses(&call.callee) else {
                return None;
            };
            if callee.optional || callee.property.name.as_str() != "indexOf" {
                return None;
            }
            let value = call.arguments[0].as_expression()?;
            let negated = match (operator, literal) {
                (Op::StrictEquality | Op::Equality, -1) | (Op::LessThan, 0) => true,
                (Op::StrictInequality | Op::Inequality | Op::GreaterThan, -1)
                | (Op::GreaterEqualThan, 0) => false,
                _ => return None,
            };
            Some(PredicateTest {
                predicate: Predicate::Includes { object: &callee.object, value },
                negated,
            })
        }
        _ => None,
    }
}

/// The argument of a call to the `Boolean` global with a single plain
/// argument, looking through parentheses.
pub(super) fn match_boolean_call<'a, 'b>(
    expr: &'b Expression<'a>,
    cx: &ConversionContext,
) -> Option<&'b Expression<'a>> {
    let Expression::CallExpression(call) = strip_parentheses(expr) else {
        return None;
    };
    boolean_call_argument(call, cx)
}

/// [`match_boolean_call`] for a call expression.
pub(super) fn boolean_call_argument<'a, 'b>(
    call: &'b CallExpression<'a>,
    cx: &ConversionContext,
) -> Option<&'b Expression<'a>> {
    if call.optional || call.arguments.len() != 1 {
        return None;
    }
    let Expression::Identifier(ident) = strip_parentheses(&call.callee) else {
        return None;
    };
    if ident.name.as_str() != "Boolean" || cx.is_locally_bound(ident.span) {
        return None;
    }
    call.arguments[0].as_expression()
}

/// Whether control flow can never continue past `stmt` (it returns,
/// throws, breaks, continues, or is a block/if that always does). Used to
/// decide when `if (c) { …jump } else { B }` can flatten to
/// `if (c) { …jump } B`.
pub(super) fn statement_always_terminates(stmt: &Statement) -> bool {
    match stmt {
        Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::BreakStatement(_)
        | Statement::ContinueStatement(_) => true,
        Statement::BlockStatement(block) => {
            block.body.last().is_some_and(statement_always_terminates)
        }
        Statement::IfStatement(if_stmt) => {
            statement_always_terminates(&if_stmt.consequent)
                && if_stmt.alternate.as_ref().is_some_and(|alt| statement_always_terminates(alt))
        }
        _ => false,
    }
}
