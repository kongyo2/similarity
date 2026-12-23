//! What a class is to the comparison: its members, each with its type in
//! the one spelling of [`crate::type_syntax`], and what its constructor
//! wires. Where classes are found is the business of
//! [`crate::declarations`].

use oxc_ast::ast::{
    AccessorProperty, ArrowFunctionExpression, AssignmentOperator, AssignmentTarget,
    BindingPattern, Class, ClassElement, Expression, FormalParameter, FormalParameters, Function,
    MethodDefinition, MethodDefinitionKind, PropertyDefinition, PropertyKey, Statement,
    TSThisParameter, TSTypeAnnotation, TSTypeParameterDeclaration, UnaryOperator,
};
use oxc_span::{GetSpan, Span};
use std::hash::{Hash, Hasher};

#[cfg(test)]
use crate::declarations::{extract_declarations, DeclarationKinds};
use crate::function_extractor::member_name;
use crate::function_fragment::{unused_synthetic_name, CLASS_WRAPPER_NAME, METHOD_FRAGMENT_NAME};
use crate::parser::parse_and_convert_to_tree_canonical;
use crate::source::slice;
use crate::tree::TreeNode;
use crate::type_extractor::{Scope, TypeExtractor};
use crate::type_syntax::optional_member;

#[derive(Debug, Clone)]
pub struct ClassDefinition {
    pub name: String,
    pub properties: Vec<ClassProperty>,
    pub methods: Vec<ClassMethod>,
    /// Where the constructor stores its parameters: `(parameter, target)`
    /// pairs, the parameter named by position (`#0`, `#1.host` for a
    /// destructured member, `...` for the rest parameter) and the target a
    /// field (`this.x = p` or a parameter property) or a `super(…)`
    /// argument slot (`super[0]`). Two classes with the same fields but
    /// opposite wiring (`this.x = y; this.y = x`) initialize differently.
    pub constructor_wiring: Vec<(String, String)>,
    pub extends: Option<String>,
    pub implements: Vec<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub file_path: String,
    pub has_ignore_directive: bool,
}

#[derive(Debug, Clone)]
pub struct ClassProperty {
    pub name: String,
    pub type_annotation: String,
    pub is_static: bool,
    pub is_optional: bool,
}

#[derive(Debug, Clone)]
pub struct ClassMethod {
    pub name: String,
    /// The names of the parameters, in order. They are local to the method
    /// and take no part in [`Self::signature`].
    pub parameter_names: Vec<String>,
    /// The function type the method has, spelled like that of an interface
    /// member.
    pub signature: String,
    pub is_static: bool,
    /// `f?(): T` — an optional method may be absent on an instance.
    pub is_optional: bool,
    pub kind: MethodKind,
    /// What the method does; `None` when its body could not be parsed
    /// standalone.
    pub body: Option<MethodBody>,
}

/// A method's canonicalized params+body tree, reduced to what two methods
/// are compared by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodBody {
    /// Structural hash of the tree (the method's name excluded, locals
    /// alpha-renamed, and the members of `this` numbered). Two methods with
    /// the same fingerprint have behaviorally-equivalent bodies up to the
    /// canonicalizer's equivalences — provided that the members with the
    /// same number are the same member.
    pub fingerprint: u64,
    /// The members of `this` the method uses, by number: in the order it
    /// first mentions them. Renaming private storage fields is the
    /// class-level analogue of renaming locals, so their names are no part
    /// of the fingerprint.
    pub this_members: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodKind {
    Method,
    Getter,
    Setter,
    Constructor,
}

/// The members collected from one class body.
#[derive(Default)]
struct ClassMembers {
    properties: Vec<ClassProperty>,
    methods: Vec<ClassMethod>,
    constructor_wiring: Vec<(String, String)>,
}

/// The parts of a signature, whether of a `function` or of an arrow.
struct Signature<'t, 'a> {
    generics: Option<&'t TSTypeParameterDeclaration<'a>>,
    this: Option<&'t TSThisParameter<'a>>,
    parameters: &'t FormalParameters<'a>,
    return_type: Option<&'t TSTypeAnnotation<'a>>,
}

impl<'t, 'a> Signature<'t, 'a> {
    fn of_function(function: &'t Function<'a>) -> Self {
        Self {
            generics: function.type_parameters.as_deref(),
            this: function.this_param.as_deref(),
            parameters: &function.params,
            return_type: function.return_type.as_deref(),
        }
    }

    fn of_arrow(arrow: &'t ArrowFunctionExpression<'a>) -> Self {
        Self {
            generics: arrow.type_parameters.as_deref(),
            this: None,
            parameters: &arrow.params,
            return_type: arrow.return_type.as_deref(),
        }
    }
}

/// Reads one class of a source file.
pub(crate) struct ClassExtractor<'e, 's> {
    /// Type mode's reader: member annotations are spelled exactly the way
    /// an interface member's would be. The class extractor used to carry a
    /// renderer of its own that collapsed every qualified reference
    /// (`SyntaxKind.Block`, `React.ComponentType<P>`) onto `unknown`,
    /// dropped the type arguments of nested references (`Promise<User>`
    /// rendered as `Promise`) and turned literal, tuple, `keyof`,
    /// `readonly`, `typeof` and every other type onto `any` — so classes
    /// whose members disagreed on all of those compared as identical.
    types: &'e TypeExtractor<'s>,
    /// What the names in the class stand for. `Alpha<TItem> extends
    /// Base<TItem>` and `Beta<UItem> extends Base<UItem>` are the same
    /// contract, so every member annotation and heritage clause spells the
    /// type parameters by position.
    scope: Scope,
}

