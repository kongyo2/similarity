//! Function comparison: the score of one pair, and the pairwise scan.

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
    /// Lines a refactor could remove: the smaller function's line count.
    pub impact: u32,
}

impl SimilarityResult {
    #[must_use]
    pub fn new(func1: FunctionDefinition, func2: FunctionDefinition, similarity: f64) -> Self {
        let impact = func1.line_count().min(func2.line_count());
        SimilarityResult { func1, func2, similarity, impact }
    }
}

/// One canonical tree of a function, the same tree prepared for the
/// distance and the edit script, and its behavioral atoms. Each of those is
/// the same for every pair the function takes part in, so it is computed
/// once — the atoms the first time a pair gets far enough to need them.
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

    /// Number of nodes of the tree.
    fn size(&self) -> usize {
        self.script.prepared().len()
    }

    /// The size the token cutoff is measured on: the nodes of the tree.
    fn token_count(&self) -> u32 {
        u32::try_from(self.size()).unwrap_or(u32::MAX)
    }

    fn atoms(&self) -> &AtomSets {
        self.atoms.get_or_init(|| AtomSets::of(&self.tree))
    }
}

/// A function ready to be compared.
struct ComparableFunction<'a> {
    func: &'a FunctionDefinition,
    /// The canonical tree.
    view: View,
    /// The function with the loops that fill an array left as loops, when
    /// it has one (see [`crate::parser::CanonicalViews`]).
    with_loops: Option<View>,
    yields_promise: OnceCell<bool>,
}

impl<'a> ComparableFunction<'a> {
    /// Parse `func` for comparison with the other functions prepared by
    /// `symbols`.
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

    /// The views the function is compared in: its canonical tree, and
    /// the one that keeps its loops where it has one.
    fn views(&self) -> impl Iterator<Item = &View> {
        std::iter::once(&self.view).chain(&self.with_loops)
    }

    /// Whether the function visibly hands its callers a promise without
    /// being `async`: it declares `Promise<…>`/`PromiseLike<…>`, chains a
    /// promise the canonicalizer lowered to `await`, or returns
    /// `new Promise(…)` or a `Promise.*(…)` call.
    fn yields_promise(&self) -> bool {
        self.func.declares_promise_return
            || *self.yields_promise.get_or_init(|| {
                fragment_awaits(&self.view.tree) || fragment_returns_promise(&self.view.tree)
            })
    }
}

/// The parameters of `func`, their types in the canonical spelling.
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

/// The similarity of two functions, each parsed from its own source.
///
/// # Errors
///
/// Returns an error when either function cannot be parsed on its own.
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

/// The similarity of two functions prepared by `symbols`: that of their
/// canonical trees, or — where one of them fills an array in a loop — that
/// of the trees with such loops left as loops, when those are closer.
/// Either function may keep its loops next to the other one's calls: one
/// of two loops may be a call in the other function already, while its
/// other loop is none in this one.
fn score_pair(
    left: &ComparableFunction,
    right: &ComparableFunction,
    symbols: &mut SymbolTable,
    options: &TSEDOptions,
    threshold: f64,
) -> f64 {
    // A view below the token cutoff is not compared: the cutoff holds for
    // the trees that are scored, whichever view let the function in.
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

/// From which score on a difference in behavior caps it. What the trees put
/// below that is no twin of anything.
const CAPPED_FROM: f64 = 0.6;

/// Most that two functions score of which one does something in the place of
/// something else the other does.
const SUBSTITUTION_CAP: f64 = 0.75;

/// [`SUBSTITUTION_CAP`] for a pair that differs in `atoms` behavior-carrying
/// atoms, counted on both sides: the more they are, the lower.
#[allow(clippy::cast_precision_loss)]
fn substitution_cap(atoms: usize) -> f64 {
    (SUBSTITUTION_CAP - 0.03 * atoms.saturating_sub(2) as f64).max(0.55)
}

/// The similarity of one view of each of two functions.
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
    // Pre-filter by size ratio. The minimum edit distance is at least
    // `|size1 - size2| * min(delete_cost, insert_cost)` (one tree has to
    // consume the size gap via deletes or inserts at that per-op rate),
    // so the base TSED is bounded above by
    //   `1 - |size1 - size2| * min_op_cost / max_size`.
    // When `delete_cost = insert_cost = 1.0` (the only configuration the
    // WASM CLI ever sets and the documented default) this collapses to
    // `size_ratio`, which gives us a clean `size_ratio < threshold` gate.
    //
    // Direct callers can override `costs` though, and with
    // smaller per-op costs the bound is looser — pairs that the simple
    // `size_ratio` formula would discard might still legitimately clear
    // the threshold. Skip the prune entirely in that case rather than
    // attempt a more elaborate bound; the threshold-aware cutoff below
    // still keeps the worst case bounded.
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

    // Every layer below only ever lowers the score: each is a factor of at
    // most one or a cap. So a pair stays under the threshold when one of the
    // caps is…
    let cap = behavior_cap(left, left_view, right, right_view);
    if threshold > CAPPED_FROM && cap < threshold {
        return 0.0;
    }
    // …or when the trees are with all locals alike, which is as close as any
    // naming of the locals can bring them; the distance can give up at
    // exactly the threshold. (Where nodes come or go for free, two trees of
    // different size may be at no distance, and score less for it than at a
    // small one.)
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

    // Numbered by position, the locals of two functions that declare the
    // same ones line up. When they do not, they are named by what takes
    // whose place: what is another local by its number alone — because one
    // of the two copies declares one more before it — is the same local.
    //
    // Which of the two names what stands in the place of something else is
    // not always the one that is closer: a parameter list in another order
    // differs in every parameter, and in the one place that uses one of them
    // when they go by their places.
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
    // (Two readings, unless every local has kept its number.)
    if are_numbered_alike && named.prepared() != right_script.prepared() {
        similarity.max(score(right_script, symbols))
    } else {
        similarity
    }
}

