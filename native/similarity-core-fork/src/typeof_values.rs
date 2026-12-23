//! What `typeof` asks about.
//!
//! `type Schema = z.infer<typeof schema>` is written the same in every file
//! with a `schema` of its own, and is as many types as there are schemas:
//! each Storybook file has its `type Story = StoryObj<typeof meta>`. So the
//! type of a value the file declares is spelled by what the value is, and
//! by its name only when the file does not say what that is — for an
//! import.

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

        let file = File { semantic: &semantic, source_text, file_path };
        let mut values: HashMap<SymbolId, Option<String>> = HashMap::new();
        let queries = queries
            .mentions
            .into_iter()
            .filter_map(|(span, name, reference)| {
                let symbol = semantic.scoping().get_reference(reference?).symbol_id()?;
                let value = values.entry(symbol).or_insert_with(|| file.value_of(symbol));
                Some(Query { offset: span.start, name, value: value.clone()? })
            })
            .collect();
        Self { queries }
    }

    /// The values asked about inside `span`, by name.
    pub(crate) fn within(&self, span: Span) -> HashMap<String, String> {
        self.queries
            .iter()
            .filter(|query| (span.start..span.end).contains(&query.offset))
            .map(|query| (query.name.clone(), query.value.clone()))
            .collect()
    }
}

struct File<'s, 'a> {
    semantic: &'s Semantic<'a>,
    source_text: &'s str,
    file_path: &'s str,
}

impl File<'_, '_> {
    /// What the file says `symbol` is; `None` when it does not.
    fn value_of(&self, symbol: SymbolId) -> Option<String> {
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
        spelled(("type", crate::type_syntax::spell(text, crate::type_syntax::Names::default())))
    }

    /// A value as it is computed: what the expression at `span` is as code,
    /// whatever its variables are called.
    fn computed(&self, span: Span, picked: &str) -> String {
        let text = slice(self.source_text, span).unwrap_or_default();
        let name = unused_synthetic_name(METHOD_FRAGMENT_NAME, text);
        let fragment = format!("function {name}() {{ return ({text}\n); }}");
        match parse_and_convert_to_tree_canonical(self.file_path, &fragment) {
            Ok(tree) => spelled(("value", picked, tree.structural_hash())),
            // No expression: the members of an enum.
            Err(_) => spelled(("text", picked, text.split_whitespace().collect::<Vec<_>>())),
        }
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
