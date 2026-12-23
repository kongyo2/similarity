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

#[derive(Debug, Default)]
pub(crate) struct TypeofValues {
    queries: Vec<Query>,
}

#[derive(Debug)]
struct Query {
    offset: u32,
    name: String,
    declared: u32,
    value: String,
}

impl TypeofValues {
    pub(crate) fn of(program: &Program, source_text: &str, file_path: &str) -> Self {
        struct Queries {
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

    pub(crate) fn within(&self, span: Span) -> HashMap<String, String> {
        let is_within = |offset: u32| (span.start..span.end).contains(&offset);
        self.queries
            .iter()
            .filter(|query| is_within(query.offset) && !is_within(query.declared))
            .map(|query| (query.name.clone(), query.value.clone()))
            .collect()
    }
}

pub(crate) fn value_of_type(spelling: &str, picked: &str) -> String {
    if picked.is_empty() {
        spelled(("type", spelling))
    } else {
        spelled(("picked", picked, spelling))
    }
}

const DEEPEST_VALUE: usize = 100;

struct File<'s, 'a> {
    semantic: &'s Semantic<'a>,
    source_text: &'s str,
    file_path: &'s str,
    mentions: Vec<Mention>,
    values: RefCell<HashMap<SymbolId, Option<String>>>,
    depth: Cell<usize>,
}

struct Mention {
    span: Span,
    symbol: SymbolId,
    is_shorthand: bool,
    is_query: bool,
}

impl<'s, 'a> File<'s, 'a> {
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

    fn value_of(&self, symbol: SymbolId) -> Option<String> {
        if let Some(known) = self.values.borrow().get(&symbol) {
            return known.clone();
        }
        let depth = self.depth.get();
        if depth == DEEPEST_VALUE {
            return None;
        }
        self.values.borrow_mut().insert(symbol, None);
        self.depth.set(depth + 1);
        let value = self.described(symbol);
        self.depth.set(depth);
        self.values.borrow_mut().insert(symbol, value.clone());
        value
    }

    fn described(&self, symbol: SymbolId) -> Option<String> {
        let (scoping, nodes) = (self.semantic.scoping(), self.semantic.nodes());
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

    fn variable(
        &self,
        symbol: SymbolId,
        name: Span,
        declarator: &VariableDeclarator,
    ) -> Option<String> {
        let picked = path_to(name, &declarator.id, self.source_text)?;
        match (&declarator.type_annotation, &declarator.init) {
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
            let text = |span| self.code(span, function.span);
            let signature = Signature::of_function(function).function_type("_", text);
            return value_of_type(&spell(&signature, Names::default()), "");
        }
        let types = self.types_in(function.span, |types| {
            types.visit_function(function, ScopeFlags::Function);
        });
        self.computed(function.span, "", &types)
    }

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

    fn types_in(&self, value: Span, visit: impl FnOnce(&mut WrittenTypes)) -> Vec<WrittenType> {
        let (generics, found) = (Vec::new(), Vec::new());
        let mut types = WrittenTypes { file: self, value, generics, names: 0, found };
        visit(&mut types);
        types.found
    }

    fn computed(&self, span: Span, picked: &str, types: &[WrittenType]) -> String {
        let text = self.code(span, span);
        let name = unused_synthetic_name(METHOD_FRAGMENT_NAME, &text);
        let fragment = format!("function {name}() {{ return ({text}\n); }}");
        match parse_and_convert_to_tree_canonical(self.file_path, &fragment) {
            Ok(tree) => spelled(("value", picked, tree.structural_hash(), types)),
            Err(_) => spelled(("text", picked, text.split_whitespace().collect::<Vec<_>>())),
        }
    }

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

    fn local(&self, symbol: SymbolId) -> Option<String> {
        let scoping = self.semantic.scoping();
        let is_local = scoping
            .scope_ancestors(scoping.symbol_scope_id(symbol))
            .any(|scope| scoping.scope_flags(scope).is_function());
        is_local.then(|| spelled(("local", self.file_path, scoping.symbol_span(symbol).start)))
    }
}

type WrittenType = (usize, &'static str, String);

struct WrittenTypes<'f, 's, 'a> {
    file: &'f File<'s, 'a>,
    value: Span,
    generics: Vec<String>,
    names: usize,
    found: Vec<WrittenType>,
}

impl WrittenTypes<'_, '_, '_> {
    fn add(&mut self, said_of: &'static str, text: &str) {
        let names = Names { declared: &self.generics, ..Names::default() };
        self.found.push((self.names, said_of, spell(text, names)));
    }

    fn mark(&mut self, mark: &'static str) {
        self.found.push((self.names, mark, String::new()));
    }

    fn declare(&mut self, declared: &TSTypeParameterDeclaration) {
        for generic in &declared.params {
            let name = generic.name.to_string();
            let hidden = self.generics.iter().position(|around| *around == name);
            if let Some(hidden) = hidden {
                self.generics[hidden] = format!("_{hidden}");
            }
            self.generics.push(name);
        }
    }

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

    fn visit_ts_type_assertion(&mut self, value: &TSTypeAssertion<'a>) {
        self.visit_expression(&value.expression);
        self.visit_ts_type(&value.type_annotation);
    }

    fn visit_ts_satisfies_expression(&mut self, value: &TSSatisfiesExpression<'a>) {
        self.visit_expression(&value.expression);
    }
}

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

fn creates_symbol(value: &Expression) -> bool {
    matches!(
        value.get_inner_expression(),
        Expression::CallExpression(call)
            if matches!(&call.callee, Expression::Identifier(callee) if callee.name == "Symbol")
    )
}

fn spelled(value: impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("$v{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use crate::type_extractor::extract_types_from_code;

    fn bodies(code: &str) -> Vec<String> {
        extract_types_from_code(code, "test.ts")
            .unwrap()
            .into_iter()
            .map(|mut alias| alias.properties.remove(0).type_annotation)
            .collect()
    }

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
        assert!(is_same(
            &file("const fields = { id: z.string() };", "const schema = z.object(fields);"),
            &file("const shape = { id: z.string() };", "const schema = z.object(shape);"),
        ));
        assert!(!is_same(
            &file("const tag = 1;", "const schema = { tag };"),
            &file("const tag = 1;", "const schema = { label: tag };"),
        ));
        assert!(is_same(
            &file("const id = () => z.string();", "const schema = z.object({ id: id() });"),
            &file("const id = () => z.string().min(1);", "const schema = z.object({ id: id() });"),
        ));
        let chain = |first: &str| {
            let links: Vec<String> =
                (1..20_000).map(|at| format!("const c{at} = f(c{});", at - 1)).collect();
            file(&format!("const c0 = {first}; {}", links.join(" ")), "const schema = f(c19999);")
        };
        assert!(is_same(&chain("1"), &chain("1")));
        let cyclic = "const node = { get next() { return schema; } };";
        let made = "const schema = { get last() { return node; } };";
        assert!(is_same(&file(cyclic, made), &file(cyclic, made)));
    }

    #[test]
    fn the_types_a_value_is_written_with_are_part_of_it() {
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
            (
                "const VALUE = <T>(x: T): Array<T> => [x];",
                "const VALUE = function <U>(y: U): U[] { return [y]; };",
            ),
            ("const VALUE = go() as A | B;", "const VALUE = <B | A>go();"),
            (
                "const VALUE = new Map<string, [from: A, to: A]>();",
                "const VALUE = new Map<string, [A, A]>();",
            ),
            (
                "const VALUE = (x: A, y: typeof x): x is B => go(x, y);",
                "const VALUE = (a: A, b: typeof a): a is B => go(a, b);",
            ),
            ("declare function VALUE(a: A): A;", "declare function VALUE(b: A): A;"),
            (
                "const VALUE = { a: <T>(x: T) => x, b: <T>(y: T) => y };",
                "const VALUE = { a: <T>(x: T) => x, b: <U>(y: U) => y };",
            ),
            (
                "const VALUE = <T>(x: T) => <T>(y: T) => y;",
                "const VALUE = <T>(x: T) => <U>(y: U) => y;",
            ),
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
        let same = bodies("function f(value) { type A = typeof value; type B = typeof value; }");
        assert_eq!(same[0], same[1]);
    }

    #[test]
    fn what_the_file_does_not_describe_keeps_its_name() {
        assert_eq!(
            bodies("import { schema } from './schema'; type A = typeof schema; type B = typeof window;"),
            ["typeof schema", "typeof window"]
        );
        assert_eq!(
            bodies(
                "const EMPTY = Symbol('empty'); declare const skip: unique symbol;
                 type A = typeof EMPTY; type B = typeof skip;"
            ),
            ["typeof EMPTY", "typeof skip"]
        );
    }
}