/// The similarity of two functions whose locals of one number are the same
/// local. `cap` is the [`behavior_cap`] of the two.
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

    // The atoms are sets, and see a substitution only when a function loses
    // the last use of a name to one it did not have. The edit script says
    // what stands in the place of what: one of three calls of `read` that
    // calls `peek` instead, the arguments of a call the other way round,
    // `total` where `subtotal` was.
    //
    // One such place makes another function of ten lines and is a detail in
    // two hundred, so the cap goes up as the part of the function that is
    // replaced goes down: at one in a hundred it is 0.8.
    if similarity > SUBSTITUTION_CAP && similarity < 1.0 {
        let replaced = replacements(left_script, right_script, symbols, &options.costs);
        if replaced > 0 {
            let size = left_script.behavior_size().min(right_script.behavior_size()).max(1);
            let kept = 1.0 - 20.0 * replaced as f64 / size as f64;
            similarity = similarity.min(substitution_cap(2 * replaced).max(kept));
        }
    }

    // Statement-order factor: two bodies made of the same statements in a
    // different order share all their atoms and most of their tree. When
    // the reordered statements touch the same identifiers, order is
    // behavior (`total += fee; total *= rate;` vs the reverse) and the
    // pair gets a distinctness multiplier; independent statements (two
    // unrelated `const`s swapped) reorder freely and stay untouched.
    if similarity >= 0.8 && reorders_dependent_statements(left_script, right_script) {
        similarity *= 0.85;
    }

    similarity
}

/// The line-count size penalty for short functions, where it is enabled: a
/// second, coarser guard on top of the node-count penalty of the tree
/// similarity, to filter trivial lookalikes like `() => 0` vs `() => 1`.
///
/// The original formulation (`similarity *= avg_lines / 10.0` for functions
/// under 10 lines) was far too aggressive for rename-only duplicates: a
/// genuinely-duplicated 6-line helper with renamed identifiers would have
/// its real ~0.91 TSED reduced to 0.55 purely because it happened to be
/// short, hiding obvious duplication from the default 0.8 threshold. We
/// still want to discount pairs where the similarity signal is thin AND the
/// function is short, but we should not punish high-similarity matches on
/// short functions just for being short.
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
    // Confidence softener: scale the base short-function factor back toward
    // 1.0 as the raw similarity approaches 1.0. At sim >= 0.92 (essentially
    // identical bodies) we apply no further penalty; below 0.6 we apply the
    // full original short-function discount. The previous curve still pulled
    // identical 3-line functions down by ~30% because the confidence range
    // bottomed out at similarity 0.6 — but identical bodies already register
    // at the node-count layer's softened score (~0.85) so the avg_lines
    // multiplier should let those through.
    let base_factor = (avg_lines / 10.0).max(0.1);
    let confidence = ((similarity - 0.6) / 0.32).clamp(0.0, 1.0);
    similarity * (base_factor + (1.0 - base_factor) * confidence)
}

/// Most that two functions score for what they do, whatever they call their
/// locals and however alike they are otherwise. It applies to pairs above
/// [`CAPPED_FROM`].
///
/// *Behavioral atoms.* Alpha-renaming makes true rename clones exactly
/// equal, so a pair that is near-identical EXCEPT for a couple of
/// behavior-carrying atoms — a different callee (`sendEmail` vs `sendSms`),
/// a flipped operator (`*` vs `/`, `&&` vs `||`), a different builtin
/// (`find` vs `findLast`), a for-of turned for-in — is precisely the "twins
/// that do different things" false-positive shape. The direction of the
/// difference matters:
///
///   * SUBSTITUTIONS (each side has atoms the other lacks) rewrite
///     behavior and cap hard;
///   * one-sided ADDITIONS (one function is the other plus extra work,
///     e.g. an added logging line) are the classic copy-paste-and-extend
///     duplicate and stay reportable;
///   * any CONTROL-flow atom difference (loop kind, `break`, `continue`)
///     caps hard even one-sided — an added `break` changes what the loop
///     computes, unlike an added call.
///
/// Plain string/number/boolean literals are deliberately NOT atoms: twins
/// differing only in data constants are parameterizable duplicates (the
/// corpus's F-P02 precedent).
///
/// *Call contract.* An `async` function returns a promise and a generator
/// returns an iterator, so a plain twin with the same body is a different
/// contract for every caller (`getSymbol(): Promise<Symbol>` in an async API
/// vs `getSymbol(): Symbol` in its sync sibling). The one equivalence is a
/// sync function that chains the same promise — `return fetch(u).then((r)
/// => …)` vs `const r = await fetch(u); …` — and the canonicalizer has
/// already lowered that `.then` into the `await` the async twin spells, so
/// an awaiting sync side is not a contract change. The marker used to be one
/// relabelled node (or, for static methods and accessors, nothing at all),
/// which identical bodies easily outweighed.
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

