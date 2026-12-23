//! What `typeof` asks about.
//!
//! `type Schema = z.infer<typeof schema>` is written the same in every file
//! with a `schema` of its own, and is as many types as there are schemas:
//! each Storybook file has its `type Story = StoryObj<typeof meta>`. So the
//! type of a value the file declares is spelled by what the value is, and
//! by its name only when the file does not say what that is — for an
//! import.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use oxc_ast::ast::{
    ArrowFunctionExpression, BindingIdentifier, BindingPattern, Class, Expression, Function,
    IdentifierName, IdentifierReference, PrivateIdentifier, Program, PropertyDefinition,
    TSNonNullExpression, TSSatisfiesExpression, TSType, TSTypeAnnotation, TSTypeAssertion,
    TSTypeOperatorOperator, TSTypeParameterDeclaration, TSTypeQuery, VariableDeclarator,
};
use oxc_ast::AstKind;
use oxc_ast_visit::{walk, Visit};
use oxc_semantic::{ScopeFlags, Semantic, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::function_extractor::member_name;
use crate::function_fragment::{unused_synthetic_name, METHOD_FRAGMENT_NAME};
use crate::parser::parse_and_convert_to_tree_canonical;
use crate::signature::Signature;
use crate::source::slice;
use crate::type_syntax::{spell, Names};

/// The `typeof` queries of one source file that ask about a value the file
/// declares.
#[derive(Debug, Default)]
pub(crate) struct TypeofValues {
    queries: Vec<Query>,
}

#[derive(Debug)]
struct Query {
    /// Where the query names the value.
    offset: u32,
    name: String,
    /// Where the value is declared.
    declared: u32,
    /// The value, spelled as an identifier: equal for equal values.
    value: String,
}

impl TypeofValues {
    pub(crate) fn of(program: &Program, source_text: &str, file_path: &str) -> Self {
        struct Queries {
            /// Every value asked about: where, its name, its reference.
            mentions: Vec<(Span, String, Option<oxc_semantic::ReferenceId>)>,
        }
        impl<'a> Visit<'a> for Queries {
            fn visit_ts_type_query(&mut self, query: &TSTypeQuery<'a>) {
                let root = query.expr_name.as_ts_type_name();
                if let Some(root) = root.and_then(|name| name.get_identifier_reference()) {
                    self.mentions.push((root.span, root.name.to_string(), root.reference_id.get()));
                }
                walk::walk_ts_type_query(self, query);
            }
        }

        // Few files have any; the analysis is for those that do.
        let mut queries = Queries { mentions: Vec::new() };
        queries.visit_program(program);
        if queries.mentions.is_empty() {
            return Self::default();
        }
        let semantic = SemanticBuilder::new().build(program).semantic;
        queries.mentions.clear();
        queries.visit_program(program);

        let asked = queries.mentions.iter().map(|(span, ..)| span.start).collect();
        let file = File::new(&semantic, source_text, file_path, &asked);
        let queries = queries
            .mentions
            .into_iter()
            .filter_map(|(span, name, reference)| {
                let symbol = semantic.scoping().get_reference(reference?).symbol_id()?;
                let declared = semantic.scoping().symbol_span(symbol).start;
                Some(Query { offset: span.start, name, declared, value: file.value_of(symbol)? })
            })
            .collect();
        Self { queries }
    }

    /// The values asked about inside `span`, by name: those from around it.
    /// A parameter of a signature may have the name of one of them, and is
    /// known where the signature is spelled (see [`crate::type_syntax`]).
    pub(crate) fn within(&self, span: Span) -> HashMap<String, String> {
        let is_within = |offset: u32| (span.start..span.end).contains(&offset);
        self.queries
            .iter()
            .filter(|query| is_within(query.offset) && !is_within(query.declared))
            .map(|query| (query.name.clone(), query.value.clone()))
            .collect()
    }
}

/// How `typeof` a value is spelled that is declared with the type spelled
/// `spelling`, or that is `picked` from such a value (see [`path_to`]).
pub(crate) fn value_of_type(spelling: &str, picked: &str) -> String {
    if picked.is_empty() {
        spelled(("type", spelling))
    } else {
        spelled(("picked", picked, spelling))
    }
}

/// How many constants a value may be made of one through the other. Past
/// that they go by their names: a generated file has any number of them.
const DEEPEST_VALUE: usize = 100;

struct File<'s, 'a> {
    semantic: &'s Semantic<'a>,
    source_text: &'s str,
    file_path: &'s str,
    /// Every mention of something the file declares, in order.
    mentions: Vec<Mention>,
    /// What was asked before.
    values: RefCell<HashMap<SymbolId, Option<String>>>,
    /// How many constants made of each other are being looked into.
    depth: Cell<usize>,
}

struct Mention {
    span: Span,
    symbol: SymbolId,
    /// `{ tag }`: a property and what it holds in one.
    is_shorthand: bool,
    /// `typeof tag`, in a type.
    is_query: bool,
}

impl<'s, 'a> File<'s, 'a> {
    /// `asked` is where the `typeof` queries of the file name a value.
    fn new(
        semantic: &'s Semantic<'a>,
        source_text: &'s str,
        file_path: &'s str,
        asked: &HashSet<u32>,
    ) -> Self {
        let (scoping, nodes) = (semantic.scoping(), semantic.nodes());
        let mut mentions: Vec<Mention> = scoping
            .symbol_ids()
            .flat_map(|symbol| {
                scoping.get_resolved_references(symbol).map(move |reference| {
                    let node = reference.node_id();
                    let is_shorthand = matches!(
                        nodes.parent_kind(node),
                        AstKind::ObjectProperty(property) if property.shorthand
                    );
                    let span = nodes.get_node(node).kind().span();
                    Mention { span, symbol, is_shorthand, is_query: asked.contains(&span.start) }
                })
            })
            .collect();
        mentions.sort_by_key(|mention| mention.span.start);
        let (values, depth) = (RefCell::default(), Cell::default());
        Self { semantic, source_text, file_path, mentions, values, depth }
    }

    /// What the file says `symbol` is; `None` when it does not.
    fn value_of(&self, symbol: SymbolId) -> Option<String> {
        if let Some(known) = self.values.borrow().get(&symbol) {
            return known.clone();
        }
        let depth = self.depth.get();
        if depth == DEEPEST_VALUE {
            return None;
        }
        // What is made of itself goes by its name in there.
        self.values.borrow_mut().insert(symbol, None);
        self.depth.set(depth + 1);
        let value = self.described(symbol);
        self.depth.set(depth);
        self.values.borrow_mut().insert(symbol, value.clone());
        value
    }

    fn described(&self, symbol: SymbolId) -> Option<String> {
        let (scoping, nodes) = (self.semantic.scoping(), self.semantic.nodes());
        // One declaration, but for overloads, an enum in parts, and a class
        // or a function with an interface or a namespace of its name.
        let once = (scoping.symbol_span(symbol), scoping.symbol_declaration(symbol));
        let again = scoping.symbol_redeclarations(symbol);
        let declarations: Vec<(Span, AstKind)> = again
            .iter()
            .map(|declared| (declared.span, declared.declaration))
            .chain(again.is_empty().then_some(once))
            .map(|(name, node)| (name, nodes.get_node(node).kind()))
            .collect();
        let has_instances =
            declarations.iter().any(|(_, declared)| matches!(declared, AstKind::Class(_)));
        let mut parts: Vec<String> = Vec::new();
        for (name, declared) in declarations {
            let part = match declared {
                AstKind::VariableDeclarator(declarator) => {
                    self.variable(symbol, name, declarator)?
                }
                AstKind::FormalParameter(parameter) => {
                    let annotation = parameter.type_annotation.as_deref();
                    let is_optional = parameter.optional;
                    self.parameter(symbol, name, &parameter.pattern, annotation, is_optional)?
                }
                AstKind::FormalParameterRest(rest) => {
                    let annotation = rest.type_annotation.as_deref();
                    self.parameter(symbol, name, &rest.rest.argument, annotation, false)?
                }
                AstKind::Function(function) => self.function(function),
                AstKind::Class(class) => {
                    let types = self.types_in(class.span, |types| types.visit_class(class));
                    self.computed(class.span, "", &types)
                }
                AstKind::TSEnumDeclaration(declaration) => {
                    self.computed(declaration.body.span, "enum", &[])
                }
                AstKind::TSInterfaceDeclaration(interface) if has_instances => {
                    let body = interface.body.span;
                    value_of_type(&spell(&self.code(body, body), Names::default()), "")
                }
                AstKind::TSModuleDeclaration(module) if !parts.is_empty() => {
                    let code = self.code(module.span, module.span);
                    spelled(("text", code.split_whitespace().collect::<Vec<_>>()))
                }
                // A type of the same name is no part of the value.
                _ => continue,
            };
            parts.push(part);
        }
        match parts.as_slice() {
            [] => self.local(symbol),
            [value] => Some(value.clone()),
            _ => Some(spelled(parts)),
        }
    }

    /// A variable, called `name` where `declarator` declares it. It may be
    /// picked out of the value that is there: `const { schema } = create()`.
    fn variable(
        &self,
        symbol: SymbolId,
        name: Span,
        declarator: &VariableDeclarator,
    ) -> Option<String> {
        let picked = path_to(name, &declarator.id, self.source_text)?;
        match (&declarator.type_annotation, &declarator.init) {
            // No symbol is another one, however they are declared.
            (Some(annotation), _) if is_unique_symbol(&annotation.type_annotation) => None,
            (None, Some(value)) if creates_symbol(value) => None,
            (Some(annotation), _) => Some(self.annotated(annotation, false, &picked)),
            (None, Some(value)) => {
                let types = self.types_in(value.span(), |types| types.visit_expression(value));
                Some(self.computed(value.span(), &picked, &types))
            }
            (None, None) => self.local(symbol),
        }
    }

    /// A parameter, called `name` in `pattern`.
    fn parameter(
        &self,
        symbol: SymbolId,
        name: Span,
        pattern: &BindingPattern,
        annotation: Option<&TSTypeAnnotation>,
        is_optional: bool,
    ) -> Option<String> {
        let Some(annotation) = annotation else {
            return self.local(symbol);
        };
        let picked = path_to(name, pattern, self.source_text)?;
        Some(self.annotated(annotation, is_optional, &picked))
    }

    fn function(&self, function: &Function) -> String {
        if function.body.is_none() {
            // An overload, or one that is only declared.
            let text = |span| self.code(span, function.span);
            let signature = Signature::of_function(function).function_type("_", text);
            return value_of_type(&spell(&signature, Names::default()), "");
        }
        let types = self.types_in(function.span, |types| {
            types.visit_function(function, ScopeFlags::Function);
        });
        self.computed(function.span, "", &types)
    }

    /// A value declared with its type: that is what `typeof` gives, or what
    /// is `picked` from it.
    fn annotated(&self, annotation: &TSTypeAnnotation, is_optional: bool, picked: &str) -> String {
        let span = annotation.type_annotation.span();
        let text = self.code(span, span);
        let spelling = if is_optional {
            spell(&format!("({text}) | undefined"), Names::default())
        } else {
            spell(&text, Names::default())
        };
        value_of_type(&spelling, picked)
    }

    /// The types written in what `visit` visits, which is at `value`.
    fn types_in(&self, value: Span, visit: impl FnOnce(&mut WrittenTypes)) -> Vec<WrittenType> {
        let (generics, found) = (Vec::new(), Vec::new());
        let mut types = WrittenTypes { file: self, value, generics, names: 0, found };
        visit(&mut types);
        types.found
    }

    /// A value as it is computed: what the expression at `span` is as code,
    /// whatever its variables are called, and the types it is written with.
    fn computed(&self, span: Span, picked: &str, types: &[WrittenType]) -> String {
        let text = self.code(span, span);
        let name = unused_synthetic_name(METHOD_FRAGMENT_NAME, &text);
        let fragment = format!("function {name}() {{ return ({text}\n); }}");
        match parse_and_convert_to_tree_canonical(self.file_path, &fragment) {
            Ok(tree) => spelled(("value", picked, tree.structural_hash(), types)),
            // No expression: the members of an enum.
            Err(_) => spelled(("text", picked, text.split_whitespace().collect::<Vec<_>>())),
        }
    }

    /// The code at `span` in the value at `around`, with the constants that
    /// takes from elsewhere in the file spelled by what they are, and what
    /// it asks about with `typeof`: `z.object(fields)` is as many schemas as
    /// there are `fields`.
    fn code(&self, span: Span, around: Span) -> String {
        let text = |start, end| slice(self.source_text, Span::new(start, end)).unwrap_or_default();
        let mut code = String::new();
        let mut written = span.start;
        let first = self.mentions.partition_point(|mention| mention.span.start < span.start);
        let mentions = self.mentions[first..].iter();
        for mention in mentions.take_while(|mention| mention.span.end <= span.end) {
            let declared = self.semantic.scoping().symbol_span(mention.symbol);
            let is_outside = !around.contains_inclusive(declared);
            let is_spelled = is_outside && (mention.is_query || self.is_constant(mention.symbol));
            let Some(value) = is_spelled.then(|| self.value_of(mention.symbol)).flatten() else {
                continue;
            };
            code.push_str(text(written, mention.span.start));
            if mention.is_shorthand {
                code.push_str(text(mention.span.start, mention.span.end));
                code.push_str(": ");
            }
            code.push_str(&value);
            written = mention.span.end;
        }
        code.push_str(text(written, span.end));
        code
    }

    /// Whether `symbol` is a constant. A function or a class goes by its name
    /// where it is used: what it is called for is in there.
    fn is_constant(&self, symbol: SymbolId) -> bool {
        let declaration = self.semantic.scoping().symbol_declaration(symbol);
        match self.semantic.nodes().get_node(declaration).kind() {
            AstKind::VariableDeclarator(declarator) => match &declarator.init {
                Some(value) => !matches!(
                    value.get_inner_expression(),
                    Expression::ArrowFunctionExpression(_)
                        | Expression::FunctionExpression(_)
                        | Expression::ClassExpression(_)
                ),
                None => declarator.type_annotation.is_some(),
            },
            AstKind::TSEnumDeclaration(_) => true,
            _ => false,
        }
    }

    /// A value that nothing describes. One that is only there while a
    /// function runs — a parameter, a loop variable — is like no other one.
    /// What is declared for the whole file keeps its name.
    fn local(&self, symbol: SymbolId) -> Option<String> {
        let scoping = self.semantic.scoping();
        let is_local = scoping
            .scope_ancestors(scoping.symbol_scope_id(symbol))
            .any(|scope| scoping.scope_flags(scope).is_function());
        is_local.then(|| spelled(("local", self.file_path, scoping.symbol_span(symbol).start)))
    }
}

/// A type in a value: how many names are written before it, what it is said
/// of there, and its spelling.
type WrittenType = (usize, &'static str, String);

/// Collects the types a value is written with. Its code says nothing of
/// them, and `typeof` asks for little else: `createContext<User>(null)`,
/// `load() as Config`.
struct WrittenTypes<'f, 's, 'a> {
    file: &'f File<'s, 'a>,
    /// Where the value is.
    value: Span,
    /// The type parameters around, which the value declares itself.
    generics: Vec<String>,
    /// How many names there have been.
    names: usize,
    found: Vec<WrittenType>,
}

impl WrittenTypes<'_, '_, '_> {
    fn add(&mut self, said_of: &'static str, text: &str) {
        let names = Names { declared: &self.generics, ..Names::default() };
        self.found.push((self.names, said_of, spell(text, names)));
    }

    /// Something that a type says without being written as one.
    fn mark(&mut self, mark: &'static str) {
        self.found.push((self.names, mark, String::new()));
    }

    /// The names of `declared` stand for its type parameters from here on.
    fn declare(&mut self, declared: &TSTypeParameterDeclaration) {
        for generic in &declared.params {
            let name = generic.name.to_string();
            // Around another one of its name it cannot be meant any more.
            let hidden = self.generics.iter().position(|around| *around == name);
            if let Some(hidden) = hidden {
                self.generics[hidden] = format!("_{hidden}");
            }
            self.generics.push(name);
        }
    }

    /// A signature is one type, that of the function.
    fn visit_signature(&mut self, signature: &Signature) {
        if signature.is_typed() {
            let text = signature.function_type("_", |span| self.file.code(span, self.value));
            self.add("signature", &text);
        }
        if let Some(generics) = signature.generics {
            self.declare(generics);
        }
        for parameter in &signature.parameters.items {
            self.visit_binding_pattern(&parameter.pattern);
            if let Some(default) = &parameter.initializer {
                self.visit_expression(default);
            }
        }
        if let Some(rest) = &signature.parameters.rest {
            self.visit_binding_pattern(&rest.rest.argument);
        }
    }

    /// The type parameters that `inside` declares end with it.
    fn scoped(&mut self, inside: impl FnOnce(&mut Self)) {
        let around = self.generics.clone();
        inside(self);
        self.generics = around;
    }
}

