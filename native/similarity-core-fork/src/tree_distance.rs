use crate::tree::TreeNode;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct EditCosts {
    pub rename_cost: f64,
    pub delete_cost: f64,
    pub insert_cost: f64,
}

const EXACT_ALIGNMENT_CELLS: usize = 1 << 20;

const MAX_LIST_EDITS: usize = 2000;

const WRAP_LIST_LIMIT: usize = 48;
const WRAP_PAIR_LIMIT: usize = 2_000;

const LOWER_BOUND_SLACK: f64 = 1e-9;

pub const DISTANCE_EXCEEDED: f64 = f64::MAX / 4.0;

fn is_identifier_like_kind(kind: &str) -> bool {
    matches!(kind, "Identifier" | "BindingIdentifier" | "PrivateIdentifier" | "Parameter")
}

fn is_semantic_builtin_name(label: &str) -> bool {
    matches!(
        label,
        "map"
            | "filter"
            | "forEach"
            | "reduce"
            | "reduceRight"
            | "some"
            | "every"
            | "find"
            | "findIndex"
            | "findLast"
            | "findLastIndex"
            | "flatMap"
            | "push"
            | "pop"
            | "shift"
            | "unshift"
            | "slice"
            | "splice"
            | "concat"
            | "join"
            | "reverse"
            | "sort"
            | "includes"
            | "indexOf"
            | "lastIndexOf"
            | "keys"
            | "values"
            | "entries"
            | "min"
            | "max"
            | "floor"
            | "ceil"
            | "round"
            | "trunc"
            | "abs"
            | "parse"
            | "stringify"
            | "toUpperCase"
            | "toLowerCase"
            | "trim"
            | "trimStart"
            | "trimEnd"
            | "startsWith"
            | "endsWith"
            | "padStart"
            | "padEnd"
            | "get"
            | "set"
            | "has"
            | "delete"
            | "add"
    )
}

