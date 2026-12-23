use oxc_ast::ast::{Expression, Program};
use oxc_ast::AstKind;
use oxc_semantic::{AstNodes, NodeId, Scoping, SemanticBuilder, SymbolFlags, SymbolId};
use oxc_span::GetSpan;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::RenameMap;
use crate::tree::TreeNode;

pub(super) struct FragmentSymbols {
    pub(super) renames: RenameMap,
    pub(super) writes: HashMap<Rc<str>, u32>,
    pub(super) written_by_closures: HashSet<Rc<str>>,
    pub(super) function_scoped: HashSet<Rc<str>>,
}

pub(super) fn build_rename_map(program: &Program, aliases: &[(String, String)]) -> FragmentSymbols {
    let semantic = SemanticBuilder::new().build(program).semantic;
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();

    let mut symbols: Vec<_> = scoping.symbol_ids().collect();
    symbols.sort_by_key(|&symbol_id| {
        let span = scoping.symbol_span(symbol_id);
        (span.start, span.end)
    });

    let mut map = RenameMap::new();
    let mut writes = HashMap::new();
    let mut written_by_closures = HashSet::new();
    let mut function_scoped = HashSet::new();
    for (ordinal, symbol_id) in symbols.into_iter().enumerate() {
        let canonical: Rc<str> = Rc::from(format!("§{ordinal}"));
        if shows_function_scope(scoping, nodes, symbol_id) {
            function_scoped.insert(Rc::clone(&canonical));
        }
        let home = scoping.symbol_scope_id(symbol_id);
        let mut write_count = 0u32;
        for reference in scoping.get_resolved_references(symbol_id) {
            if !reference.is_write() {
                continue;
            }
            write_count = write_count.saturating_add(1);
            let deferred = scoping
                .scope_ancestors(reference.scope_id())
                .take_while(|&scope| scope != home)
                .any(|scope| {
                    let holder = scoping.get_node_id(scope);
                    matches!(nodes.kind(holder), AstKind::Class(_))
                        || (scoping.scope_flags(scope).is_function()
                            && !is_for_each_callback(nodes, holder))
                });
            if deferred {
                written_by_closures.insert(Rc::clone(&canonical));
            }
        }
        writes.insert(Rc::clone(&canonical), write_count);
        let declaration = scoping.symbol_span(symbol_id);
        map.insert((declaration.start, declaration.end), Rc::clone(&canonical));
        for redeclaration in scoping.symbol_redeclarations(symbol_id) {
            map.insert((redeclaration.span.start, redeclaration.span.end), Rc::clone(&canonical));
        }
        for &reference_id in scoping.get_resolved_reference_ids(symbol_id) {
            let reference = scoping.get_reference(reference_id);
            let span = nodes.get_node(reference.node_id()).kind().span();
            map.insert((span.start, span.end), Rc::clone(&canonical));
        }
    }

    for (alias, binding) in aliases {
        let Some(symbol_id) = scoping.get_root_binding(oxc_span::Ident::from(binding.as_str()))
        else {
            continue;
        };
        let declaration = scoping.symbol_span(symbol_id);
        let Some(canonical) = map.get(&(declaration.start, declaration.end)).cloned() else {
            continue;
        };
        for (name, reference_ids) in scoping.root_unresolved_references() {
            if name.as_str() != alias.as_str() {
                continue;
            }
            for &reference_id in reference_ids {
                let reference = scoping.get_reference(reference_id);
                let span = nodes.get_node(reference.node_id()).kind().span();
                map.insert((span.start, span.end), Rc::clone(&canonical));
            }
        }
    }
    FragmentSymbols { renames: map, writes, written_by_closures, function_scoped }
}

fn shows_function_scope(scoping: &Scoping, nodes: &AstNodes, symbol_id: SymbolId) -> bool {
    if !scoping.symbol_flags(symbol_id).contains(SymbolFlags::FunctionScopedVariable) {
        return false;
    }
    if !scoping.symbol_redeclarations(symbol_id).is_empty() {
        return true;
    }
    let declaration = scoping.symbol_declaration(symbol_id);
    let AstKind::VariableDeclarator(declarator) = nodes.kind(declaration) else {
        return false;
    };
    let declared = scoping.symbol_span(symbol_id);
    let home = scoping.symbol_scope_id(symbol_id);
    let mut captured = false;
    for reference in scoping.get_resolved_references(symbol_id) {
        if nodes.kind(reference.node_id()).span().start < declared.start {
            return true;
        }
        captured |= scoping
            .scope_ancestors(reference.scope_id())
            .take_while(|&scope| scope != home)
            .any(|scope| scoping.scope_flags(scope).is_function());
    }
    let mut enclosing = nodes.ancestor_kinds(declaration).take_while(|kind| {
        !matches!(kind, AstKind::Function(_) | AstKind::ArrowFunctionExpression(_))
    });
    let assigned_each_pass = declarator.init.is_some()
        || matches!(
            enclosing.clone().nth(1),
            Some(AstKind::ForInStatement(_) | AstKind::ForOfStatement(_))
        );
    let in_a_loop = enclosing.any(|kind| {
        matches!(
            kind,
            AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
        )
    });
    in_a_loop && (captured || !assigned_each_pass)
}

fn is_for_each_callback(nodes: &AstNodes, function: NodeId) -> bool {
    let AstKind::CallExpression(call) = nodes.parent_kind(function) else {
        return false;
    };
    matches!(
        &call.callee,
        Expression::StaticMemberExpression(member) if member.property.name == "forEach"
    )
}

pub(super) fn relabel_canonical_ordinals(root: &Rc<TreeNode>) -> Rc<TreeNode> {
    fn remap_label(label: &str, mapping: &mut HashMap<String, String>) -> String {
        if !label.contains('§') {
            return label.to_string();
        }
        let mut result = String::with_capacity(label.len());
        let mut chars = label.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch != '§' {
                result.push(ch);
                continue;
            }
            let mut token = String::from("§");
            while let Some(&digit) = chars.peek() {
                if digit.is_ascii_digit() {
                    token.push(digit);
                    chars.next();
                } else {
                    break;
                }
            }
            if token.len() == '§'.len_utf8() {
                result.push('§');
                continue;
            }
            let next = mapping.len();
            let renamed = mapping.entry(token).or_insert_with(|| format!("§{next}"));
            result.push_str(renamed);
        }
        result
    }

    fn rebuild(node: &TreeNode, mapping: &mut HashMap<String, String>) -> TreeNode {
        let relabel = matches!(
            node.kind,
            "Identifier" | "BindingIdentifier" | "FunctionDeclaration" | "ClassDeclaration"
        );
        let label = if relabel { remap_label(&node.label, mapping) } else { node.label.clone() };
        let mut fresh = TreeNode::new(label, node.kind);
        fresh.source_span = node.source_span;
        for child in &node.children {
            fresh.add_child(Rc::new(rebuild(child, mapping)));
        }
        fresh
    }

    Rc::new(rebuild(root, &mut HashMap::new()))
}
