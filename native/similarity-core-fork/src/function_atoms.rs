use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::function_fragment::{FragmentPlace, FragmentPlaces};
use crate::tree::TreeNode;

#[derive(Debug, Default)]
pub(crate) struct AtomSets {
    value_atoms: HashSet<String>,
    control_atoms: HashSet<String>,
    synthetic_atoms: HashMap<String, usize>,
}

impl AtomSets {
    pub(crate) fn of(tree: &TreeNode) -> Self {
        let mut string_literal_locals = HashSet::new();
        collect_string_literal_locals(tree, &mut string_literal_locals);
        let mut collector = Collector {
            places: FragmentPlaces::of(tree),
            string_literal_locals,
            atoms: Self::default(),
        };
        collector.collect(tree, FragmentPlace::default());
        collector.atoms
    }

    fn add_synthetic(&mut self, atom: String) {
        *self.synthetic_atoms.entry(atom).or_insert(0) += 1;
    }

    pub(crate) fn difference(&self, right: &AtomSets) -> AtomDifference {
        AtomDifference {
            missing_in_right: self.value_atoms.difference(&right.value_atoms).count()
                + synthetic_missing(&self.synthetic_atoms, &right.synthetic_atoms),
            missing_in_left: right.value_atoms.difference(&self.value_atoms).count()
                + synthetic_missing(&right.synthetic_atoms, &self.synthetic_atoms),
            control: self.control_atoms.symmetric_difference(&right.control_atoms).count(),
        }
    }

    #[cfg(test)]
    pub(crate) fn synthetic_atom_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.synthetic_atoms.keys().cloned().collect();
        names.sort();
        names
    }
}

fn synthetic_missing(left: &HashMap<String, usize>, right: &HashMap<String, usize>) -> usize {
    left.iter()
        .map(|(atom, &count)| count.saturating_sub(right.get(atom).copied().unwrap_or(0)))
        .sum()
}

pub(crate) struct AtomDifference {
    pub(crate) missing_in_left: usize,
    pub(crate) missing_in_right: usize,
    pub(crate) control: usize,
}

fn boundary_builtin(name: &str) -> bool {
    matches!(
        name,
        "at" | "slice"
            | "splice"
            | "charAt"
            | "charCodeAt"
            | "codePointAt"
            | "substring"
            | "substr"
    )
}

fn collect_string_literal_locals(node: &TreeNode, locals: &mut HashSet<String>) {
    if node.kind == "VariableDeclarator" && node.children.len() == 2 {
        let target = &node.children[0];
        let init = &node.children[1];
        if target.kind == "BindingIdentifier" && init.kind == "StringLiteral" {
            locals.insert(target.label.clone());
        }
    }
    for child in &node.children {
        collect_string_literal_locals(child, locals);
    }
}

struct Collector<'t> {
    places: FragmentPlaces<'t>,
    string_literal_locals: HashSet<String>,
    atoms: AtomSets,
}

impl Collector<'_> {
    fn collect(&mut self, node: &TreeNode, place: FragmentPlace) {
        let is_value_atom = match node.kind {
            "Identifier" | "BindingIdentifier" | "PrivateIdentifier" => {
                !node.label.starts_with('§')
            }
            "BinaryExpression"
            | "LogicalExpression"
            | "UnaryExpression"
            | "UpdateExpression"
            | "AssignmentExpression"
            | "RegExpLiteral"
            | "StaticMemberExpression"
            | "ComputedMemberExpression"
            | "PrivateFieldExpression"
            | "CallExpression"
            | "NullLiteral" => true,
            _ => false,
        };
        if is_value_atom {
            self.atoms.value_atoms.insert(node.label.clone());
        }
        match node.kind {
            "ForOfStatement" | "ForInStatement" | "ForStatement" | "WhileStatement"
            | "DoWhileStatement" | "BreakStatement" | "ContinueStatement" => {
                self.atoms.control_atoms.insert(node.label.clone());
            }
            _ => {}
        }
        collect_boundary_call_atoms(node, &mut self.atoms);
        collect_fold_direction_atoms(node, &mut self.atoms, &self.string_literal_locals);
        let skip_pattern_key = node.kind == "BindingProperty" && place == FragmentPlace::Contract;
        for (index, child) in node.children.iter().enumerate() {
            if skip_pattern_key && index == 0 {
                continue;
            }
            self.collect(child, self.places.of_child(place, node, child));
        }
    }
}

