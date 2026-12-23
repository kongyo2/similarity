use std::cell::OnceCell;
use std::rc::Rc;

use crate::contract::ParameterSpelling;
use crate::edit_script::{
    are_numbered_alike, corresponding_locals, reorders_dependent_statements, replacements,
    rewritten_operations, ScriptTree,
};
use crate::function_atoms::AtomSets;
#[cfg(test)]
use crate::function_extractor::extract_functions;
use crate::function_extractor::FunctionDefinition;
use crate::function_fragment::{is_function_like_node, parse_function_for_comparison};
use crate::source::slice;
use crate::tree::TreeNode;
use crate::tree_distance::SymbolTable;
use crate::tsed::{prepared_tsed, prepared_tsed_with_threshold, TSEDOptions};
use crate::type_syntax::{spell, Names};

#[derive(Debug, Clone)]
pub struct SimilarityResult {
    pub func1: FunctionDefinition,
    pub func2: FunctionDefinition,
    pub similarity: f64,
    pub impact: u32,
}

impl SimilarityResult {
    #[must_use]
    pub fn new(func1: FunctionDefinition, func2: FunctionDefinition, similarity: f64) -> Self {
        let impact = func1.line_count().min(func2.line_count());
        SimilarityResult { func1, func2, similarity, impact }
    }
}

struct View {
    tree: Rc<TreeNode>,
    script: ScriptTree,
    atoms: OnceCell<AtomSets>,
}

impl View {
    fn of(tree: Rc<TreeNode>, parameters: &[ParameterSpelling], symbols: &mut SymbolTable) -> Self {
        let script = ScriptTree::of(&tree, parameters, symbols);
        Self { script, tree, atoms: OnceCell::new() }
    }

    fn size(&self) -> usize {
        self.script.prepared().len()
    }

    fn token_count(&self) -> u32 {
        u32::try_from(self.size()).unwrap_or(u32::MAX)
    }

    fn atoms(&self) -> &AtomSets {
        self.atoms.get_or_init(|| AtomSets::of(&self.tree))
    }
}

struct ComparableFunction<'a> {
    func: &'a FunctionDefinition,
    view: View,
    with_loops: Option<View>,
    yields_promise: OnceCell<bool>,
}

impl<'a> ComparableFunction<'a> {
    fn parse(
        filename: &str,
        func: &'a FunctionDefinition,
        source: &str,
        symbols: &mut SymbolTable,
    ) -> Result<Self, String> {
        let views = parse_function_for_comparison(filename, func, source)?;
        let parameters = spellings_of_parameters(func, source);
        Ok(Self {
            func,
            view: View::of(views.tree, &parameters, symbols),
            with_loops: views.with_loops.map(|tree| View::of(tree, &parameters, symbols)),
            yields_promise: OnceCell::new(),
        })
    }

    fn views(&self) -> impl Iterator<Item = &View> {
        std::iter::once(&self.view).chain(&self.with_loops)
    }

    fn yields_promise(&self) -> bool {
        self.func.declares_promise_return
            || *self.yields_promise.get_or_init(|| {
                fragment_awaits(&self.view.tree) || fragment_returns_promise(&self.view.tree)
            })
    }
}

pub(crate) fn spellings_of_parameters(
    func: &FunctionDefinition,
    source: &str,
) -> Vec<ParameterSpelling> {
    let names = Names { declared: &func.type_parameters, ..Names::default() };
    let parameters = func.parameters.iter().map(|parameter| ParameterSpelling {
        name: parameter.name.clone(),
        type_spelling: parameter
            .type_span
            .and_then(|span| slice(source, span))
            .map(|text| spell(text, names)),
    });
    parameters.collect()
}

#[cfg(test)]
pub fn compare_functions(
    func1: &FunctionDefinition,
    func2: &FunctionDefinition,
    source1: &str,
    source2: &str,
    options: &TSEDOptions,
) -> Result<f64, String> {
    let mut symbols = SymbolTable::new();
    let left = ComparableFunction::parse("func1.ts", func1, source1, &mut symbols)?;
    let right = ComparableFunction::parse("func2.ts", func2, source2, &mut symbols)?;
    Ok(score_pair(&left, &right, &mut symbols, options, 0.0))
}

