use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

#[derive(Debug)]
pub struct TreeNode {
    pub label: String,
    pub kind: &'static str,
    pub children: Vec<Rc<TreeNode>>,
    pub source_span: (u32, u32),
    subtree_size: Cell<Option<usize>>,
}

impl Clone for TreeNode {
    fn clone(&self) -> Self {
        TreeNode {
            label: self.label.clone(),
            kind: self.kind,
            children: self.children.clone(),
            source_span: self.source_span,
            subtree_size: Cell::new(self.subtree_size.get()),
        }
    }
}

impl TreeNode {
    #[must_use]
    pub fn new(label: impl Into<String>, kind: &'static str) -> Self {
        TreeNode {
            label: label.into(),
            kind,
            children: Vec::new(),
            source_span: (0, 0),
            subtree_size: Cell::new(None),
        }
    }

    pub fn add_child(&mut self, child: Rc<TreeNode>) {
        self.subtree_size.set(None);
        self.children.push(child);
    }

    pub fn set_source_span(&mut self, start: u32, end: u32) {
        self.source_span = (start, end);
    }

    #[must_use]
    pub fn has_source_span(&self) -> bool {
        self.source_span != (0, 0)
    }

    #[must_use]
    pub fn subtree_size(&self) -> usize {
        if let Some(size) = self.subtree_size.get() {
            return size;
        }
        let size = 1 + self.children.iter().map(|child| child.subtree_size()).sum::<usize>();
        self.subtree_size.set(Some(size));
        size
    }

    #[must_use]
    pub fn structural_hash(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash_structure(&mut hasher);
        hasher.finish()
    }

    pub fn hash_structure(&self, hasher: &mut impl Hasher) {
        self.label.hash(hasher);
        self.kind.hash(hasher);
        (self.children.len() as u64).hash(hasher);
        for child in &self.children {
            child.hash_structure(hasher);
        }
    }

    #[must_use]
    pub fn local(&self) -> Option<(&str, u32)> {
        let can_name_one = matches!(
            self.kind,
            "Identifier" | "BindingIdentifier" | "FunctionDeclaration" | "ClassDeclaration"
        );
        let (prefix, number) = self.label.split_once('§').filter(|_| can_name_one)?;
        Some((prefix, number.parse().ok()?))
    }

    #[must_use]
    pub fn structurally_equals(&self, other: &TreeNode) -> bool {
        self.label == other.label
            && self.kind == other.kind
            && self.children.len() == other.children.len()
            && self.children.iter().zip(&other.children).all(|(a, b)| a.structurally_equals(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(label: &str, kind: &'static str) -> Rc<TreeNode> {
        Rc::new(TreeNode::new(label, kind))
    }

    #[test]
    fn subtree_size_counts_every_node_and_tracks_additions() {
        let mut root = TreeNode::new("root", "Program");
        assert_eq!(root.subtree_size(), 1);
        let mut branch = TreeNode::new("+", "BinaryExpression");
        branch.add_child(leaf("a", "Identifier"));
        branch.add_child(leaf("b", "Identifier"));
        root.add_child(Rc::new(branch));
        assert_eq!(root.subtree_size(), 4);
        root.add_child(leaf("c", "Identifier"));
        assert_eq!(root.subtree_size(), 5, "the cached size is invalidated by add_child");
    }

    #[test]
    fn a_node_that_names_a_local_knows_its_number() {
        assert_eq!(TreeNode::new("§12", "Identifier").local(), Some(("", 12)));
        assert_eq!(TreeNode::new("async §0", "FunctionDeclaration").local(), Some(("async ", 0)));
        assert_eq!(TreeNode::new("section", "Identifier").local(), None);
        assert_eq!(TreeNode::new("§12", "StringLiteral").local(), None);
        assert_eq!(TreeNode::new("§", "Identifier").local(), None);
    }

    #[test]
    fn structural_hash_ignores_positions_but_not_shape() {
        let build = |label: &str, span: (u32, u32)| {
            let mut node = TreeNode::new("call", "CallExpression");
            node.set_source_span(span.0, span.1);
            node.add_child(leaf(label, "Identifier"));
            node
        };
        let first = build("run", (0, 5));
        let moved = build("run", (40, 45));
        let renamed = build("stop", (0, 5));
        assert_eq!(first.structural_hash(), moved.structural_hash());
        assert!(first.structurally_equals(&moved));
        assert_ne!(first.structural_hash(), renamed.structural_hash());
        assert!(!first.structurally_equals(&renamed));
        assert_ne!(
            TreeNode::new("Identifier", "x").structural_hash(),
            TreeNode::new("x", "Identifier").structural_hash()
        );
    }
}
