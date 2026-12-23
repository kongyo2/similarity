use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use apted::{CostModel, Node, APTED};

use crate::assignment::best_assignment;
use crate::contract::{Contract, ParameterSpelling, SharedContract};
use crate::function_fragment::{FragmentPlace, FragmentPlaces};
use crate::parser::is_reorderable_declaration;
use crate::tree::TreeNode;
use crate::tree_distance::{EditCosts, PreparedTree, Symbol, SymbolTable};

const MEMORY_LIMIT: usize = 256 << 20;

const LONGEST_LIST: usize = 64;

const ROUNDS: usize = 4;

const MENTION: f64 = 1.0;

const SAME_VALUE: f64 = 3.0;

const SAME_SLOT: f64 = 1.25;

const DECLARATION: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Name(u32),
    Operator(u32),
    Logical(u32),
    Negation,
    Regex(u32),
    Local(u32),
    Declared(u32),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ordered {
    Roles,
    Nothing,
    Keyed,
    Compared,
    Sides,
    Elements,
    AfterFirst,
    First(usize),
}

#[derive(Debug, Clone)]
struct LocalNode {
    index: usize,
    number: u32,
    kind: &'static str,
    prefix: String,
}

type Slot = (&'static str, usize, usize);

#[derive(Debug, Clone, Copy)]
struct Condition {
    test: usize,
    holds: Option<usize>,
    fails: Option<usize>,
}

impl Condition {
    fn branches(&self) -> [Option<usize>; 2] {
        [self.holds, self.fails]
    }
}

fn first_done(statement: &TreeNode, index: usize) -> Option<usize> {
    match statement.kind {
        "BlockStatement" => first_done(statement.children.first()?, index + 1),
        "IfStatement" => Some(index + 1),
        _ => Some(index),
    }
}

#[derive(Debug)]
pub(crate) struct ScriptTree {
    prepared: PreparedTree,
    anonymous: PreparedTree,
    roles: Vec<Role>,
    ordered: Vec<Ordered>,
    parents: Vec<Option<usize>>,
    locals: Vec<LocalNode>,
    values: HashMap<usize, Range<usize>>,
    slots: HashMap<usize, Slot>,
    contract: Contract,
    conditions: Vec<Condition>,
    statements: Vec<(usize, bool)>,
}

impl ScriptTree {
    pub(crate) fn of(
        tree: &TreeNode,
        parameters: &[ParameterSpelling],
        table: &mut SymbolTable,
    ) -> Self {
        let prepared = table.prepare(tree);
        let mut reader = Reader {
            table,
            parameters,
            places: FragmentPlaces::of(tree),
            roles: Vec::with_capacity(prepared.len()),
            ordered: Vec::with_capacity(prepared.len()),
            locals: Vec::new(),
            values: HashMap::new(),
            slots: HashMap::new(),
            contract: Contract::default(),
            conditions: Vec::new(),
        };
        reader.read(tree, Place::default());
        let Reader { roles, ordered, locals, values, slots, contract, conditions, .. } = reader;
        let mut out = Self {
            anonymous: prepared.clone(),
            parents: prepared.parents(),
            prepared,
            roles,
            ordered,
            locals,
            values,
            slots,
            contract,
            conditions,
            statements: Vec::new(),
        };
        out.anonymous = out.respelled(table, |_| String::new());
        out.statements = body_statements(tree, &out.prepared);
        out
    }

    pub(crate) fn prepared(&self) -> &PreparedTree {
        &self.prepared
    }

    pub(crate) fn anonymous(&self) -> &PreparedTree {
        &self.anonymous
    }

    pub(crate) fn behavior_size(&self) -> usize {
        let roles = self.roles.iter();
        roles
            .filter(|role| !matches!(role, Role::Local(_) | Role::Declared(_) | Role::Other))
            .count()
    }

    fn respelled(&self, table: &mut SymbolTable, name: impl Fn(u32) -> String) -> PreparedTree {
        let mut symbols = self.prepared.symbols().to_vec();
        for local in &self.locals {
            let label = format!("{}§{}", local.prefix, name(local.number));
            symbols[local.index] = table.symbol(&label, local.kind);
        }
        table.with_symbols(&self.prepared, symbols)
    }

    pub(crate) fn in_the_names_of(
        &self,
        other: &ScriptTree,
        correspondence: &HashMap<u32, u32>,
        table: &mut SymbolTable,
    ) -> Self {
        let first_free = other.locals.iter().map(|local| local.number + 1).max().unwrap_or(0);
        let renamed =
            |number: u32| correspondence.get(&number).copied().unwrap_or(first_free + number);
        let roles = self
            .roles
            .iter()
            .map(|role| match *role {
                Role::Local(number) => Role::Local(renamed(number)),
                Role::Declared(number) => Role::Declared(renamed(number)),
                other => other,
            })
            .collect();
        let locals = self
            .locals
            .iter()
            .map(|local| LocalNode { number: renamed(local.number), ..local.clone() })
            .collect();
        Self {
            prepared: self.respelled(table, |number| renamed(number).to_string()),
            anonymous: self.anonymous.clone(),
            roles,
            ordered: self.ordered.clone(),
            parents: self.parents.clone(),
            locals,
            values: self.values.clone(),
            slots: self.slots.clone(),
            contract: self.contract.renumbered(renamed),
            conditions: self.conditions.clone(),
            statements: self.statements.clone(),
        }
    }

    fn local_numbers(&self) -> Vec<u32> {
        let mut numbers: Vec<u32> = self.locals.iter().map(|local| local.number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        numbers
    }

    fn role_counts(&self) -> HashMap<Role, usize> {
        let mut counts = HashMap::new();
        for &role in &self.roles {
            *counts.entry(role).or_insert(0) += 1;
        }
        counts
    }

    fn ordered_children(&self, index: usize) -> Vec<Nodes<'_>> {
        let (skipped, taken) = match self.ordered[index] {
            Ordered::Roles | Ordered::Nothing | Ordered::Keyed => return Vec::new(),
            Ordered::Compared | Ordered::Sides | Ordered::Elements => (0, usize::MAX),
            Ordered::AfterFirst => (1, usize::MAX),
            Ordered::First(count) => (0, count),
        };
        let children = self.prepared.children(index).skip(skipped).take(taken);
        children.map(|child| self.subtree(child)).collect()
    }

    fn subtree(&self, index: usize) -> Nodes<'_> {
        self.prepared.run(self.prepared.nodes_of(index))
    }

    fn is_one_chain(&self, outer: usize, inner: usize) -> bool {
        let role = self.roles[outer];
        matches!(role, Role::Operator(_) | Role::Logical(_)) && role == self.roles[inner]
    }

    fn members(&self, index: usize) -> Vec<usize> {
        let is_inner = self.parents[index].is_some_and(|outer| self.is_one_chain(outer, index));
        if is_inner {
            return Vec::new();
        }
        let children = self.prepared.children(index);
        match self.ordered[index] {
            Ordered::Roles => Vec::new(),
            Ordered::AfterFirst => children.skip(1).collect(),
            Ordered::First(count) => children.take(count).collect(),
            _ => {
                let mut operands: Vec<usize> = children.collect();
                while let Some(at) = operands.iter().position(|&o| self.is_one_chain(index, o)) {
                    let inner: Vec<usize> = self.prepared.children(operands[at]).collect();
                    operands.splice(at..=at, inner);
                }
                operands
            }
        }
    }
}

fn body_statements(tree: &TreeNode, prepared: &PreparedTree) -> Vec<(usize, bool)> {
    fn find<'t>(
        (parent, at): (&'t TreeNode, usize),
        prepared: &PreparedTree,
        kinds: &[&str],
    ) -> Option<(&'t TreeNode, usize)> {
        let mut children = parent.children.iter().zip(prepared.children(at));
        let (child, index) = children.find(|(child, _)| kinds.contains(&child.kind))?;
        Some((child, index))
    }
    let function = find((tree, 0), prepared, &["FunctionDeclaration", "ClassDeclaration"]);
    let body = function.and_then(|function| find(function, prepared, &["BlockStatement"]));
    body.map_or_else(Vec::new, |(body, at)| {
        let statements = body.children.iter().zip(prepared.children(at));
        statements.map(|(node, index)| (index, is_reorderable_declaration(node))).collect()
    })
}

