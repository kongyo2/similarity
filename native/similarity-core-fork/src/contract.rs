//! What the callers of two functions know of their locals.
//!
//! A caller knows a parameter by its place in the list, and what the
//! function takes out of a parameter by its key. `rank(a) - rank(b)` and
//! `rank(b) - rank(a)` are opposite orders for whoever sorts by them,
//! although each is the other with `a` and `b` in each other's place, and
//! so are `({ from, to }) => to - from` and `({ from, to }) => from - to`.
//!
//! Which local of one function is which of another is seen in what the two
//! do with them ([`crate::edit_script`]). Where that swaps what the callers
//! of both know, it takes a reason: the parameters have kept their names in
//! their other places, or have types that fit there and not here, as when a
//! helper takes `(header: string, now: number)` and its copy `(nowMs:
//! number, value: string)`.

use std::collections::{HashMap, HashSet};

use crate::tree::TreeNode;

/// A parameter of a function, as the declaration spells it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ParameterSpelling {
    /// `None` for one that is taken apart.
    pub(crate) name: Option<String>,
    /// The canonical spelling of its type, when it says one.
    pub(crate) type_spelling: Option<String>,
}

/// What the callers know one local by.
#[derive(Debug, Clone)]
struct Known {
    /// The number of the local.
    number: u32,
    /// The parameter it is, or is a part of, by its place in the list.
    parameter: usize,
    is_part: bool,
    /// The name of the parameter, or the keys that lead to the part.
    name: Option<String>,
    type_spelling: Option<String>,
}

impl Known {
    fn is_named_like(&self, other: &Known) -> bool {
        self.name.is_some() && self.name == other.name
    }

    fn is_in_the_place_of(&self, other: &Known) -> bool {
        !self.is_part && !other.is_part && self.parameter == other.parameter
    }

    /// Whether the types of the two are one, when both say one.
    fn is_typed_like(&self, other: &Known) -> Option<bool> {
        let types = self.type_spelling.as_ref().zip(other.type_spelling.as_ref());
        types.map(|(one, two)| one == two)
    }

    /// How much speaks for the two being one, whatever places they are in.
    fn likeness(&self, other: &Known) -> i32 {
        let types = self.is_typed_like(other).map_or(0, |is_same| if is_same { 1 } else { -1 });
        2 * i32::from(self.is_named_like(other)) + types
    }
}

/// The locals of a function that its callers know.
#[derive(Debug, Clone, Default)]
pub(crate) struct Contract {
    /// How many parameters there are.
    parameters: usize,
    known: Vec<Known>,
}

impl Contract {
    /// Adds the next parameter of the function, a `Parameter` of its tree.
    pub(crate) fn add_parameter(&mut self, node: &TreeNode, spelling: Option<&ParameterSpelling>) {
        let parameter = self.parameters;
        self.parameters += 1;
        let mut target = node.children.first();
        // `size = 10`, `...sizes`
        while let Some(inner) =
            target.filter(|target| matches!(target.kind, "AssignmentPattern" | "RestElement"))
        {
            target = inner.children.first();
        }
        let Some(target) = target else {
            return;
        };
        match target.local() {
            Some((_, number)) => {
                let ParameterSpelling { name, type_spelling } =
                    spelling.cloned().unwrap_or_default();
                let is_part = false;
                self.known.push(Known { number, parameter, is_part, name, type_spelling });
            }
            None => self.add_parts(target, parameter, ""),
        }
    }

    /// Adds what `pattern` takes out of the parameter with the given number:
    /// `const { size, ...rest } = options;` in the body.
    pub(crate) fn add_parts_of(&mut self, number: u32, pattern: &TreeNode) {
        let mut known = self.known.iter();
        if let Some(whole) = known.find(|known| known.number == number && !known.is_part) {
            self.add_parts(pattern, whole.parameter, "");
        }
    }

    /// Adds the locals of `target`, which is what `path` leads to in the
    /// parameter.
    fn add_parts(&mut self, target: &TreeNode, parameter: usize, path: &str) {
        if let Some((_, number)) = target.local() {
            let (name, type_spelling) = (Some(path.to_string()), None);
            self.known.push(Known { number, parameter, is_part: true, name, type_spelling });
            return;
        }
        match (target.kind, target.children.as_slice()) {
            ("ObjectPattern", properties) => {
                for property in properties {
                    match property.children.as_slice() {
                        // (Which part `[key]` is does not stand there.)
                        [key, part] if property.label == property.kind => {
                            let separator = if path.is_empty() { "" } else { "." };
                            let path = format!("{path}{separator}{}", key.label);
                            self.add_parts(part, parameter, &path);
                        }
                        [_] => self.add_parts(property, parameter, path),
                        _ => {}
                    }
                }
            }
            ("ArrayPattern", elements) => {
                for (position, element) in elements.iter().enumerate() {
                    self.add_parts(element, parameter, &format!("{path}[{position}]"));
                }
            }
            ("RestElement", [rest]) => self.add_parts(rest, parameter, &format!("{path}...")),
            // `size = 10`
            ("AssignmentPattern", [part, _]) => self.add_parts(part, parameter, path),
            _ => {}
        }
    }

