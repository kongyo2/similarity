//! The signature of a function as the type the function has.

use oxc_ast::ast::{
    ArrowFunctionExpression, FormalParameters, Function, TSThisParameter, TSTypeAnnotation,
    TSTypeParameterDeclaration,
};
use oxc_span::{GetSpan, Span};

/// The parts of a signature, whether of a `function` or of an arrow.
pub(crate) struct Signature<'t, 'a> {
    pub(crate) generics: Option<&'t TSTypeParameterDeclaration<'a>>,
    this: Option<&'t TSThisParameter<'a>>,
    pub(crate) parameters: &'t FormalParameters<'a>,
    return_type: Option<&'t TSTypeAnnotation<'a>>,
}

impl<'t, 'a> Signature<'t, 'a> {
    pub(crate) fn of_function(function: &'t Function<'a>) -> Self {
        Self {
            generics: function.type_parameters.as_deref(),
            this: function.this_param.as_deref(),
            parameters: &function.params,
            return_type: function.return_type.as_deref(),
        }
    }

    pub(crate) fn of_arrow(arrow: &'t ArrowFunctionExpression<'a>) -> Self {
        Self {
            generics: arrow.type_parameters.as_deref(),
            this: None,
            parameters: &arrow.params,
            return_type: arrow.return_type.as_deref(),
        }
    }

    /// Whether it says anything of types.
    pub(crate) fn is_typed(&self) -> bool {
        let parameters = &self.parameters;
        self.generics.is_some()
            || self.this.is_some()
            || self.return_type.is_some()
            || parameters.items.iter().any(|item| item.optional || item.type_annotation.is_some())
            || parameters.rest.as_ref().is_some_and(|rest| rest.type_annotation.is_some())
    }

    /// The function type, for [`crate::type_syntax::spell`] to read. An
    /// optional or defaulted parameter admits `undefined`, and the rest
    /// parameter keeps its `...`: it used to be dropped, so `log(...args:
    /// unknown[])` and `log()` had the same signature. What the parameters
    /// are called stays in the text, because `typeof` and type predicates
    /// refer to them, and goes when the type is spelled.
    ///
    /// `text` gives the source at a span, and `undeclared` is what a function
    /// returns that does not say.
    pub(crate) fn function_type(&self, undeclared: &str, text: impl Fn(Span) -> String) -> String {
        let type_text = |annotation: Option<&TSTypeAnnotation>, missing: &str| {
            annotation.map_or(missing.to_string(), |written| text(written.type_annotation.span()))
        };
        let this = self
            .this
            .iter()
            .map(|this| format!("this: {}", type_text(this.type_annotation.as_deref(), "any")));
        let items = self.parameters.items.iter().map(|parameter| {
            let is_optional = parameter.optional || parameter.initializer.is_some();
            format!(
                "{}{}: {}",
                text(parameter.pattern.span()),
                if is_optional { "?" } else { "" },
                type_text(parameter.type_annotation.as_deref(), "any")
            )
        });
        let rest = self.parameters.rest.iter().map(|rest| {
            format!(
                "...{}: {}",
                text(rest.rest.argument.span()),
                type_text(rest.type_annotation.as_deref(), "any")
            )
        });
        format!(
            "{}({}) => {}",
            self.generics.map_or(String::new(), |generics| text(generics.span)),
            this.chain(items).chain(rest).collect::<Vec<_>>().join(", "),
            type_text(self.return_type, undeclared),
        )
    }
}