/// Whether the two functions expose different call contracts: generator vs
/// plain, or `async` vs a sync function that cannot be shown to return a
/// promise (see [`ComparableFunction::yields_promise`]); without any such
/// evidence, nothing in the syntax says its callers get a promise.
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

/// Whether `matches` holds for a node of the comparison fragment's own
/// function — nodes inside nested functions belong to those functions,
/// not to the fragment.
fn fragment_has_own_node(tree: &TreeNode, matches: &dyn Fn(&TreeNode) -> bool) -> bool {
    fn walk(node: &TreeNode, inside_fragment: bool, matches: &dyn Fn(&TreeNode) -> bool) -> bool {
        if inside_fragment && matches(node) {
            return true;
        }
        node.children.iter().any(|child| {
            if is_function_like_node(child.kind) {
                // The first function-like node is the fragment itself;
                // any function inside it acts for its own sake.
                !inside_fragment && walk(child, true, matches)
            } else {
                walk(child, inside_fragment, matches)
            }
        })
    }
    walk(tree, false, matches)
}

/// Whether the fragment's own function body contains an `await` (or
/// `for await`).
fn fragment_awaits(tree: &TreeNode) -> bool {
    fragment_has_own_node(tree, &|node| {
        node.kind == "AwaitExpression" || node.label == "ForAwaitOfStatement"
    })
}

/// Whether one of the fragment's own `return`s yields `new Promise(…)` or
/// a `Promise.resolve(…)`-style call.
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

/// Pair-generation scope for [`find_similar_function_pairs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairScope {
    All,
    SameFileOnly,
    CrossFileOnly,
}

impl PairScope {
    /// Whether a pair of declarations from the same file (`true`) or from
    /// two files (`false`) is in scope.
    #[must_use]
    pub fn includes(self, same_file: bool) -> bool {
        match self {
            PairScope::All => true,
            PairScope::SameFileOnly => same_file,
            PairScope::CrossFileOnly => !same_file,
        }
    }
}

/// One source file and the functions extracted from it.
#[derive(Debug, Clone, Copy)]
pub struct FunctionSource<'a> {
    pub path: &'a str,
    pub source_text: &'a str,
    pub functions: &'a [FunctionDefinition],
}

/// A reported pair of functions, with the positions of their files in the
/// scanned slice.
#[derive(Debug, Clone)]
pub struct SimilarFunctionPair {
    pub left_file: usize,
    pub right_file: usize,
    pub result: SimilarityResult,
}

/// Similar-function scan across a set of files.
///
/// Every function is parsed for comparison exactly once, then a single
/// O(N²) pairwise loop runs over the pairs in `scope`. Functions under a
/// `similarity-ignore` directive, functions below the size gate
/// (`min_tokens` when set, `min_lines` otherwise) and functions that do not
/// parse on their own take no part.
///
/// Returns the pairs at or above `threshold`, ordered by impact
/// (descending), then similarity (descending).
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
            // The line gate needs no tree, so it runs before the parse —
            // parsing dominates the cost of preparing a function.
            if options.min_tokens.is_none() && func.line_count() < options.min_lines {
                continue;
            }
            let Ok(function) =
                ComparableFunction::parse(source.path, func, source.source_text, &mut symbols)
            else {
                continue;
            };
            // The token gate is measured on the trees that get compared,
            // so the gate and the score agree: a function is in when one
            // of its views is large enough, and only such views are
            // scored (see `score_pair`).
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
            // Nested-function containment is only meaningful within one
            // file — across files the span/line comparison is between
            // unrelated coordinate spaces and used to spuriously drop
            // pairs whose ranges happened to nest.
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

    // Sort by impact (descending), then by similarity (descending).
    similar_pairs.sort_by(|a, b| {
        b.result
            .impact
            .cmp(&a.result.impact)
            .then(b.result.similarity.total_cmp(&a.result.similarity))
    });

    similar_pairs
}

/// A file that could not be analyzed, with the reason.
#[cfg(test)]
pub type SkippedFile = (String, String);

/// [`find_similar_function_pairs`] over `(path, source text)` pairs: the
/// functions are extracted first, and the files that cannot be analyzed
/// are returned next to the pairs. Pairs carry their two file paths.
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

/// Find similar functions within one file.
///
/// # Errors
///
/// Returns an error when the file cannot be analyzed.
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

/// Find similar functions across files (cross-file pairs only; same-file
/// pairs are the domain of [`find_similar_functions_in_file`]). Files that
/// cannot be analyzed are skipped.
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