impl<'a> Visit<'a> for WrittenTypes<'_, '_, '_> {
    fn visit_ts_type(&mut self, ts_type: &TSType<'a>) {
        self.add("", &self.file.code(ts_type.span(), self.value));
    }

    fn visit_identifier_name(&mut self, _: &IdentifierName<'a>) {
        self.names += 1;
    }

    fn visit_identifier_reference(&mut self, _: &IdentifierReference<'a>) {
        self.names += 1;
    }

    fn visit_binding_identifier(&mut self, _: &BindingIdentifier<'a>) {
        self.names += 1;
    }

    fn visit_private_identifier(&mut self, _: &PrivateIdentifier<'a>) {
        self.names += 1;
    }

    // What a function or a class is called is no part of what it is.
    fn visit_function(&mut self, function: &Function<'a>, _: ScopeFlags) {
        self.scoped(|types| {
            types.visit_signature(&Signature::of_function(function));
            if let Some(body) = &function.body {
                types.visit_function_body(body);
            }
        });
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        self.scoped(|types| {
            types.visit_signature(&Signature::of_arrow(arrow));
            types.visit_function_body(&arrow.body);
        });
    }

    // (What a class implements is checked, and changes nothing.)
    fn visit_class(&mut self, class: &Class<'a>) {
        self.scoped(|types| {
            if let Some(generics) = &class.type_parameters {
                types.visit_ts_type_parameter_declaration(generics);
            }
            if let Some(base) = &class.super_class {
                types.visit_expression(base);
            }
            if let Some(arguments) = &class.super_type_arguments {
                types.visit_ts_type_parameter_instantiation(arguments);
            }
            types.visit_class_body(&class.body);
        });
    }

    fn visit_ts_type_parameter_declaration(&mut self, declared: &TSTypeParameterDeclaration<'a>) {
        self.declare(declared);
        for generic in &declared.params {
            self.mark("generic");
            let bounds = [("extended", &generic.constraint), ("default", &generic.default)];
            for (said_of, bound) in bounds {
                if let Some(bound) = bound {
                    self.add(said_of, &self.file.code(bound.span(), self.value));
                }
            }
        }
    }

    fn visit_property_definition(&mut self, property: &PropertyDefinition<'a>) {
        if property.optional {
            self.mark("optional");
        }
        if property.readonly {
            self.mark("readonly");
        }
        walk::walk_property_definition(self, property);
    }

    fn visit_ts_non_null_expression(&mut self, value: &TSNonNullExpression<'a>) {
        walk::walk_ts_non_null_expression(self, value);
        self.mark("non-null");
    }

    // `<Config>load()` is `load() as Config`.
    fn visit_ts_type_assertion(&mut self, value: &TSTypeAssertion<'a>) {
        self.visit_expression(&value.expression);
        self.visit_ts_type(&value.type_annotation);
    }

    // It is checked, and stays what it is.
    fn visit_ts_satisfies_expression(&mut self, value: &TSSatisfiesExpression<'a>) {
        self.visit_expression(&value.expression);
    }
}

