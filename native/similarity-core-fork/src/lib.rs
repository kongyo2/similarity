//! TypeScript-only similarity core (fork of `similarity-core`).
//!
//! The module set is intentionally small — exactly the pipeline the WASM
//! entry point (`similarity-core-ts`) drives:
//!
//! * `source` — parsing, line lookup, and the nesting guard
//! * `declarations` — every declaration of a file from one parse and one
//!   walk
//! * `parser`/`tree` — oxc AST → canonicalized `TreeNode` conversion,
//!   including alpha-renaming and refactor-equivalence lowering
//! * `tree_distance`/`tsed` — tree distance and the TSED similarity score
//! * `edit_script` — which local of a function is which of another one, and
//!   what stands in the place of what
//! * `function_extractor`/`function_comparator` — what a function is, the
//!   score of a pair, and the pairwise scan
//! * `type_syntax`/`typeof_values` — one spelling per type, and how alike
//!   two types are
//! * `type_extractor`/`type_normalizer`/`type_comparator` — type mode
//! * `class_extractor`/`class_comparator` — class mode
//! * `assignment` — one-to-one matching of members and of locals
//! * `subtree_fingerprint`/`overlap_detector` — overlap mode

mod assignment;
mod class_comparator;
mod class_extractor;
mod contract;
mod declarations;
mod edit_script;
mod function_atoms;
mod function_comparator;
mod function_extractor;
mod function_fragment;
mod ignore_directive;
mod module_scope;
mod overlap_detector;
mod parser;
mod signature;
mod source;
mod subtree_fingerprint;
mod text;
mod tree;
mod tree_distance;
mod tsed;
mod type_comparator;
mod type_extractor;
mod type_normalizer;
mod type_syntax;
mod typeof_values;

// What the entry point uses, and nothing else: with the modules private,
// the compiler reports a function nothing reaches as dead code.
pub use class_comparator::find_similar_classes;
pub use class_extractor::ClassDefinition;
pub use declarations::{extract_declarations, DeclarationKinds, FileDeclarations};
pub use function_comparator::{find_similar_function_pairs, FunctionSource, PairScope};
pub use function_extractor::FunctionDefinition;
pub use overlap_detector::find_overlaps;
pub use source::check_source;
pub use subtree_fingerprint::OverlapOptions;
pub use tsed::TSEDOptions;
pub use type_comparator::{find_similar_types, TypeComparisonOptions};
pub use type_extractor::{TypeDefinition, TypeKind};
