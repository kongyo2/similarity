//! What a function is to the comparison: every form one is written in, and
//! the parts it is compared and reported by. Where functions are found is
//! the business of [`crate::declarations`].

use oxc_ast::ast::{
    ArrowFunctionExpression, BindingPattern, Class, FormalParameters, Function, FunctionBody,
    PropertyKey, TSType, TSTypeAnnotation, TSTypeName, TSTypeParameterDeclaration,
};
use oxc_span::{GetSpan, Span};

#[cfg(test)]
use crate::declarations::{extract_declarations, DeclarationKinds};
use crate::source::{slice, LineIndex};

/// A parameter as the declaration spells it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parameter {
    /// `None` for one that is taken apart (`{ id }`).
    pub name: Option<String>,
    /// Where its type is written.
    pub type_span: Option<Span>,
}

#[derive(Debug, Clone)]
pub struct FunctionDefinition {
    /// The name the function is reported under: the path that leads to it
    /// from the top of the file — the namespaces it is declared in, then
    /// the class or the object literal that holds it (`Legacy.parse`,
    /// `Repo.save`, `handlers.onSave`, `Legacy.Repo.constructor`). A
    /// function declared inside another function is reported under its own
    /// name alone.
    pub name: String,
    pub function_type: FunctionType,
    /// The names of its type parameters.
    pub type_parameters: Vec<String>,
    /// The parameters in order, a rest parameter last.
    pub parameters: Vec<Parameter>,
    /// Span of the whole declaration: the function or arrow itself, or the
    /// class or object member that holds it. Its text parses on its own the
    /// way [`Self::form`] says; nested functions sit strictly inside it.
    pub span: Span,
    pub form: SourceForm,
    /// Span of the formal parameter list (`(x, y)` or, for arrow functions
    /// with a single un-parenthesised parameter, just `x`). Used together
    /// with `body_span` to assemble a normalization wrapper that treats
    /// arrow functions and regular function declarations equivalently.
    pub params_span: Span,
    /// Span of just the function body (the `{ ... }` block, or the
    /// expression for expression-bodied arrow functions). Used to extract
    /// a normalized comparison fragment so a `function foo` and a
    /// `const foo = () => ...` with identical bodies look structurally
    /// equivalent to the comparator.
    pub body_span: Span,
    /// True when this is an arrow function whose body is a single
    /// expression (e.g. `x => x + 1`). The normalization wrapper has to
    /// add an explicit `return` in that case.
    pub is_arrow_expression: bool,
    /// True when the declaration was `async function ...` or
    /// `async (...) => ...`. Preserved through normalization so an
    /// `async` and a sync function with otherwise-identical bodies
    /// don't collapse into the same tree (their runtime contracts
    /// differ — `Promise<T>` vs `T`).
    pub is_async: bool,
    /// True when the declaration was `function* ...` or, for methods,
    /// `*foo() ...`. Generators differ structurally from non-generator
    /// counterparts and have to survive normalization.
    pub is_generator: bool,
    /// True when the declared return type is `Promise<…>`/`PromiseLike<…>`:
    /// a sync function with that annotation has the same call contract as
    /// an `async` twin.
    pub declares_promise_return: bool,
    /// True only for class methods declared `static`. Static and
    /// instance methods with identical bodies are runtime-distinct,
    /// so the normalized fragment carries this prefix forward.
    pub is_static: bool,
    /// Method kind: `Normal`, `Getter`, or `Setter`. For functions,
    /// arrows, and constructors this is always `Normal`.
    pub method_kind: MethodKind,
    /// The exact source text of the method key (`"alpha"`, `#load`,
    /// `[Symbol.iterator]`, …) or, for functions and arrows, the name the
    /// body is bound under — the declaration name, or a named function
    /// expression's own name (`recur` in `const f = function recur() {…}`).
    /// Used in the normalization wrapper so a `static "alpha"()` and a
    /// `static "beta"()` do not collapse onto one placeholder, and so
    /// recursive self-references keep resolving. Falls back to `name`
    /// when the underlying span can't be recovered.
    pub display_name: String,
    /// The other name a named function expression is reachable under:
    /// `factorial` in `const factorial = function recur(n) {…}`, where the
    /// body may recurse through either binding, or `walk` in an object
    /// member `visit: function walk(node) {…}`, whose fragment is declared
    /// under a placeholder because the key binds nothing inside the body.
    /// `None` when the function has a single name.
    pub self_alias: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    /// For a class member, the class as it is reported (see [`Self::name`]).
    pub class_name: Option<String>,
    pub parent_function: Option<String>,
    /// Whether a `// similarity-ignore` comment excludes the function from
    /// the report: one right above it, above the statement that declares
    /// it, or above a declaration it is nested in (its class, the object
    /// literal that holds it, an enclosing function or namespace).
    pub has_ignore_directive: bool,
}

