mod classes;
mod expressions;
mod jsx;
mod lowering;
mod patterns;
mod peephole;
mod predicates;
mod rename;
mod statements;

#[cfg(test)]
mod tests;

use oxc_ast::ast::{Expression, Program};
use oxc_span::Span;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub(crate) use peephole::is_reorderable_declaration;

use crate::source::with_program;
use crate::tree::TreeNode;

type RenameMap = HashMap<(u32, u32), Rc<str>>;

pub(crate) struct ConversionContext {
    canonical: bool,
    renames: RenameMap,
    writes: HashMap<Rc<str>, u32>,
    written_by_closures: HashSet<Rc<str>>,
    function_scoped: HashSet<Rc<str>>,
    array_methods: Cell<bool>,
    met_array_loop: Cell<bool>,
}

impl ConversionContext {
    fn literal() -> Self {
        Self {
            canonical: false,
            renames: RenameMap::new(),
            writes: HashMap::new(),
            written_by_closures: HashSet::new(),
            function_scoped: HashSet::new(),
            array_methods: Cell::new(false),
            met_array_loop: Cell::new(false),
        }
    }

    fn canonical(program: &Program, aliases: &[(String, String)]) -> Self {
        let symbols = rename::build_rename_map(program, aliases);
        Self {
            canonical: true,
            renames: symbols.renames,
            writes: symbols.writes,
            written_by_closures: symbols.written_by_closures,
            function_scoped: symbols.function_scoped,
            array_methods: Cell::new(true),
            met_array_loop: Cell::new(false),
        }
    }

    fn write_count(&self, label: &str) -> u32 {
        self.writes.get(label).copied().unwrap_or(u32::MAX)
    }

    fn is_function_scoped(&self, label: &str) -> bool {
        self.function_scoped.contains(label)
    }

    fn closure_writes(&self, label: &str) -> bool {
        self.written_by_closures.contains(label)
    }

    fn call_may_write(&self, label: &str) -> bool {
        !self.writes.contains_key(label) || self.closure_writes(label)
    }

    fn identifier_label(&self, span: Span, original: &str) -> String {
        self.renames
            .get(&(span.start, span.end))
            .map_or_else(|| original.to_string(), |name| name.to_string())
    }

    fn is_locally_bound(&self, span: Span) -> bool {
        self.renames.contains_key(&(span.start, span.end))
    }
}

pub fn parse_and_convert_to_tree(
    filename: &str,
    source_text: &str,
) -> Result<Rc<TreeNode>, String> {
    with_program(filename, source_text, |program| {
        program_to_tree(program, &ConversionContext::literal())
    })
}

pub fn parse_and_convert_to_tree_canonical(
    filename: &str,
    source_text: &str,
) -> Result<Rc<TreeNode>, String> {
    with_program(filename, source_text, |program| {
        canonical_tree(program, &ConversionContext::canonical(program, &[]))
    })
}

pub struct CanonicalViews {
    pub tree: Rc<TreeNode>,
    pub with_loops: Option<Rc<TreeNode>>,
}

pub fn parse_canonical_views(
    filename: &str,
    source_text: &str,
    aliases: &[(String, String)],
) -> Result<CanonicalViews, String> {
    with_program(filename, source_text, |program| {
        let cx = ConversionContext::canonical(program, aliases);
        let tree = canonical_tree(program, &cx);
        let with_loops = cx.met_array_loop.get().then(|| {
            cx.array_methods.set(false);
            canonical_tree(program, &cx)
        });
        CanonicalViews { tree, with_loops }
    })
}

fn canonical_tree(program: &Program, cx: &ConversionContext) -> Rc<TreeNode> {
    rename::relabel_canonical_ordinals(&program_to_tree(program, cx))
}

fn program_to_tree(program: &Program, cx: &ConversionContext) -> Rc<TreeNode> {
    let mut root = TreeNode::new("Program", "Program");
    for stmt in &program.body {
        statements::append_statement_to_list(&mut root, stmt, cx);
    }
    Rc::new(root)
}

fn make_node(label: &str, kind: &'static str) -> TreeNode {
    TreeNode::new(label, kind)
}

fn stamp(mut node: Rc<TreeNode>, span: Span) -> Rc<TreeNode> {
    if !node.has_source_span() {
        if let Some(unique) = Rc::get_mut(&mut node) {
            unique.set_source_span(span.start, span.end);
        }
    }
    node
}

fn leaf(label: &str, kind: &'static str) -> Rc<TreeNode> {
    Rc::new(make_node(label, kind))
}

fn strip_parentheses<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    let mut current = expr;
    while let Expression::ParenthesizedExpression(paren) = current {
        current = &paren.expression;
    }
    current
}