fn score_pair(
    left: &ComparableFunction,
    right: &ComparableFunction,
    symbols: &mut SymbolTable,
    options: &TSEDOptions,
    threshold: f64,
) -> f64 {
    let fits =
        |view: &&View| options.min_tokens.is_none_or(|minimum| view.token_count() >= minimum);
    let mut similarity = 0.0f64;
    for left_view in left.views().filter(fits) {
        for right_view in right.views().filter(fits) {
            similarity = similarity
                .max(score_views(left, left_view, right, right_view, symbols, options, threshold));
        }
    }
    similarity
}

const CAPPED_FROM: f64 = 0.6;

const SUBSTITUTION_CAP: f64 = 0.75;

#[allow(clippy::cast_precision_loss)]
fn substitution_cap(atoms: usize) -> f64 {
    (SUBSTITUTION_CAP - 0.03 * atoms.saturating_sub(2) as f64).max(0.55)
}

#[allow(clippy::cast_precision_loss)]
fn score_views(
    left: &ComparableFunction,
    left_view: &View,
    right: &ComparableFunction,
    right_view: &View,
    symbols: &mut SymbolTable,
    options: &TSEDOptions,
    threshold: f64,
) -> f64 {
    let size1 = left_view.size() as f64;
    let size2 = right_view.size() as f64;
    if threshold > 0.0 && size1 > 0.0 && size2 > 0.0 {
        let delete_cost = options.costs.delete_cost;
        let insert_cost = options.costs.insert_cost;
        if delete_cost >= 1.0 && insert_cost >= 1.0 {
            let size_ratio = size1.min(size2) / size1.max(size2);
            if size_ratio < threshold {
                return 0.0;
            }
        }
    }

    let cap = behavior_cap(left, left_view, right, right_view);
    if threshold > CAPPED_FROM && cap < threshold {
        return 0.0;
    }
    let (left_script, right_script) = (&left_view.script, &right_view.script);
    let bound = prepared_tsed_with_threshold(
        left_script.anonymous(),
        right_script.anonymous(),
        symbols,
        options,
        threshold,
    );
    let is_bound = options.costs.delete_cost > 0.0 && options.costs.insert_cost > 0.0;
    if is_bound && with_line_penalty(bound, left, right, options) < threshold {
        return 0.0;
    }

    let score = |right_script: &ScriptTree, symbols: &SymbolTable| {
        score_scripts((left, left_script), (right, right_script), cap, symbols, options, threshold)
    };
    let numbered = prepared_tsed(left_script.prepared(), right_script.prepared(), symbols, options);
    let are_numbered_alike = are_numbered_alike(left_script, right_script);
    if are_numbered_alike && is_bound && numbered >= bound {
        return score(right_script, symbols);
    }
    let Some(locals) = corresponding_locals(left_script, right_script, symbols, &options.costs)
    else {
        return score(right_script, symbols);
    };
    let named = right_script.in_the_names_of(left_script, &locals, symbols);
    let similarity = score(&named, symbols);
    if are_numbered_alike && named.prepared() != right_script.prepared() {
        similarity.max(score(right_script, symbols))
    } else {
        similarity
    }
}

#[allow(clippy::cast_precision_loss)]
fn score_scripts(
    (left, left_script): (&ComparableFunction, &ScriptTree),
    (right, right_script): (&ComparableFunction, &ScriptTree),
    cap: f64,
    symbols: &SymbolTable,
    options: &TSEDOptions,
    threshold: f64,
) -> f64 {
    let similarity =
        prepared_tsed(left_script.prepared(), right_script.prepared(), symbols, options);
    let mut similarity = with_line_penalty(similarity, left, right, options);
    if similarity < threshold {
        return 0.0;
    }

    if similarity > CAPPED_FROM {
        similarity = similarity.min(cap);
        let rewritten = rewritten_operations(left_script, right_script);
        if rewritten > 0 {
            similarity = similarity.min(substitution_cap(2 * rewritten));
        }
    }

    if similarity > SUBSTITUTION_CAP && similarity < 1.0 {
        let replaced = replacements(left_script, right_script, symbols, &options.costs);
        if replaced > 0 {
            let size = left_script.behavior_size().min(right_script.behavior_size()).max(1);
            let kept = 1.0 - 20.0 * replaced as f64 / size as f64;
            similarity = similarity.min(substitution_cap(2 * replaced).max(kept));
        }
    }

    if similarity >= 0.8 && reorders_dependent_statements(left_script, right_script) {
        similarity *= 0.85;
    }

    similarity
}

