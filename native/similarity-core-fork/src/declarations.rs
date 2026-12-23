//! One pass over a source file: every kind of declaration the analysis
//! modes compare, from a single parse and a single walk.
//!
//! Where the walk goes is oxc's business: its visitor knows every place of
//! the grammar a statement or an expression can be in. Functions, types and
//! classes used to have a walk each, which listed the statements that may
//! hold a declaration and forgot the rest — a function declared in a block
//! or in a callback, everything inside an immediately invoked function, the
//! methods of an object handed to a call, `declare global` — and what the
//! walk does not find is never compared.

use std::mem;

use oxc_ast::ast::{
    AccessorProperty, ArrowFunctionExpression, AssignmentExpression, AssignmentOperator,
    AssignmentTarget, BindingPattern, Class, ClassElement, ExportDefaultDeclaration,
    ExportDefaultDeclarationKind, Expression, FormalParameters, Function, FunctionBody,
    MethodDefinition, MethodDefinitionKind, ObjectExpression, ObjectProperty, ObjectPropertyKind,
    PropertyDefinition, PropertyKey, PropertyKind, Statement, StaticMemberExpression,
    TSInterfaceDeclaration, TSModuleDeclaration, TSTypeAliasDeclaration, TSTypeAnnotation,
    TSTypeParameterDeclaration, VariableDeclarator,
};
use oxc_ast_visit::{walk, Visit};
use oxc_semantic::ScopeFlags;
use oxc_span::GetSpan;
use oxc_syntax::identifier::is_identifier_name;

use crate::class_extractor::{ClassDefinition, ClassExtractor};
use crate::function_extractor::{
    member_key_text, member_name, member_path, own_name, Callable, DeclarationSite,
    FunctionDefinition, FunctionType, MethodKind, SourceForm,
};
use crate::ignore_directive::IgnoreDirectives;
use crate::module_scope::{module_qualifier, qualified_name};
use crate::source::{with_checked_program, LineIndex};
use crate::type_extractor::{
    TypeDefinition, TypeExtractor, TypeLiteralContext, TypeLiteralDefinition,
};

/// Which declarations [`extract_declarations`] collects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeclarationKinds {
    pub functions: bool,
    pub types: bool,
    pub type_literals: bool,
    pub classes: bool,
}

/// The declarations of one source file.
#[derive(Debug, Clone, Default)]
pub struct FileDeclarations {
    pub functions: Vec<FunctionDefinition>,
    pub types: Vec<TypeDefinition>,
    pub type_literals: Vec<TypeLiteralDefinition>,
    pub classes: Vec<ClassDefinition>,
}

/// Parse a source file once and extract the requested declarations.
///
/// # Errors
///
/// Returns the reason the file cannot be analyzed: syntax errors, or
/// nesting beyond the limits of [`crate::source`]. The check does not
/// depend on `kinds`, so a file is either analyzable by every mode or by
/// none.
pub fn extract_declarations(
    path: &str,
    source_text: &str,
    kinds: DeclarationKinds,
) -> Result<FileDeclarations, String> {
    let lines = LineIndex::new(source_text);
    with_checked_program(path, source_text, |program| {
        let mut walk = Walk {
            kinds,
            source_text,
            lines: &lines,
            directives: IgnoreDirectives::of(program),
            types: TypeExtractor::new(program, source_text, path, &lines),
            found: FileDeclarations::default(),
            qualifier: String::new(),
            binding: Binding::default(),
            parent_function: None,
            ignored: false,
        };
        walk.visit_program(program);
        walk.found
    })
}

/// What the expression being walked is bound to.
#[derive(Debug, Default)]
struct Binding {
    /// The path that leads to it: `slice`, `Legacy.table`,
    /// `slice.reducers`. Empty when nothing does.
    path: String,
    /// The name it has inside the expression, where the binding is a
    /// variable.
    name: String,
}

struct Walk<'s> {
    kinds: DeclarationKinds,
    source_text: &'s str,
    lines: &'s LineIndex,
    directives: IgnoreDirectives,
    types: TypeExtractor<'s>,
    found: FileDeclarations,
    /// Dotted path of the `namespace`/`module` blocks around (`""` at the
    /// top level and inside a function body, whose declarations no path
    /// leads to); see [`crate::module_scope`].
    qualifier: String,
    binding: Binding,
    /// Name of the function whose body is being walked: one that takes
    /// part in the comparison. A callback nobody named is none.
    parent_function: Option<String>,
    /// Whether what is being walked belongs to a declaration under a
    /// `similarity-ignore` directive.
    ignored: bool,
}