impl<'e, 's> ClassExtractor<'e, 's> {
    pub(crate) fn new(types: &'e TypeExtractor<'s>, class: &Class) -> Self {
        Self { types, scope: types.scope(class.span, class.type_parameters.as_deref()) }
    }

    /// The class, reported as `name`.
    pub(crate) fn define(&self, class: &Class, name: String, ignored: bool) -> ClassDefinition {
        // Heritage is spelled in full. Only bare identifiers used to
        // survive, so a qualified base (`React.Component`), a mixin call
        // (`Mixin(Base)`) or type arguments (`Base<string>`) all looked
        // like *no* superclass — invisible to the comparator's heritage
        // check.
        let extends = class.super_class.as_ref().map(|base| {
            let end = class.super_type_arguments.as_ref().map_or(base.span().end, |a| a.span.end);
            self.spell(self.types.text(Span::new(base.span().start, end)))
        });
        let implements = class
            .implements
            .iter()
            .map(|clause| self.spell(self.types.text(clause.span)))
            .collect();

        let mut members = ClassMembers::default();
        for element in &class.body.body {
            match element {
                ClassElement::PropertyDefinition(field) => self.field(field, &mut members),
                ClassElement::AccessorProperty(accessor) => {
                    members.properties.push(self.auto_accessor(accessor));
                }
                ClassElement::MethodDefinition(method) => {
                    if method.kind == MethodDefinitionKind::Constructor {
                        self.constructor(method, &mut members);
                    } else {
                        members.methods.push(self.method(method));
                    }
                }
                ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => {}
            }
        }

        ClassDefinition {
            name,
            properties: members.properties,
            methods: members.methods,
            constructor_wiring: members.constructor_wiring,
            extends,
            implements,
            start_line: self.types.line_of(class.span.start),
            end_line: self.types.line_of(class.span.end),
            file_path: self.types.file_path.to_string(),
            has_ignore_directive: ignored,
        }
    }

    fn spell(&self, text: &str) -> String {
        self.types.spell(text, &self.scope)
    }

    fn key(&self, key: &PropertyKey, computed: bool) -> String {
        member_name(key, computed, self.types.source_text)
    }

    /// A field or parameter property. Its type is its annotation when it
    /// has one, else what its initializer pins down, else `any`.
    fn property(
        &self,
        name: String,
        annotation: Option<&TSTypeAnnotation>,
        initializer: Option<&Expression>,
        is_static: bool,
        is_optional: bool,
    ) -> ClassProperty {
        let spelling = match (annotation, initializer) {
            (None, Some(value)) => self.initializer_type(value),
            (annotation, _) => self.spell(self.types.annotation_text(annotation)),
        };
        let (type_annotation, is_optional) = optional_member(spelling, is_optional);
        ClassProperty { name, type_annotation, is_static, is_optional }
    }

    /// The type a field's initializer pins down when it carries no
    /// annotation: a literal's primitive (`count = 0`), or the constructed
    /// class (`cache = new Map<string, User>()`). Everything else stays
    /// `any`. Unannotated fields are the norm in TypeScript classes, and
    /// rendering all of them `any` made `enabled = false` and `enabled =
    /// 0` the same member while `count = 0` and `count: number` differed.
    fn initializer_type(&self, initializer: &Expression) -> String {
        let primitive = match initializer.get_inner_expression() {
            Expression::NumericLiteral(_) => "number",
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => "string",
            Expression::BooleanLiteral(_) => "boolean",
            Expression::BigIntLiteral(_) => "bigint",
            // A signed literal is still a literal: `offset = -1` is the
            // same `number` field as `offset = 0`.
            Expression::UnaryExpression(unary) => {
                match (unary.operator, unary.argument.get_inner_expression()) {
                    (
                        UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus,
                        Expression::NumericLiteral(_),
                    ) => "number",
                    (UnaryOperator::UnaryNegation, Expression::BigIntLiteral(_)) => "bigint",
                    (UnaryOperator::LogicalNot, _) => "boolean",
                    (UnaryOperator::Typeof, _) => "string",
                    _ => "any",
                }
            }
            Expression::NewExpression(new) => {
                let callee = self.types.text(new.callee.get_inner_expression().span());
                let arguments = new.type_arguments.as_ref().map_or("", |a| self.types.text(a.span));
                return self.spell(&format!("{callee}{arguments}"));
            }
            _ => "any",
        };
        primitive.to_string()
    }

    /// `handle = (event) => { … }` class fields are methods in everything
    /// but declaration syntax; extract them as methods so the arrow-field
    /// and method spellings of the same class compare member-for-member.
    /// Parentheses and `as`/`satisfies` wrappers are transparent.
    fn field(&self, field: &PropertyDefinition, members: &mut ClassMembers) {
        let name = self.key(&field.key, field.computed);
        if let Some(Expression::ArrowFunctionExpression(arrow)) =
            field.value.as_ref().map(Expression::get_inner_expression)
        {
            let signature = Signature::of_arrow(arrow);
            members.methods.push(ClassMethod {
                name,
                parameter_names: parameter_names(signature.parameters),
                signature: self.function_type(&signature),
                is_static: field.r#static,
                is_optional: field.optional,
                kind: MethodKind::Method,
                body: self.arrow_body(arrow),
            });
            return;
        }
        members.properties.push(self.property(
            name,
            field.type_annotation.as_deref(),
            field.value.as_ref(),
            field.r#static,
            field.optional,
        ));
    }