impl FunctionDefinition {
    #[must_use]
    pub fn line_count(&self) -> u32 {
        self.end_line - self.start_line + 1
    }

    /// Whether one of the two functions is nested inside the other.
    #[must_use]
    pub fn is_parent_child_relationship(&self, other: &FunctionDefinition) -> bool {
        self.contains(other) || other.contains(self)
    }

    fn contains(&self, inner: &FunctionDefinition) -> bool {
        self.start_line <= inner.start_line
            && self.end_line >= inner.end_line
            && self.span.start < inner.span.start
            && self.span.end > inner.span.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionType {
    Function,
    Method,
    Arrow,
    Constructor,
}

impl FunctionType {
    /// The name the report uses for this kind of function.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            FunctionType::Function => "function",
            FunctionType::Method => "method",
            FunctionType::Arrow => "arrow",
            FunctionType::Constructor => "constructor",
        }
    }
}

/// Class-method kind preserved across normalization so a `get` accessor
/// and a regular method, or `set` vs `get`, never collapse into the same
/// tree. Non-method functions always carry `Normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodKind {
    Normal,
    Getter,
    Setter,
}

/// How the text of a declaration's [`FunctionDefinition::span`] parses on
/// its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceForm {
    /// A named `function` declaration: a statement as it stands.
    Statement,
    /// An arrow or an anonymous `function`: an expression.
    Expression,
    /// A method, accessor or constructor: valid inside a class body.
    ClassMember,
    /// A method, accessor or function-valued property: valid inside an
    /// object literal.
    ObjectMember,
}

/// Extract all functions from TypeScript/JavaScript code.
///
/// # Errors
///
/// Returns an error when the file cannot be analyzed: syntax errors, or
/// nesting beyond the limits of [`crate::source`].
#[cfg(test)]
pub fn extract_functions(
    filename: &str,
    source_text: &str,
) -> Result<Vec<FunctionDefinition>, String> {
    let kinds = DeclarationKinds { functions: true, ..DeclarationKinds::default() };
    extract_declarations(filename, source_text, kinds).map(|declarations| declarations.functions)
}

/// The parts every function form shares, whether it is written as a
/// `function` or as an arrow.
pub(crate) struct Callable<'a, 'b> {
    type_parameters: Option<&'b TSTypeParameterDeclaration<'a>>,
    pub(crate) params: &'b FormalParameters<'a>,
    pub(crate) body: &'b FunctionBody<'a>,
    return_type: Option<&'b TSTypeAnnotation<'a>>,
    is_async: bool,
    is_generator: bool,
    /// An arrow whose body is a single expression.
    is_expression: bool,
}

impl<'a, 'b> Callable<'a, 'b> {
    /// `None` for a bodiless declaration — an overload signature, a
    /// `declare function …;`, an abstract or ambient member. There is no
    /// code to deduplicate there, and comparing their (type-less)
    /// parameter lists used to report every overload of the same function
    /// as a 1.0 duplicate of the next one.
    pub(crate) fn of_function(func: &'b Function<'a>) -> Option<Self> {
        Some(Self {
            type_parameters: func.type_parameters.as_deref(),
            params: &func.params,
            body: func.body.as_deref()?,
            return_type: func.return_type.as_deref(),
            is_async: func.r#async,
            is_generator: func.generator,
            is_expression: false,
        })
    }

    pub(crate) fn of_arrow(arrow: &'b ArrowFunctionExpression<'a>) -> Self {
        Self {
            type_parameters: arrow.type_parameters.as_deref(),
            params: &arrow.params,
            body: &arrow.body,
            return_type: arrow.return_type.as_deref(),
            is_async: arrow.r#async,
            is_generator: false,
            is_expression: arrow.expression,
        }
    }
}

/// How a [`Callable`] is declared: what it is called and where it sits.
pub(crate) struct DeclarationSite {
    /// See [`FunctionDefinition::name`]; functions nested in the body
    /// record it as their parent.
    pub(crate) name: String,
    pub(crate) function_type: FunctionType,
    pub(crate) method_kind: MethodKind,
    pub(crate) is_static: bool,
    pub(crate) display_name: String,
    pub(crate) self_alias: Option<String>,
    pub(crate) class_name: Option<String>,
    pub(crate) span: Span,
    pub(crate) form: SourceForm,
    /// The span whose lines the function is reported at. An arrow-valued
    /// class field is reported at the field, not at the arrow alone.
    pub(crate) reported: Span,
}