type Nodes<'t> = (&'t [u32], &'t [u32]);

#[derive(Debug, Clone, Copy, Default)]
struct Place {
    fragment: FragmentPlace,
    is_pattern_key: bool,
    next: Option<usize>,
}

struct Reader<'t> {
    table: &'t mut SymbolTable,
    parameters: &'t [ParameterSpelling],
    places: FragmentPlaces<'t>,
    roles: Vec<Role>,
    ordered: Vec<Ordered>,
    locals: Vec<LocalNode>,
    values: HashMap<usize, Range<usize>>,
    slots: HashMap<usize, Slot>,
    contract: Contract,
    conditions: Vec<Condition>,
}

impl Reader<'_> {
    fn read(&mut self, node: &TreeNode, place: Place) {
        let index = self.roles.len();
        let role = self.role_of(node, place, index);
        self.roles.push(role);
        self.ordered.push(match place.fragment {
            FragmentPlace::Contract if node.kind == "ArrayPattern" => Ordered::Nothing,
            _ => ordered_children_of(node),
        });

        let mut starts = Vec::with_capacity(node.children.len());
        let mut start = index + 1;
        for child in &node.children {
            starts.push(start);
            start += child.subtree_size();
        }
        let nodes_of =
            |child: usize| starts[child]..starts[child] + node.children[child].subtree_size();

        let parameters = node.children.iter().filter(|child| child.kind == "Parameter").count();
        for (position, child) in node.children.iter().take(parameters).enumerate() {
            if child.children.first().is_some_and(|target| target.local().is_some()) {
                self.slots.insert(starts[position] + 1, ("Parameter", position, parameters));
            }
        }

        match (node.kind, node.children.as_slice()) {
            ("VariableDeclarator", [target, _]) if target.local().is_some() => {
                self.values.insert(starts[0], nodes_of(1));
            }
            ("BindingProperty", [_, target]) if target.local().is_some() => {
                self.values.insert(starts[1], nodes_of(0));
            }
            ("FunctionDeclaration" | "ClassDeclaration", _) if node.local().is_some() => {
                self.values.insert(index, index + 1..start);
            }
            ("ArrayPattern" | "RestElement", targets) => {
                for (position, target) in targets.iter().enumerate() {
                    if target.local().is_some() {
                        self.slots.insert(starts[position], (node.kind, position, targets.len()));
                    }
                }
            }
            ("ForOfStatement" | "ForInStatement", [head, ..]) => {
                let declarator = head.children.first();
                let target = declarator.and_then(|declarator| declarator.children.first());
                if target.is_some_and(|target| target.local().is_some()) {
                    self.slots.insert(starts[0] + 2, (node.kind, 0, 1));
                }
            }
            ("ConditionalExpression", [_, _, _]) => self.conditions.push(Condition {
                test: starts[0],
                holds: Some(starts[1]),
                fails: Some(starts[2]),
            }),
            ("IfStatement", [_, branches @ ..]) => {
                let first_of =
                    |position: usize| first_done(branches.get(position)?, starts[position + 1]);
                self.conditions.push(Condition {
                    test: starts[0],
                    holds: first_of(0).or(place.next),
                    fails: first_of(1).or(place.next),
                });
            }
            _ => {}
        }

        for (position, child) in node.children.iter().enumerate() {
            let fragment = self.places.of_child(place.fragment, node, child);
            if fragment == FragmentPlace::Contract && place.fragment != fragment {
                match node.children.get(1).and_then(|value| value.local()) {
                    Some((_, options)) if node.kind == "VariableDeclarator" => {
                        self.contract.add_parts_of(options, child);
                    }
                    _ => self.contract.add_parameter(child, self.parameters.get(position)),
                }
            }
            let place = Place {
                fragment,
                is_pattern_key: node.kind == "BindingProperty" && position == 0,
                next: node
                    .children
                    .get(position + 1)
                    .and_then(|next| first_done(next, starts[position + 1])),
            };
            self.read(child, place);
        }
    }

    fn role_of(&mut self, node: &TreeNode, place: Place, index: usize) -> Role {
        if let Some((prefix, number)) = node.local() {
            let prefix = prefix.to_string();
            self.locals.push(LocalNode { index, number, kind: node.kind, prefix });
            return if node.kind == "Identifier" {
                Role::Local(number)
            } else {
                Role::Declared(number)
            };
        }
        let is_contract = place.is_pattern_key && place.fragment == FragmentPlace::Contract;
        match node.kind {
            "Identifier" | "BindingIdentifier" | "PrivateIdentifier" if !is_contract => {
                Role::Name(self.table.symbol(&node.label, "Identifier"))
            }
            "UnaryExpression" if node.label == "LogicalNot" => Role::Negation,
            "BinaryExpression"
            | "UnaryExpression"
            | "UpdateExpression"
            | "AssignmentExpression" => Role::Operator(self.table.symbol(&node.label, node.kind)),
            "LogicalExpression" => Role::Logical(self.table.symbol(&node.label, node.kind)),
            "RegExpLiteral" => Role::Regex(self.table.symbol(&node.label, node.kind)),
            _ => Role::Other,
        }
    }
}

fn ordered_children_of(node: &TreeNode) -> Ordered {
    match (node.kind, node.label.as_str()) {
        ("CallExpression", _) if is_symmetric(node) => Ordered::Nothing,
        ("CallExpression" | "NewExpression", _) => Ordered::AfterFirst,
        ("BinaryExpression", "LessThan" | "LessEqualThan" | "GreaterThan" | "GreaterEqualThan") => {
            Ordered::Compared
        }
        (
            "BinaryExpression",
            "Subtraction" | "Division" | "Remainder" | "Exponential" | "ShiftLeft" | "ShiftRight"
            | "ShiftRightZeroFill",
        ) => Ordered::Sides,
        ("BinaryExpression", "In" | "Instanceof") => Ordered::Roles,
        ("ArrayPattern", _) => Ordered::Elements,
        ("ArrowFunctionExpression" | "FunctionExpression", _) => {
            let parameters = node.children.iter().take_while(|child| child.kind == "Parameter");
            Ordered::First(parameters.count())
        }
        ("ObjectExpression" | "ObjectPattern" | "SwitchStatement", _) => Ordered::Keyed,
        (
            "Program"
            | "BlockStatement"
            | "ClassDeclaration"
            | "VariableDeclaration"
            | "SwitchCase"
            | "ArrayExpression"
            | "BinaryExpression"
            | "LogicalExpression"
            | "SequenceExpression"
            | "TemplateLiteral"
            | "JSXElement"
            | "JSXFragment",
            _,
        ) => Ordered::Nothing,
        _ => Ordered::Roles,
    }
}

fn is_symmetric(call: &TreeNode) -> bool {
    let Some(callee) = call.children.first() else {
        return false;
    };
    match (callee.kind, callee.children.as_slice()) {
        ("StaticMemberExpression", [object, method]) => match method.label.as_str() {
            "substring" => true,
            "max" | "min" | "hypot" => object.kind == "Identifier" && object.label == "Math",
            _ => false,
        },
        _ => false,
    }
}

struct Costs(EditCosts);

impl Costs {
    fn of(costs: &EditCosts) -> Self {
        let thousandths = |cost: f64| (cost * 1000.0).round();
        Self(EditCosts {
            rename_cost: thousandths(costs.rename_cost),
            delete_cost: thousandths(costs.delete_cost),
            insert_cost: thousandths(costs.insert_cost),
        })
    }
}

#[allow(clippy::cast_possible_truncation)]
impl CostModel<Symbol> for Costs {
    fn del(&self, _: &Node<Symbol>) -> f32 {
        self.0.delete_cost as f32
    }

    fn ins(&self, _: &Node<Symbol>) -> f32 {
        self.0.insert_cost as f32
    }

    fn ren(&self, left: &Node<Symbol>, right: &Node<Symbol>) -> f32 {
        left.node_data().rename_cost(*right.node_data(), &self.0) as f32
    }
}

type Mapping = Vec<(usize, usize)>;