fn collect_boundary_call_atoms(node: &TreeNode, atoms: &mut AtomSets) {
    if node.kind != "CallExpression" {
        return;
    }
    let Some(callee) = node.children.first() else {
        return;
    };
    if callee.children.len() != 2 {
        return;
    }
    let property = &callee.children[1];
    let name = match callee.kind {
        "StaticMemberExpression" if property.kind == "Identifier" => property.label.as_str(),
        "ComputedMemberExpression" if property.kind == "StringLiteral" => {
            property.label.trim_start_matches('"').trim_end_matches('"')
        }
        _ => return,
    };
    if !boundary_builtin(name) {
        return;
    }
    let mut arguments: &[Rc<TreeNode>] = &node.children[1..];
    if name != "splice" {
        while let Some(last) = arguments.last() {
            if last.kind == "Identifier" && last.label == "undefined" {
                arguments = &arguments[..arguments.len() - 1];
            } else {
                break;
            }
        }
        let meaningful_arity = match name {
            "at" | "charAt" | "charCodeAt" | "codePointAt" => 1,
            _ => 2,
        };
        if arguments.len() > meaningful_arity {
            arguments = &arguments[..meaningful_arity];
        }
    }
    let arity = arguments.len();
    if arity == 0 && name != "splice" {
        atoms.add_synthetic(format!("boundary:{name}/1"));
        atoms.add_synthetic(boundary_literal_atom(name, 0, "0"));
        return;
    }
    atoms.add_synthetic(format!("boundary:{name}/{arity}"));
    let boundary_positions = if name == "splice" { 2 } else { usize::MAX };
    for (position, argument) in arguments.iter().enumerate() {
        if position >= boundary_positions {
            break;
        }
        if let Some(index_literal) = static_index_literal(argument) {
            atoms.add_synthetic(boundary_literal_atom(name, position, &index_literal));
        }
    }
}

fn boundary_literal_atom(name: &str, position: usize, literal: &str) -> String {
    if name == "substring" {
        let clamped = if literal.starts_with('-') { "0" } else { literal };
        format!("boundary:{name}[]={clamped}")
    } else {
        format!("boundary:{name}[{position}]={literal}")
    }
}

fn static_index_literal(node: &TreeNode) -> Option<String> {
    if node.kind == "NumericLiteral" {
        return Some(node.label.clone());
    }
    if node.kind == "UnaryExpression" && node.label == "UnaryNegation" && node.children.len() == 1 {
        let inner = &node.children[0];
        if inner.kind == "NumericLiteral" {
            return Some(format!("-{}", inner.label));
        }
    }
    None
}

fn collect_fold_direction_atoms(
    node: &TreeNode,
    atoms: &mut AtomSets,
    string_literal_locals: &HashSet<String>,
) {
    if node.kind != "AssignmentExpression" || node.children.len() != 2 {
        return;
    }
    let target = &node.children[0];
    if !matches!(
        target.kind,
        "Identifier"
            | "BindingIdentifier"
            | "StaticMemberExpression"
            | "PrivateFieldExpression"
            | "ComputedMemberExpression"
    ) {
        return;
    }
    let target_is_string_local = matches!(target.kind, "Identifier" | "BindingIdentifier")
        && string_literal_locals.contains(&target.label);
    let chain = &node.children[1];
    let mut leaves = Vec::new();
    if node.label == "Addition" {
        flatten_addition_chain(chain, &mut leaves);
        if target_is_string_local || leaves.iter().any(|leaf| leaf.kind == "StringLiteral") {
            atoms.add_synthetic("fold:head".to_string());
        }
        return;
    }
    if node.label != "Assign" {
        return;
    }
    if chain.kind != "BinaryExpression" || chain.label != "Addition" {
        return;
    }
    flatten_addition_chain(chain, &mut leaves);
    if !target_is_string_local && !leaves.iter().any(|leaf| leaf.kind == "StringLiteral") {
        return;
    }
    let target_hash = target.structural_hash();
    for (position, leaf) in leaves.iter().enumerate() {
        if leaf.kind == target.kind && leaf.structural_hash() == target_hash {
            let marker = if position == 0 {
                "fold:head"
            } else if position == leaves.len() - 1 {
                "fold:tail"
            } else {
                "fold:mid"
            };
            atoms.add_synthetic(marker.to_string());
        }
    }
}

fn flatten_addition_chain<'a>(node: &'a TreeNode, leaves: &mut Vec<&'a TreeNode>) {
    if node.kind == "BinaryExpression" && node.label == "Addition" {
        for child in &node.children {
            flatten_addition_chain(child, leaves);
        }
    } else {
        leaves.push(node);
    }
}