    /// `accessor count = 0` (an auto-accessor) is a field behind a
    /// generated getter/setter pair — a member like any other, which the
    /// scan used to skip.
    fn auto_accessor(&self, accessor: &AccessorProperty) -> ClassProperty {
        self.property(
            self.key(&accessor.key, accessor.computed),
            accessor.type_annotation.as_deref(),
            accessor.value.as_ref(),
            accessor.r#static,
            false,
        )
    }

    /// The function type of a signature: the names of the parameters go,
    /// what they say besides stays. An optional or defaulted parameter
    /// admits `undefined`, and the rest parameter keeps its `...`: it used
    /// to be dropped, so `log(...args: unknown[])` and `log()` had the same
    /// signature. A method that declares no return type returns `void`.
    fn function_type(&self, signature: &Signature) -> String {
        let this = signature.this.iter().map(|this| {
            format!("this: {}", self.types.annotation_text(this.type_annotation.as_deref()))
        });
        let items = signature.parameters.items.iter().map(|parameter| {
            let optional = parameter.optional || parameter.initializer.is_some();
            format!(
                "_{}: {}",
                if optional { "?" } else { "" },
                self.types.annotation_text(parameter.type_annotation.as_deref())
            )
        });
        let rest = signature.parameters.rest.iter().map(|rest| {
            format!("..._: {}", self.types.annotation_text(rest.type_annotation.as_deref()))
        });
        self.spell(&format!(
            "{}({}) => {}",
            signature.generics.map_or("", |generics| self.types.text(generics.span)),
            this.chain(items).chain(rest).collect::<Vec<_>>().join(", "),
            signature
                .return_type
                .map_or("void", |returned| { self.types.text(returned.type_annotation.span()) }),
        ))
    }

    /// A method, getter or setter.
    fn method(&self, method: &MethodDefinition) -> ClassMethod {
        let signature = Signature::of_function(&method.value);
        ClassMethod {
            name: self.key(&method.key, method.computed),
            parameter_names: parameter_names(signature.parameters),
            signature: self.function_type(&signature),
            is_static: method.r#static,
            is_optional: method.optional,
            kind: match method.kind {
                MethodDefinitionKind::Get => MethodKind::Getter,
                MethodDefinitionKind::Set => MethodKind::Setter,
                MethodDefinitionKind::Method | MethodDefinitionKind::Constructor => {
                    MethodKind::Method
                }
            },
            body: self.method_body(&method.value),
        }
    }

    /// What a constructor contributes: its wiring, the fields its parameter
    /// properties declare, and — when it does real work — itself, as a
    /// member.
    fn constructor(&self, method: &MethodDefinition, members: &mut ClassMembers) {
        let function = &method.value;
        members.constructor_wiring = constructor_wiring(function);

        // Constructor parameter properties (`constructor(private readonly
        // repo: Repo)`) declare real fields; surface them so the shorthand
        // and the explicit field-plus-assignment spelling extract the same
        // shape.
        for parameter in &function.params.items {
            let (true, BindingPattern::BindingIdentifier(name)) =
                (is_parameter_property(parameter), &parameter.pattern)
            else {
                continue;
            };
            members.properties.push(self.property(
                name.name.to_string(),
                parameter.type_annotation.as_deref(),
                // An unannotated parameter property with a default
                // (`private indent = "\t"`) is typed by its default,
                // exactly like the field spelling.
                parameter.initializer.as_deref(),
                false,
                parameter.optional,
            ));
        }

        // A constructor that does real work is a member like any other:
        // two classes with the same fields and methods but a constructor
        // that spawns a timer, validates, or delegates used to compare as
        // identical because the constructor was skipped. Wiring-only
        // constructors (`super(…)` plus `this.x = x`, or the empty body of
        // a parameter-property constructor) add nothing the field list
        // doesn't already say, so they stay out — otherwise a class that
        // happens to have one would be "missing" it on the other side.
        // What they wire where is still compared, through
        // `constructor_wiring`.
        if !is_wiring_only_constructor(function) {
            let signature = Signature::of_function(function);
            members.methods.push(ClassMethod {
                name: self.key(&method.key, method.computed),
                parameter_names: parameter_names(signature.parameters),
                signature: self.function_type(&signature),
                is_static: false,
                is_optional: false,
                kind: MethodKind::Constructor,
                body: self.constructor_body(function),
            });
        }
    }