fn edit_mapping(
    (left, mut a): (&PreparedTree, usize),
    (right, mut b): (&PreparedTree, usize),
    table: &SymbolTable,
    costs: &EditCosts,
) -> Option<Mapping> {
    let mut mapping = Vec::with_capacity(left.nodes_of(a).len().max(right.nodes_of(b).len()));
    loop {
        let same = |a: usize, b: usize| left.run(left.nodes_of(a)) == right.run(right.nodes_of(b));
        let mut map_onto =
            |a: usize, b: usize| mapping.extend(left.nodes_of(a).zip(right.nodes_of(b)));
        if same(a, b) {
            map_onto(a, b);
            return Some(mapping);
        }
        let mut of_a: Vec<usize> = left.children(a).collect();
        let mut of_b: Vec<usize> = right.children(b).collect();
        if left.symbols()[a] != right.symbols()[b] {
            script_between((left, a, &of_a), (right, b, &of_b), table, costs, &mut mapping)?;
            return Some(mapping);
        }
        while of_a.last().zip(of_b.last()).is_some_and(|(&a, &b)| same(a, b)) {
            map_onto(of_a.pop()?, of_b.pop()?);
        }
        let common = of_a.iter().zip(&of_b).take_while(|&(&a, &b)| same(a, b)).count();
        for (a, b) in of_a.drain(..common).zip(of_b.drain(..common)) {
            map_onto(a, b);
        }
        if let ([next_a], [next_b]) = (of_a.as_slice(), of_b.as_slice()) {
            mapping.push((a, b));
            (a, b) = (*next_a, *next_b);
            continue;
        }
        script_between((left, a, &of_a), (right, b, &of_b), table, costs, &mut mapping)?;
        return Some(mapping);
    }
}

fn script_between(
    (left, a, of_a): (&PreparedTree, usize, &[usize]),
    (right, b, of_b): (&PreparedTree, usize, &[usize]),
    table: &SymbolTable,
    costs: &EditCosts,
    mapping: &mut Mapping,
) -> Option<()> {
    fn build(
        tree: &PreparedTree,
        index: usize,
        children: &mut dyn Iterator<Item = usize>,
        table: &SymbolTable,
        order: &mut Vec<usize>,
    ) -> Node<Symbol> {
        let mut node = Node::new(table.described(tree.symbols()[index]));
        for child in children {
            node.add_child(build(tree, child, &mut tree.children(child), table, order));
        }
        order.push(index);
        node
    }

    let (mut left_order, mut right_order) = (Vec::new(), Vec::new());
    let left = build(left, a, &mut of_a.iter().copied(), table, &mut left_order);
    let right = build(right, b, &mut of_b.iter().copied(), table, &mut right_order);
    let mut apted = APTED::new(Costs::of(costs)).with_memory_limit(MEMORY_LIMIT);
    apted.try_compute_edit_distance(&left, &right).ok()?;
    let index = |number: i32, order: &[usize]| {
        usize::try_from(number).ok()?.checked_sub(1).map(|position| order[position])
    };
    let pairs = apted.try_compute_edit_mapping().ok()?;
    let pairs = pairs.iter().map(|&[a, b]| (index(a, &left_order), index(b, &right_order)));
    mapping.extend(pairs.filter_map(|(a, b)| Some((a?, b?))));
    Some(())
}

struct Laid<'t> {
    left: &'t PreparedTree,
    right: &'t PreparedTree,
    onto: HashMap<usize, usize>,
    back: HashMap<usize, usize>,
}