fn with_line_penalty(
    similarity: f64,
    left: &ComparableFunction,
    right: &ComparableFunction,
    options: &TSEDOptions,
) -> f64 {
    let avg_lines = f64::from(left.func.line_count() + right.func.line_count()) / 2.0;
    if !options.size_penalty || avg_lines >= 10.0 {
        return similarity;
    }
    let base_factor = (avg_lines / 10.0).max(0.1);
    let confidence = ((similarity - 0.6) / 0.32).clamp(0.0, 1.0);
    similarity * (base_factor + (1.0 - base_factor) * confidence)
}

fn behavior_cap(
    left: &ComparableFunction,
    left_view: &View,
    right: &ComparableFunction,
    right_view: &View,
) -> f64 {
    let difference = left_view.atoms().difference(right_view.atoms());
    let changed = difference.missing_in_left + difference.missing_in_right;
    let atoms = if difference.control > 0 {
        0.72
    } else if difference.missing_in_left > 0 && difference.missing_in_right > 0 {
        substitution_cap(changed)
    } else if changed >= 4 {
        0.85
    } else {
        1.0
    };
    if call_contract_differs(left, right) {
        atoms.min(0.72)
    } else {
        atoms
    }
}

fn call_contract_differs(left: &ComparableFunction, right: &ComparableFunction) -> bool {
    if left.func.is_generator != right.func.is_generator {
        return true;
    }
    if left.func.is_async == right.func.is_async {
        return false;
    }
    let sync_side = if left.func.is_async { right } else { left };
    !sync_side.yields_promise()
}

fn fragment_has_own_node(tree: &TreeNode, matches: &dyn Fn(&TreeNode) -> bool) -> bool {
    fn walk(node: &TreeNode, inside_fragment: bool, matches: &dyn Fn(&TreeNode) -> bool) -> bool {
        if inside_fragment && matches(node) {
            return true;
        }
        node.children.iter().any(|child| {
            if is_function_like_node(child.kind) {
                !inside_fragment && walk(child, true, matches)
            } else {
                walk(child, inside_fragment, matches)
            }
        })
    }
    walk(tree, false, matches)
}

fn fragment_awaits(tree: &TreeNode) -> bool {
    fragment_has_own_node(tree, &|node| {
        node.kind == "AwaitExpression" || node.label == "ForAwaitOfStatement"
    })
}