    /// A method's params+body (the method NAME is deliberately excluded so
    /// consistently-renamed methods with equal bodies fingerprint
    /// identically).
    fn method_body(&self, function: &Function) -> Option<MethodBody> {
        let body = function.body.as_ref()?;
        let params_text = slice(self.types.source_text, function.params.span)?;
        let body_text = slice(self.types.source_text, body.span)?;
        let mut prefix = String::new();
        if function.r#async {
            prefix.push_str("async ");
        }
        prefix.push_str("function");
        if function.generator {
            prefix.push('*');
        }
        self.function_body(&prefix, params_text, body_text)
    }

    /// The body of `<keyword> <name><params> <body>`, the standalone
    /// function a method's parameters and body make. The function is
    /// declared under a name its text does not spell, so no call in the body
    /// resolves to it: a member's key binds nothing inside the member.
    fn function_body(
        &self,
        keyword: &str,
        params_text: &str,
        body_text: &str,
    ) -> Option<MethodBody> {
        let name =
            unused_synthetic_name(METHOD_FRAGMENT_NAME, &format!("{params_text} {body_text}"));
        self.fragment_body(&format!("{keyword} {name}{params_text} {body_text}"))
    }

    /// The body of an arrow-function class field, shaped exactly like
    /// [`Self::method_body`] so `handle = () => {…}` and `handle() {…}` with
    /// equal bodies hash identically.
    fn arrow_body(&self, arrow: &ArrowFunctionExpression) -> Option<MethodBody> {
        let params_text = slice(self.types.source_text, arrow.params.span)?;
        let params_text = if params_text.starts_with('(') {
            params_text.to_string()
        } else {
            format!("({params_text})")
        };
        let body_text = slice(self.types.source_text, arrow.body.span)?;
        let body_text = if arrow.expression {
            format!("{{ return {body_text}; }}")
        } else {
            body_text.to_string()
        };
        let keyword = if arrow.r#async { "async function" } else { "function" };
        self.function_body(keyword, &params_text, &body_text)
    }

    /// The body of a constructor. Parsed inside a class wrapper so the
    /// canonicalizer's parameter-property desugaring applies:
    /// `constructor(private readonly repo: Repo) {}` and
    /// `constructor(repo: Repo) { this.repo = repo; }` hash identically.
    fn constructor_body(&self, function: &Function) -> Option<MethodBody> {
        let body = function.body.as_ref()?;
        let params_text = slice(self.types.source_text, function.params.span)?;
        let body_text = slice(self.types.source_text, body.span)?;
        let wrapper =
            unused_synthetic_name(CLASS_WRAPPER_NAME, &format!("{params_text} {body_text}"));
        self.fragment_body(&format!("class {wrapper} {{ constructor{params_text} {body_text} }}"))
    }

    /// Parse a synthesized standalone function (or class-wrapped
    /// constructor) and reduce its canonical tree. `None` when the fragment
    /// does not parse.
    ///
    /// The fragment is parsed as the file is — a method of a `.tsx` file
    /// may hold JSX, which does not parse as plain TypeScript, and a body
    /// that does not parse has no fingerprint to compare.
    fn fragment_body(&self, fragment: &str) -> Option<MethodBody> {
        let tree = parse_and_convert_to_tree_canonical(self.types.file_path, fragment).ok()?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut this_members = Vec::new();
        hash_method_tree(&tree, &mut this_members, &mut hasher);
        Some(MethodBody { fingerprint: hasher.finish(), this_members })
    }
}

/// The names of the parameters, in order: `param` for a destructuring
/// pattern.
fn parameter_names(parameters: &FormalParameters) -> Vec<String> {
    let name = |pattern: &BindingPattern| match pattern {
        BindingPattern::BindingIdentifier(name) => name.name.to_string(),
        _ => "param".to_string(),
    };
    let items = parameters.items.iter().map(|parameter| name(&parameter.pattern));
    items.chain(parameters.rest.iter().map(|rest| name(&rest.rest.argument))).collect()
}

/// Whether a constructor parameter declares a field (`private x`,
/// `readonly x`, `override x`).
fn is_parameter_property(param: &FormalParameter) -> bool {
    param.accessibility.is_some() || param.readonly || param.r#override
}

/// Where a constructor stores its parameters — see
/// [`ClassDefinition::constructor_wiring`]. Parameter properties wire
/// their parameter into the same-named field; top-level `this.f = p`
/// statements and `super(…)` arguments that are bare parameter
/// references wire `p` into `f` / the argument slot.
fn constructor_wiring(function: &Function) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = Vec::new();
    for (index, param) in function.params.items.iter().enumerate() {
        binding_keys(&param.pattern, &format!("#{index}"), &mut keys);
    }
    if let Some(rest) = &function.params.rest {
        binding_keys(&rest.rest.argument, "...", &mut keys);
    }
    let key_of =
        |name: &str| keys.iter().find(|(binding, _)| binding == name).map(|(_, key)| key.clone());

    let mut wiring = Vec::new();
    for param in &function.params.items {
        if let (true, BindingPattern::BindingIdentifier(ident)) =
            (is_parameter_property(param), &param.pattern)
        {
            if let Some(key) = key_of(ident.name.as_str()) {
                wiring.push((key, ident.name.to_string()));
            }
        }
    }
    let Some(body) = &function.body else {
        return wiring;
    };
    for stmt in &body.statements {
        let Statement::ExpressionStatement(expr_stmt) = stmt else {
            continue;
        };
        match &expr_stmt.expression {
            Expression::CallExpression(call) if matches!(call.callee, Expression::Super(_)) => {
                for (slot, argument) in call.arguments.iter().enumerate() {
                    let Some(Expression::Identifier(ident)) =
                        argument.as_expression().map(Expression::get_inner_expression)
                    else {
                        continue;
                    };
                    if let Some(key) = key_of(ident.name.as_str()) {
                        wiring.push((key, format!("super[{slot}]")));
                    }
                }
            }
            Expression::AssignmentExpression(assign)
                if assign.operator == AssignmentOperator::Assign =>
            {
                let AssignmentTarget::StaticMemberExpression(member) = &assign.left else {
                    continue;
                };
                if !matches!(member.object, Expression::ThisExpression(_)) {
                    continue;
                }
                let Expression::Identifier(ident) = assign.right.get_inner_expression() else {
                    continue;
                };
                if let Some(key) = key_of(ident.name.as_str()) {
                    wiring.push((key, member.property.name.to_string()));
                }
            }
            _ => {}
        }
    }
    wiring
}