#[derive(Debug, Default)]
pub struct SymbolTable {
    symbols: HashMap<&'static str, HashMap<String, u32>>,
    traits: Vec<SymbolTraits>,
    kinds: HashMap<&'static str, u32>,
    identifier_like_kinds: Vec<bool>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Symbol {
    number: u32,
    traits: SymbolTraits,
}

impl Symbol {
    pub(crate) fn rename_cost(self, other: Self, options: &EditCosts) -> f64 {
        if self.number == other.number {
            return 0.0;
        }
        let (traits1, traits2) = (self.traits, other.traits);
        if traits1.kind == traits2.kind {
            if traits1.identifier_like {
                if traits1.semantic_builtin && traits2.semantic_builtin {
                    rename_cap(options)
                } else {
                    options.rename_cost
                }
            } else {
                (options.rename_cost * 2.0).min(rename_cap(options))
            }
        } else {
            (options.rename_cost * 3.0).min(rename_cap(options))
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SymbolTraits {
    kind: u32,
    identifier_like: bool,
    semantic_builtin: bool,
}

impl SymbolTable {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn intern(&mut self, label: &str, kind: &'static str) -> u32 {
        let of_kind = self.symbols.entry(kind).or_default();
        if let Some(&symbol) = of_kind.get(label) {
            return symbol;
        }
        let next_kind = u32::try_from(self.kinds.len()).expect("fewer than 2^32 kinds");
        let kind_number = *self.kinds.entry(kind).or_insert(next_kind);
        if kind_number == next_kind {
            self.identifier_like_kinds.push(is_identifier_like_kind(kind));
        }
        let symbol = u32::try_from(self.traits.len()).expect("fewer than 2^32 symbols");
        self.traits.push(SymbolTraits {
            kind: kind_number,
            identifier_like: is_identifier_like_kind(kind),
            semantic_builtin: is_semantic_builtin_name(label),
        });
        of_kind.insert(label.to_string(), symbol);
        symbol
    }

    pub(crate) fn symbol(&mut self, label: &str, kind: &'static str) -> u32 {
        self.intern(label, kind)
    }

    pub fn prepare(&mut self, root: &TreeNode) -> PreparedTree {
        let node_count = root.subtree_size();
        let mut symbols = Vec::with_capacity(node_count);
        let mut sizes = Vec::with_capacity(node_count);
        let mut stack: Vec<&TreeNode> = vec![root];
        while let Some(node) = stack.pop() {
            symbols.push(self.intern(&node.label, node.kind));
            #[allow(clippy::cast_possible_truncation)]
            sizes.push(node.subtree_size() as u32);
            stack.extend(node.children.iter().rev().map(Rc::as_ref));
        }
        PreparedTree { histogram: self.histogram(&symbols), symbols, sizes }
    }

    pub(crate) fn with_symbols(&self, tree: &PreparedTree, symbols: Vec<u32>) -> PreparedTree {
        PreparedTree { histogram: self.histogram(&symbols), symbols, sizes: tree.sizes.clone() }
    }

    fn histogram(&self, symbols: &[u32]) -> Vec<SymbolCount> {
        let mut sorted: Vec<(u32, u32)> =
            symbols.iter().map(|&symbol| (self.traits[symbol as usize].kind, symbol)).collect();
        sorted.sort_unstable();
        let mut histogram: Vec<SymbolCount> = Vec::new();
        for (kind, symbol) in sorted {
            match histogram.last_mut() {
                Some(last) if last.symbol == symbol => last.count += 1,
                _ => histogram.push(SymbolCount { kind, symbol, count: 1 }),
            }
        }
        histogram
    }

    fn edit_lower_bound(
        &self,
        tree1: &PreparedTree,
        tree2: &PreparedTree,
        options: &EditCosts,
    ) -> f64 {
        let cap = rename_cap(options);
        let (within_identifiers, within_others, across) = (
            options.rename_cost.min(cap),
            (options.rename_cost * 2.0).min(cap),
            (options.rename_cost * 3.0).min(cap),
        );

        let (left, right) = (&tree1.histogram, &tree2.histogram);
        let (mut i, mut j) = (0, 0);
        let mut bound = 0.0;
        let (mut spare_left, mut spare_right) = (0u64, 0u64);
        while i < left.len() || j < right.len() {
            let kind = match (left.get(i), right.get(j)) {
                (Some(a), Some(b)) => a.kind.min(b.kind),
                (Some(a), None) => a.kind,
                (None, Some(b)) => b.kind,
                (None, None) => unreachable!("the loop runs while one list has entries"),
            };
            let (mut in_left, mut in_right, mut equal) = (0u64, 0u64, 0u64);
            loop {
                let a = left.get(i).filter(|entry| entry.kind == kind);
                let b = right.get(j).filter(|entry| entry.kind == kind);
                match (a, b) {
                    (Some(a), Some(b)) if a.symbol == b.symbol => {
                        equal += u64::from(a.count.min(b.count));
                        in_left += u64::from(a.count);
                        in_right += u64::from(b.count);
                        i += 1;
                        j += 1;
                    }
                    (Some(a), Some(b)) if a.symbol < b.symbol => {
                        in_left += u64::from(a.count);
                        i += 1;
                    }
                    (Some(_), Some(b)) => {
                        in_right += u64::from(b.count);
                        j += 1;
                    }
                    (Some(a), None) => {
                        in_left += u64::from(a.count);
                        i += 1;
                    }
                    (None, Some(b)) => {
                        in_right += u64::from(b.count);
                        j += 1;
                    }
                    (None, None) => break,
                }
            }
            let paired = in_left.min(in_right);
            let within = if self.identifier_like_kinds[kind as usize] {
                within_identifiers
            } else {
                within_others
            };
            #[allow(clippy::cast_precision_loss)]
            {
                bound += (paired - equal) as f64 * within;
            }
            spare_left += in_left - paired;
            spare_right += in_right - paired;
        }

        let across_kinds = spare_left.min(spare_right);
        #[allow(clippy::cast_precision_loss)]
        {
            bound
                + across_kinds as f64 * across
                + (spare_left - across_kinds) as f64 * options.delete_cost
                + (spare_right - across_kinds) as f64 * options.insert_cost
        }
    }

    fn rename_cost(&self, symbol1: u32, symbol2: u32, options: &EditCosts) -> f64 {
        self.described(symbol1).rename_cost(self.described(symbol2), options)
    }

    pub(crate) fn described(&self, symbol: u32) -> Symbol {
        Symbol { number: symbol, traits: self.traits[symbol as usize] }
    }
}

fn rename_cap(options: &EditCosts) -> f64 {
    ((options.delete_cost + options.insert_cost) * 0.99).max(0.0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedTree {
    symbols: Vec<u32>,
    sizes: Vec<u32>,
    histogram: Vec<SymbolCount>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SymbolCount {
    kind: u32,
    symbol: u32,
    count: u32,
}

impl PreparedTree {
    #[must_use]
    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    pub(crate) fn symbols(&self) -> &[u32] {
        &self.symbols
    }

    pub(crate) fn children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let end = index + self.sizes[index] as usize;
        let first = Some(index + 1).filter(|&first| first < end);
        std::iter::successors(first, move |&child| {
            Some(child + self.sizes[child] as usize).filter(|&next| next < end)
        })
    }

    pub(crate) fn parents(&self) -> Vec<Option<usize>> {
        let mut parents = vec![None; self.len()];
        for index in 0..self.len() {
            for child in self.children(index) {
                parents[child] = Some(index);
            }
        }
        parents
    }

    pub(crate) fn nodes_of(&self, index: usize) -> Range<usize> {
        index..index + self.sizes[index] as usize
    }

    pub(crate) fn run(&self, range: Range<usize>) -> (&[u32], &[u32]) {
        (&self.symbols[range.clone()], &self.sizes[range])
    }

    fn size(&self, index: usize) -> f64 {
        f64::from(self.sizes[index])
    }

    fn is_leaf(&self, index: usize) -> bool {
        self.sizes[index] == 1
    }

    fn push_children(&self, index: usize, out: &mut Vec<u32>) {
        let end = index + self.sizes[index] as usize;
        let mut child = index + 1;
        while child < end {
            #[allow(clippy::cast_possible_truncation)]
            out.push(child as u32);
            child += self.sizes[child] as usize;
        }
    }

    fn subtree_hashes(&self) -> Vec<u64> {
        let mut hashes = vec![0u64; self.len()];
        for index in (0..self.len()).rev() {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            self.symbols[index].hash(&mut hasher);
            let end = index + self.sizes[index] as usize;
            let mut child = index + 1;
            while child < end {
                hashes[child].hash(&mut hasher);
                child += self.sizes[child] as usize;
            }
            hashes[index] = hasher.finish();
        }
        hashes
    }
}

struct Alignment<'t> {
    tree1: &'t PreparedTree,
    tree2: &'t PreparedTree,
    table: &'t SymbolTable,
    options: &'t EditCosts,
    costs: Vec<f64>,
    children: Vec<u32>,
    subtree_hashes: Option<(Vec<u64>, Vec<u64>)>,
    exact_cells: usize,
    wrapper_kinds: [(Option<u32>, usize); 2],
    block_kind: Option<u32>,
    searching_wrappers: bool,
}

struct Wrapper {
    position: usize,
    wrapped: Vec<u32>,
    shell: f64,
}

type ChildRange = (usize, usize);

impl<'t> Alignment<'t> {
    fn new(
        tree1: &'t PreparedTree,
        tree2: &'t PreparedTree,
        table: &'t SymbolTable,
        options: &'t EditCosts,
    ) -> Self {
        Self {
            tree1,
            tree2,
            table,
            options,
            costs: Vec::new(),
            children: Vec::new(),
            subtree_hashes: None,
            exact_cells: EXACT_ALIGNMENT_CELLS,
            wrapper_kinds: [
                (table.kinds.get("IfStatement").copied(), 1),
                (table.kinds.get("TryStatement").copied(), 0),
            ],
            block_kind: table.kinds.get("BlockStatement").copied(),
            searching_wrappers: false,
        }
    }

    fn wrapped_statements(&self, tree: &PreparedTree, node: usize) -> Option<Vec<u32>> {
        let kind = self.table.traits[tree.symbols[node] as usize].kind;
        let &(_, block_position) =
            self.wrapper_kinds.iter().find(|(wrapper, _)| *wrapper == Some(kind))?;
        let mut children = Vec::new();
        tree.push_children(node, &mut children);
        let block = *children.get(block_position)? as usize;
        if Some(self.table.traits[tree.symbols[block] as usize].kind) != self.block_kind {
            return None;
        }
        let mut wrapped = Vec::new();
        tree.push_children(block, &mut wrapped);
        (!wrapped.is_empty()).then_some(wrapped)
    }

    fn wrappers_in(
        &self,
        tree: &PreparedTree,
        range: ChildRange,
        other_tree: &PreparedTree,
        others: ChildRange,
    ) -> Vec<Wrapper> {
        let kind_of = |tree: &PreparedTree, node: u32| {
            self.table.traits[tree.symbols[node as usize] as usize].kind
        };
        (range.0..range.1)
            .filter_map(|position| {
                let node = self.children[position] as usize;
                let wrapped = self.wrapped_statements(tree, node)?;
                let has_counterpart = wrapped.iter().any(|&inner| {
                    self.children[others.0..others.1]
                        .iter()
                        .any(|&other| kind_of(other_tree, other) == kind_of(tree, inner))
                });
                if !has_counterpart {
                    return None;
                }
                let inside: f64 = wrapped.iter().map(|&child| tree.size(child as usize)).sum();
                Some(Wrapper {
                    position: position - range.0,
                    wrapped,
                    shell: tree.size(node) - inside,
                })
            })
            .collect()
    }

    fn statement_distance(&mut self, i: usize, j: usize) -> f64 {
        let kind =
            |tree: &PreparedTree, node: usize| self.table.traits[tree.symbols[node] as usize].kind;
        if kind(self.tree1, i) == kind(self.tree2, j) {
            self.distance(i, j)
        } else {
            self.options.delete_cost * self.tree1.size(i)
                + self.options.insert_cost * self.tree2.size(j)
        }
    }

    fn distance(&mut self, i: usize, j: usize) -> f64 {
        let rename_cost =
            self.table.rename_cost(self.tree1.symbols[i], self.tree2.symbols[j], self.options);
        if self.tree1.is_leaf(i) && self.tree2.is_leaf(j) {
            return rename_cost;
        }
        let replace_cost = self.options.delete_cost * self.tree1.size(i)
            + self.options.insert_cost * self.tree2.size(j);
        let rename_plus_cost = rename_cost + self.align_children(i, j);
        replace_cost.min(rename_plus_cost)
    }

    fn align_children(&mut self, i: usize, j: usize) -> f64 {
        let children_base = self.children.len();
        self.tree1.push_children(i, &mut self.children);
        let left = (children_base, self.children.len());
        self.tree2.push_children(j, &mut self.children);
        let right = (left.1, self.children.len());

        let cost = if (left.1 - left.0).saturating_mul(right.1 - right.0) > self.exact_cells {
            self.align_wide(left, right)
        } else {
            self.align(left, right)
        };
        self.children.truncate(children_base);
        cost
    }

    fn delete_cost_of(&self, range: ChildRange) -> f64 {
        self.children[range.0..range.1]
            .iter()
            .map(|&child| self.options.delete_cost * self.tree1.size(child as usize))
            .sum()
    }

    fn insert_cost_of(&self, range: ChildRange) -> f64 {
        self.children[range.0..range.1]
            .iter()
            .map(|&child| self.options.insert_cost * self.tree2.size(child as usize))
            .sum()
    }

    fn align(&mut self, left: ChildRange, right: ChildRange) -> f64 {
        let (m, n) = (left.1 - left.0, right.1 - right.0);
        if m == 0 {
            return self.insert_cost_of(right);
        }
        if n == 0 {
            return self.delete_cost_of(left);
        }

        let pair_base = self.costs.len();
        let row_base = pair_base + m * n;
        self.costs.resize(row_base + n + 1, 0.0);

        for a in 0..m {
            for b in 0..n {
                let child1 = self.children[left.0 + a] as usize;
                let child2 = self.children[right.0 + b] as usize;
                let cost = self.distance(child1, child2);
                self.costs[pair_base + a * n + b] = cost;
            }
        }

        let (delete_unit, insert_unit) = (self.options.delete_cost, self.options.insert_cost);
        let delete_cost_of = |this: &Self, a: usize| {
            delete_unit * this.tree1.size(this.children[left.0 + a] as usize)
        };
        let insert_cost_of = |this: &Self, b: usize| {
            insert_unit * this.tree2.size(this.children[right.0 + b] as usize)
        };

        self.costs[row_base] = 0.0;
        for b in 1..=n {
            self.costs[row_base + b] = self.costs[row_base + b - 1] + insert_cost_of(self, b - 1);
        }
        for a in 1..=m {
            let delete_cost = delete_cost_of(self, a - 1);
            let mut diagonal = self.costs[row_base];
            self.costs[row_base] += delete_cost;
            for b in 1..=n {
                let insert_cost = insert_cost_of(self, b - 1);
                let match_cost = diagonal + self.costs[pair_base + (a - 1) * n + (b - 1)];
                diagonal = self.costs[row_base + b];
                self.costs[row_base + b] = (self.costs[row_base + b] + delete_cost)
                    .min(self.costs[row_base + b - 1] + insert_cost)
                    .min(match_cost);
            }
        }

        let cost = self.costs[row_base + n];

        let mut wrapped_cost = cost;
        if cost > 0.0 && !self.searching_wrappers && m <= WRAP_LIST_LIMIT && n <= WRAP_LIST_LIMIT {
            let left_wrappers = self.wrappers_in(self.tree1, left, self.tree2, right);
            let right_wrappers = self.wrappers_in(self.tree2, right, self.tree1, left);
            let cheapest_shell = left_wrappers
                .iter()
                .map(|wrapper| delete_unit * wrapper.shell)
                .chain(right_wrappers.iter().map(|wrapper| insert_unit * wrapper.shell))
                .fold(f64::INFINITY, f64::min);
            let pairs: usize = left_wrappers.iter().map(|w| w.wrapped.len() * n).sum::<usize>()
                + right_wrappers.iter().map(|w| w.wrapped.len() * m).sum::<usize>();
            if cheapest_shell < cost && pairs <= WRAP_PAIR_LIMIT {
                let pair: Vec<f64> = self.costs[pair_base..row_base].to_vec();
                self.searching_wrappers = true;
                wrapped_cost =
                    self.align_with_wrappers(left, right, &left_wrappers, &right_wrappers, &pair);
                self.searching_wrappers = false;
            }
        }
        self.costs.truncate(pair_base);
        wrapped_cost.min(cost)
    }

    fn align_with_wrappers(
        &mut self,
        left: ChildRange,
        right: ChildRange,
        left_wrappers: &[Wrapper],
        right_wrappers: &[Wrapper],
        pair: &[f64],
    ) -> f64 {
        let (m, n) = (left.1 - left.0, right.1 - right.0);
        let left_nodes: Vec<u32> = self.children[left.0..left.1].to_vec();
        let right_nodes: Vec<u32> = self.children[right.0..right.1].to_vec();
        let (delete_unit, insert_unit) = (self.options.delete_cost, self.options.insert_cost);
        let deletions: Vec<f64> =
            left_nodes.iter().map(|&node| delete_unit * self.tree1.size(node as usize)).collect();
        let insertions: Vec<f64> =
            right_nodes.iter().map(|&node| insert_unit * self.tree2.size(node as usize)).collect();

        let mut right_runs: Vec<Vec<Vec<f64>>> = Vec::with_capacity(right_wrappers.len());
        for wrapper in right_wrappers {
            let costs: Vec<Vec<f64>> = left_nodes
                .iter()
                .map(|&node| {
                    wrapper
                        .wrapped
                        .iter()
                        .map(|&inner| self.statement_distance(node as usize, inner as usize))
                        .collect()
                })
                .collect();
            let inner_insertions: Vec<f64> = wrapper
                .wrapped
                .iter()
                .map(|&inner| insert_unit * self.tree2.size(inner as usize))
                .collect();
            right_runs.push(run_alignments(&costs, &deletions, &inner_insertions));
        }
        let mut left_runs: Vec<Vec<Vec<f64>>> = Vec::with_capacity(left_wrappers.len());
        for wrapper in left_wrappers {
            let costs: Vec<Vec<f64>> = right_nodes
                .iter()
                .map(|&node| {
                    wrapper
                        .wrapped
                        .iter()
                        .map(|&inner| self.statement_distance(inner as usize, node as usize))
                        .collect()
                })
                .collect();
            let inner_deletions: Vec<f64> = wrapper
                .wrapped
                .iter()
                .map(|&inner| delete_unit * self.tree1.size(inner as usize))
                .collect();
            left_runs.push(run_alignments(&costs, &insertions, &inner_deletions));
        }

        let width = n + 1;
        let mut table = vec![0.0; (m + 1) * width];
        for b in 1..=n {
            table[b] = table[b - 1] + insertions[b - 1];
        }
        for a in 1..=m {
            table[a * width] = table[(a - 1) * width] + deletions[a - 1];
            for b in 1..=n {
                let mut best = (table[(a - 1) * width + b] + deletions[a - 1])
                    .min(table[a * width + b - 1] + insertions[b - 1])
                    .min(table[(a - 1) * width + b - 1] + pair[(a - 1) * n + b - 1]);
                for (wrapper, runs) in right_wrappers.iter().zip(&right_runs) {
                    if wrapper.position != b - 1 {
                        continue;
                    }
                    let shell = insert_unit * wrapper.shell;
                    for start in 0..a {
                        best = best.min(table[start * width + b - 1] + shell + runs[start][a]);
                    }
                }
                for (wrapper, runs) in left_wrappers.iter().zip(&left_runs) {
                    if wrapper.position != a - 1 {
                        continue;
                    }
                    let shell = delete_unit * wrapper.shell;
                    for start in 0..b {
                        best = best.min(table[(a - 1) * width + start] + shell + runs[start][b]);
                    }
                }
                table[a * width + b] = best;
            }
        }
        table[m * width + n]
    }

    fn align_wide(&mut self, left: ChildRange, right: ChildRange) -> f64 {
        if self.subtree_hashes.is_none() {
            self.subtree_hashes = Some((self.tree1.subtree_hashes(), self.tree2.subtree_hashes()));
        }

        let mut cost = 0.0;
        let mut pending: Vec<(ChildRange, ChildRange)> = vec![(left, right)];
        while let Some((left, right)) = pending.pop() {
            let (left, right) = self.trim_shared_ends(left, right);
            let (m, n) = (left.1 - left.0, right.1 - right.0);
            if m.saturating_mul(n) <= self.exact_cells {
                cost += self.align(left, right);
                continue;
            }
            let shared = self.shared_children(left, right);
            if shared.is_empty() {
                cost += self.align_in_pieces(left, right);
                continue;
            }
            let (mut left_start, mut right_start) = (left.0, right.0);
            for (left_shared, right_shared) in shared {
                pending.push(((left_start, left_shared), (right_start, right_shared)));
                left_start = left_shared + 1;
                right_start = right_shared + 1;
            }
            pending.push(((left_start, left.1), (right_start, right.1)));
        }
        cost
    }

    fn left_hash(&self, position: usize) -> u64 {
        let (hashes, _) = self.subtree_hashes.as_ref().expect("hashes are computed first");
        hashes[self.children[position] as usize]
    }

    fn right_hash(&self, position: usize) -> u64 {
        let (_, hashes) = self.subtree_hashes.as_ref().expect("hashes are computed first");
        hashes[self.children[position] as usize]
    }

    fn trim_shared_ends(
        &self,
        mut left: ChildRange,
        mut right: ChildRange,
    ) -> (ChildRange, ChildRange) {
        while left.0 < left.1
            && right.0 < right.1
            && self.left_hash(left.0) == self.right_hash(right.0)
        {
            left.0 += 1;
            right.0 += 1;
        }
        while left.0 < left.1
            && right.0 < right.1
            && self.left_hash(left.1 - 1) == self.right_hash(right.1 - 1)
        {
            left.1 -= 1;
            right.1 -= 1;
        }
        (left, right)
    }

    fn shared_children(&self, left: ChildRange, right: ChildRange) -> Vec<(usize, usize)> {
        let left_hashes: Vec<u64> =
            (left.0..left.1).map(|position| self.left_hash(position)).collect();
        let right_hashes: Vec<u64> =
            (right.0..right.1).map(|position| self.right_hash(position)).collect();
        common_subsequence(&left_hashes, &right_hashes, MAX_LIST_EDITS)
            .unwrap_or_default()
            .into_iter()
            .map(|(in_left, in_right)| (left.0 + in_left, right.0 + in_right))
            .collect()
    }

    fn align_in_pieces(&mut self, left: ChildRange, right: ChildRange) -> f64 {
        let (m, n) = (left.1 - left.0, right.1 - right.0);
        let mut pieces = 2usize;
        while m.div_ceil(pieces).saturating_mul(n.div_ceil(pieces)) > self.exact_cells.max(1) {
            pieces += 1;
        }
        let piece = |range: ChildRange, length: usize, index: usize| -> ChildRange {
            (range.0 + length * index / pieces, range.0 + length * (index + 1) / pieces)
        };
        (0..pieces).map(|index| self.align(piece(left, m, index), piece(right, n, index))).sum()
    }
}

fn run_alignments(costs: &[Vec<f64>], skipped: &[f64], unmatched: &[f64]) -> Vec<Vec<f64>> {
    let (length, inner) = (costs.len(), unmatched.len());
    let mut result = vec![vec![0.0; length + 1]; length + 1];
    let mut row = vec![0.0; inner + 1];
    for (start, from_start) in result.iter_mut().enumerate().take(length) {
        row[0] = 0.0;
        for y in 1..=inner {
            row[y] = row[y - 1] + unmatched[y - 1];
        }
        from_start[start] = row[inner];
        for (statement, to_end) in
            from_start.iter_mut().enumerate().skip(start + 1).map(|(end, cell)| (end - 1, cell))
        {
            let mut diagonal = row[0];
            row[0] += skipped[statement];
            for y in 1..=inner {
                let matched = diagonal + costs[statement][y - 1];
                diagonal = row[y];
                row[y] =
                    (row[y] + skipped[statement]).min(row[y - 1] + unmatched[y - 1]).min(matched);
            }
            *to_end = row[inner];
        }
    }
    result
}

fn common_subsequence(
    left: &[u64],
    right: &[u64],
    max_edits: usize,
) -> Option<Vec<(usize, usize)>> {
    let (left_len, right_len) = (left.len() as isize, right.len() as isize);
    let max_edits = max_edits.min(left.len() + right.len()) as isize;
    let offset = max_edits + 1;
    let mut furthest = vec![0isize; (2 * max_edits + 3) as usize];
    let mut rounds: Vec<Vec<isize>> = Vec::new();

    for edits in 0..=max_edits {
        let mut diagonal = -edits;
        while diagonal <= edits {
            let below = furthest[(offset + diagonal - 1) as usize];
            let above = furthest[(offset + diagonal + 1) as usize];
            let mut in_left = if diagonal == -edits || (diagonal != edits && below < above) {
                above
            } else {
                below + 1
            };
            let mut in_right = in_left - diagonal;
            while in_left < left_len
                && in_right < right_len
                && left[in_left as usize] == right[in_right as usize]
            {
                in_left += 1;
                in_right += 1;
            }
            furthest[(offset + diagonal) as usize] = in_left;
            if in_left >= left_len && in_right >= right_len {
                return Some(walk_back(&rounds, left_len, right_len));
            }
            diagonal += 2;
        }
        rounds.push(furthest[(offset - edits) as usize..=(offset + edits) as usize].to_vec());
    }
    None
}

fn walk_back(rounds: &[Vec<isize>], left_len: isize, right_len: isize) -> Vec<(usize, usize)> {
    let mut matches = Vec::new();
    let (mut in_left, mut in_right) = (left_len, right_len);
    for edits in (1..=rounds.len() as isize).rev() {
        let previous = &rounds[(edits - 1) as usize];
        let reached = |diagonal: isize| previous[(diagonal + edits - 1) as usize];
        let diagonal = in_left - in_right;
        let from = if diagonal == -edits
            || (diagonal != edits && reached(diagonal - 1) < reached(diagonal + 1))
        {
            diagonal + 1
        } else {
            diagonal - 1
        };
        let from_left = reached(from);
        let from_right = from_left - from;
        let (landed_left, landed_right) = if from == diagonal + 1 {
            (from_left, from_right + 1)
        } else {
            (from_left + 1, from_right)
        };
        while in_left > landed_left && in_right > landed_right {
            in_left -= 1;
            in_right -= 1;
            matches.push((in_left as usize, in_right as usize));
        }
        in_left = from_left;
        in_right = from_right;
    }
    while in_left > 0 && in_right > 0 {
        in_left -= 1;
        in_right -= 1;
        matches.push((in_left as usize, in_right as usize));
    }
    matches.reverse();
    matches
}

#[cfg(test)]
#[must_use]
pub fn compute_edit_distance(
    tree1: &Rc<TreeNode>,
    tree2: &Rc<TreeNode>,
    options: &EditCosts,
) -> f64 {
    let mut table = SymbolTable::new();
    let (prepared1, prepared2) = (table.prepare(tree1), table.prepare(tree2));
    prepared_edit_distance(&prepared1, &prepared2, &table, options)
}

#[must_use]
pub fn prepared_edit_distance(
    tree1: &PreparedTree,
    tree2: &PreparedTree,
    table: &SymbolTable,
    options: &EditCosts,
) -> f64 {
    Alignment::new(tree1, tree2, table, options).distance(0, 0)
}

#[cfg(test)]
#[must_use]
pub fn compute_edit_distance_with_cutoff(
    tree1: &Rc<TreeNode>,
    tree2: &Rc<TreeNode>,
    options: &EditCosts,
    max_distance: f64,
) -> f64 {
    let mut table = SymbolTable::new();
    let (prepared1, prepared2) = (table.prepare(tree1), table.prepare(tree2));
    prepared_edit_distance_with_cutoff(&prepared1, &prepared2, &table, options, max_distance)
}

#[must_use]
pub fn prepared_edit_distance_with_cutoff(
    tree1: &PreparedTree,
    tree2: &PreparedTree,
    table: &SymbolTable,
    options: &EditCosts,
    max_distance: f64,
) -> f64 {
    let min_op_cost = options.delete_cost.min(options.insert_cost);
    let size_gap = (tree1.size(0) - tree2.size(0)).abs();
    if size_gap * min_op_cost > max_distance {
        return DISTANCE_EXCEEDED;
    }

    if table.edit_lower_bound(tree1, tree2, options) > max_distance + LOWER_BOUND_SLACK {
        return DISTANCE_EXCEEDED;
    }

    let distance = prepared_edit_distance(tree1, tree2, table, options);
    if distance > max_distance {
        DISTANCE_EXCEEDED
    } else {
        distance
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(label: &str, kind: &'static str) -> Rc<TreeNode> {
        Rc::new(TreeNode::new(label, kind))
    }

    fn node(label: &str, kind: &'static str, children: Vec<Rc<TreeNode>>) -> Rc<TreeNode> {
        let mut inner = TreeNode::new(label, kind);
        for child in children {
            inner.add_child(child);
        }
        Rc::new(inner)
    }

    fn unit_options() -> EditCosts {
        EditCosts { rename_cost: 1.0, delete_cost: 1.0, insert_cost: 1.0 }
    }

    #[test]
    fn identical_trees_have_zero_distance() {
        let t1 = node("A", "K", vec![leaf("x", "Identifier"), leaf("y", "Identifier")]);
        let t2 = node("A", "K", vec![leaf("x", "Identifier"), leaf("y", "Identifier")]);
        assert_eq!(compute_edit_distance(&t1, &t2, &unit_options()), 0.0);
    }

    #[test]
    fn replace_branch_charges_delete_plus_insert() {
        let t1 = leaf("a", "Identifier");
        let t2 = node("B", "K", vec![leaf("c", "Identifier"), leaf("d", "Identifier")]);
        let distance = compute_edit_distance(&t1, &t2, &unit_options());
        assert!(distance >= 3.0, "distance {distance} must not undercut the size gap");
    }

    #[test]
    fn distance_respects_size_gap_lower_bound() {
        let big =
            node("Root", "K", (1..=10).map(|i| leaf(&format!("n{i}"), "Identifier")).collect());
        let small = node("Root", "K", vec![leaf("n1", "Identifier")]);
        let distance = compute_edit_distance(&big, &small, &unit_options());
        assert!(distance >= 9.0, "distance {distance} must cover the 9-node gap");
    }

    #[test]
    fn cutoff_matches_exact_distance_when_budget_allows() {
        let t1 = node(
            "F",
            "K",
            vec![leaf("a", "Identifier"), leaf("b", "Identifier"), leaf("c", "Identifier")],
        );
        let t2 = node(
            "F",
            "K",
            vec![leaf("a", "Identifier"), leaf("x", "Identifier"), leaf("c", "Identifier")],
        );
        let options = unit_options();
        let exact = compute_edit_distance(&t1, &t2, &options);
        let with_budget = compute_edit_distance_with_cutoff(&t1, &t2, &options, 100.0);
        assert!((exact - with_budget).abs() < 1e-12);
    }

    #[test]
    fn cutoff_flags_pairs_beyond_budget() {
        let t1 = node("F", "K", (1..=12).map(|i| leaf(&format!("a{i}"), "Identifier")).collect());
        let t2 = node("G", "K", vec![leaf("z", "Identifier")]);
        let distance = compute_edit_distance_with_cutoff(&t1, &t2, &unit_options(), 1.0);
        assert!(distance >= DISTANCE_EXCEEDED);
    }

    #[test]
    fn cutoff_prunes_same_size_unrelated_trees() {
        let t1 = node("F", "K", (1..=12).map(|i| leaf(&format!("a{i}"), "Identifier")).collect());
        let t2 = node("F", "K", (1..=12).map(|i| leaf(&format!("z{i}"), "Identifier")).collect());
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let distance = compute_edit_distance_with_cutoff(&t1, &t2, &options, 1.0);
        assert!(distance >= DISTANCE_EXCEEDED);
    }

    #[test]
    fn builtin_method_swap_costs_more_than_identifier_rename() {
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let map1 = leaf("map", "Identifier");
        let filter = leaf("filter", "Identifier");
        let local1 = leaf("total", "Identifier");
        let local2 = leaf("sum", "Identifier");
        let builtin_swap = compute_edit_distance(&map1, &filter, &options);
        let plain_rename = compute_edit_distance(&local1, &local2, &options);
        assert!(builtin_swap > plain_rename);
        assert!((plain_rename - 0.3).abs() < 1e-12);
    }

    fn distance_with_limit(t1: &Rc<TreeNode>, t2: &Rc<TreeNode>, exact_cells: usize) -> f64 {
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let mut table = SymbolTable::new();
        let (prepared1, prepared2) = (table.prepare(t1), table.prepare(t2));
        let mut alignment = Alignment::new(&prepared1, &prepared2, &table, &options);
        alignment.exact_cells = exact_cells;
        alignment.distance(0, 0)
    }

    fn statement(name: &str, number: usize) -> Rc<TreeNode> {
        node(
            "ExpressionStatement",
            "ExpressionStatement",
            vec![node(
                "CallExpression",
                "CallExpression",
                vec![
                    leaf("log", "Identifier"),
                    leaf(name, "Identifier"),
                    leaf(&number.to_string(), "NumericLiteral"),
                ],
            )],
        )
    }

    fn block(statements: Vec<Rc<TreeNode>>) -> Rc<TreeNode> {
        node("BlockStatement", "BlockStatement", statements)
    }

    fn random_numbers(seed: u64) -> impl FnMut(usize) -> usize {
        let mut state = seed;
        move |bound: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) as usize) % bound
        }
    }

    fn subsequence_length(left: &[u64], right: &[u64]) -> usize {
        let mut table = vec![vec![0usize; right.len() + 1]; left.len() + 1];
        for (i, a) in left.iter().enumerate() {
            for (j, b) in right.iter().enumerate() {
                table[i + 1][j + 1] =
                    if a == b { table[i][j] + 1 } else { table[i][j + 1].max(table[i + 1][j]) };
            }
        }
        table[left.len()][right.len()]
    }

    #[test]
    fn common_subsequences_are_found() {
        let found = |left: &[u64], right: &[u64]| common_subsequence(left, right, 100).unwrap();
        assert_eq!(found(&[], &[]), []);
        assert_eq!(found(&[1, 2, 3], &[]), []);
        assert_eq!(found(&[], &[1, 2, 3]), []);
        assert_eq!(found(&[1, 2, 3], &[1, 2, 3]), [(0, 0), (1, 1), (2, 2)]);
        assert_eq!(found(&[1, 2, 3], &[4, 5, 6]), []);
        assert_eq!(found(&[1, 2, 3], &[1, 9, 3]), [(0, 0), (2, 2)]);
        assert_eq!(found(&[1, 2, 3], &[1, 2, 9, 3]), [(0, 0), (1, 1), (2, 3)]);
        assert_eq!(found(&[1, 2, 9, 3], &[1, 2, 3]), [(0, 0), (1, 1), (3, 2)]);
        let left = [7, 1, 2, 1, 2, 1, 2];
        let right = [1, 2, 1, 2, 1, 2, 7];
        assert_eq!(found(&left, &right).len(), 6);
    }

    #[test]
    fn common_subsequences_are_longest_and_in_order() {
        let mut next = random_numbers(11);
        for round in 0..300 {
            let alphabet = 1 + next(6);
            let left: Vec<u64> = (0..next(40)).map(|_| next(alphabet) as u64).collect();
            let right: Vec<u64> = (0..next(40)).map(|_| next(alphabet) as u64).collect();
            let found = common_subsequence(&left, &right, usize::MAX).unwrap();
            assert_eq!(found.len(), subsequence_length(&left, &right), "round {round}");
            for &(in_left, in_right) in &found {
                assert_eq!(left[in_left], right[in_right], "round {round}");
            }
            assert!(
                found.windows(2).all(|pair| pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1),
                "round {round}: {found:?}"
            );
            let edits = left.len() + right.len() - 2 * found.len();
            assert!(common_subsequence(&left, &right, edits).is_some(), "round {round}");
            if edits > 0 {
                assert!(common_subsequence(&left, &right, edits - 1).is_none(), "round {round}");
            }
        }
    }

    #[test]
    fn long_lists_that_are_mostly_the_same_align_as_the_exact_computation_does() {
        let base: Vec<Rc<TreeNode>> = (0..60).map(|i| statement(&format!("v{i}"), i)).collect();
        let mut variants: Vec<Vec<Rc<TreeNode>>> = Vec::new();
        for position in [0, 1, 29, 30, 58, 59] {
            let mut changed = base.clone();
            changed[position] = statement("other", 1000 + position);
            variants.push(changed);
            let mut inserted = base.clone();
            inserted.insert(position, statement("extra", 2000 + position));
            variants.push(inserted);
            let mut removed = base.clone();
            removed.remove(position);
            variants.push(removed);
        }
        let mut scattered = base.clone();
        scattered[5] = statement("a", 3001);
        scattered.remove(20);
        scattered.insert(40, statement("b", 3002));
        scattered[55] = statement("c", 3003);
        variants.push(scattered);

        let left = block(base.clone());
        assert_eq!(distance_with_limit(&left, &block(base.clone()), 16), 0.0);

        let mut moved = base;
        let chunk: Vec<Rc<TreeNode>> = moved.drain(10..15).collect();
        moved.splice(35..35, chunk);
        let right = block(moved);
        let exact = distance_with_limit(&left, &right, usize::MAX);
        let wide = distance_with_limit(&left, &right, 16);
        assert!(exact < wide, "exact {exact}, wide {wide}");
        assert!((wide - 50.0).abs() < 1e-9, "{wide}");

        for (index, variant) in variants.into_iter().enumerate() {
            let right = block(variant);
            let exact = distance_with_limit(&left, &right, usize::MAX);
            let wide = distance_with_limit(&left, &right, 16);
            assert!(exact > 0.0);
            assert!((wide - exact).abs() < 1e-9, "variant {index}: exact {exact}, wide {wide}");
            let exact = distance_with_limit(&right, &left, usize::MAX);
            let wide = distance_with_limit(&right, &left, 16);
            assert!((wide - exact).abs() < 1e-9, "variant {index} reversed: {exact} vs {wide}");
        }
    }

    #[test]
    fn the_alignment_of_long_lists_never_undercuts_the_exact_distance() {
        let mut next = random_numbers(7);
        for round in 0..60 {
            let alphabet = 2 + next(12);
            let mut list = |length: usize| -> Vec<Rc<TreeNode>> {
                (0..length)
                    .map(|_| {
                        let symbol = next(alphabet);
                        statement(&format!("v{symbol}"), symbol)
                    })
                    .collect()
            };
            let left = block(list(30 + round % 25));
            let right = block(list(30 + (round * 7) % 25));
            let exact = distance_with_limit(&left, &right, usize::MAX);
            for limit in [1, 16, 100] {
                let wide = distance_with_limit(&left, &right, limit);
                assert!(wide >= exact - 1e-9, "round {round}: exact {exact}, wide {wide}");
                let replace = (left.subtree_size() + right.subtree_size()) as f64;
                assert!(wide <= replace + 1e-9, "round {round}: {wide} > {replace}");
            }
        }
    }

    #[test]
    fn repeated_entries_do_not_mislead_the_alignment_of_long_lists() {
        let table = |changed: usize| {
            let entries: Vec<Rc<TreeNode>> = (0..1500)
                .map(|i| {
                    let value = if i == changed { 9999 } else { i % 7 };
                    leaf(&value.to_string(), "NumericLiteral")
                })
                .collect();
            node("ArrayExpression", "ArrayExpression", entries)
        };
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let distance = compute_edit_distance(&table(10), &table(1400), &options);
        assert!((distance - 2.0 * 0.6).abs() < 1e-9, "{distance}");
    }

    #[test]
    fn lists_longer_than_the_exact_limit_are_compared() {
        let table = |changed: &[usize]| {
            let entries: Vec<Rc<TreeNode>> = (0..1500)
                .map(|i| {
                    let value = if changed.contains(&i) { i + 5000 } else { i };
                    leaf(&value.to_string(), "NumericLiteral")
                })
                .collect();
            node("ArrayExpression", "ArrayExpression", entries)
        };
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let distance = compute_edit_distance(&table(&[]), &table(&[3, 700, 1499]), &options);
        assert!((distance - 3.0 * 0.6).abs() < 1e-9, "{distance}");
        assert_eq!(compute_edit_distance(&table(&[]), &table(&[]), &options), 0.0);
    }

    fn call(name: &str) -> Rc<TreeNode> {
        node(
            "ExpressionStatement",
            "ExpressionStatement",
            vec![node(
                "CallExpression",
                "CallExpression",
                vec![leaf(name, "Identifier"), leaf("x", "Identifier")],
            )],
        )
    }

    fn if_around(test: &str, statements: Vec<Rc<TreeNode>>) -> Rc<TreeNode> {
        node("IfStatement", "IfStatement", vec![leaf(test, "Identifier"), block(statements)])
    }

    #[test]
    fn statements_match_the_same_statements_inside_a_wrapper() {
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let body = || vec![call("load"), call("check"), call("store"), call("notify")];
        let flat = block(body());
        let wrapped = block(vec![if_around("enabled", body())]);
        let distance = compute_edit_distance(&flat, &wrapped, &options);
        assert!((distance - 3.0).abs() < 1e-9, "{distance}");
        assert!((compute_edit_distance(&wrapped, &flat, &options) - 3.0).abs() < 1e-9);

        let mut guarded = vec![call("load")];
        guarded.push(node(
            "TryStatement",
            "TryStatement",
            vec![
                block(vec![call("check"), call("store")]),
                node("CatchClause", "CatchClause", vec![block(vec![call("report")])]),
            ],
        ));
        guarded.push(call("notify"));
        let distance = compute_edit_distance(&flat, &block(guarded), &options);
        assert!((distance - 8.0).abs() < 1e-9, "{distance}");

        let other =
            block(vec![if_around("enabled", vec![call("a"), call("b"), call("c"), call("d")])]);
        let unrelated = compute_edit_distance(&flat, &other, &options);
        assert!(unrelated > 3.0 + 4.0 * 0.3 - 1e-9, "{unrelated}");
    }

    #[test]
    fn a_wrapper_is_only_taken_when_it_is_cheaper() {
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let left = block(vec![call("a"), if_around("c", vec![call("b")]), call("d")]);
        let right = block(vec![call("a"), if_around("c", vec![call("b")]), call("e")]);
        assert!((compute_edit_distance(&left, &right, &options) - 0.3).abs() < 1e-9);
        assert_eq!(compute_edit_distance(&left, &left, &options), 0.0);
    }

    fn random_tree(next: &mut impl FnMut(usize) -> usize, budget: usize) -> Rc<TreeNode> {
        const LEAVES: [(&str, &str); 6] = [
            ("a", "Identifier"),
            ("b", "Identifier"),
            ("map", "Identifier"),
            ("filter", "Identifier"),
            ("1", "NumericLiteral"),
            ("\"x\"", "StringLiteral"),
        ];
        const BRANCHES: [(&str, &str); 6] = [
            ("CallExpression", "CallExpression"),
            ("Addition", "BinaryExpression"),
            ("Subtraction", "BinaryExpression"),
            ("BlockStatement", "BlockStatement"),
            ("IfStatement", "IfStatement"),
            ("TryStatement", "TryStatement"),
        ];
        if budget <= 1 || next(4) == 0 {
            let (label, kind) = LEAVES[next(LEAVES.len())];
            return leaf(label, kind);
        }
        let (label, kind) = BRANCHES[next(BRANCHES.len())];
        let child_count = 1 + next(4);
        let children =
            (0..child_count).map(|_| random_tree(next, (budget - 1) / child_count)).collect();
        node(label, kind, children)
    }

    #[test]
    fn the_lower_bound_never_exceeds_the_distance() {
        let mut next = random_numbers(23);
        let option_sets = [
            EditCosts { rename_cost: 0.3, ..unit_options() },
            unit_options(),
            EditCosts { rename_cost: 5.0, ..unit_options() },
            EditCosts { rename_cost: 0.4, delete_cost: 0.5, insert_cost: 2.0 },
        ];
        let mut tight = 0;
        for round in 0..400 {
            let left = random_tree(&mut next, 1 + round % 40);
            let right = random_tree(&mut next, 1 + (round * 7) % 40);
            for options in &option_sets {
                let mut table = SymbolTable::new();
                let (prepared1, prepared2) = (table.prepare(&left), table.prepare(&right));
                let bound = table.edit_lower_bound(&prepared1, &prepared2, options);
                let distance = prepared_edit_distance(&prepared1, &prepared2, &table, options);
                assert!(
                    bound <= distance + 1e-9,
                    "round {round}, {options:?}: bound {bound} > distance {distance}"
                );
                let reversed = EditCosts {
                    delete_cost: options.insert_cost,
                    insert_cost: options.delete_cost,
                    ..options.clone()
                };
                let mirrored = table.edit_lower_bound(&prepared2, &prepared1, &reversed);
                assert!((bound - mirrored).abs() < 1e-9, "round {round}: {bound} vs {mirrored}");
                let within = prepared_edit_distance_with_cutoff(
                    &prepared1, &prepared2, &table, options, distance,
                );
                assert!((within - distance).abs() < 1e-9, "round {round}");
                if distance > 0.5 {
                    let beyond = prepared_edit_distance_with_cutoff(
                        &prepared1,
                        &prepared2,
                        &table,
                        options,
                        distance - 0.25,
                    );
                    assert!(beyond >= DISTANCE_EXCEEDED, "round {round}");
                }
                if (bound - distance).abs() < 1e-9 {
                    tight += 1;
                }
            }
        }
        assert!(tight > 100, "{tight}");
    }

    #[test]
    fn the_lower_bound_prices_what_differs_by_what_it_is() {
        let options = EditCosts { rename_cost: 0.3, ..unit_options() };
        let bound = |left: &Rc<TreeNode>, right: &Rc<TreeNode>| {
            let mut table = SymbolTable::new();
            let (prepared1, prepared2) = (table.prepare(left), table.prepare(right));
            table.edit_lower_bound(&prepared1, &prepared2, &options)
        };
        let call = |callee: &str, argument: Rc<TreeNode>| {
            node("CallExpression", "CallExpression", vec![leaf(callee, "Identifier"), argument])
        };
        let base = call("run", leaf("1", "NumericLiteral"));
        assert_eq!(bound(&base, &base), 0.0);
        assert!((bound(&base, &call("go", leaf("1", "NumericLiteral"))) - 0.3).abs() < 1e-9);
        assert!((bound(&base, &call("run", leaf("2", "NumericLiteral"))) - 0.6).abs() < 1e-9);
        assert!((bound(&base, &call("run", leaf("\"1\"", "StringLiteral"))) - 0.9).abs() < 1e-9);
        let longer = node(
            "CallExpression",
            "CallExpression",
            vec![leaf("run", "Identifier"), leaf("1", "NumericLiteral"), leaf("run", "Identifier")],
        );
        assert!((bound(&base, &longer) - 1.0).abs() < 1e-9);
        assert!((bound(&longer, &base) - 1.0).abs() < 1e-9);
        let statements = node(
            "BlockStatement",
            "BlockStatement",
            (0..3).map(|_| leaf("IfStatement", "IfStatement")).collect(),
        );
        let expressions = node(
            "BlockStatement",
            "BlockStatement",
            (0..3).map(|_| leaf("Addition", "BinaryExpression")).collect(),
        );
        assert!((bound(&statements, &expressions) - 2.7).abs() < 1e-9);
    }
}