    /// Whether the callers know the local with the given number.
    pub(crate) fn knows(&self, number: u32) -> bool {
        self.known.iter().any(|known| known.number == number)
    }

    /// The contract with the locals under other numbers.
    pub(crate) fn renumbered(&self, renumber: impl Fn(u32) -> u32) -> Self {
        let known = self.known.iter();
        Self {
            parameters: self.parameters,
            known: known
                .map(|known| Known { number: renumber(known.number), ..known.clone() })
                .collect(),
        }
    }
}

/// Two locals, one of each function.
type Pair<'c> = (&'c Known, &'c Known);

/// What the callers of two functions know, laid side by side.
#[derive(Debug)]
pub(crate) struct SharedContract<'c> {
    left: &'c Contract,
    right: &'c Contract,
}

impl<'c> SharedContract<'c> {
    pub(crate) fn between(left: &'c Contract, right: &'c Contract) -> Self {
        Self { left, right }
    }

    /// Whether the lists have as many parameters, so that one in the place
    /// of another is the same argument of a call.
    fn are_as_many(&self) -> bool {
        self.left.parameters == self.right.parameters
    }

    /// The locals, by their numbers, that look like one before anything is
    /// seen of what is done with them: those of one name, and those in one
    /// place whose types do not say otherwise.
    pub(crate) fn alike(&self) -> Vec<(u32, u32)> {
        let mut alike = Vec::new();
        for one in &self.left.known {
            for other in &self.right.known {
                let is_in_place = self.are_as_many()
                    && one.is_in_the_place_of(other)
                    && one.is_typed_like(other) != Some(false);
                if one.is_named_like(other) || is_in_place {
                    alike.push((one.number, other.number));
                }
            }
        }
        alike
    }

    /// Which parameter is which for the callers, as far as they can tell: in
    /// lists of as many the one in the same place, in others the one of the
    /// same name, and those that are left in order.
    fn parameters(&self) -> Vec<Pair<'c>> {
        let mut pairs = Vec::new();
        let are_whole = |one: &Known, other: &Known| !one.is_part && !other.is_part;
        if self.are_as_many() {
            self.pair_up(&mut pairs, Known::is_in_the_place_of);
        } else {
            self.pair_up(&mut pairs, |one, other| {
                are_whole(one, other) && one.is_named_like(other)
            });
            self.pair_up(&mut pairs, are_whole);
        }
        pairs
    }

    /// The same for the parts, which go by their keys: of two of one key,
    /// those of the parameters that `onto`, for each local of the left
    /// function the one of the right, takes for the same. A part may have
    /// been a parameter.
    fn parts(&self, mut pairs: Vec<Pair<'c>>, onto: &HashMap<u32, u32>) -> Vec<Pair<'c>> {
        let of_parameter: HashMap<usize, usize> = self
            .left
            .known
            .iter()
            .filter(|one| !one.is_part)
            .filter_map(|one| {
                let other =
                    self.right.known.iter().find(|o| onto.get(&one.number) == Some(&o.number));
                Some((one.parameter, other.filter(|other| !other.is_part)?.parameter))
            })
            .collect();
        self.pair_up(&mut pairs, |one, other| {
            let parameter = of_parameter.get(&one.parameter).unwrap_or(&one.parameter);
            one.is_part && *parameter == other.parameter && one.is_named_like(other)
        });
        self.pair_up(&mut pairs, Known::is_named_like);
        pairs
    }

    /// Adds to `pairs` those still alone that `are_one`, the first with the
    /// first.
    fn pair_up(&self, pairs: &mut Vec<Pair<'c>>, are_one: impl Fn(&Known, &Known) -> bool) {
        for one in &self.left.known {
            if pairs.iter().any(|(paired, _)| paired.number == one.number) {
                continue;
            }
            let partner = self.right.known.iter().find(|other| {
                are_one(one, other)
                    && !pairs.iter().any(|(_, paired)| paired.number == other.number)
            });
            pairs.extend(partner.map(|other| (one, other)));
        }
    }

    /// The locals that are one for the callers, and that `found` — for each
    /// local of the right function the one of the left — puts in each
    /// other's place for no reason.
    pub(crate) fn swapped_in(&self, found: &HashMap<u32, u32>) -> Vec<(u32, u32)> {
        let onto: HashMap<u32, u32> = found.iter().map(|(&right, &left)| (left, right)).collect();
        // What is a part of which parameter is known when the parameters are.
        let parameters = self.parameters();
        let swapped = swapped_of(&parameters, found, &onto);
        if swapped.is_empty() {
            return swapped_of(&self.parts(parameters, &onto), found, &onto);
        }
        swapped
    }
}