/// Positional keys for every binding a parameter pattern introduces:
/// `#0` for a plain parameter, `#1.host` for a destructured member,
/// `#2[0]` for an array element.
fn binding_keys(pattern: &BindingPattern, key: &str, out: &mut Vec<(String, String)>) {
    match pattern {
        BindingPattern::BindingIdentifier(ident) => {
            out.push((ident.name.to_string(), key.to_string()));
        }
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                let member = match &property.key {
                    PropertyKey::StaticIdentifier(ident) => ident.name.to_string(),
                    PropertyKey::StringLiteral(literal) => literal.value.to_string(),
                    _ => "?".to_string(),
                };
                binding_keys(&property.value, &format!("{key}.{member}"), out);
            }
            if let Some(rest) = &object.rest {
                binding_keys(&rest.argument, &format!("{key}..."), out);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for (index, element) in array.elements.iter().enumerate() {
                if let Some(element) = element {
                    binding_keys(element, &format!("{key}[{index}]"), out);
                }
            }
            if let Some(rest) = &array.rest {
                binding_keys(&rest.argument, &format!("{key}[...]"), out);
            }
        }
        BindingPattern::AssignmentPattern(assignment) => {
            binding_keys(&assignment.left, key, out);
        }
    }
}

/// Whether a constructor body only forwards to `super(…)` and stores
/// its own parameters into `this` fields (or is empty). Storing
/// anything else — a module-level singleton, a computed value — is
/// work the class does, and counts as a member. See
/// `ClassExtractor::extract_constructor`.
fn is_wiring_only_constructor(function: &Function) -> bool {
    let Some(body) = &function.body else {
        return true;
    };
    let parameters: std::collections::HashSet<&str> = function
        .params
        .items
        .iter()
        .map(|param| &param.pattern)
        .chain(function.params.rest.as_ref().map(|rest| &rest.rest.argument))
        .flat_map(|pattern| pattern.get_binding_identifiers())
        .map(|ident| ident.name.as_str())
        .collect();
    body.statements.iter().all(|stmt| {
        let Statement::ExpressionStatement(expr_stmt) = stmt else {
            return false;
        };
        match &expr_stmt.expression {
            Expression::CallExpression(call) => matches!(call.callee, Expression::Super(_)),
            // Parentheses and `as`/`satisfies`/`!` around the stored
            // parameter are transparent, as in `constructor_wiring`:
            // `this.x = (x)` and `this.x = x as T` are wiring too.
            Expression::AssignmentExpression(assign) => {
                assign.operator == AssignmentOperator::Assign
                    && matches!(
                        &assign.left,
                        AssignmentTarget::StaticMemberExpression(member)
                            if matches!(member.object, Expression::ThisExpression(_))
                    )
                    && matches!(
                        assign.right.get_inner_expression(),
                        Expression::Identifier(ident)
                            if parameters.contains(ident.name.as_str())
                    )
            }
            _ => false,
        }
    })
}

/// Feed a method's canonical tree into `hasher`, with the number of the
/// member in place of its name in every `this.<member>` / `this.#<member>`
/// (see [`MethodBody`]).
fn hash_method_tree(node: &TreeNode, this_members: &mut Vec<String>, hasher: &mut impl Hasher) {
    node.label.hash(hasher);
    node.kind.hash(hasher);
    node.children.len().hash(hasher);
    let this_member = matches!(node.kind, "StaticMemberExpression" | "PrivateFieldExpression")
        && node.children.first().is_some_and(|obj| obj.kind == "ThisExpression");
    for (index, child) in node.children.iter().enumerate() {
        if this_member && index == 1 && matches!(child.kind, "Identifier" | "PrivateIdentifier") {
            // Named like the declarations of the class: `#count`.
            let name = match child.kind {
                "PrivateIdentifier" => format!("#{}", child.label.trim_start_matches('#')),
                _ => child.label.clone(),
            };
            let number =
                this_members.iter().position(|member| *member == name).unwrap_or_else(|| {
                    this_members.push(name);
                    this_members.len() - 1
                });
            number.hash(hasher);
            child.kind.hash(hasher);
        } else {
            hash_method_tree(child, this_members, hasher);
        }
    }
}

