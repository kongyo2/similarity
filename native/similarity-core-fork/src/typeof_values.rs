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
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use oxc_ast::ast::{
    BindingPattern, Expression, Program, TSType, TSTypeAnnotation, TSTypeOperatorOperator,
    TSTypeQuery,
};
use oxc_ast::AstKind;
use oxc_ast_visit::{walk, Visit};
use oxc_semantic::{Scoping, Semantic, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::function_fragment::{unused_synthetic_name, METHOD_FRAGMENT_NAME};
use crate::parser::parse_and_convert_to_tree_canonical;
use crate::source::slice;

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

        let file = File::new(&semantic, source_text, file_path);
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
/// `spelling`.
pub(crate) fn value_of_type(spelling: &str) -> String {
    spelled(("type", spelling))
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
}

impl<'s, 'a> File<'s, 'a> {
    fn new(semantic: &'s Semantic<'a>, source_text: &'s str, file_path: &'s str) -> Self {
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
                    Mention { span: nodes.get_node(node).kind().span(), symbol, is_shorthand }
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
        let scoping = self.semantic.scoping();
        let declaration = scoping.symbol_declaration(symbol);
        match self.semantic.nodes().get_node(declaration).kind() {
            AstKind::VariableDeclarator(declarator) => {
                let is_whole = matches!(declarator.id, BindingPattern::BindingIdentifier(_));
                match (&declarator.type_annotation, &declarator.init) {
                    // No symbol is another one, however they are declared.
                    (Some(annotation), _) if is_unique_symbol(&annotation.type_annotation) => None,
                    (None, Some(value)) if creates_symbol(value) => None,
                    (Some(annotation), _) if is_whole => Some(self.annotated(annotation)),
                    // A value picked out of another one: `const { schema } =
                    // create()`.
                    (_, Some(value)) => {
                        let picked = if is_whole { "" } else { scoping.symbol_name(symbol) };
                        Some(self.computed(value.span(), picked))
                    }
                    _ => self.local(scoping, symbol),
                }
            }
            AstKind::Function(function) => Some(self.computed(function.span, "")),
            AstKind::Class(class) => Some(self.computed(class.span, "")),
            AstKind::TSEnumDeclaration(declaration) => {
                Some(self.computed(declaration.body.span, "enum"))
            }
            AstKind::FormalParameter(parameter) => {
                match (&parameter.type_annotation, &parameter.pattern) {
                    (Some(annotation), BindingPattern::BindingIdentifier(_)) => {
                        Some(self.annotated(annotation))
                    }
                    _ => self.local(scoping, symbol),
                }
            }
            _ => self.local(scoping, symbol),
        }
    }

    /// A value declared with its type: that is what `typeof` gives.
    fn annotated(&self, annotation: &TSTypeAnnotation) -> String {
        let text = slice(self.source_text, annotation.type_annotation.span()).unwrap_or_default();
        value_of_type(&crate::type_syntax::spell(text, crate::type_syntax::Names::default()))
    }

    /// A value as it is computed: what the expression at `span` is as code,
    /// whatever its variables are called.
    fn computed(&self, span: Span, picked: &str) -> String {
        let text = self.code(span);
        let name = unused_synthetic_name(METHOD_FRAGMENT_NAME, &text);
        let fragment = format!("function {name}() {{ return ({text}\n); }}");
        match parse_and_convert_to_tree_canonical(self.file_path, &fragment) {
            Ok(tree) => spelled(("value", picked, tree.structural_hash())),
            // No expression: the members of an enum.
            Err(_) => spelled(("text", picked, text.split_whitespace().collect::<Vec<_>>())),
        }
    }

    /// The code at `span`, with the constants it takes from elsewhere in the
    /// file spelled by what they are: `z.object(fields)` is as many schemas
    /// as there are `fields`.
    fn code(&self, span: Span) -> String {
        let text = |start, end| slice(self.source_text, Span::new(start, end)).unwrap_or_default();
        let mut code = String::new();
        let mut written = span.start;
        let first = self.mentions.partition_point(|mention| mention.span.start < span.start);
        let mentions = self.mentions[first..].iter();
        for mention in mentions.take_while(|mention| mention.span.end <= span.end) {
            let Some(value) = self.constant_outside(mention.symbol, span) else {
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

    /// What `symbol` is when it is a constant declared outside of `span`. A
    /// function or a class goes by its name: what it is called for is in
    /// there.
    fn constant_outside(&self, symbol: SymbolId, span: Span) -> Option<String> {
        let scoping = self.semantic.scoping();
        let declaration = scoping.symbol_declaration(symbol);
        let is_constant = match self.semantic.nodes().get_node(declaration).kind() {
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
        };
        let is_outside = !span.contains_inclusive(scoping.symbol_span(symbol));
        (is_outside && is_constant).then(|| self.value_of(symbol))?
    }

    /// A value that is only there while a function runs — a parameter, a
    /// loop variable — and that nothing describes is like no other one.
    /// What is declared for the whole file keeps its name.
    fn local(&self, scoping: &Scoping, symbol: SymbolId) -> Option<String> {
        let is_local = scoping
            .scope_ancestors(scoping.symbol_scope_id(symbol))
            .any(|scope| scoping.scope_flags(scope).is_function());
        is_local.then(|| spelled(("local", self.file_path, scoping.symbol_span(symbol).start)))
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