/// The keys that lead to the name at `name` in a pattern: `.schema`, `[0]`.
pub(crate) fn path_to(name: Span, pattern: &BindingPattern, source_text: &str) -> Option<String> {
    let through = |step: String, inner: &BindingPattern| {
        path_to(name, inner, source_text).map(|path| step + &path)
    };
    match pattern {
        BindingPattern::BindingIdentifier(identifier) => {
            (identifier.span == name).then(String::new)
        }
        BindingPattern::AssignmentPattern(with_default) => {
            path_to(name, &with_default.left, source_text)
        }
        BindingPattern::ObjectPattern(object) => {
            let keys: Vec<String> = object
                .properties
                .iter()
                .map(|property| member_name(&property.key, property.computed, source_text))
                .collect();
            let mut properties = object.properties.iter().zip(&keys);
            properties
                .find_map(|(property, key)| through(format!(".{key}"), &property.value))
                .or_else(|| {
                    // The rest is what no key takes.
                    let mut taken = keys.clone();
                    taken.sort_unstable();
                    through(format!("...{taken:?}"), &object.rest.as_ref()?.argument)
                })
        }
        BindingPattern::ArrayPattern(array) => {
            let mut elements = array.elements.iter().enumerate();
            elements
                .find_map(|(position, element)| through(format!("[{position}]"), element.as_ref()?))
                .or_else(|| {
                    let taken = array.elements.len();
                    through(format!("[{taken}...]"), &array.rest.as_ref()?.argument)
                })
        }
    }
}