impl Walk<'_> {
    /// `name` as it is reported: under the namespaces it is declared in.
    fn qualified(&self, name: &str) -> String {
        qualified_name(&self.qualifier, name)
    }

    /// Run `walk` with everything it finds ignored when `ignored` says so
    /// (or when it already is).
    fn ignoring(&mut self, ignored: bool, walk: impl FnOnce(&mut Self)) {
        let outer = self.ignored;
        self.ignored = outer || ignored;
        walk(self);
        self.ignored = outer;
    }

    /// Run `walk` over an expression bound to `binding`.
    fn bound_to(&mut self, binding: Binding, walk: impl FnOnce(&mut Self)) {
        let outer = mem::replace(&mut self.binding, binding);
        walk(self);
        self.binding = outer;
    }

    /// Walk what a function holds. No path leads to what a function
    /// declares for itself.
    fn inside_function(&mut self, parameters: &FormalParameters, body: &FunctionBody) {
        let outer_qualifier = mem::take(&mut self.qualifier);
        self.bound_to(Binding::default(), |this| {
            this.visit_formal_parameters(parameters);
            this.visit_function_body(body);
        });
        self.qualifier = outer_qualifier;
    }

    /// The binding that names a function which is handed to a call instead
    /// of being bound itself: `const Card = memo((props) => {…})` declares
    /// `Card` as much as the bare arrow does. Inside a function that is
    /// compared there is no need for it — a callback is part of the function
    /// around it.
    fn wrapper(&self) -> Option<(String, String)> {
        (self.parent_function.is_none() && !self.binding.path.is_empty())
            .then(|| (self.binding.path.clone(), self.binding.name.clone()))
    }

    /// The declarations an expression bound to `name` contributes: the
    /// function, arrow or class itself (`const Store = class { … }` declares
    /// a class as much as `class Store { … }` does), the members of an object
    /// literal, or whatever a call is handed.
    ///
    /// Parentheses and TypeScript-only wrappers around the expression are
    /// transparent at runtime — `const parse = (function (line) {…});`,
    /// `const handle = ((event) => {…}) as Handler;`, `… satisfies Handler`,
    /// `<Handler>(…)` and a trailing `!` all bind the inner function — so
    /// they are looked through instead of hiding the function from the scan.
    fn bound_expression(&mut self, expression: &Expression, name: &str) {
        let path = self.qualified(name);
        match expression.get_inner_expression() {
            Expression::ArrowFunctionExpression(arrow) => self.arrow(arrow, path, name.to_string()),
            Expression::FunctionExpression(function) => self.function(function, path, name),
            Expression::ObjectExpression(object) => self.object_members(object, &path),
            // Reported under the binding, the name the rest of the module
            // knows the class by.
            Expression::ClassExpression(class) => self.class(class, Some(path)),
            other => self.bound_to(Binding { path, name: name.to_string() }, |this| {
                this.visit_expression(other);
            }),
        }
    }

    /// A `function` that is reported as `path` and that the scope it is
    /// declared in knows as `name`.
    fn function(&mut self, function: &Function, path: String, name: &str) {
        self.signature_literals(
            &path,
            function.type_parameters.as_deref(),
            &function.params,
            function.return_type.as_deref(),
            TypeLiteralContext::FunctionReturn,
        );
        let Some(callable) = Callable::of_function(function) else {
            return;
        };
        // A named function expression (`const factorial = function recur(n)
        // {…}`) binds its own name inside its body. The comparison fragment
        // is rebuilt under that binding so `recur(n - 1)` keeps resolving to
        // the function itself; rebuilding it under the variable name used to
        // leave `recur` as a free identifier that differed between otherwise
        // identical copies. The variable binding is the same function, so it
        // is kept as an alias: a body recursing through `factorial(n - 1)`
        // resolves to the function too.
        let own_name = function.id.as_ref().map(|id| id.name.to_string());
        let display_name = own_name.clone().unwrap_or_else(|| name.to_string());
        let self_alias =
            (display_name != name && is_identifier_name(name)).then(|| name.to_string());
        self.record(
            &DeclarationSite {
                name: path,
                function_type: FunctionType::Function,
                method_kind: MethodKind::Normal,
                is_static: false,
                display_name,
                self_alias,
                class_name: None,
                span: function.span,
                // A function without a name of its own is no statement.
                form: if own_name.is_some() {
                    SourceForm::Statement
                } else {
                    SourceForm::Expression
                },
                reported: function.span,
            },
            &callable,
        );
    }

    /// An arrow function reported as `path`, and known inside its own body
    /// as `display_name`.
    fn arrow(&mut self, arrow: &ArrowFunctionExpression, path: String, display_name: String) {
        self.signature_literals(
            &path,
            arrow.type_parameters.as_deref(),
            &arrow.params,
            arrow.return_type.as_deref(),
            TypeLiteralContext::ArrowFunctionReturn,
        );
        self.record(
            &DeclarationSite {
                name: path,
                display_name,
                function_type: FunctionType::Arrow,
                method_kind: MethodKind::Normal,
                is_static: false,
                self_alias: None,
                class_name: None,
                span: arrow.span,
                form: SourceForm::Expression,
                reported: arrow.span,
            },
            &Callable::of_arrow(arrow),
        );
    }

    /// The functions an object literal holds — `const handlers = {
    /// onSave(doc) {…}, onClose: (doc) => {…} }`, `createSlice({ reducers: {
    /// added(state) {…} } })`, nested objects included. Dispatch tables,
    /// plugin and handler objects, stores and test doubles are written this
    /// way. Members are reported under the `owner`, the path to the object
    /// (`handlers.onSave`, `slice.reducers.added`, `table[SyntaxKind.Block]`),
    /// or by their key alone where no path leads to it.
    fn object_members(&mut self, object: &ObjectExpression, owner: &str) {
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                // What is spread into the object is part of it.
                self.bound_to(
                    Binding { path: owner.to_string(), name: owner.to_string() },
                    |this| {
                        walk::walk_object_property_kind(this, property);
                    },
                );
                continue;
            };
            let key = member_name(&property.key, property.computed, self.source_text);
            let path = member_path(owner, &key);
            let ignored = self.directives.above(property.span.start);
            self.ignoring(ignored, |this| match property.value.get_inner_expression() {
                // `save(doc) {…}`, `get size() {…}` and `save: function (doc)
                // {…}` are methods: `this` is the object, exactly as in a
                // class.
                Expression::FunctionExpression(function) => {
                    this.object_method(function, property, path);
                }
                Expression::ArrowFunctionExpression(arrow) => {
                    this.arrow(arrow, path.clone(), path);
                }
                Expression::ObjectExpression(inner) => this.object_members(inner, &path),
                Expression::ClassExpression(class) => this.class(class, Some(path)),
                other => this.bound_to(Binding { name: path.clone(), path }, |this| {
                    this.visit_expression(other);
                }),
            });
        }
    }

    /// A function-valued object member (see [`Self::object_members`]).
    fn object_method(&mut self, function: &Function, property: &ObjectProperty, path: String) {
        let kind = match property.kind {
            PropertyKind::Get => MethodKind::Getter,
            PropertyKind::Set => MethodKind::Setter,
            PropertyKind::Init => MethodKind::Normal,
        };
        self.method(
            function,
            path,
            &property.key,
            property.computed,
            DeclarationSite {
                name: String::new(),
                function_type: FunctionType::Method,
                method_kind: kind,
                is_static: false,
                display_name: String::new(),
                // `visit: function walk(node) {… walk(node.left) …}`: the
                // function expression's own name is a binding inside the
                // body, the property key is not. The own name is an alias of
                // the fragment's declaration, so recursion through `walk`
                // alpha-renames with the function instead of staying a free
                // identifier that differs between otherwise identical copies.
                // The fragment is not declared under the key (see
                // `METHOD_FRAGMENT_NAME`), so a call to an outer `visit`
                // stays free.
                self_alias: function.id.as_ref().map(|id| id.name.to_string()),
                class_name: None,
                span: property.span,
                form: SourceForm::ObjectMember,
                reported: property.span,
            },
        );
    }

    /// A method of an object literal or a class, reported as `path`: `site`
    /// says the rest.
    fn method(
        &mut self,
        function: &Function,
        path: String,
        key: &PropertyKey,
        computed: bool,
        site: DeclarationSite,
    ) {
        let ignored = self.directives.above(site.reported.start);
        self.ignoring(ignored, |this| {
            this.signature_literals(
                &path,
                function.type_parameters.as_deref(),
                &function.params,
                function.return_type.as_deref(),
                TypeLiteralContext::FunctionReturn,
            );
            // Abstract methods and overload signatures have no body —
            // nothing to compare.
            let Some(callable) = Callable::of_function(function) else {
                return;
            };
            // The key's source text keeps string, number and computed keys
            // spelled exactly during comparison, and private `#name` methods
            // apart from each other.
            let display_name =
                member_key_text(key, computed, this.source_text).unwrap_or_else(|| path.clone());
            this.record(&DeclarationSite { name: path, display_name, ..site }, &callable);
        });
    }

    /// A class reported as `path`, or one nobody named: the class itself,
    /// then the functions it holds.
    fn class(&mut self, class: &Class, path: Option<String>) {
        // Decorators sit above the `class` keyword (and above `export`).
        let ignored = self.directives.above(class.span.start)
            || class
                .decorators
                .first()
                .is_some_and(|first| self.directives.above(first.span.start));
        self.ignoring(ignored, |this| {
            if this.kinds.classes {
                let name = path.clone().unwrap_or_else(|| "AnonymousClass".to_string());
                let definition =
                    ClassExtractor::new(&this.types, class).define(class, name, this.ignored);
                this.found.classes.push(definition);
            }
            this.class_members(class, path.as_deref());
        });
    }

    /// The methods, accessors, constructor and arrow-valued fields of a
    /// class. They are reported under the class (`Repo.save`,
    /// `Sequence[Symbol.iterator]`), like the members of an object literal
    /// under its binding: a report that lists four functions named
    /// `constructor` says nothing about which.
    fn class_members(&mut self, class: &Class, class_path: Option<&str>) {
        self.visit_decorators(&class.decorators);
        if let Some(base) = &class.super_class {
            self.visit_expression(base);
        }
        for element in &class.body.body {
            match element {
                ClassElement::MethodDefinition(method) => self.class_method(method, class_path),
                ClassElement::PropertyDefinition(field) => self.class_field(field, class_path),
                ClassElement::AccessorProperty(field) => {
                    self.accessor_field(field, class_path);
                }
                other => walk::walk_class_element(self, other),
            }
        }
    }

    fn class_method(&mut self, method: &MethodDefinition, class_path: Option<&str>) {
        self.visit_decorators(&method.decorators);
        let key = member_name(&method.key, method.computed, self.source_text);
        self.method(
            &method.value,
            member_path(class_path.unwrap_or_default(), &key),
            &method.key,
            method.computed,
            DeclarationSite {
                name: String::new(),
                function_type: if method.kind == MethodDefinitionKind::Constructor {
                    FunctionType::Constructor
                } else {
                    FunctionType::Method
                },
                method_kind: match method.kind {
                    MethodDefinitionKind::Get => MethodKind::Getter,
                    MethodDefinitionKind::Set => MethodKind::Setter,
                    _ => MethodKind::Normal,
                },
                is_static: method.r#static,
                display_name: String::new(),
                self_alias: None,
                class_name: class_path.map(str::to_string),
                span: method.span,
                form: SourceForm::ClassMember,
                reported: method.span,
            },
        );
    }

    /// `handle = (event) => { … }` class fields are methods in everything
    /// but declaration syntax (the class comparator treats them that way
    /// too), so an arrow-field method and its `handle(event) { … }` twin meet
    /// in the function scan.
    fn class_field(&mut self, field: &PropertyDefinition, class_path: Option<&str>) {
        self.visit_decorators(&field.decorators);
        let Some(value) = &field.value else {
            return;
        };
        let key = member_name(&field.key, field.computed, self.source_text);
        let path = member_path(class_path.unwrap_or_default(), &key);
        let ignored = self.directives.above(field.span.start);
        self.ignoring(ignored, |this| match value.get_inner_expression() {
            Expression::ArrowFunctionExpression(arrow) => {
                this.signature_literals(
                    &path,
                    arrow.type_parameters.as_deref(),
                    &arrow.params,
                    arrow.return_type.as_deref(),
                    TypeLiteralContext::ArrowFunctionReturn,
                );
                let display_name = member_key_text(&field.key, field.computed, this.source_text)
                    .unwrap_or_else(|| key.clone());
                this.record(
                    &DeclarationSite {
                        name: path,
                        function_type: FunctionType::Method,
                        method_kind: MethodKind::Normal,
                        is_static: field.r#static,
                        display_name,
                        self_alias: None,
                        class_name: class_path.map(str::to_string),
                        span: arrow.span,
                        form: SourceForm::Expression,
                        reported: field.span,
                    },
                    &Callable::of_arrow(arrow),
                );
            }
            Expression::ObjectExpression(object) => this.object_members(object, &path),
            Expression::FunctionExpression(function) => this.function(function, path, &key),
            other => this.bound_to(Binding { name: path.clone(), path }, |this| {
                this.visit_expression(other);
            }),
        });
    }

    fn accessor_field(&mut self, field: &AccessorProperty, class_path: Option<&str>) {
        self.visit_decorators(&field.decorators);
        if let Some(value) = &field.value {
            let key = member_name(&field.key, field.computed, self.source_text);
            let path = member_path(class_path.unwrap_or_default(), &key);
            self.bound_to(Binding { name: path.clone(), path }, |this| {
                this.visit_expression(value);
            });
        }
    }

    /// Record one function and walk its body for what is declared in it.
    fn record(&mut self, site: &DeclarationSite, callable: &Callable) {
        let ignored = self.ignored || self.directives.above(site.reported.start);
        if self.kinds.functions {
            self.found.functions.push(FunctionDefinition::new(
                site,
                callable,
                self.lines,
                self.parent_function.clone(),
                ignored,
            ));
        }
        let outer_parent = self.parent_function.replace(site.name.clone());
        self.ignoring(ignored, |this| this.inside_function(callable.params, callable.body));
        self.parent_function = outer_parent;
    }

    /// The anonymous object types in the signature of the function
    /// reported as `owner`.
    fn signature_literals(
        &mut self,
        owner: &str,
        type_parameters: Option<&TSTypeParameterDeclaration>,
        parameters: &FormalParameters,
        return_type: Option<&TSTypeAnnotation>,
        return_context: fn(String) -> TypeLiteralContext,
    ) {
        if !self.kinds.type_literals {
            return;
        }
        let ignored = self.ignored;
        if let Some(annotation) = return_type {
            let context = return_context(owner.to_string());
            let literal = self.types.literal(annotation, type_parameters, &context, ignored);
            self.found.type_literals.extend(literal);
        }
        for parameter in &parameters.items {
            if let (BindingPattern::BindingIdentifier(name), Some(annotation)) =
                (&parameter.pattern, &parameter.type_annotation)
            {
                let context =
                    TypeLiteralContext::FunctionParameter(owner.to_string(), name.name.to_string());
                let literal = self.types.literal(annotation, type_parameters, &context, ignored);
                self.found.type_literals.extend(literal);
            }
        }
    }
}