/// Extract the classes of a source file.
///
/// # Errors
///
/// Returns an error when the file cannot be analyzed: syntax errors, or
/// nesting beyond the limits of [`crate::source`].
#[cfg(test)]
pub fn extract_classes_from_code(
    code: &str,
    file_path: &str,
) -> Result<Vec<ClassDefinition>, String> {
    let kinds = DeclarationKinds { classes: true, ..DeclarationKinds::default() };
    extract_declarations(file_path, code, kinds).map(|declarations| declarations.classes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{with_checked_program, LineIndex};

    #[test]
    fn test_extract_classes_marks_similarity_ignore_directives() {
        let source = r#"
class ActiveService {
    run(): void {}
}

// similarity-ignore
class IgnoredService {
    run(): void {}
}
"#;

        let classes = extract_classes_from_code(source, "test.ts").unwrap();

        let active = classes.iter().find(|class| class.name == "ActiveService").unwrap();
        assert!(!active.has_ignore_directive);

        let ignored = classes.iter().find(|class| class.name == "IgnoredService").unwrap();
        assert!(ignored.has_ignore_directive);
    }

    #[test]
    fn methods_of_tsx_files_are_fingerprinted() {
        // Method bodies used to be parsed as plain TypeScript whatever the
        // file was: a body holding JSX did not parse and had no
        // fingerprint, so `render` methods never compared by body.
        let class = |name: &str, body: &str| {
            let source = format!(
                "export class {name} extends Component {{ render() {{ {body} }} handle = () => {{ {body} }}; }}"
            );
            extract_classes_from_code(&source, "view.tsx").unwrap().remove(0)
        };
        let card =
            class("Card", "return <section className=\"card\">{this.props.title}</section>;");
        let panel =
            class("Panel", "return <section className=\"card\">{this.props.title}</section>;");
        let list = class("List", "return <ul className=\"list\">{this.props.items}</ul>;");
        for method in card.methods.iter().chain(&list.methods) {
            assert!(method.body.is_some(), "{}", method.name);
        }
        assert_eq!(card.methods[0].body, panel.methods[0].body);
        assert_ne!(card.methods[0].body, list.methods[0].body);
        // The arrow field and the method with the same body agree.
        assert_eq!(card.methods[0].body, card.methods[1].body);
    }

    #[test]
    fn a_call_spelled_like_the_fragment_name_is_not_recursion() {
        // A method is fingerprinted as a standalone function. Declared
        // under a fixed name, a call to an outer function of that name
        // resolved to the function itself.
        let source = "class A { down(n: number) { return __m__(n - 1); } }";
        let lines = LineIndex::new(source);
        with_checked_program("test.ts", source, |program| {
            let Statement::ClassDeclaration(class) = &program.body[0] else {
                panic!("a class");
            };
            let types = TypeExtractor::new(program, source, "test.ts", &lines);
            let extractor = ClassExtractor::new(&types, class);
            let calls_outer = extractor.define(class, "A".to_string(), false).methods.remove(0);
            let calls_outer = calls_outer.body.unwrap();
            let recursive = extractor
                .fragment_body("function __m__(n: number) { return __m__(n - 1); }")
                .unwrap();
            assert_ne!(calls_outer, recursive);
            // The name the fragment is declared under takes no part.
            let renamed = extractor
                .fragment_body("function other(n: number) { return __m__(n - 1); }")
                .unwrap();
            assert_eq!(calls_outer, renamed);
        })
        .unwrap();
    }

    #[test]
    fn working_constructors_are_members_with_desugared_parameter_properties() {
        let shorthand = extract_classes_from_code(
            "export class A extends B { constructor(private readonly repo: Repo) { super(); this.repo.warm(); } }",
            "a.ts",
        )
        .unwrap();
        let explicit = extract_classes_from_code(
            "export class C extends B { private readonly repo: Repo; constructor(repo: Repo) { super(); this.repo = repo; this.repo.warm(); } }",
            "b.ts",
        )
        .unwrap();
        let ctor = |class: &ClassDefinition| {
            class
                .methods
                .iter()
                .find(|m| m.kind == MethodKind::Constructor)
                .cloned()
                .expect("constructor member")
        };
        let (a, c) = (ctor(&shorthand[0]), ctor(&explicit[0]));
        assert_eq!(a.name, "constructor");
        assert!(a.body.is_some());
        assert_eq!(a.body, c.body, "shorthand and explicit wiring must fingerprint identically");

        let divergent = extract_classes_from_code(
            "export class D extends B { private readonly repo: Repo; constructor(repo: Repo) { super(); this.repo = repo; this.repo.warm(); this.repo.prime(); } }",
            "d.ts",
        )
        .unwrap();
        assert_ne!(ctor(&divergent[0]).body, c.body);
    }

    #[test]
    fn wiring_only_constructors_are_not_members() {
        for source in [
            "export class A { constructor(private readonly repo: Repo) {} }",
            "export class B extends Base { constructor(private readonly repo: Repo) { super(); } }",
            "export class C { private repo: Repo; constructor(repo: Repo) { this.repo = repo; } }",
        ] {
            let classes = extract_classes_from_code(source, "wiring.ts").unwrap();
            assert!(
                classes[0].methods.iter().all(|m| m.kind != MethodKind::Constructor),
                "wiring-only constructor must not be a member: {source}"
            );
        }
    }

    #[test]
    fn computed_and_private_member_keys_are_kept() {
        let classes = extract_classes_from_code(
            "export class C { #count = 0; [Symbol.iterator]() { return this; } get [Symbol.toStringTag]() { return 'C'; } }",
            "c.ts",
        )
        .unwrap();
        let props: Vec<&str> = classes[0].properties.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(props, vec!["#count"]);
        let methods: Vec<&str> = classes[0].methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(methods, vec!["[Symbol.iterator]", "[Symbol.toStringTag]"]);
    }

    #[test]
    fn heritage_is_recorded_as_written() {
        let classes = extract_classes_from_code(
            r"
export class Widget extends React.Component<Props, State> implements ts.Node, Disposable {}
export class Mixed extends Mixin( Base ) {}
export class Plain extends Base {}
",
            "h.ts",
        )
        .unwrap();
        // Type arguments are normalized like annotations (`Props, State`).
        assert_eq!(classes[0].extends.as_deref(), Some("React.Component<Props, State>"));
        assert_eq!(classes[0].implements, vec!["ts.Node", "Disposable"]);
        assert_eq!(classes[1].extends.as_deref(), Some("Mixin(Base)"));
        assert_eq!(classes[2].extends.as_deref(), Some("Base"));
    }

    #[test]
    fn transparent_wrappers_around_stored_parameters_are_wiring() {
        // `this.x = (x)` and `this.x = x as T` store the parameter like
        // `this.x = x`: wiring, not constructor work.
        for source in [
            "export class A { x: number; y: number; constructor(x: number, y: number) { this.x = (x); this.y = y; } }",
            "export class B { x: number; y: number; constructor(x: number, y: number) { this.x = x as number; this.y = y!; } }",
            "export class C { x: number; y: number; constructor(x: number, y: number) { this.x = x satisfies number; this.y = <number>y; } }",
        ] {
            let classes = extract_classes_from_code(source, "wrap.ts").unwrap();
            assert!(
                classes[0].methods.iter().all(|m| m.kind != MethodKind::Constructor),
                "{source}: a wiring-only constructor is not a member"
            );
            assert_eq!(
                classes[0].constructor_wiring,
                vec![("#0".to_string(), "x".to_string()), ("#1".to_string(), "y".to_string())],
                "{source}"
            );
        }
    }

    #[test]
    fn constructors_storing_non_parameters_are_work() {
        // `this.registry = globalRegistry` stores something the parameter
        // list never mentions; that is work, not wiring.
        let classes = extract_classes_from_code(
            "export class A { private registry: Registry; constructor() { this.registry = globalRegistry; } }",
            "work.ts",
        )
        .unwrap();
        assert!(classes[0].methods.iter().any(|m| m.kind == MethodKind::Constructor));

        // Destructured and rest parameters are still parameters.
        for source in [
            "export class B { constructor({ host, port }: Opts) { this.host = host; this.port = port; } }",
            "export class C { constructor(...items: string[]) { this.items = items; } }",
        ] {
            let classes = extract_classes_from_code(source, "wiring.ts").unwrap();
            assert!(
                classes[0].methods.iter().all(|m| m.kind != MethodKind::Constructor),
                "parameter wiring must not be a member: {source}"
            );
        }
    }

    #[test]
    fn member_types_render_like_type_mode() {
        let classes = extract_classes_from_code(
            r#"
export class Widget {
  status: "open" | "closed" = "open";
  kind: SyntaxKind.Block;
  render: React.ComponentType<Props>;
  ids: readonly string[] = [];
  pair: [string, number];
  key: keyof Options;
  count = 0;
  cache = new Map<string, Array<User>>();
  label = `w`;
  load(): Promise<User> { return this.repo.load(); }
  log(prefix?: string, ...args: unknown[]): void {}
}
"#,
            "w.ts",
        )
        .unwrap();
        let types: Vec<(&str, &str)> = classes[0]
            .properties
            .iter()
            .map(|p| (p.name.as_str(), p.type_annotation.as_str()))
            .collect();
        assert_eq!(
            types,
            vec![
                ("status", "\"closed\" | \"open\""),
                ("kind", "SyntaxKind.Block"),
                ("render", "React.ComponentType<Props>"),
                ("ids", "ReadonlyArray<string>"),
                ("pair", "[string, number]"),
                ("key", "keyof Options"),
                ("count", "number"),
                ("cache", "Map<string, User[]>"),
                ("label", "string"),
            ]
        );
        let load = &classes[0].methods[0];
        assert_eq!(load.signature, "() => Promise<User>");
        let signed = extract_classes_from_code(
            "export class Cursor { offset = -1; step = +2; big = -1n; open = !0; kind = typeof window; }",
            "s.ts",
        )
        .unwrap();
        let types: Vec<&str> =
            signed[0].properties.iter().map(|p| p.type_annotation.as_str()).collect();
        assert_eq!(types, vec!["number", "number", "bigint", "boolean", "string"]);
        let accessors = extract_classes_from_code(
            "export class Counter { accessor count = 0; static accessor label: string; }",
            "a.ts",
        )
        .unwrap();
        let members: Vec<(&str, &str, bool)> = accessors[0]
            .properties
            .iter()
            .map(|p| (p.name.as_str(), p.type_annotation.as_str(), p.is_static))
            .collect();
        assert_eq!(members, vec![("count", "number", false), ("label", "string", true)]);
        let log = &classes[0].methods[1];
        assert_eq!(log.signature, "(_: string | undefined, ..._: unknown[]) => void");
        assert_eq!(log.parameter_names, ["prefix", "args"]);
    }

    #[test]
    fn class_type_parameters_are_positional() {
        let classes = extract_classes_from_code(
            r"
export class Alpha<TItem> extends Base<TItem> implements Store<TItem> {
  private items: TItem[] = [];
  add(item: TItem): void { this.items.push(item); }
  map<R>(fn: (item: TItem) => R): R[] { return this.items.map(fn); }
}
export class Beta<U> extends Base<U> implements Store<U> {
  private items: U[] = [];
  add(item: U): void { this.items.push(item); }
  map<S>(fn: (item: U) => S): S[] { return this.items.map(fn); }
}
",
            "g.ts",
        )
        .unwrap();
        // Literal text and qualified-name segments that happen to spell a
        // type parameter are not references to it.
        let spelled = extract_classes_from_code(
            r#"
export class Walker<Node> extends ts.Visitor<Node> {
  root: ts.Node;
  kind: "Node" = "Node";
  label: `${Node}-walker`;
  current: Node;
}
"#,
            "w.ts",
        )
        .unwrap();
        assert_eq!(spelled[0].extends.as_deref(), Some("ts.Visitor<$0>"));
        let annotations: Vec<&str> =
            spelled[0].properties.iter().map(|p| p.type_annotation.as_str()).collect();
        assert_eq!(annotations, vec!["ts.Node", "\"Node\"", "`${$0}-walker`", "$0"]);
        for class in &classes {
            assert_eq!(class.extends.as_deref(), Some("Base<$0>"));
            assert_eq!(class.implements, vec!["Store<$0>"]);
            assert_eq!(class.properties[0].type_annotation, "$0[]");
            // The type parameters of a method are part of its signature, the
            // names of its parameters are not.
            assert_eq!(class.methods[1].signature, "<$f0>(_: (_: $0) => $f0) => $f0[]");
            assert_eq!(class.methods[1].parameter_names, ["fn"]);
        }
    }

    #[test]
    fn constructor_wiring_records_parameter_targets() {
        let wiring = |source: &str| {
            extract_classes_from_code(source, "c.ts").unwrap()[0].constructor_wiring.clone()
        };
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter().map(|(a, b)| ((*a).to_string(), (*b).to_string())).collect()
        };
        assert_eq!(
            wiring("export class P { x: number; y: number; constructor(x: number, y: number) { this.x = y; this.y = x; } }"),
            pairs(&[("#1", "x"), ("#0", "y")])
        );
        assert_eq!(
            wiring("export class P { constructor(public x: number, readonly y: number) {} }"),
            pairs(&[("#0", "x"), ("#1", "y")])
        );
        assert_eq!(
            wiring("export class S extends B { constructor(name: string, id: string) { super(id, name); } }"),
            pairs(&[("#1", "super[0]"), ("#0", "super[1]")])
        );
        assert_eq!(
            wiring("export class D { constructor({ host, port }: Opts, ...rest: string[]) { this.host = host; this.port = port; this.rest = rest; } }"),
            pairs(&[("#0.host", "host"), ("#0.port", "port"), ("...", "rest")])
        );
    }

    #[test]
    fn namespace_scoped_classes_are_extracted() {
        let source = r"
export namespace Legacy {
    export class Pager {
        advance(): void {}
    }
    namespace Inner {
        class Hidden {}
    }
}
";
        let classes = extract_classes_from_code(source, "test.ts").unwrap();
        let names: Vec<&str> = classes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["Legacy.Pager", "Legacy.Inner.Hidden"]);
    }

    #[test]
    fn class_expressions_bound_to_a_name_are_extracted() {
        let source = r"
export const UserStore = class {
    items = new Map<string, User>();
    load(id: string): User | undefined { return this.items.get(id); }
};
// Known to the module by its binding, whatever the class calls itself.
const Internal = (class Named extends Base {
    size = 0;
}) satisfies Constructor;
export namespace Legacy {
    export const Pager = class { advance(): void {} };
}
// similarity-ignore
const Skipped = class { size = 0; };
// Handed to a call, it goes by what the call is bound to.
const made = make(class { size = 0; });
export default (class { size = 0; });
";
        let classes = extract_classes_from_code(source, "test.ts").unwrap();
        let found: Vec<(&str, usize, usize, bool)> = classes
            .iter()
            .map(|c| (c.name.as_str(), c.start_line, c.end_line, c.has_ignore_directive))
            .collect();
        assert_eq!(
            found,
            vec![
                ("UserStore", 2, 5, false),
                ("Internal", 7, 9, false),
                ("Legacy.Pager", 11, 11, false),
                ("Skipped", 14, 14, true),
                ("made", 16, 16, false),
                ("default", 17, 17, false),
            ]
        );
        let store = &classes[0];
        assert_eq!(store.properties.len(), 1);
        assert_eq!(store.methods.len(), 1);
        assert_eq!(classes[1].extends.as_deref(), Some("Base"));
    }

    #[test]
    fn a_class_expression_compares_like_the_declaration_it_stands_for() {
        let declared = r"
export class Store {
    private items = new Map<string, Item>();
    constructor(private readonly audit: Audit) {}
    load(id: string): Item | undefined { return this.items.get(id); }
    save(item: Item): void { this.items.set(item.id, item); this.audit.record(item.id); }
}
";
        let bound = declared.replace("export class Store {", "export const Store = class {");
        let mut declared_classes = extract_classes_from_code(declared, "test.ts").unwrap();
        let mut bound_classes = extract_classes_from_code(&bound, "test.ts").unwrap();
        assert_eq!((declared_classes.len(), bound_classes.len()), (1, 1));
        let (declaration, expression) = (declared_classes.remove(0), bound_classes.remove(0));
        let result = crate::class_comparator::compare_classes(&declaration, &expression);
        assert!(
            (result.similarity - 1.0).abs() < 1e-9,
            "expected identical classes, got {}",
            result.similarity
        );
    }
}