/// Which of `pairs` have their locals in each other's place for no reason.
///
/// Only what both contracts have can be swapped. From `(from, to)` to `(log,
/// start, end)`, and from `({ title, label })` to `({ label, hint })`,
/// something has come or gone, so that the rest may well have moved or be
/// called something else.
fn swapped_of(
    pairs: &[Pair],
    found: &HashMap<u32, u32>,
    onto: &HashMap<u32, u32>,
) -> Vec<(u32, u32)> {
    let pair_of_left = |number: u32| pairs.iter().position(|(one, _)| one.number == number);
    let pair_of_right = |number: u32| pairs.iter().position(|(_, other)| other.number == number);

    let mut swapped = Vec::new();
    let mut seen = HashSet::new();
    for start in 0..pairs.len() {
        // Whoever is in the place of whom, starting from one pair, until the
        // circle closes or leads out of what both have.
        let (mut circle, mut is_closed, mut next) = (Vec::new(), true, vec![start]);
        while let Some(index) = next.pop() {
            if !seen.insert(index) {
                continue;
            }
            let (one, other) = pairs[index];
            circle.push((one, other));
            let found_for_one = onto.get(&one.number).map(|&right| pair_of_right(right));
            let found_for_other = found.get(&other.number).map(|&left| pair_of_left(left));
            for pair in [found_for_one, found_for_other].into_iter().flatten() {
                is_closed &= pair.is_some();
                next.extend(pair);
            }
        }
        if !is_closed || circle.len() < 2 {
            continue;
        }
        // Whom each is found to be. One on either side may be found to be
        // nobody, and then stands for what is left: the other.
        let found_for = |one: &Known| {
            let right = onto.get(&one.number).and_then(|&right| pair_of_right(right));
            right.map(|right| pairs[right].1)
        };
        let left_over = circle.iter().find(|(_, other)| !found.contains_key(&other.number));
        let moved: Vec<Pair> = circle
            .iter()
            .filter_map(|(one, _)| {
                Some((*one, found_for(one).or(left_over.map(|(_, other)| *other))?))
            })
            .collect();
        let likeness =
            |pairs: &[Pair]| -> i32 { pairs.iter().map(|(one, other)| one.likeness(other)).sum() };
        let is_in_place = moved.iter().all(|(one, other)| one.is_in_the_place_of(other));
        if !is_in_place && likeness(&moved) <= likeness(&circle) {
            swapped.extend(circle.iter().map(|(one, other)| (one.number, other.number)));
        }
    }
    swapped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function_comparator::spellings_of_parameters;
    use crate::function_extractor::extract_functions;
    use crate::parser::parse_and_convert_to_tree_canonical;

    /// The contract of a function with the given signature, `(a, { b })`,
    /// whose locals are numbered from one.
    fn contract(signature: &str) -> Contract {
        let code = format!("function f{signature} {{}}");
        let function = extract_functions("test.ts", &code).unwrap().remove(0);
        let spellings = spellings_of_parameters(&function, &code);
        let tree = parse_and_convert_to_tree_canonical("test.ts", &code).unwrap();
        let mut contract = Contract::default();
        let children = tree.children[0].children.iter();
        for (position, node) in children.filter(|child| child.kind == "Parameter").enumerate() {
            contract.add_parameter(node, spellings.get(position));
        }
        contract
    }

    /// The pairs that finding `found`, pairs of a local of the left function
    /// and one of the right, takes apart for no reason.
    fn swapped(left: &str, right: &str, found: &[(u32, u32)]) -> Vec<(u32, u32)> {
        let (one, two) = (contract(left), contract(right));
        let mut swapped = SharedContract::between(&one, &two)
            .swapped_in(&found.iter().map(|&(a, b)| (b, a)).collect());
        swapped.sort_unstable();
        // Which of the two comes first does not matter.
        let mut mirrored =
            SharedContract::between(&two, &one).swapped_in(&found.iter().copied().collect());
        mirrored.iter_mut().for_each(|pair| *pair = (pair.1, pair.0));
        mirrored.sort_unstable();
        assert_eq!(swapped, mirrored, "{left} / {right}");
        swapped
    }

    const TURNED: [(u32, u32); 2] = [(1, 2), (2, 1)];
    const IN_PLACE: [(u32, u32); 2] = [(1, 1), (2, 2)];

    #[test]
    fn a_parameter_is_the_one_in_the_same_place() {
        for (left, right) in [
            ("(a, b)", "(a, b)"),
            ("(a, b)", "(one, two)"),
            ("(a: Item, b: Item)", "(one: Entry, two: Entry)"),
            ("(a: Item, b)", "(a, b: Item)"),
            ("(a, ...b)", "(one, ...two)"),
            // A longer list has the first two in the same places.
            ("(a, b)", "(one, two, locale)"),
        ] {
            assert_eq!(swapped(left, right, &TURNED), IN_PLACE, "{left} / {right}");
            assert!(swapped(left, right, &IN_PLACE).is_empty(), "{left} / {right}");
            // The one that is used in the place of one that is not.
            assert_eq!(swapped(left, right, &[(1, 2)]), IN_PLACE, "{left} / {right}");
        }
    }

    #[test]
    fn it_is_another_one_for_a_reason() {
        for (left, right) in [
            ("(a, b)", "(b, a)"),
            ("(a: string, b: string)", "(b: string, a: string)"),
            ("(header: string, now: number)", "(nowMs: number, value: string)"),
            ("(rows: Row[], limit)", "(max, items: Row[])"),
            // One of them tells for both.
            ("(rows, limit)", "(max, rows)"),
            // Type parameters are known by their places.
            (
                "<T>(items: T[], test: (item: T) => boolean)",
                "<U>(is: (one: U) => boolean, all: U[])",
            ),
        ] {
            assert!(swapped(left, right, &TURNED).is_empty(), "{left} / {right}");
            // … if it is another one: `(a, b) => a - b` is `(b, a) => b - a`.
            assert!(swapped(left, right, &IN_PLACE).is_empty(), "{left} / {right}");
        }
        // Three in a circle, by the name of one, and three in none.
        let (list, other) = ("(value, low, high)", "(min, max, value)");
        assert!(swapped(list, other, &[(1, 3), (2, 1), (3, 2)]).is_empty());
        assert_eq!(swapped(list, other, &[(1, 2), (2, 3), (3, 1)]), [(1, 1), (2, 2), (3, 3)]);
        // The types say no to what the names say.
        assert_eq!(swapped("(a: A, b: B)", "(b: A, a: B)", &TURNED), IN_PLACE);
    }

    #[test]
    fn a_part_is_the_one_under_the_same_key() {
        for (left, right) in [
            ("({ a, b })", "({ a, b })"),
            ("({ a, b = 1 })", "({ a: one, b: two })"),
            ("({ at: { a, b } })", "({ at: { a, b } })"),
            ("([a, b])", "([one, two])"),
            ("({ a, ...b })", "({ a: one, ...two })"),
            // Of two under one key, those of the same parameter.
            ("({ rank: a }, { rank: b })", "({ rank: one }, { rank: two })"),
            // A list of parameters that became an object.
            ("(a, b)", "({ a, b })"),
            ("(a, { b })", "(one, { b })"),
        ] {
            assert_eq!(swapped(left, right, &TURNED), IN_PLACE, "{left} / {right}");
            assert!(swapped(left, right, &IN_PLACE).is_empty(), "{left} / {right}");
        }
        // The order of the keys says nothing.
        assert_eq!(swapped("({ a, b })", "({ b, a })", &IN_PLACE), TURNED);
        assert_eq!(swapped("({ a, b })", "({ b: a, a: b })", &IN_PLACE), TURNED);
    }

    #[test]
    fn what_has_come_or_gone_may_have_moved_the_rest() {
        for (left, right, found) in [
            // Another one first, or under a new name.
            ("(from, to)", "(log, start, end)", [(1, 2), (2, 3)]),
            ("({ title, label })", "({ label, hint })", TURNED),
            ("({ a, b })", "({ one, two })", TURNED),
            ("({ a, [key]: b })", "({ a, [key]: b })", TURNED),
            // `(a, b)`, and then `(options) => { const a = options.a; … }`.
            ("(a, b)", "(b, options)", [(1, 3), (2, 1)]),
        ] {
            let found = match right {
                "({ label, hint })" => [(1, 1), (2, 2)],
                _ => found,
            };
            assert!(swapped(left, right, &found).is_empty(), "{left} / {right}");
        }
        // The names tell which one has come.
        assert_eq!(swapped("(a, b)", "(log, a, b)", &[(1, 3), (2, 2)]), [(1, 2), (2, 3)]);
        assert!(swapped("(a, b)", "(log, a, b)", &[(1, 2), (2, 3)]).is_empty());
    }
}