impl<'t> Laid<'t> {
    fn over(
        (left, right): (&'t ScriptTree, &'t ScriptTree),
        of: fn(&'t ScriptTree) -> &'t PreparedTree,
        table: &SymbolTable,
        costs: &EditCosts,
    ) -> Option<Self> {
        let (onto, back) = (HashMap::new(), HashMap::new());
        let mut laid = Self { left: of(left), right: of(right), onto, back };
        let between =
            |a: usize, b: usize| edit_mapping((of(left), a), (of(right), b), table, costs);
        laid.lay(between(0, 0)?);
        for index in 0..left.roles.len() {
            let Some(&other) = laid.onto.get(&index) else {
                continue;
            };
            let branches = |tree: &ScriptTree, index: usize| -> Option<Vec<usize>> {
                let mut conditions = tree.conditions.iter();
                let condition = conditions
                    .find(|asked| asked.test == index || tree.parents[asked.test] == Some(index))?;
                Some(condition.branches().into_iter().flatten().collect())
            };
            let lists = [
                Some((left.members(index), right.members(other), left.ordered[index])),
                branches(left, index)
                    .zip(branches(right, other))
                    .map(|(branches, others)| (branches, others, Ordered::Nothing)),
            ];
            for (members, others, ordered) in lists.into_iter().flatten() {
                let pairs = laid.closest(&members, &others, ordered);
                let mut mapping = Mapping::new();
                for &(a, b) in &pairs {
                    mapping.extend(between(a, b)?);
                }
                let lifted = laid.lift(&pairs);
                let is_better = laid.agreement(&mapping) > laid.agreement(&lifted);
                laid.lay(if is_better { mapping } else { lifted });
            }
        }
        Some(laid)
    }

    fn are_like(&self, a: usize, b: usize) -> bool {
        self.left.symbols()[a] == self.right.symbols()[b]
    }

    fn are_same(&self, a: usize, b: usize) -> bool {
        self.left.run(self.left.nodes_of(a)) == self.right.run(self.right.nodes_of(b))
    }

    fn agreement(&self, mapping: &Mapping) -> isize {
        mapping.iter().map(|&(a, b)| if self.are_like(a, b) { 1 } else { -1 }).sum()
    }

    fn lay(&mut self, mapping: Mapping) {
        for (a, b) in mapping {
            self.onto.insert(a, b);
            self.back.insert(b, a);
        }
    }

    fn lift(&mut self, pairs: &Mapping) -> Mapping {
        let mut lifted = Mapping::new();
        for &(a, b) in pairs {
            for a in self.left.nodes_of(a) {
                if let Some(b) = self.onto.remove(&a) {
                    self.back.remove(&b);
                    lifted.push((a, b));
                }
            }
            for b in self.right.nodes_of(b) {
                if let Some(a) = self.back.remove(&b) {
                    self.onto.remove(&a);
                    lifted.push((a, b));
                }
            }
        }
        lifted
    }

    fn closest(&self, members: &[usize], others: &[usize], ordered: Ordered) -> Mapping {
        let members =
            members.iter().filter(|a| !self.onto.get(a).is_some_and(|&b| self.are_same(**a, b)));
        let others =
            others.iter().filter(|b| !self.back.get(b).is_some_and(|&a| self.are_same(a, **b)));
        let (members, others): (Vec<usize>, Vec<usize>) =
            (members.copied().collect(), others.copied().collect());
        if members.len().max(others.len()) > LONGEST_LIST {
            return Mapping::new();
        }

        let sorted = |tree: &PreparedTree, nodes: &[usize]| -> Vec<Vec<u32>> {
            let symbols = nodes.iter().map(|&node| {
                let mut symbols = tree.symbols()[tree.nodes_of(node)].to_vec();
                symbols.sort_unstable();
                symbols
            });
            symbols.collect()
        };
        let (of_members, of_others) = (sorted(self.left, &members), sorted(self.right, &others));
        let have_one_key = |a: usize, b: usize| {
            let keys = self.left.children(a).next().zip(self.right.children(b).next());
            keys.is_some_and(|(a, b)| self.are_same(a, b))
        };
        let is_over_nothing = |a: usize| !self.left.nodes_of(a).any(|a| self.onto.contains_key(&a));
        let is_under_nothing =
            |b: usize| !self.right.nodes_of(b).any(|b| self.back.contains_key(&b));
        let brings = |at: usize, of_other: usize| {
            let (a, b) = (members[at], others[of_other]);
            let (symbols, of_b) = (&of_members[at], &of_others[of_other]);
            let common = count_common(symbols, of_b);
            let are_two = is_over_nothing(a) && is_under_nothing(b);
            if !self.are_like(a, b) || are_two {
                return 0;
            }
            match ordered {
                Ordered::Keyed => {
                    if have_one_key(a, b) {
                        common
                    } else {
                        0
                    }
                }
                _ if 4 * common > symbols.len() + of_b.len() => {
                    2 * common - symbols.len().min(of_b.len())
                }
                _ => 0,
            }
        };
        let brought: Vec<Vec<usize>> = (0..members.len())
            .map(|at| (0..others.len()).map(|of_other| brings(at, of_other)).collect())
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let best = best_assignment(members.len(), others.len(), |a, b| brought[a][b] as f64);
        let mut pairs: Mapping = best.into_iter().map(|(a, b)| (members[a], others[b])).collect();
        if !matches!(ordered, Ordered::Nothing | Ordered::Keyed) {
            let of_left = members.iter().filter(|&a| !pairs.iter().any(|pair| pair.0 == *a));
            let of_right = others.iter().filter(|&b| !pairs.iter().any(|pair| pair.1 == *b));
            let left_over: Mapping = of_left.copied().zip(of_right.copied()).collect();
            pairs.extend(left_over);
        }
        pairs.retain(|(a, b)| self.onto.get(a) != Some(b));
        pairs
    }
}

fn count_common(mut left: &[u32], mut right: &[u32]) -> usize {
    let mut common = 0;
    while let ([a, rest_a @ ..], [b, rest_b @ ..]) = (left, right) {
        match a.cmp(b) {
            Ordering::Less => left = rest_a,
            Ordering::Greater => right = rest_b,
            Ordering::Equal => {
                common += 1;
                (left, right) = (rest_a, rest_b);
            }
        }
    }
    common
}

pub(crate) fn corresponding_locals(
    left: &ScriptTree,
    right: &ScriptTree,
    table: &SymbolTable,
    costs: &EditCosts,
) -> Option<HashMap<u32, u32>> {
    let declared_alike = |a: usize, b: usize| {
        let values = left.values.get(&a).zip(right.values.get(&b));
        let is_same_value = values.is_some_and(|(a, b)| {
            let says_what = left.roles[a.clone()].iter().any(|role| matches!(role, Role::Name(_)));
            says_what && left.anonymous.run(a.clone()) == right.anonymous.run(b.clone())
        });
        let is_same_slot = left.slots.get(&a).zip(right.slots.get(&b)).is_some_and(|(a, b)| a == b);
        match (is_same_value, is_same_slot) {
            (true, _) => SAME_VALUE,
            (_, true) => SAME_SLOT,
            _ => DECLARATION,
        }
    };
    let contract = SharedContract::between(&left.contract, &right.contract);
    let alike = contract.alike().into_iter();
    let mut votes: HashMap<(u32, u32), f64> = alike.map(|locals| (locals, SAME_SLOT)).collect();
    let laid = Laid::over((left, right), ScriptTree::anonymous, table, costs)?;
    for (&a, &b) in &laid.onto {
        let (locals, vote) = match (left.roles[a], right.roles[b]) {
            (Role::Local(left), Role::Local(right)) => ((left, right), MENTION),
            (Role::Declared(one), Role::Declared(other)) => {
                let are_known = left.contract.knows(one) && right.contract.knows(other);
                ((one, other), if are_known { DECLARATION } else { declared_alike(a, b) })
            }
            _ => continue,
        };
        *votes.entry(locals).or_default() += vote;
    }
    let (of_left, of_right) = (left.local_numbers(), right.local_numbers());
    let most_votes = |votes: &HashMap<(u32, u32), f64>| -> HashMap<u32, u32> {
        let mut settled: HashMap<u32, u32> = HashMap::new();
        loop {
            let pairs = best_assignment(of_left.len(), of_right.len(), |a, b| {
                let (a, b) = (of_left[a], of_right[b]);
                let vote = votes.get(&(a, b)).copied().unwrap_or(0.0);
                match settled.get(&b) {
                    Some(&settled) if settled == a => vote.max(DECLARATION),
                    None if !settled.values().any(|&settled| settled == a) => vote,
                    _ => 0.0,
                }
            });
            let found = pairs.into_iter().map(|(a, b)| (of_right[b], of_left[a])).collect();
            let swapped = contract.swapped_in(&found);
            if swapped.is_empty() {
                return found;
            }
            settled.extend(swapped.into_iter().map(|(a, b)| (b, a)));
        }
    };

    let mut found = most_votes(&votes);
    for _ in 0..ROUNDS {
        let is_made_of_the_same = |a: &Range<usize>, b: &Range<usize>| {
            let mut locals = 0;
            left.anonymous.run(a.clone()) == right.anonymous.run(b.clone())
                && left.roles[a.clone()].iter().zip(&right.roles[b.clone()]).all(|roles| {
                    let (Role::Local(a), Role::Local(b)) = roles else {
                        return true;
                    };
                    locals += 1;
                    found.get(b) == Some(a)
                })
                && locals > 0
        };
        let mut votes = votes.clone();
        for (&a, of_a) in &left.values {
            for (&b, of_b) in &right.values {
                if let (Role::Declared(a), Role::Declared(b)) = (left.roles[a], right.roles[b]) {
                    if is_made_of_the_same(of_a, of_b) {
                        *votes.entry((a, b)).or_default() += SAME_VALUE;
                    }
                }
            }
        }
        let next = most_votes(&votes);
        if next == found {
            break;
        }
        found = next;
    }
    Some(found)
}

pub(crate) fn are_numbered_alike(left: &ScriptTree, right: &ScriptTree) -> bool {
    let of_right: HashSet<u32> = right.local_numbers().into_iter().collect();
    let common = left.local_numbers().into_iter().filter(|number| of_right.contains(number));
    let contract = SharedContract::between(&left.contract, &right.contract);
    contract.swapped_in(&common.map(|number| (number, number)).collect()).is_empty()
}

pub(crate) fn rewritten_operations(left: &ScriptTree, right: &ScriptTree) -> usize {
    #[derive(PartialEq)]
    struct Operation<'t> {
        kind: Ordered,
        operator: u32,
        operands: Vec<Nodes<'t>>,
    }
    fn operations(tree: &ScriptTree) -> Vec<Operation<'_>> {
        let ordered = tree.ordered.iter().enumerate();
        ordered
            .filter(|(_, kind)| matches!(kind, Ordered::Compared | Ordered::Sides))
            .map(|(index, &kind)| Operation {
                kind,
                operator: tree.prepared.symbols()[index],
                operands: tree.ordered_children(index),
            })
            .collect()
    }
    let is_rewritten = |operation: &Operation, other: &Operation| {
        let is_swapped = operation.operands.iter().rev().eq(&other.operands);
        match (operation.kind, other.kind) {
            (Ordered::Compared, Ordered::Compared) => {
                is_swapped || operation.operands == other.operands
            }
            _ => is_swapped && operation.operator == other.operator,
        }
    };
    count_changed(operations(left), operations(right), is_rewritten)
}

struct Side<'t> {
    tree: &'t ScriptTree,
    onto: HashMap<usize, usize>,
    counts: HashMap<Role, usize>,
}

impl<'t> Side<'t> {
    fn new(tree: &'t ScriptTree, onto: HashMap<usize, usize>) -> Self {
        Self { tree, onto, counts: tree.role_counts() }
    }

    fn has(&self, role: Role) -> bool {
        self.counts.contains_key(&role)
    }

    fn surplus(&self, other: &Side, role: Role) -> usize {
        let count = |side: &Side| side.counts.get(&role).copied().unwrap_or(0);
        count(self).saturating_sub(count(other))
    }

    fn is_compared_only_here(&self, index: usize, other: &Side) -> bool {
        let place = self.tree.parents[index].and_then(|parent| self.onto.get(&parent));
        self.tree.ordered[index] == Ordered::Compared
            && place.is_some()
            && self.tree.prepared.children(index).any(|operand| {
                let value = self.onto.get(&operand);
                value.is_some_and(|&value| other.tree.parents[value].as_ref() == place)
            })
    }
}