impl<'a> Visit<'a> for Walk<'_> {
    /// A directive above a statement covers everything it declares:
    /// `export const handler: Handler<…> = async (event) => {…}` may start
    /// its arrow lines below the comment.
    fn visit_statement(&mut self, statement: &Statement<'a>) {
        let ignored = self.directives.above(statement.span().start);
        self.ignoring(ignored, |this| walk::walk_statement(this, statement));
    }

    /// `namespace`/`module` blocks are ordinary declaration scopes for what
    /// they contain (`namespace ts { export function isBlock(node) {…} }` is
    /// the classic TypeScript-compiler style), reported under the qualified
    /// name. (`namespace a.b.c { … }` is nested declarations to oxc.)
    fn visit_ts_module_declaration(&mut self, module: &TSModuleDeclaration<'a>) {
        let qualifier = module_qualifier(&module.id, &self.qualifier);
        let outer = mem::replace(&mut self.qualifier, qualifier);
        walk::walk_ts_module_declaration(self, module);
        self.qualifier = outer;
    }

    fn visit_ts_interface_declaration(&mut self, interface: &TSInterfaceDeclaration<'a>) {
        if self.kinds.types {
            let ignored = self.ignored || self.directives.above(interface.span.start);
            let name = self.qualified(interface.id.name.as_str());
            self.found.types.push(self.types.interface(interface, name, ignored));
        }
    }

    fn visit_ts_type_alias_declaration(&mut self, alias: &TSTypeAliasDeclaration<'a>) {
        if self.kinds.types {
            let ignored = self.ignored || self.directives.above(alias.span.start);
            let name = self.qualified(alias.id.name.as_str());
            self.found.types.push(self.types.alias(alias, name, ignored));
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        let BindingPattern::BindingIdentifier(name) = &declarator.id else {
            walk::walk_variable_declarator(self, declarator);
            return;
        };
        if let (true, Some(annotation)) = (self.kinds.type_literals, &declarator.type_annotation) {
            let context =
                TypeLiteralContext::VariableDeclaration(self.qualified(name.name.as_str()));
            let literal = self.types.literal(annotation, None, &context, self.ignored);
            self.found.type_literals.extend(literal);
        }
        if let Some(value) = &declarator.init {
            self.bound_expression(value, name.name.as_str());
        }
    }

    /// `exports.handler = async (event) => {…}` and `Queue.prototype.take =
    /// function () {…}` name what they assign.
    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        match assigned_name(&assignment.left) {
            Some(name) if assignment.operator == AssignmentOperator::Assign => {
                self.bound_expression(&assignment.right, &name);
            }
            _ => walk::walk_assignment_expression(self, assignment),
        }
    }

    /// `export default` takes a declaration or an expression; what has no
    /// name of its own is reported as `default`.
    fn visit_export_default_declaration(&mut self, export: &ExportDefaultDeclaration<'a>) {
        match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                let name = function.id.as_ref().map_or("default", |id| id.name.as_str());
                self.function(function, name.to_string(), name);
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                self.class(class, Some(own_name(class).unwrap_or("default").to_string()));
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                self.visit_ts_interface_declaration(interface);
            }
            other => {
                if let Some(expression) = other.as_expression() {
                    self.bound_expression(expression, "default");
                }
            }
        }
    }

    /// A function declaration, or a `function` nothing is bound to: one that
    /// is handed to a call goes by what the call is bound to, one with a name
    /// of its own by that. What is left is a callback — part of the function
    /// around it, but the place other functions may be declared in.
    fn visit_function(&mut self, function: &Function<'a>, _: ScopeFlags) {
        let own_name = function.id.as_ref().map(|id| id.name.as_str());
        match (own_name, self.wrapper()) {
            (Some(name), wrapper) if function.is_declaration() || wrapper.is_none() => {
                self.function(function, self.qualified(name), name);
            }
            (_, Some((path, name))) => self.function(function, path, &name),
            _ => {
                if let Some(body) = &function.body {
                    self.inside_function(&function.params, body);
                }
            }
        }
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        match self.wrapper() {
            Some((path, name)) => self.arrow(arrow, path, name),
            None => self.inside_function(&arrow.params, &arrow.body),
        }
    }

    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        let owner = self.binding.path.clone();
        self.object_members(object, &owner);
    }

    /// A class declaration, or a class expression nothing is bound to:
    /// `return class extends Base { … }`, `observer(class View { … })`.
    fn visit_class(&mut self, class: &Class<'a>) {
        let path = match self.wrapper() {
            Some((path, _)) if class.is_expression() => Some(path),
            _ => own_name(class).map(|name| self.qualified(name)),
        };
        self.class(class, path);
    }
}

