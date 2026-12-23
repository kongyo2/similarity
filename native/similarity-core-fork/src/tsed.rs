#[cfg(test)]
use crate::tree::TreeNode;
use crate::tree_distance::{
    prepared_edit_distance, prepared_edit_distance_with_cutoff, EditCosts, PreparedTree,
    SymbolTable, DISTANCE_EXCEEDED,
};
#[cfg(test)]
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct TSEDOptions {
    pub costs: EditCosts,
    pub min_lines: u32,
    pub min_tokens: Option<u32>,
    pub size_penalty: bool,
}

impl Default for TSEDOptions {
    fn default() -> Self {
        TSEDOptions {
            costs: EditCosts { rename_cost: 0.3, delete_cost: 1.0, insert_cost: 1.0 },
            min_lines: 5,
            min_tokens: None,
            size_penalty: true,
        }
    }
}

#[cfg(test)]
#[must_use]
pub fn calculate_tsed(tree1: &Rc<TreeNode>, tree2: &Rc<TreeNode>, options: &TSEDOptions) -> f64 {
    let mut table = SymbolTable::new();
    let (prepared1, prepared2) = (table.prepare(tree1), table.prepare(tree2));
    prepared_tsed(&prepared1, &prepared2, &table, options)
}

#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn prepared_tsed(
    tree1: &PreparedTree,
    tree2: &PreparedTree,
    table: &SymbolTable,
    options: &TSEDOptions,
) -> f64 {
    let distance = prepared_edit_distance(tree1, tree2, table, &options.costs);
    finalize_tsed_similarity(distance, tree1.len() as f64, tree2.len() as f64, options)
}

#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn prepared_tsed_with_threshold(
    tree1: &PreparedTree,
    tree2: &PreparedTree,
    table: &SymbolTable,
    options: &TSEDOptions,
    threshold: f64,
) -> f64 {
    let size1 = tree1.len() as f64;
    let size2 = tree2.len() as f64;
    let max_size = size1.max(size2);
    if max_size == 0.0 {
        return 1.0;
    }
    let max_distance = (max_size * (1.0 - threshold) + 1e-9).max(0.0);

    let distance =
        prepared_edit_distance_with_cutoff(tree1, tree2, table, &options.costs, max_distance);
    if distance >= DISTANCE_EXCEEDED {
        return 0.0;
    }
    finalize_tsed_similarity(distance, size1, size2, options)
}

#[must_use]
#[allow(clippy::cast_precision_loss)]
fn finalize_tsed_similarity(distance: f64, size1: f64, size2: f64, options: &TSEDOptions) -> f64 {
    let max_size = size1.max(size2);
    let tsed_similarity = if max_size > 0.0 { (1.0 - distance / max_size).max(0.0) } else { 1.0 };

    let tsed_similarity = if distance == 0.0 && size1 != size2 {
        let size_ratio = size1.min(size2) / size1.max(size2);
        let size_diff = (size1 - size2).abs();
        if size_diff > 10.0 {
            tsed_similarity * 0.5
        } else if size_ratio < 0.95 || size_diff > 3.0 {
            tsed_similarity * size_ratio.powf(0.5)
        } else {
            tsed_similarity
        }
    } else {
        tsed_similarity
    };

    let mut similarity = tsed_similarity;
    let size_ratio = size1.min(size2) / size1.max(size2);
    let min_size = size1.min(size2);
    let normalized_distance = if max_size > 0.0 { distance / max_size } else { 0.0 };

    if options.size_penalty {
        if max_size < 8.0 && distance > 0.0 {
            similarity *= 0.55;
        } else if max_size < 16.0 && distance > 0.0 {
            let softener = (1.0 - normalized_distance * 8.0).clamp(0.0, 1.0);
            let effective = 0.92 + (1.0 - 0.92) * softener;
            similarity *= effective;
        }

        if distance > 0.0 {
            if min_size < 10.0 {
                let base_factor = (min_size / 10.0).powf(0.7).max(0.25);
                similarity *= base_factor;
                if normalized_distance > 0.04 {
                    similarity *= 0.6;
                }
            } else if min_size < 20.0 {
                let softener = (1.0 - normalized_distance * 4.0).clamp(0.0, 1.0);
                let base_factor = 0.92;
                let effective_factor = base_factor + (1.0 - base_factor) * softener;
                similarity *= effective_factor;
                if normalized_distance > 0.18 {
                    similarity *= 0.85;
                }
            } else if min_size < 30.0 {
                let softener = (1.0 - normalized_distance * 4.0).clamp(0.0, 1.0);
                let base_factor = 0.95;
                let effective_factor = base_factor + (1.0 - base_factor) * softener;
                similarity *= effective_factor;
                if normalized_distance > 0.13 {
                    similarity *= 0.88;
                }
            }
        } else if min_size < 8.0 {
            let base_factor = ((min_size + 4.0) / 12.0).clamp(0.7, 0.95);
            similarity *= base_factor;
        }

        if normalized_distance > 0.16 {
            let excess = normalized_distance - 0.16;
            let penalty_factor = (1.0 - excess * 4.0).max(0.3);
            similarity *= penalty_factor;
        }

        if size_ratio < 0.5 {
            similarity *= size_ratio.powf(0.5);
        }
    }

    similarity
}

#[cfg(test)]
pub fn calculate_tsed_from_code(
    code1: &str,
    code2: &str,
    filename1: &str,
    filename2: &str,
    options: &TSEDOptions,
) -> Result<f64, String> {
    use crate::parser::parse_and_convert_to_tree;

    let tree1 = parse_and_convert_to_tree(filename1, code1)?;
    let tree2 = parse_and_convert_to_tree(filename2, code2)?;

    Ok(calculate_tsed(&tree1, &tree2, options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_identical_code() {
        let code = "function add(a: number, b: number) { return a + b; }";
        let options = TSEDOptions { size_penalty: false, ..Default::default() };

        let similarity =
            calculate_tsed_from_code(code, code, "test1.ts", "test2.ts", &options).unwrap();
        assert!((similarity - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_renamed_function() {
        let code1 = "function add(a: number, b: number) { return a + b; }";
        let code2 = "function sum(x: number, y: number) { return x + y; }";
        let options = TSEDOptions { size_penalty: false, ..Default::default() };

        let similarity =
            calculate_tsed_from_code(code1, code2, "test1.ts", "test2.ts", &options).unwrap();
        assert!(similarity > 0.8);
    }

    #[test]
    fn test_different_structure() {
        let code1 = "function test() { return 1; }";
        let code2 = "class Test { method() { return 1; } }";
        let options = TSEDOptions::default();

        let similarity =
            calculate_tsed_from_code(code1, code2, "test1.ts", "test2.ts", &options).unwrap();
        assert!(similarity < 0.7);
    }
}
