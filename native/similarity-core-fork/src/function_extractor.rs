use oxc_ast::ast::{
    ArrowFunctionExpression, BindingPattern, Class, FormalParameters, Function, FunctionBody,
    PropertyKey, TSType, TSTypeAnnotation, TSTypeName, TSTypeParameterDeclaration,
};
use oxc_span::{GetSpan, Span};

#[cfg(test)]
use crate::declarations::{extract_declarations, DeclarationKinds};
use crate::source::{slice, LineIndex};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parameter {
    pub name: Option<String>,
    pub type_span: Option<Span>,
}

#[derive(Debug, Clone)]
pub struct FunctionDefinition {
    pub name: String,
    pub function_type: FunctionType,
    pub type_parameters: Vec<String>,
    pub parameters: Vec<Parameter>,
    pub span: Span,
    pub form: SourceForm,
    pub params_span: Span,
    pub body_span: Span,
    pub is_arrow_expression: bool,
    pub is_async: bool,
    pub is_generator: bool,
    pub declares_promise_return: bool,
    pub is_static: bool,
    pub method_kind: MethodKind,
    pub display_name: String,
    pub self_alias: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub class_name: Option<String>,
    pub parent_function: Option<String>,
    pub has_ignore_directive: bool,
}

impl FunctionDefinition {
    #[must_use]
    pub fn line_count(&self) -> u32 {
        self.end_line - self.start_line + 1
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodKind {
    Normal,
    Getter,
    Setter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceForm {
    Statement,
    Expression,
    ClassMember,
    ObjectMember,
}

#[cfg(test)]
pub fn extract_functions(
    filename: &str,
    source_text: &str,
) -> Result<Vec<FunctionDefinition>, String> {
    let kinds = DeclarationKinds { functions: true, ..DeclarationKinds::default() };
    extract_declarations(filename, source_text, kinds).map(|declarations| declarations.functions)
}

pub(crate) struct Callable<'a, 'b> {
    type_parameters: Option<&'b TSTypeParameterDeclaration<'a>>,
    pub(crate) params: &'b FormalParameters<'a>,
    pub(crate) body: &'b FunctionBody<'a>,
    return_type: Option<&'b TSTypeAnnotation<'a>>,
    is_async: bool,
    is_generator: bool,
    is_expression: bool,
}

impl<'a, 'b> Callable<'a, 'b> {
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

pub(crate) struct DeclarationSite {
    pub(crate) name: String,
    pub(crate) function_type: FunctionType,
    pub(crate) method_kind: MethodKind,
    pub(crate) is_static: bool,
    pub(crate) display_name: String,
    pub(crate) self_alias: Option<String>,
    pub(crate) class_name: Option<String>,
    pub(crate) span: Span,
    pub(crate) form: SourceForm,
    pub(crate) reported: Span,
}

impl FunctionDefinition {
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

pub(crate) fn own_name<'a>(class: &'a Class) -> Option<&'a str> {
    class.id.as_ref().map(|id| id.name.as_str())
}

pub(crate) fn member_name(key: &PropertyKey, computed: bool, source_text: &str) -> String {
    match key {
        PropertyKey::StaticIdentifier(ident) => ident.name.to_string(),
        PropertyKey::PrivateIdentifier(ident) => format!("#{}", ident.name),
        PropertyKey::StringLiteral(literal) => literal.value.to_string(),
        _ => member_key_text(key, computed, source_text).unwrap_or_else(|| "anonymous".to_string()),
    }
}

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