pub(crate) fn replacements(
    left: &ScriptTree,
    right: &ScriptTree,
    table: &SymbolTable,
    costs: &EditCosts,
) -> usize {
    let Some(laid) = Laid::over((left, right), ScriptTree::prepared, table, costs) else {
        return 0;
    };
    let (left, right) = (Side::new(left, laid.onto), Side::new(right, laid.back));
    let is_known = |local: u32| {
        let declared = Role::Declared(local);
        left.has(declared) && right.has(declared)
    };
    let are_of_a_kind = |before: Role, after: Role| match (before, after) {
        (Role::Name(_), Role::Name(_))
        | (Role::Regex(_), Role::Regex(_))
        | (Role::Local(_), Role::Local(_))
        | (Role::Operator(_) | Role::Negation, Role::Operator(_) | Role::Negation) => {
            before != after
        }
        _ => false,
    };
    let is_another = |before: Role, after: Role| match (before, after) {
        (Role::Local(local), Role::Name(_)) | (Role::Name(_), Role::Local(local)) => {
            is_known(local)
        }
        _ => are_of_a_kind(before, after),
    };
    let in_one_place = |a: usize, b: usize| match (left.tree.parents[a], right.tree.parents[b]) {
        (Some(a), Some(b)) => left.onto.get(&a) == Some(&b),
        _ => false,
    };
    let inverted = inverted_conditions(left.tree, right.tree);
    let mut balance: HashMap<Role, isize> = HashMap::new();
    let mut exchanged: HashMap<Role, (usize, usize)> = HashMap::new();
    for (&a, &b) in &left.onto {
        let (before, after) = (left.tree.roles[a], right.tree.roles[b]);
        if !is_another(before, after) || !in_one_place(a, b) {
            continue;
        }
        *balance.entry(before).or_default() -= 1;
        *balance.entry(after).or_default() += 1;
        if inverted == 0 && are_of_a_kind(before, after) {
            exchanged.entry(before).or_default().0 += 1;
            exchanged.entry(after).or_default().1 += 1;
        }
    }
    let renamed_of = |is_of_kind: fn(&Role) -> bool| -> usize {
        let (mut lost, mut got) = (0, 0);
        for (&role, &change) in balance.iter().filter(|(role, _)| is_of_kind(role)) {
            if change < 0 {
                lost += change.unsigned_abs().min(left.surplus(&right, role));
            } else {
                got += change.unsigned_abs().min(right.surplus(&left, role));
            }
        }
        let exchanged = exchanged.iter().filter(|(role, _)| is_of_kind(role));
        lost.min(got) + exchanged.map(|(_, (lost, got))| lost.min(got)).sum::<usize>()
    };
    let renamed = renamed_of(|role| matches!(role, Role::Name(_) | Role::Local(_)))
        + renamed_of(|role| matches!(role, Role::Operator(_) | Role::Negation))
        + renamed_of(|role| matches!(role, Role::Regex(_)));

    let filled_differently = |a: usize, b: usize| {
        let (of_a, of_b): (Vec<usize>, Vec<usize>) =
            (left.tree.prepared.children(a).collect(), right.tree.prepared.children(b).collect());
        let symbols = (left.tree.prepared.symbols()[a], right.tree.prepared.symbols()[b]);
        if symbols.0 != symbols.1 || of_a.len() != of_b.len() {
            return 0;
        }
        let is_expression = |tree: &ScriptTree, index: usize| {
            let nodes = tree.prepared.nodes_of(index);
            nodes.len() > 1
                && tree.roles[nodes]
                    .iter()
                    .any(|role| matches!(role, Role::Name(_) | Role::Local(_)))
        };
        let slots = of_a.into_iter().zip(of_b);
        slots
            .filter(|&(a, b)| match (left.tree.roles[a], right.tree.roles[b]) {
                (local @ Role::Local(number), _) if is_expression(right.tree, b) => {
                    is_known(number) && left.surplus(&right, local) > 0
                }
                (_, local @ Role::Local(number)) if is_expression(left.tree, a) => {
                    is_known(number) && right.surplus(&left, local) > 0
                }
                _ => false,
            })
            .count()
    };
    let count_only_in = |side: &Side, other: &Side| {
        let is_changed = |&index: &usize| {
            side.tree.roles[index] == Role::Negation && side.surplus(other, Role::Negation) > 0
                || side.is_compared_only_here(index, other)
        };
        let nodes = 0..side.tree.roles.len();
        nodes.filter(|index| !side.onto.contains_key(index)).filter(is_changed).count()
    };
    let replaced: usize = left
        .onto
        .iter()
        .map(|(&a, &b)| {
            let is_reordered =
                is_reordered(left.tree.ordered_children(a), right.tree.ordered_children(b));
            usize::from(is_reordered) + filled_differently(a, b)
        })
        .sum();
    let replaced = replaced + count_only_in(&left, &right) + count_only_in(&right, &left);

    let more_logic = |side: &Side, other: &Side| -> usize {
        let roles = side.counts.keys().filter(|role| matches!(role, Role::Logical(_)));
        roles.map(|&role| side.surplus(other, role)).sum()
    };
    let regrouped = more_logic(&left, &right).min(more_logic(&right, &left));

    renamed + replaced + regrouped + inverted
}

fn is_reordered(mut left: Vec<Nodes>, mut right: Vec<Nodes>) -> bool {
    if left.len() != right.len() || left == right {
        return false;
    }
    left.sort_unstable();
    right.sort_unstable();
    left == right
}

fn inverted_conditions(left: &ScriptTree, right: &ScriptTree) -> usize {
    #[derive(PartialEq)]
    struct Reading<'t> {
        test: Nodes<'t>,
        branches: [Option<Nodes<'t>>; 2],
        anonymous: [Option<Nodes<'t>>; 2],
    }
    fn conditions(tree: &ScriptTree) -> Vec<Reading<'_>> {
        let conditions = tree.conditions.iter().map(|condition| {
            let branches = condition.branches();
            let anonymous = |index| tree.anonymous.run(tree.anonymous.nodes_of(index));
            Reading {
                test: tree.subtree(condition.test),
                branches: branches.map(|branch| branch.map(|index| tree.subtree(index))),
                anonymous: branches.map(|branch| branch.map(anonymous)),
            }
        });
        conditions.collect()
    }
    let is_inverted = |condition: &Reading, other: &Reading| {
        let ([holds, fails], [other_holds, other_fails]) = (condition.branches, other.branches);
        let is_one_moved =
            holds.is_some() && holds == other_fails || fails.is_some() && fails == other_holds;
        let ([a, b], [other_a, other_b]) = (condition.anonymous, other.anonymous);
        let are_both_moved = a != b && a == other_b && b == other_a;
        condition.test == other.test && holds != fails && (is_one_moved || are_both_moved)
    };
    count_changed(conditions(left), conditions(right), is_inverted)
}

fn count_changed<T: PartialEq>(
    mut left: Vec<T>,
    mut right: Vec<T>,
    is_changed: impl Fn(&T, &T) -> bool,
) -> usize {
    left.retain(|item| {
        let same = right.iter().position(|other| other == item);
        same.map(|position| right.swap_remove(position)).is_none()
    });
    left.retain(|item| {
        let changed = right.iter().position(|other| is_changed(item, other));
        changed.map(|position| right.swap_remove(position)).is_some()
    });
    left.len()
}