impl FunctionDefinition {
    /// The function `callable` declared at `site`.
    pub(crate) fn new(
        site: &DeclarationSite,
        callable: &Callable,
        lines: &LineIndex,
        parent_function: Option<String>,
        has_ignore_directive: bool,
    ) -> Self {
        Self {
            name: site.name.clone(),
            function_type: site.function_type,
            type_parameters: callable
                .type_parameters
                .iter()
                .flat_map(|declared| &declared.params)
                .map(|parameter| parameter.name.to_string())
                .collect(),
            parameters: parameters_of(callable.params),
            span: site.span,
            form: site.form,
            params_span: callable.params.span,
            body_span: callable.body.span,
            is_arrow_expression: callable.is_expression,
            is_async: callable.is_async,
            is_generator: callable.is_generator,
            declares_promise_return: is_promise_annotation(callable.return_type),
            is_static: site.is_static,
            method_kind: site.method_kind,
            display_name: site.display_name.clone(),
            self_alias: site.self_alias.clone(),
            start_line: lines.line_of(site.reported.start),
            end_line: lines.line_of(site.reported.end),
            class_name: site.class_name.clone(),
            parent_function,
            has_ignore_directive,
        }
    }
}

/// The path to the member `key` of `owner`, a class or an object bound to
/// a name: `owner.key`, or `owner[key]` for a key the dot cannot spell — a
/// computed key (which comes with its brackets) or a number. The key alone
/// when nothing names the owner.
pub(crate) fn member_path(owner: &str, key: &str) -> String {
    if owner.is_empty() {
        key.to_string()
    } else if key.starts_with('[') {
        format!("{owner}{key}")
    } else if key.starts_with(|first: char| first.is_ascii_digit()) {
        format!("{owner}[{key}]")
    } else {
        format!("{owner}.{key}")
    }
}

/// The name a class declares for itself, if any.
pub(crate) fn own_name<'a>(class: &'a Class) -> Option<&'a str> {
    class.id.as_ref().map(|id| id.name.as_str())
}

/// Member name for a class or object member key: identifiers as written,
/// private names with their `#`, string-literal keys by value, numeric and
/// computed keys by their source text (`0`, `[Symbol.iterator]`). Every
/// non-identifier key used to collapse onto `anonymous`, which made the
/// reported name useless even though `display_name` kept such methods
/// apart during comparison.
pub(crate) fn member_name(key: &PropertyKey, computed: bool, source_text: &str) -> String {
    match key {
        PropertyKey::StaticIdentifier(ident) => ident.name.to_string(),
        PropertyKey::PrivateIdentifier(ident) => format!("#{}", ident.name),
        PropertyKey::StringLiteral(literal) => literal.value.to_string(),
        _ => member_key_text(key, computed, source_text).unwrap_or_else(|| "anonymous".to_string()),
    }
}

/// Exact source text of a member key (`"alpha"`, `#load`, `0`), bracketed
/// when the key is computed so the text re-parses as a key inside the
/// synthetic class wrapper. `None` when the span cannot be recovered.
pub(crate) fn member_key_text(
    key: &PropertyKey,
    computed: bool,
    source_text: &str,
) -> Option<String> {
    let text = slice(source_text, key.span())?;
    Some(if computed && !text.starts_with('[') { format!("[{text}]") } else { text.to_string() })
}

fn parameters_of(params: &FormalParameters) -> Vec<Parameter> {
    let parameter = |pattern: &BindingPattern, annotation: Option<&TSTypeAnnotation>| Parameter {
        name: match pattern {
            BindingPattern::BindingIdentifier(ident) => Some(ident.name.to_string()),
            _ => None,
        },
        type_span: annotation.map(|annotation| annotation.type_annotation.span()),
    };
    let items =
        params.items.iter().map(|item| parameter(&item.pattern, item.type_annotation.as_deref()));
    let rest = params
        .rest
        .iter()
        .map(|rest| parameter(&rest.rest.argument, rest.type_annotation.as_deref()));
    items.chain(rest).collect()
}

/// `Promise<…>` or `PromiseLike<…>` as a declared return type.
fn is_promise_annotation(annotation: Option<&TSTypeAnnotation>) -> bool {
    let Some(TSType::TSTypeReference(reference)) = annotation.map(|a| &a.type_annotation) else {
        return false;
    };
    matches!(
        &reference.type_name,
        TSTypeName::IdentifierReference(ident)
            if matches!(ident.name.as_str(), "Promise" | "PromiseLike")
    )
}