/// The name an assignment gives what it assigns: the variable, or the path
/// to the property (`module.exports`, `Queue.prototype.take`; the receiver
/// of `this.handle` goes without saying). `None` for a target no name
/// spells.
fn assigned_name(target: &AssignmentTarget) -> Option<String> {
    fn path_of(member: &StaticMemberExpression) -> Option<String> {
        let property = member.property.name.as_str();
        match &member.object {
            Expression::ThisExpression(_) => Some(property.to_string()),
            Expression::Identifier(object) => Some(format!("{}.{property}", object.name)),
            Expression::StaticMemberExpression(object) => {
                Some(format!("{}.{property}", path_of(object)?))
            }
            _ => None,
        }
    }
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(name) => Some(name.name.to_string()),
        AssignmentTarget::StaticMemberExpression(member) => path_of(member),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r"
export interface Point { x: number; y: number }
export function norm(point: { x: number; y: number }): number {
    return Math.hypot(point.x, point.y);
}
export class Path {
    private points: Point[] = [];
    add(point: Point): void { this.points.push(point); }
}
";

    const ALL: DeclarationKinds =
        DeclarationKinds { functions: true, types: true, type_literals: true, classes: true };

    fn declared(source: &str) -> FileDeclarations {
        extract_declarations("test.tsx", source, ALL).unwrap()
    }

    /// The names of the functions of `source`, in order.
    fn functions(source: &str) -> Vec<String> {
        declared(source).functions.into_iter().map(|function| function.name).collect()
    }

    #[test]
    fn extracts_only_the_requested_kinds() {
        let declarations = extract_declarations("shapes.ts", SOURCE, ALL).unwrap();
        let functions: Vec<&str> = declarations.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(functions, vec!["norm", "Path.add"]);
        assert_eq!(declarations.types.len(), 1);
        assert_eq!(declarations.type_literals.len(), 1);
        assert_eq!(declarations.type_literals[0].name, "norm (parameter: point)");
        assert_eq!(declarations.classes.len(), 1);

        let only_classes = DeclarationKinds { classes: true, ..DeclarationKinds::default() };
        let declarations = extract_declarations("shapes.ts", SOURCE, only_classes).unwrap();
        assert!(declarations.functions.is_empty());
        assert!(declarations.types.is_empty());
        assert!(declarations.type_literals.is_empty());
        assert_eq!(declarations.classes[0].name, "Path");
    }

    #[test]
    fn a_file_that_does_not_parse_is_an_error_whatever_is_requested() {
        for kinds in [
            DeclarationKinds::default(),
            DeclarationKinds { types: true, ..DeclarationKinds::default() },
            DeclarationKinds { classes: true, ..DeclarationKinds::default() },
        ] {
            let error =
                extract_declarations("broken.ts", "export class {{{ nope", kinds).unwrap_err();
            assert!(error.starts_with("Parse errors: "), "{error}");
        }
    }

    #[test]
    fn functions_are_found_wherever_they_are_declared() {
        // None of these used to be compared with anything.
        for (place, source) in [
            ("a block", "{ function inner() {} }"),
            ("an if", "if (a) { b(); } else { const inner = () => {}; }"),
            ("a try", "try { function inner() {} } catch {}"),
            ("a loop", "for (const x of xs) { const inner = function () {}; }"),
            ("a switch", "switch (a) { case 1: function inner() {} }"),
            ("a callback", "describe('x', () => { function inner() {} });"),
            ("a callback of a callback", "a(() => b(function () { const inner = () => {}; }));"),
            ("an immediately invoked function", "(() => { function inner() {} })();"),
            ("a static block", "new (class { static { function inner() {} } })();"),
            ("a default value", "register(({ on = () => { function inner() {} } }) => {});"),
        ] {
            assert_eq!(functions(source), ["inner"], "{place}");
        }
        // Redux Toolkit declares its main function like this.
        assert_eq!(
            functions("export const createThunk = (() => { function createThunk() {} return createThunk; })();"),
            ["createThunk", "createThunk"],
        );
    }

    #[test]
    fn functions_handed_to_a_call_go_by_what_the_call_is_bound_to() {
        assert_eq!(functions("const Card = memo((props) => { return <p />; });"), ["Card"]);
        assert_eq!(functions("const Card = memo(function Inner(props) {});"), ["Card"]);
        assert_eq!(
            functions("export const fetchUser = thunk('user', async (id) => {});"),
            ["fetchUser"]
        );
        assert_eq!(
            functions("const validate = Effect.fn('validate')(function* (n) {});"),
            ["validate"]
        );
        assert_eq!(
            functions(
                "const router = make({ byId: query.input(id).query(async ({ ctx }) => {}) });"
            ),
            ["router.byId"]
        );
        assert_eq!(functions("class A { save = debounce(() => {}); }"), ["A.save"]);
        assert_eq!(functions("export default withAuth(async (req) => {});"), ["default"]);
        // Inside a function that is compared, a callback is part of it.
        assert_eq!(
            functions("function total(xs) { const sum = xs.reduce((a, x) => a + x, 0); }"),
            ["total"]
        );
        // Nothing names these.
        assert!(functions("app.get('/', (req, res) => { res.end(); });").is_empty());
        // The function's own name does where nothing else does.
        assert_eq!(functions("on('close', function onClose() {});"), ["onClose"]);
    }

    #[test]
    fn members_of_any_object_are_found() {
        assert_eq!(
            functions("const slice = createSlice({ name: 'a', reducers: { add(state) {}, set: (state) => {} } });"),
            ["slice.reducers.add", "slice.reducers.set"]
        );
        assert_eq!(
            functions("function open() { return { read() {}, close: () => {} }; }"),
            ["open", "read", "close"]
        );
        assert_eq!(
            functions("function open() { const response = make({ onError() {} }); }"),
            ["open", "response.onError"]
        );
        assert_eq!(
            functions("const routes = [{ handler() {} }, { handler() {} }];"),
            ["routes.handler", "routes.handler"]
        );
        assert_eq!(functions("const a = { ...{ b() {} }, c: [{ d() {} }] };"), ["a.b", "a.c.d"]);
    }

    #[test]
    fn assignments_name_what_they_assign() {
        assert_eq!(
            functions(
                "exports.handler = async (event) => {};
                 Queue.prototype.take = function () {};
                 module.exports = { start() {} };
                 later = () => {};
                 class A { constructor() { this.onClose = () => {}; } }
                 table[key] = () => {};
                 total += (() => 1)();"
            ),
            [
                "exports.handler",
                "Queue.prototype.take",
                "module.exports.start",
                "later",
                "A.constructor",
                "onClose"
            ]
        );
    }

    #[test]
    fn types_and_classes_are_found_wherever_they_are_declared() {
        let found = declared(
            "export {};
             declare global { interface Window { app: App } }
             function f() { interface Local { a: A } type Alias = Local; class Inner { x = 1 } }
             describe('x', () => { interface InCallback { a: A } class Double { y = 1 } });
             const Timestamped = (Base) => class extends Base { at = 1; touch() {} };
             const View = observer(class Named extends Component { render() {} });
             namespace N { if (a) { type InBlock = A; } }",
        );
        let types: Vec<&str> = found.types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(types, ["Window", "Local", "Alias", "InCallback", "N.InBlock"]);
        let classes: Vec<&str> = found.classes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(classes, ["Inner", "Double", "AnonymousClass", "View"]);
        let functions: Vec<&str> = found.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(functions, ["f", "Timestamped", "touch", "View.render"]);
    }

    #[test]
    fn every_function_is_found_once() {
        let source = "
            const a = () => { const b = () => ({ c() {}, d: wrap(() => {}) }); };
            const e = wrap(() => { const f = wrap(() => {}); return { g() {} }; });
            class H { i = { j() {} }; k = () => { class L { m() {} } }; }
            export default { n: { o() {} }, p: class { q() {} } };
        ";
        assert_eq!(
            functions(source),
            ["a", "b", "c", "e", "g", "H.i.j", "H.k", "L.m", "default.n.o", "default.p.q"]
        );
        let found = declared(source);
        let mut spans: Vec<_> = found.functions.iter().map(|f| f.span).collect();
        spans.sort_by_key(|span| (span.start, span.end));
        spans.dedup();
        assert_eq!(spans.len(), found.functions.len());
    }

    #[test]
    fn an_ignore_directive_covers_what_the_declaration_holds() {
        let found = declared(
            "// similarity-ignore
             const slice = createSlice({ add() {} });
             describe('x', () => {
                 // similarity-ignore
                 function skipped() { return { inner() {} }; }
                 function kept() {}
             });
             const table = {
                 // similarity-ignore
                 a() {},
                 b() {},
             };
             class A {
                 // similarity-ignore
                 *first() { yield 1; }
                 second() {}
                 // similarity-ignore
                 @bound() third() {}
             }
             // similarity-ignore
             @injectable()
             export class B { x = 1; run() {} }",
        );
        let kept: Vec<&str> = found
            .functions
            .iter()
            .filter(|f| !f.has_ignore_directive)
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(kept, ["kept", "table.b", "A.second"]);
        let kept: Vec<&str> = found
            .classes
            .iter()
            .filter(|c| !c.has_ignore_directive)
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(kept, ["A"]);
    }

    #[test]
    fn an_ignored_function_has_no_signature_to_compare() {
        let kept = |source: &str| -> Vec<String> {
            let literals = declared(source).type_literals.into_iter();
            literals.filter(|found| !found.has_ignore_directive).map(|found| found.name).collect()
        };
        let take = "(from: { id: string }): { ok: boolean }";
        for source in [
            format!("class A {{\n // similarity-ignore\n take{take} {{ return x; }} }}"),
            format!("abstract class A {{\n // similarity-ignore\n abstract take{take}; }}"),
            format!("class A {{\n // similarity-ignore\n take = {take} => x; }}"),
            format!("const a = {{\n // similarity-ignore\n take{take} {{ return x; }} }};"),
            format!("const a = {{\n // similarity-ignore\n take: {take} => x }};"),
            format!("// similarity-ignore\n function take{take} {{ return x; }}"),
            format!("// similarity-ignore\n export const take = {take} => x;"),
        ] {
            assert!(kept(&source).is_empty(), "{source}: {:?}", kept(&source));
            assert_eq!(kept(&source.replace("similarity-ignore", "")).len(), 2, "{source}");
        }
    }

    #[test]
    fn type_literals_are_named_after_where_they_are() {
        let names: Vec<String> = declared(
            "declare function load(options: { id: string }): { ok: boolean };
             const config: { port: number } = { port: 1 };
             const pick = (from: { a: A }): { b: B } => from;
             class Repo { save(entry: { key: string }): void {} }
             namespace N { export function f(x: { y: Y }) {} }",
        )
        .type_literals
        .into_iter()
        .map(|literal| literal.name)
        .collect();
        assert_eq!(
            names,
            [
                "load (return type)",
                "load (parameter: options)",
                "config (variable)",
                "pick (arrow function)",
                "pick (parameter: from)",
                "Repo.save (parameter: entry)",
                "N.f (parameter: x)",
            ]
        );
    }
}