fn fragment_returns_promise(tree: &TreeNode) -> bool {
    fn is_promise_global(node: &TreeNode) -> bool {
        node.kind == "Identifier" && node.label == "Promise"
    }
    fn returns_promise(node: &TreeNode) -> bool {
        let Some(argument) = node.children.first() else {
            return false;
        };
        let Some(callee) = argument.children.first() else {
            return false;
        };
        match argument.kind {
            "NewExpression" => is_promise_global(callee),
            "CallExpression" => {
                callee.kind == "StaticMemberExpression"
                    && callee.children.first().is_some_and(|object| is_promise_global(object))
            }
            _ => false,
        }
    }
    fragment_has_own_node(tree, &|node| node.kind == "ReturnStatement" && returns_promise(node))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairScope {
    All,
    SameFileOnly,
    CrossFileOnly,
}

impl PairScope {
    #[must_use]
    pub fn includes(self, same_file: bool) -> bool {
        match self {
            PairScope::All => true,
            PairScope::SameFileOnly => same_file,
            PairScope::CrossFileOnly => !same_file,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FunctionSource<'a> {
    pub path: &'a str,
    pub source_text: &'a str,
    pub functions: &'a [FunctionDefinition],
}

#[derive(Debug, Clone)]
pub struct SimilarFunctionPair {
    pub left_file: usize,
    pub right_file: usize,
    pub result: SimilarityResult,
}

#[must_use]
pub fn find_similar_function_pairs(
    sources: &[FunctionSource],
    threshold: f64,
    options: &TSEDOptions,
    scope: PairScope,
) -> Vec<SimilarFunctionPair> {
    struct Candidate<'a> {
        file_index: usize,
        function: ComparableFunction<'a>,
    }

    let mut symbols = SymbolTable::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    for (file_index, source) in sources.iter().enumerate() {
        for func in source.functions {
            if func.has_ignore_directive {
                continue;
            }
            if options.min_tokens.is_none() && func.line_count() < options.min_lines {
                continue;
            }
            let Ok(function) =
                ComparableFunction::parse(source.path, func, source.source_text, &mut symbols)
            else {
                continue;
            };
            if let Some(min_tokens) = options.min_tokens {
                if !function.views().any(|view| view.token_count() >= min_tokens) {
                    continue;
                }
            }
            candidates.push(Candidate { file_index, function });
        }
    }

    let mut similar_pairs = Vec::new();
    for (i, left) in candidates.iter().enumerate() {
        for right in &candidates[i + 1..] {
            let same_file = left.file_index == right.file_index;
            if !scope.includes(same_file) {
                continue;
            }
            if same_file && left.function.func.is_parent_child_relationship(right.function.func) {
                continue;
            }

            let similarity =
                score_pair(&left.function, &right.function, &mut symbols, options, threshold);
            if similarity >= threshold {
                similar_pairs.push(SimilarFunctionPair {
                    left_file: left.file_index,
                    right_file: right.file_index,
                    result: SimilarityResult::new(
                        left.function.func.clone(),
                        right.function.func.clone(),
                        similarity,
                    ),
                });
            }
        }
    }

    similar_pairs.sort_by(|a, b| {
        b.result
            .impact
            .cmp(&a.result.impact)
            .then(b.result.similarity.total_cmp(&a.result.similarity))
    });

    similar_pairs
}

#[cfg(test)]
pub type SkippedFile = (String, String);

#[cfg(test)]
#[must_use]
pub fn find_similar_functions_in_files(
    files: &[(String, String)],
    threshold: f64,
    options: &TSEDOptions,
    scope: PairScope,
) -> (Vec<(String, SimilarityResult, String)>, Vec<SkippedFile>) {
    let mut skipped = Vec::new();
    let mut extracted: Vec<(usize, Vec<FunctionDefinition>)> = Vec::new();
    for (index, (path, source_text)) in files.iter().enumerate() {
        match extract_functions(path, source_text) {
            Ok(functions) => extracted.push((index, functions)),
            Err(error) => skipped.push((path.clone(), error)),
        }
    }
    let sources: Vec<FunctionSource> = extracted
        .iter()
        .map(|(index, functions)| FunctionSource {
            path: &files[*index].0,
            source_text: &files[*index].1,
            functions,
        })
        .collect();
    let pairs = find_similar_function_pairs(&sources, threshold, options, scope)
        .into_iter()
        .map(|pair| {
            (
                sources[pair.left_file].path.to_string(),
                pair.result,
                sources[pair.right_file].path.to_string(),
            )
        })
        .collect();
    (pairs, skipped)
}

#[cfg(test)]
pub fn find_similar_functions_in_file(
    filename: &str,
    source_text: &str,
    threshold: f64,
    options: &TSEDOptions,
) -> Result<Vec<SimilarityResult>, String> {
    let files = [(filename.to_string(), source_text.to_string())];
    let (pairs, skipped) =
        find_similar_functions_in_files(&files, threshold, options, PairScope::SameFileOnly);
    if let Some((_, error)) = skipped.into_iter().next() {
        return Err(error);
    }
    Ok(pairs.into_iter().map(|(_, result, _)| result).collect())
}

#[cfg(test)]
#[must_use]
pub fn find_similar_functions_across_files(
    files: &[(String, String)],
    threshold: f64,
    options: &TSEDOptions,
) -> Vec<(String, SimilarityResult, String)> {
    find_similar_functions_in_files(files, threshold, options, PairScope::CrossFileOnly).0
}

#[cfg(test)]
mod tests;