fn is_unique_symbol(ts_type: &TSType) -> bool {
    matches!(
        ts_type.without_parenthesized(),
        TSType::TSTypeOperatorType(operator) if operator.operator == TSTypeOperatorOperator::Unique
    )
}

/// `Symbol("name")`: a new symbol with every call.
fn creates_symbol(value: &Expression) -> bool {
    matches!(
        value.get_inner_expression(),
        Expression::CallExpression(call)
            if matches!(&call.callee, Expression::Identifier(callee) if callee.name == "Symbol")
    )
}

/// An identifier that stands for `value` and nothing else.
fn spelled(value: impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("$v{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use crate::type_extractor::extract_types_from_code;

    /// The spelled bodies of the aliases of `code`.
    fn bodies(code: &str) -> Vec<String> {
        extract_types_from_code(code, "test.ts")
            .unwrap()
            .into_iter()
            .map(|mut alias| alias.properties.remove(0).type_annotation)
            .collect()
    }

    /// Whether the alias of two files is one type.
    fn is_same(left: &str, right: &str) -> bool {
        let of = |code: &str| bodies(code).pop().expect("an alias");
        of(left) == of(right)
    }

    #[test]
    fn values_of_one_name_are_told_apart() {
        for (left, right) in [
            (
                "const schema = z.object({ id: z.string() }); type A = z.infer<typeof schema>;",
                "const schema = z.object({ at: z.date() }); type A = z.infer<typeof schema>;",
            ),
            (
                "const meta: Meta<Button> = {}; type Story = StoryObj<typeof meta>;",
                "const meta: Meta<Dialog> = {}; type Story = StoryObj<typeof meta>;",
            ),
            (
                "function load() { return 1; } type A = ReturnType<typeof load>;",
                "function load() { return ''; } type A = ReturnType<typeof load>;",
            ),
            (
                "class Store { a = 1 } type A = InstanceType<typeof Store>;",
                "class Store { b = 1 } type A = InstanceType<typeof Store>;",
            ),
            (
                "class Calls extends group(ping) {} type A = Group<typeof Calls>;",
                "class Calls extends group(stop) {} type A = Group<typeof Calls>;",
            ),
            (
                "enum Level { Low } type A = keyof typeof Level;",
                "enum Level { High } type A = keyof typeof Level;",
            ),
            (
                "const { api } = create(1); type A = typeof api;",
                "const { api } = create(2); type A = typeof api;",
            ),
            (
                "function f(value) { type A = typeof value; }",
                "function g(it) { let value; type A = typeof value; }",
            ),
            (
                "const { input } = pair; type A = typeof input;",
                "const { output } = pair; type A = typeof output;",
            ),
        ] {
            assert!(!is_same(left, right), "{left} / {right}");
            // The same file twice is the same type twice.
            assert!(is_same(left, left), "{left}");
        }
    }

    #[test]
    fn a_value_is_made_of_the_constants_it_takes() {
        let file = |declared: &str, made: &str| {
            format!("{declared} {made} type A = z.infer<typeof schema>;")
        };
        for made in [
            "const schema = { tag } as const;",
            "const schema = z.object({ kind: z.literal(tag) });",
            "const base = z.object({ tag }); const schema = base.extend({ id: z.string() });",
        ] {
            let of = |value: &str| file(&format!("const tag = {value};"), made);
            assert!(!is_same(&of("'user'"), &of("'order'")), "{made}");
            assert!(is_same(&of("'user'"), &of("'user'")), "{made}");
        }
        let of = |members: &str| {
            file(&format!("enum Kind {{ {members} }}"), "const schema = z.nativeEnum(Kind);")
        };
        assert!(!is_same(&of("User, Order"), &of("Low, High")));
        assert!(is_same(&of("User, Order"), &of("User, Order")));
        // Whatever the constants are called.
        assert!(is_same(
            &file("const fields = { id: z.string() };", "const schema = z.object(fields);"),
            &file("const shape = { id: z.string() };", "const schema = z.object(shape);"),
        ));
        // A key is no mention, and what a function does is its own affair.
        assert!(!is_same(
            &file("const tag = 1;", "const schema = { tag };"),
            &file("const tag = 1;", "const schema = { label: tag };"),
        ));
        assert!(is_same(
            &file("const id = () => z.string();", "const schema = z.object({ id: id() });"),
            &file("const id = () => z.string().min(1);", "const schema = z.object({ id: id() });"),
        ));
        // Any number of constants, one made of the other.
        let chain = |first: &str| {
            let links: Vec<String> =
                (1..20_000).map(|at| format!("const c{at} = f(c{});", at - 1)).collect();
            file(&format!("const c0 = {first}; {}", links.join(" ")), "const schema = f(c19999);")
        };
        assert!(is_same(&chain("1"), &chain("1")));
        // Constants that are made of each other.
        let cyclic = "const node = { get next() { return schema; } };";
        let made = "const schema = { get last() { return node; } };";
        assert!(is_same(&file(cyclic, made), &file(cyclic, made)));
    }

    #[test]
    fn the_types_a_value_is_written_with_are_part_of_it() {
        // Two files, each with a value under a name of its own.
        let are_same = |left: &str, right: &str| {
            let file = |name: &str, declared: &str| {
                format!("{} type A = Of<typeof {name}>;", declared.replace("VALUE", name))
            };
            is_same(&file("one", left), &file("two", right))
        };
        for (left, right) in [
            ("const VALUE = (x: number) => x;", "const VALUE = (x: string) => x;"),
            ("const VALUE = (x: A, y) => [x, y];", "const VALUE = (x, y: A) => [x, y];"),
            ("const VALUE = (x: A) => go(x);", "const VALUE = (x): A => go(x);"),
            ("const VALUE = (x?: A) => go(x);", "const VALUE = (x: A) => go(x);"),
            ("function VALUE(): A { return go(); }", "function VALUE(): B { return go(); }"),
            (
                "const VALUE = () => { const x: A = go(); return x; };",
                "const VALUE = () => { const x: B = go(); return x; };",
            ),
            ("const VALUE = createContext<A>(null);", "const VALUE = createContext<B>(null);"),
            ("const VALUE = new Map<string, A>();", "const VALUE = new Map<string, B>();"),
            ("const VALUE = go<A>`select`;", "const VALUE = go<B>`select`;"),
            ("const VALUE = go() as A;", "const VALUE = go() as B;"),
            ("const VALUE = { kind: 1 } as const;", "const VALUE = { kind: 1 };"),
            ("const VALUE = go()!;", "const VALUE = go();"),
            ("class VALUE { items: A[] = []; }", "class VALUE { items: B[] = []; }"),
            ("class VALUE { readonly item = 1; }", "class VALUE { item = 1; }"),
            ("class VALUE extends Base<A> {}", "class VALUE extends Base<B> {}"),
            ("const VALUE = <T extends A>(x: T) => x;", "const VALUE = <T extends B>(x: T) => x;"),
            ("const VALUE = <T>(x: T) => x;", "const VALUE = <T, U>(x: T) => x;"),
            ("const VALUE = <T>(x: T) => x;", "const VALUE = (x: T) => x;"),
            (
                "const VALUE = (x: A, y: A): x is B => go(x, y);",
                "const VALUE = (x: A, y: A): y is B => go(x, y);",
            ),
            ("declare function VALUE(a, b): A;", "declare function VALUE(a): A;"),
            ("declare function VALUE(a: A);", "declare function VALUE(a: B);"),
        ] {
            assert!(!are_same(left, right), "{left} / {right}");
            assert!(are_same(left, left), "{left}");
        }
        for (left, right) in [
            // One spelling for one type, and one form for one function.
            (
                "const VALUE = <T>(x: T): Array<T> => [x];",
                "const VALUE = function <U>(y: U): U[] { return [y]; };",
            ),
            ("const VALUE = go() as A | B;", "const VALUE = <B | A>go();"),
            (
                "const VALUE = new Map<string, [from: A, to: A]>();",
                "const VALUE = new Map<string, [A, A]>();",
            ),
            // What the parameters are called is up to the function.
            (
                "const VALUE = (x: A, y: typeof x): x is B => go(x, y);",
                "const VALUE = (a: A, b: typeof a): a is B => go(a, b);",
            ),
            ("declare function VALUE(a: A): A;", "declare function VALUE(b: A): A;"),
            // Each `T` is that of its function.
            (
                "const VALUE = { a: <T>(x: T) => x, b: <T>(y: T) => y };",
                "const VALUE = { a: <T>(x: T) => x, b: <U>(y: U) => y };",
            ),
            (
                "const VALUE = <T>(x: T) => <T>(y: T) => y;",
                "const VALUE = <T>(x: T) => <U>(y: U) => y;",
            ),
            // These are checked, and change nothing.
            ("const VALUE = { kind: 1 } satisfies A;", "const VALUE = { kind: 1 };"),
            ("class VALUE implements A { x = 1; }", "class VALUE { x = 1; }"),
        ] {
            assert!(are_same(left, right), "{left} / {right}");
        }
    }

    #[test]
    fn a_picked_value_is_known_by_the_keys_that_lead_to_it() {
        let are_same = |left: &str, right: &str| {
            let file = |pattern: &str, name: &str| {
                format!("const {pattern} = go(); type A = typeof {name};")
            };
            is_same(&file(left, "one"), &file(right, "two"))
        };
        for (left, right) in [
            ("{ input: one }", "{ input: two }"),
            ("{ input: one }", "{ 'input': two = 1 }"),
            ("{ at: [, one] }", "{ at: [first, two] }"),
            ("{ id, at, ...one }", "{ at, id, ...two }"),
            ("[first, ...one]", "[, ...two]"),
        ] {
            assert!(are_same(left, right), "{left} / {right}");
        }
        for (left, right) in [
            ("{ input: one }", "{ output: two }"),
            ("{ input: one }", "{ at: { input: two } }"),
            ("{ input: one }", "{ [input]: two }"),
            ("[one]", "[, two]"),
            ("[one]", "[...two]"),
            ("{ id, ...one }", "{ at, ...two }"),
            ("{ input: one }", "two"),
            ("{ input: one }: A", "{ input: two }: B"),
            ("{ input: one }: A", "two: A"),
        ] {
            assert!(!are_same(left, right), "{left} / {right}");
        }
        assert!(are_same("{ input: one }: A", "{ input: two }: A"));
    }

    #[test]
    fn a_value_is_all_that_is_declared_under_its_name() {
        let are_same = |left: &str, right: &str| {
            let file = |code: &str| format!("{code} type A = Of<typeof made>;");
            is_same(&file(left), &file(right))
        };
        for (left, right) in [
            // Overloads, an enum in parts, and what else instances have.
            (
                "function made(x: A): B; function made(x: C): D; function made(x: any) {}",
                "function made(x: A): B; function made(x: C): E; function made(x: any) {}",
            ),
            ("enum made { A } enum made { B = 1 }", "enum made { A } enum made { C = 1 }"),
            (
                "class made { x = 1 } interface made { y: A }",
                "class made { x = 1 } interface made { y: B }",
            ),
            (
                "function made() {} namespace made { export const x = 1; }",
                "function made() {} namespace made { export const y = 1; }",
            ),
            // The constants its types ask about.
            (
                "const first = { a: 1 }; const made = createContext<typeof first | null>(null);",
                "const first = { b: 1 }; const made = createContext<typeof first | null>(null);",
            ),
            (
                "const first = { a: 1 }; const made: Box<typeof first> = go();",
                "const first = { b: 1 }; const made: Box<typeof first> = go();",
            ),
        ] {
            assert!(!are_same(left, right), "{left} / {right}");
            assert!(are_same(left, left), "{left}");
        }
        for (left, right) in [
            (
                "const first = { a: 1 }; const made = createContext<typeof first | null>(null);",
                "const other = { a: 1 }; const made = createContext<typeof other | null>(null);",
            ),
            // The type of the same name is another thing.
            ("const made = go(); type made = A;", "const made = go(); type made = B;"),
            ("const made = go(); interface made { a: A }", "const made = go();"),
        ] {
            assert!(are_same(left, right), "{left} / {right}");
        }
    }

    #[test]
    fn a_parameter_is_what_it_is_declared_as() {
        let are_same = |left: (&str, &str), right: (&str, &str)| {
            let file = |(list, name): (&str, &str)| {
                format!("function f({list}) {{ type A = Of<typeof {name}>; }}")
            };
            is_same(&file(left), &file(right))
        };
        for (left, right) in [
            (("x: A", "x"), ("y: A", "y")),
            (("x?: A", "x"), ("y: undefined | A", "y")),
            (("{ size }: Options", "size"), ("{ size: rows }: Options", "rows")),
            (("...x: A[]", "x"), ("...y: A[]", "y")),
        ] {
            assert!(are_same(left, right), "{left:?} / {right:?}");
        }
        for (left, right) in [
            (("x: A", "x"), ("x: B", "x")),
            (("x?: A", "x"), ("x: A", "x")),
            (("{ size }: Options", "size"), ("{ size }: Settings", "size")),
            (("{ size }: Options", "size"), ("{ rows: size }: Options", "size")),
            // Nothing says what these are.
            (("x", "x"), ("a, x", "x")),
        ] {
            assert!(!are_same(left, right), "{left:?} / {right:?}");
        }
    }

    #[test]
    fn a_parameter_is_not_the_constant_of_its_name() {
        let members = |parameter: &str, returned: &str| {
            let code = format!(
                "const value = 'outer';
                 interface Contract {{ field: typeof value; take({parameter}: number): typeof {returned} }}"
            );
            let contract = extract_types_from_code(&code, "test.ts").unwrap().remove(0);
            contract.properties.into_iter().map(|p| p.type_annotation).collect::<Vec<_>>()
        };
        assert_eq!(members("value", "value"), members("size", "size"));
        assert_ne!(members("value", "value"), members("size", "value"));
    }

    #[test]
    fn a_value_is_known_by_what_it_is_not_by_its_name() {
        assert!(is_same(
            "const userSchema = z.object({ id: z.string() }); type A = z.infer<typeof userSchema>;",
            "const schema = z.object({\n  id: z.string(),\n}); type A = z.infer<typeof schema>;",
        ));
        assert!(is_same(
            "const store = create(); type A = ReturnType<typeof store.getState>;",
            "const app = create(); type A = ReturnType<typeof app.getState>;",
        ));
        assert!(!is_same(
            "const store = create(); type A = ReturnType<typeof store.getState>;",
            "const store = create(); type A = ReturnType<typeof store.dispatch>;",
        ));
        assert!(is_same(
            "function f(options: Options) { type K = keyof typeof options; }",
            "function g(settings: Options) { type K = keyof typeof settings; }",
        ));
        // Two mentions of one value are one value.
        let same = bodies("function f(value) { type A = typeof value; type B = typeof value; }");
        assert_eq!(same[0], same[1]);
    }

    #[test]
    fn what_the_file_does_not_describe_keeps_its_name() {
        assert_eq!(
            bodies("import { schema } from './schema'; type A = typeof schema; type B = typeof window;"),
            ["typeof schema", "typeof window"]
        );
        // Every symbol is its own.
        assert_eq!(
            bodies(
                "const EMPTY = Symbol('empty'); declare const skip: unique symbol;
                 type A = typeof EMPTY; type B = typeof skip;"
            ),
            ["typeof EMPTY", "typeof skip"]
        );
    }
}