pub(crate) fn reorders_dependent_statements(left: &ScriptTree, right: &ScriptTree) -> bool {
    let statements = |tree: &'_ ScriptTree| -> Vec<(Vec<u32>, Vec<u32>)> {
        let nodes = tree.statements.iter().map(|&(statement, _)| tree.subtree(statement));
        nodes.map(|(symbols, sizes)| (symbols.to_vec(), sizes.to_vec())).collect()
    };
    let (of_left, of_right) = (statements(left), statements(right));
    if of_left.len() != of_right.len() || of_left == of_right {
        return false;
    }
    let mut taken = vec![false; of_right.len()];
    let mut places = Vec::with_capacity(of_left.len());
    for statement in &of_left {
        let mut candidates = of_right.iter().enumerate();
        let Some((place, _)) =
            candidates.find(|&(place, candidate)| !taken[place] && candidate == statement)
        else {
            return false;
        };
        taken[place] = true;
        places.push(place);
    }
    let names: Vec<HashSet<Role>> = left
        .statements
        .iter()
        .map(|&(statement, _)| {
            let roles = &left.roles[left.prepared.nodes_of(statement)];
            roles
                .iter()
                .filter_map(|&role| match role {
                    Role::Local(number) | Role::Declared(number) => Some(Role::Local(number)),
                    Role::Name(_) => Some(role),
                    _ => None,
                })
                .collect()
        })
        .collect();
    let only_reads = |statement: usize| left.statements[statement].1;
    let reads_what_is_declared_by = |reader: usize, statement: usize| {
        let nodes = left.prepared.nodes_of(left.statements[statement].0);
        left.roles[nodes].iter().any(|role| {
            matches!(role, Role::Declared(number) if names[reader].contains(&Role::Local(*number)))
        })
    };
    (0..places.len()).any(|first| {
        (first + 1..places.len()).any(|second| {
            let are_constants = only_reads(first) && only_reads(second);
            let depend = if are_constants {
                reads_what_is_declared_by(second, first) || reads_what_is_declared_by(first, second)
            } else {
                !names[first].is_disjoint(&names[second])
            };
            places[first] > places[second] && depend
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function_comparator::spellings_of_parameters;
    use crate::function_extractor::extract_functions;
    use crate::parser::parse_and_convert_to_tree_canonical;

    fn script(code: &str, table: &mut SymbolTable) -> ScriptTree {
        let tree = parse_and_convert_to_tree_canonical("test.ts", code).unwrap();
        let function = extract_functions("test.ts", code).unwrap().remove(0);
        ScriptTree::of(&tree, &spellings_of_parameters(&function, code), table)
    }

    const COSTS: EditCosts = EditCosts { rename_cost: 0.3, delete_cost: 1.0, insert_cost: 1.0 };

    fn scripts(left: &str, right: &str) -> (ScriptTree, ScriptTree, SymbolTable) {
        let mut table = SymbolTable::new();
        let (left, right) = (script(left, &mut table), script(right, &mut table));
        let locals = corresponding_locals(&left, &right, &table, &COSTS).unwrap();
        let right = right.in_the_names_of(&left, &locals, &mut table);
        (left, right, table)
    }

    fn replaced(left: &str, right: &str) -> usize {
        let count = |left: &str, right: &str| {
            let (left, right, table) = scripts(left, right);
            replacements(&left, &right, &table, &COSTS)
        };
        let found = count(left, right);
        assert_eq!(found, count(right, left), "the order of the two:\n{left}\n{right}");
        found
    }

    fn functions(left: (&str, &str), right: (&str, &str)) -> [String; 2] {
        [left, right].map(|(parameters, body)| format!("function f({parameters}) {{ {body} }}"))
    }

    fn replaced_in(left: (&str, &str), right: (&str, &str)) -> usize {
        let [left, right] = functions(left, right);
        replaced(&left, &right)
    }

    #[test]
    fn what_stands_in_the_place_of_something_else_is_replaced() {
        for (parameters, left, right) in [
            ("a, b", "read(a); peek(b); read(b);", "read(a); peek(b); peek(b);"),
            (
                "a",
                "log(a.size); log(a.length); log(a.size);",
                "log(a.size); log(a.length); log(a.length);",
            ),
            ("a, b, c", "return a * b + a / c + b * c;", "return a * b + a / c + b / c;"),
            ("a, b", "return a <= 0 && a <= b && b < 9;", "return a <= 0 && a < b && b < 9;"),
            (
                "a",
                "return /x/.test(a) && /y/.test(a) && /x/g.test(a);",
                "return /x/.test(a) && /y/.test(a) && /y/.test(a);",
            ),
        ] {
            assert_eq!(replaced_in((parameters, left), (parameters, right)), 1, "{left}\n{right}");
        }
    }

    #[test]
    fn a_variable_in_the_place_of_another_is_replaced() {
        let body = |used: &str| {
            format!("const total = sum(rows); const fee = feeOf(total); audit(total, fee); audit(fee); return {used};")
        };
        assert_eq!(replaced_in(("rows", &body("total")), ("rows", &body("fee"))), 1);
        assert_eq!(
            replaced_in(
                ("rows", &body("total")),
                ("lines", &body("total").replace("rows", "lines"))
            ),
            0
        );
        assert_eq!(replaced_in(("rows", &body("total")), ("rows", &body("limit"))), 1);
        assert_eq!(replaced_in(("rows", &body("total")), ("rows", &body("feeOf(rows).due"))), 1);
    }

    #[test]
    fn operands_in_another_order_are_replaced() {
        for (parameters, left, right) in [
            ("a, b", "return a - b;", "return b - a;"),
            ("a, b", "return a < b;", "return b < a;"),
            ("from, to", "move(from, to); log(from);", "move(to, from); log(from);"),
            (
                "xs",
                "return xs.sort((a, b) => a.at - b.at);",
                "return xs.sort((a, b) => b.at - a.at);",
            ),
            (
                "xs",
                "return xs.sort((a, b) => order(a, b));",
                "return xs.sort((b, a) => order(a, b));",
            ),
            ("a, b", "return new Range(a, b);", "return new Range(b, a);"),
        ] {
            assert_eq!(replaced_in((parameters, left), (parameters, right)), 1, "{left}\n{right}");
        }
        for (left, right) in [
            ("return Math.max(a, b);", "return Math.max(b, a);"),
            ("return s.substring(a, b);", "return s.substring(b, a);"),
            ("return a + b;", "return b + a;"),
        ] {
            assert_eq!(replaced_in(("a, b", left), ("a, b", right)), 0, "{left}\n{right}");
        }
        assert_eq!(
            replaced_in(
                ("value, low, high", "check(value); check(value); return pin(value, low, high);"),
                ("low, high, value", "check(value); check(value); return pin(value, low, high);"),
            ),
            0
        );
    }

    #[test]
    fn an_operation_done_another_way_is_found_wherever_it_is() {
        let rewritten = |left: &str, right: &str| {
            let [left, right] = functions(("a, b", left), ("a, b", right));
            let count = |left: &str, right: &str| {
                let (left, right, _) = scripts(left, right);
                rewritten_operations(&left, &right)
            };
            let found = count(&left, &right);
            assert_eq!(found, count(&right, &left), "the order of the two:\n{left}\n{right}");
            found
        };
        let both = |test: &str| format!("log(a, b); if (a <= 0) return; if ({test}) go(b - a);");
        assert_eq!(rewritten(&both("a < b"), &both("a <= b")), 1);
        assert_eq!(rewritten(&both("a < b"), &both("b < a")), 1);
        assert_eq!(rewritten("log(a, b); return a - b;", "log(a, b); return b - a;"), 1);
        let grown = format!("const startedAt = Date.now(); {}", both("a <= b"));
        assert_eq!(rewritten(&both("a < b"), &grown), 1);
        assert_eq!(rewritten("log(a / b, b / a);", "log(b / a, a / b);"), 0);
        assert_eq!(rewritten(&both("a < b"), &both("a < b.size")), 0);
        assert_eq!(rewritten(&both("a < b"), &both("a < b || b < a")), 0);
    }

    #[test]
    fn two_things_in_each_others_place_are_replaced() {
        for (left, right) in [
            ("open(a); log(1); return close(b);", "open(b); log(1); return close(a);"),
            ("const c = a.get(); return go(c, b);", "const c = b.get(); return go(c, a);"),
            ("return { from: a, to: b };", "return { from: b, to: a };"),
            ("return { from: a.x, to: a.y };", "return { from: a.y, to: a.x };"),
            ("open(a.x); return close(a.y);", "open(a.y); return close(a.x);"),
            ("up(a + 1); return b - 1;", "up(a - 1); return b + 1;"),
            ("return a(b);", "return b(a);"),
            ("a.at = b.at;", "b.at = a.at;"),
            ("return a[b];", "return b[a];"),
            (
                "return a.map((x) => up(x)).filter((x) => down(x));",
                "return a.map((x) => down(x)).filter((x) => up(x));",
            ),
        ] {
            assert_eq!(replaced_in(("a, b", left), ("a, b", right)), 2, "{left}\n{right}");
        }
        assert_eq!(
            replaced_in(
                ("a", "function up(x) { return go(x); } return (e) => { const s = code(e, up); return s; };"),
                ("a", "function up(x) { return go(x); } return (e) => { const s = code(up, e); return s; };"),
            ),
            1
        );
        assert_eq!(
            replaced_in(
                ("a, b, c", "one(a); two(b); three(c);"),
                ("a, b, c", "one(b); two(c); three(a);")
            ),
            3
        );
        for (left, right) in [
            ("open(a); log(1); close(b);", "close(b); log(1); open(a);"),
            ("return { from: a, to: b };", "return { to: b, from: a };"),
            ("return '<' + a.x + '|' + a.y + '>';", "return '<' + a.y + '|' + a.x + '>';"),
            ("return a.x && a.y && b.z;", "return b.z && a.y && a.x;"),
            (
                "up((x) => x.up(a)); down((x) => x.go(b));",
                "down((x) => x.go(b)); up((x) => x.up(a));",
            ),
            (
                "open(a); const c = close(b); return c;",
                "const c = close(b, 1); open(a, true); return c;",
            ),
            (
                "return { from: up(a), to: down(b) };",
                "return { to: down(b, 1), size: 2, from: up(a) };",
            ),
            ("log(a.x); go(a, b); up(b);", "go(a, b); up(b); trace(b.y);"),
            ("return { x: a.x, y: a.y, at: a.at };", "return { size: b.size, x: a.x, y: a.y };"),
            ("return { x: b, y: a.y, at: 1 };", "return { x: a.x, y: b, at: 1 };"),
            (
                "if (a) return keep(b); return go(a, b);",
                "if (isNo(a)) return go(a, b); return keep(b.x);",
            ),
        ] {
            assert_eq!(replaced_in(("a, b", left), ("a, b", right)), 0, "{left}\n{right}");
        }
    }

    #[test]
    fn a_limit_in_the_place_of_the_value_is_another_test() {
        for (left, right) in [
            ("if (a.length) go(a);", "if (a.length > 1) go(a);"),
            ("if (a.length > 0) go(a);", "if (a.length > 1) go(a);"),
            ("return a.size;", "return a.size > 5;"),
        ] {
            assert_eq!(replaced_in(("a", left), ("a", right)), 1, "{left}\n{right}");
        }
        for (left, right) in [
            ("if (a.length) go(a);", "if (a.length && a.size > 1) go(a);"),
            ("if (a.length > 2) go(a);", "if (a.length > 3) go(a);"),
        ] {
            assert_eq!(replaced_in(("a", left), ("a", right)), 0, "{left}\n{right}");
        }
    }

    #[test]
    fn what_changed_places_is_not_replaced() {
        let body = |read: &str| {
            format!("const dx = to.x - from.{read}; const dy = to.y - from.y; check(from.at); return {{ x: norm(dx), y: norm(dy) }};")
        };
        let parameters = "to, from";
        assert_eq!(replaced_in((parameters, &body("x")), (parameters, &body("at"))), 1);
        assert_eq!(replaced_in((parameters, &body("x")), (parameters, &body("x"))), 0);
        assert_eq!(
            replaced_in(
                (parameters, "log(to.x); log(to.y); return from;"),
                (parameters, "log(to.y); log(to.x); return from;"),
            ),
            0
        );
    }

    #[test]
    fn a_condition_and_its_negation_are_no_twins() {
        for (left, right) in [
            ("return a === 1 ? up(a) : down(a);", "return a !== 1 ? up(a) : down(a);"),
            (
                "if (a.ready) return early(a); go(a); stop(a);",
                "if (!a.ready) return early(a); go(a); stop(a);",
            ),
            ("if (a) { up(); } else { down(); }", "if (!a) { up(); } else { down(); }"),
            ("while (a.next) { up(a); }", "while (!a.next) { up(a); }"),
            ("if (a.x && a.y) go();", "if (a.x || a.y) go();"),
            ("if (a.x && a.y && a.z) go();", "if (a.x && (a.y || a.z)) go();"),
            (
                "up(a.at === 1 ? 'x' : 'y'); down(a.at === 1 ? a.x : a.y);",
                "up(a.at === 1 ? 'x' : 'y'); down(a.at !== 1 ? a.x : a.y);",
            ),
            (
                "if (a.x === 1) return up(a); if (a.y) return down(a); return a;",
                "if (a.x !== 1) return up(a); if (a.y) { down(a); } return a.z;",
            ),
            (
                "return a.x === 1 ? (e) => a.up(e) : (e) => a.down(e, 1);",
                "return a.x !== 1 ? (e) => a.up(e) : (e) => a.down(e, 1);",
            ),
        ] {
            assert_eq!(replaced_in(("a", left), ("a", right)), 1, "{left}\n{right}");
        }
        assert_eq!(
            replaced_in(
                ("a", "up(a.at === 1 ? 'x' : 'y'); down(a.at === 1 ? 'y' : 'x');"),
                ("a", "up(a.at === 1 ? 'y' : 'x'); down(a.at === 1 ? 'x' : 'y');"),
            ),
            0
        );
    }

    #[test]
    fn a_copy_that_grew_replaces_nothing() {
        let body = "const item = find(id, rows); if (!item) return null; notify(item.id, item.name); return item;";
        for (parameters, grown) in [
            ("id, rows", format!("const startedAt = Date.now(); {body}")),
            ("logger, id, rows", body.to_string()),
            ("id, rows", body.replace("if (!item)", "const at = now(); if (!item)")),
            ("id, rows", format!("console.log(id); {body}")),
            ("id, rows", format!("if (rows.length) {{ {body} }}")),
            (
                "id, rows",
                body.replace(
                    "notify(item.id, item.name);",
                    "notify(item.id, item.name); track(item.id);",
                ),
            ),
            ("id, rows, notify", body.to_string()),
            ("rows, id", body.replace("find(id, rows)", "find(id, rows, id)")),
        ] {
            assert_eq!(replaced_in(("id, rows", body), (parameters, &grown)), 0, "{grown}");
        }
        assert_eq!(
            replaced_in(
                ("n", "if (n === 0) return new Uint8Array(0); return new Uint8Array(n);"),
                ("n", "if (n === 0) return EMPTY; return new Uint8Array(n);"),
            ),
            0
        );
        assert_eq!(
            replaced_in(
                ("input", "const { hash } = input; return check(hash);"),
                ("input", "const { admin, hash } = input; return check(hash);"),
            ),
            0
        );
    }

    #[test]
    fn locals_correspond_by_what_they_are_used_for() {
        let corresponds = |left: (&str, &str), right: (&str, &str)| {
            let [left, right] = functions(left, right);
            let (left, right, _) = scripts(&left, &right);
            left.prepared() == right.prepared()
        };
        let [left, right] =
            functions(("a, b", "return go(a, b, a);"), ("first, x, y", "return go(x, y, x);"));
        let (left, right, _) = scripts(&left, &right);
        let mentions = |tree: &ScriptTree| -> Vec<Role> {
            tree.roles.iter().copied().filter(|role| matches!(role, Role::Local(_))).collect()
        };
        assert_eq!(mentions(&left), mentions(&right));
        assert!(corresponds(("a, b", "return a.x - b.y;"), ("p, q", "return p.x - q.y;")));
        assert!(!corresponds(("a, b", "return a.x - b.y;"), ("p, q", "return q.x - p.y;")));
    }

    #[test]
    fn parameters_change_places_only_for_a_reason() {
        let ascending = "if (a.rank < b.rank) return -1; if (a.rank > b.rank) return 1; if (a.id < b.id) return -1; if (a.id > b.id) return 1; return 0;";
        let turned = ascending.replace("a.", "_.").replace("b.", "a.").replace("_.", "b.");
        for (left, right) in [
            ("a, b", "a, b"),
            ("a: Item, b: Item", "a: Item, b: Item"),
            ("a: Item, b", "a, b: Item"),
        ] {
            assert!(replaced_in((left, ascending), (right, &turned)) > 0, "{left} / {right}");
        }
        let renamed = turned.replace("a.", "one.").replace("b.", "two.");
        assert!(
            replaced_in(("a: Item, b: Item", ascending), ("one: Item, two: Item", &renamed)) > 0
        );
        assert!(replaced_in(("a, b", ascending), ("one, two", &renamed)) > 0);
        assert!(replaced_in(("a, b", ascending), ("log, a, b", &turned)) > 0);

        let page = "if (rows.length < limit) return rows; trace(rows, limit); if (limit < 1) return []; return rows.slice(0, limit);";
        assert_eq!(replaced_in(("rows, limit", page), ("limit, rows", page)), 0);
        let renamed = page.replace("rows", "items").replace("limit", "max");
        assert_eq!(
            replaced_in(
                ("rows: Row[], limit: number", page),
                ("max: number, items: Row[]", &renamed)
            ),
            0
        );
        assert_eq!(
            replaced_in(
                ("rows: Row[], ...limits: number[]", &page.replace("limit", "limits")),
                ("items: Row[], ...max: number[]", &renamed)
            ),
            0
        );
    }

    #[test]
    fn a_parameter_may_be_a_constant_of_the_copy() {
        let body = "const page = rows.slice(0, limit); trace(page, limit); return page.length < limit ? page : page.slice(limit);";
        assert_eq!(
            replaced_in(
                ("rows, limit", body),
                ("rows, options", &format!("const limit = options.limit ?? 10; {body}"))
            ),
            0
        );
    }

    #[test]
    fn two_sums_that_start_at_zero_are_told_apart_by_what_they_add_up() {
        let sums = |first: &str, second: &str| {
            let loops = "for (const row of rows) { sum += row.amount; tax += row.tax; }";
            format!("let {first} = 0; let {second} = 0; {loops} return (sum + tax) / 2;")
        };
        let [declared, turned] =
            [sums("sum", "tax"), sums("tax", "sum")].map(|body| ("rows", body));
        let count = replaced_in((declared.0, &declared.1), (turned.0, &turned.1));
        assert_eq!(count, 0);
    }

    #[test]
    fn locals_correspond_by_how_they_are_declared() {
        for (parameters, body) in [
            ("id, rows", "for (const row of rows) { if (is(id, row)) return row; } return null;"),
            ("rows, put", "for (const [key, value] of rows) { put(key, value); }"),
            ("rows, put", "const { id, ...rest } = rows ?? {}; check(id); put(rows, rest);"),
            (
                "ids, rows, put",
                "check(ids, rows); check(ids, rows); let at = 0; while (at < size) { const id = ids[at]; const row = rows[at]; put(id, row); at += step(); }",
            ),
        ] {
            let swapped = body
                .replace("is(id, row)", "is(row, id)")
                .replace("put(key, value)", "put(value, key)")
                .replace("put(rows, rest)", "put(rest, rows)")
                .replace("put(id, row)", "put(row, id)");
            assert_eq!(replaced_in((parameters, body), (parameters, &swapped)), 1, "{swapped}");
            for grown in 1..3 {
                let extra: Vec<String> =
                    (0..grown).map(|at| format!("const extra{at} = compute({at});")).collect();
                let grown = format!("{} {body}", extra.join(" "));
                assert_eq!(replaced_in((parameters, body), (parameters, &grown)), 0, "{grown}");
            }
        }
    }

    #[test]
    fn statements_change_places_only_when_they_share_nothing() {
        let reordered = |left: &str, right: &str| {
            let [left, right] = functions(("a, b", left), ("a, b", right));
            let (left, right, _) = scripts(&left, &right);
            reorders_dependent_statements(&left, &right)
        };
        assert!(reordered(
            "let total = a.base; total += a.fee; total *= b; return total;",
            "let total = a.base; total *= b; total += a.fee; return total;",
        ));
        assert!(reordered("open(a); close(a); end();", "close(a); open(a); end();"));
        assert!(!reordered("open(a); close(b); end();", "close(b); open(a); end();"));
        assert!(!reordered("open(a); close(b);", "open(a); close(b);"));
        let constants = ["const { x } = a.at(0) ? a : b;", "const { y } = a;", "const z = a[b];"];
        let used = "use(x, x); use(y, y); use(z, z);";
        assert!(!reordered(
            &format!("log(a); {} {} {used}", constants[1], constants[2]),
            &format!("log(a); {} {} {used}", constants[2], constants[1]),
        ));
        assert!(reordered(
            "log(a); const x = a.x; const y = x.y; use(x, x); use(y, y);",
            "log(a); const y = x.y; const x = a.x; use(x, x); use(y, y);",
        ));
        assert!(reordered(
            &format!("log(a); {} {} {used}", constants[0], constants[1]),
            &format!("log(a); {} {} {used}", constants[1], constants[0]),
        ));
        assert!(!reordered("open(a); close(a);", "close(a); shut(a);"));
    }

    #[test]
    fn mapping_the_common_parts_first_loses_nothing() {
        fn random_tree(size: usize, random: &mut impl FnMut(usize) -> usize) -> TreeNode {
            let kinds = ["Identifier", "BlockStatement", "CallExpression"];
            let label = ["a", "b", "map", "filter"][random(4)];
            let mut node = TreeNode::new(label, kinds[random(3)]);
            let mut left = size.saturating_sub(1);
            while left > 0 {
                let part = 1 + random(left);
                node.add_child(std::rc::Rc::new(random_tree(part, random)));
                left -= part;
            }
            node
        }
        fn mutated(tree: &TreeNode, random: &mut impl FnMut(usize) -> usize) -> TreeNode {
            let label = if random(12) == 0 { "c" } else { &tree.label };
            let mut node = TreeNode::new(label, tree.kind);
            for child in &tree.children {
                match random(12) {
                    0 => {}
                    1 => {
                        node.add_child(std::rc::Rc::new(TreeNode::new("d", "Identifier")));
                        node.add_child(std::rc::Rc::clone(child));
                    }
                    2..=6 => node.add_child(std::rc::Rc::new(mutated(child, random))),
                    _ => node.add_child(std::rc::Rc::clone(child)),
                }
            }
            node
        }
        let mut state = 7_u64;
        let mut random = |below: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(state >> 40).unwrap() % below
        };
        let mut shorter = 0;
        for round in 0..400 {
            let mut table = SymbolTable::new();
            let tree = random_tree(1 + round % 40, &mut random);
            let other = mutated(&tree, &mut random);
            let (left, right) = (table.prepare(&tree), table.prepare(&other));
            let cost = |mapping: &Mapping| -> f64 {
                let renames = mapping.iter().map(|&(a, b)| {
                    let [a, b] =
                        [left.symbols()[a], right.symbols()[b]].map(|s| table.described(s));
                    a.rename_cost(b, &COSTS)
                });
                let alone = left.len() + right.len() - 2 * mapping.len();
                renames.sum::<f64>() + f64::from(u32::try_from(alone).unwrap())
            };
            let mut whole = Vec::new();
            let children = |tree: &PreparedTree| tree.children(0).collect::<Vec<_>>();
            script_between(
                (&left, 0, &children(&left)),
                (&right, 0, &children(&right)),
                &table,
                &COSTS,
                &mut whole,
            )
            .unwrap();
            let found = edit_mapping((&left, 0), (&right, 0), &table, &COSTS).unwrap();
            assert!(
                (cost(&whole) - cost(&found)).abs() < 1e-4,
                "{} / {}",
                cost(&whole),
                cost(&found)
            );
            let (of_left, of_right): (HashSet<usize>, HashSet<usize>) =
                found.iter().copied().unzip();
            assert_eq!([of_left.len(), of_right.len()], [found.len(); 2]);
            shorter += usize::from(cost(&found) > 0.0);
        }
        assert!(shorter > 200, "{shorter} pairs differ");
    }

    #[test]
    fn trees_too_large_for_a_script_are_told_apart_without_one() {
        let table = |rows: usize| {
            let rows: Vec<String> =
                (0..rows).map(|row| format!("[{row}, 'a{}', x]", rows + row)).collect();
            format!("function f(x) {{ return [{}]; }}", rows.join(", "))
        };
        let mut symbols = SymbolTable::new();
        let (left, right) =
            (script(&table(2_000), &mut symbols), script(&table(2_001), &mut symbols));
        assert!(corresponding_locals(&left, &right, &symbols, &COSTS).is_none());
        assert_eq!(replacements(&left, &right, &symbols, &COSTS), 0);
        assert!(corresponding_locals(&left, &left, &symbols, &COSTS).is_some());
    }
}
