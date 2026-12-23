use std::collections::{BTreeMap, HashMap};

use oxc_allocator::Allocator;

use crate::assignment::best_assignment;
use crate::module_scope::unqualified_name;
use crate::text::levenshtein_similarity;
use crate::type_extractor::{TypeDefinition, TypeKind};
use crate::type_syntax::{TypeTraits, TypeTrees};

#[derive(Debug, Clone)]
pub struct NormalizedType {
    pub members: BTreeMap<String, NormalizedMember>,
    pub original_name: String,
    pub kind: TypeKind,
    pub extends: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NormalizedMember {
    pub spelling: String,
    pub optional: bool,
    pub(crate) traits: TypeTraits,
}

pub fn normalize_type(type_def: &TypeDefinition) -> NormalizedType {
    let members = type_def
        .properties
        .iter()
        .map(|property| {
            let member = NormalizedMember {
                spelling: property.type_annotation.clone(),
                optional: property.optional,
                traits: TypeTraits::of(&property.type_annotation),
            };
            (property.name.clone(), member)
        })
        .collect();

    let mut extends = type_def.extends.clone();
    extends.sort();
    extends.dedup();

    NormalizedType {
        members,
        original_name: unqualified_name(&type_def.name).to_string(),
        kind: type_def.kind,
        extends,
    }
}

pub fn calculate_property_similarity(prop1: &str, prop2: &str) -> f64 {
    if prop1 == prop2 {
        return 1.0;
    }

    let normalized1 = prop1.to_lowercase();
    let normalized2 = prop2.to_lowercase();
    let normalized1 = normalized1.trim();
    let normalized2 = normalized2.trim();

    if normalized1 == normalized2 {
        return 0.95;
    }

    levenshtein_similarity(normalized1, normalized2)
}

pub(crate) struct Similarities<'a> {
    trees: TypeTrees<'a>,
    types: HashMap<(&'a str, &'a str), f64>,
    names: HashMap<(&'a str, &'a str), f64>,
}

impl<'a> Similarities<'a> {
    pub(crate) fn new(arena: &'a Allocator) -> Self {
        Self { trees: TypeTrees::new(arena), types: HashMap::new(), names: HashMap::new() }
    }

    pub(crate) fn of_types(&mut self, type1: &'a str, type2: &'a str) -> f64 {
        if type1 == type2 {
            return 1.0;
        }
        *self.types.entry((type1, type2)).or_insert_with(|| self.trees.similarity(type1, type2))
    }

    pub(crate) fn of_names(&mut self, name1: &'a str, name2: &'a str) -> f64 {
        if name1 == name2 {
            return 1.0;
        }
        *self
            .names
            .entry((name1, name2))
            .or_insert_with(|| calculate_property_similarity(name1, name2))
    }
}

#[derive(Debug, Clone)]
pub struct PropertyMatch {
    pub prop1: String,
    pub prop2: String,
    pub name_similarity: f64,
    pub overall_similarity: f64,
}

const NAME_TIE_BREAK: f64 = 1e-4;

pub(crate) fn find_property_matches<'a>(
    type1: &'a NormalizedType,
    type2: &'a NormalizedType,
    similarities: &mut Similarities<'a>,
) -> Vec<PropertyMatch> {
    let optionality_factor = |member1: &NormalizedMember, member2: &NormalizedMember| -> f64 {
        if member1.optional == member2.optional {
            1.0
        } else {
            0.5
        }
    };

    let mut matches = Vec::new();
    for (name, member1) in &type1.members {
        if let Some(member2) = type2.members.get(name) {
            let type_similarity = similarities.of_types(&member1.spelling, &member2.spelling);
            matches.push(PropertyMatch {
                prop1: name.clone(),
                prop2: name.clone(),
                name_similarity: 1.0,
                overall_similarity: type_similarity * optionality_factor(member1, member2),
            });
        }
    }

    let smaller_member_count = type1.members.len().min(type2.members.len());
    #[allow(clippy::cast_precision_loss)]
    let rename_confidence = ((smaller_member_count as f64 - 1.0) / 2.0).clamp(0.0, 1.0);
    if rename_confidence > 0.0 {
        let leftovers1 = renameable_members(type1, type2);
        let leftovers2 = renameable_members(type2, type1);
        let quality = |member1: &NormalizedMember, member2: &NormalizedMember| {
            if member1.spelling == member2.spelling {
                0.95 * optionality_factor(member1, member2) * rename_confidence
            } else {
                0.0
            }
        };
        let name_similarities: Vec<Vec<f64>> = leftovers1
            .iter()
            .map(|(name1, _)| {
                leftovers2.iter().map(|(name2, _)| similarities.of_names(name1, name2)).collect()
            })
            .collect();
        let pairs =
            best_assignment(leftovers1.len(), leftovers2.len(), |left, right| {
                match quality(leftovers1[left].1, leftovers2[right].1) {
                    quality if quality > 0.0 => {
                        quality + NAME_TIE_BREAK * name_similarities[left][right]
                    }
                    _ => 0.0,
                }
            });
        for (left, right) in pairs {
            let ((prop1, member1), (prop2, member2)) = (leftovers1[left], leftovers2[right]);
            matches.push(PropertyMatch {
                prop1: prop1.clone(),
                prop2: prop2.clone(),
                name_similarity: name_similarities[left][right],
                overall_similarity: quality(member1, member2),
            });
        }
    }
    matches
}

pub(crate) fn is_given_name(name: &str) -> bool {
    name.starts_with('<') || name.starts_with("[index: ")
}

fn renameable_members<'t>(
    of: &'t NormalizedType,
    other: &NormalizedType,
) -> Vec<(&'t String, &'t NormalizedMember)> {
    of.members
        .iter()
        .filter(|(name, member)| {
            !other.members.contains_key(*name)
                && !name.starts_with('[')
                && !is_given_name(name)
                && !matches!(member.spelling.as_str(), "any" | "unknown" | "never")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::type_extractor::{PropertyDefinition, TypeDefinition, TypeKind};

    fn create_test_type(name: &str, properties: Vec<(&str, &str, bool)>) -> TypeDefinition {
        TypeDefinition {
            name: name.to_string(),
            kind: TypeKind::Interface,
            properties: properties
                .into_iter()
                .map(|(name, type_annotation, optional)| PropertyDefinition {
                    name: name.to_string(),
                    type_annotation: type_annotation.to_string(),
                    optional,
                })
                .collect(),
            extends: Vec::new(),
            start_line: 1,
            end_line: 10,
            file_path: "test.ts".to_string(),
            has_ignore_directive: false,
        }
    }

    fn matches_of(type1: &TypeDefinition, type2: &TypeDefinition) -> Vec<PropertyMatch> {
        let (type1, type2) = (normalize_type(type1), normalize_type(type2));
        let arena = Allocator::default();
        find_property_matches(&type1, &type2, &mut Similarities::new(&arena))
    }

    #[test]
    fn test_normalize_type() {
        let mut type_def = create_test_type(
            "Models.User",
            vec![
                ("id", "string", false),
                ("name", "string", false),
                ("age", "number", true),
                ("email", "string", false),
            ],
        );
        type_def.extends = ["Tagged", "Base", "Tagged"].map(str::to_string).to_vec();

        let normalized = normalize_type(&type_def);

        assert_eq!(normalized.original_name, "User");
        assert_eq!(normalized.extends, ["Base", "Tagged"]);
        let names: Vec<&str> = normalized.members.keys().map(String::as_str).collect();
        assert_eq!(names, ["age", "email", "id", "name"]);
        assert!(normalized.members.iter().all(|(name, m)| m.optional == (name == "age")));
    }

    #[test]
    fn test_calculate_property_similarity() {
        assert_eq!(calculate_property_similarity("name", "name"), 1.0);
        assert_eq!(calculate_property_similarity("name", "Name"), 0.95);
        assert!(calculate_property_similarity("name", "fullName") > 0.0);
        assert!(calculate_property_similarity("name", "fullName") < 1.0);
    }

    #[test]
    fn index_signatures_never_pair_with_concrete_properties() {
        let with_flags = |name: &str| {
            create_test_type(
                "Flags",
                vec![
                    (name, "boolean", false),
                    ("owner", "string", false),
                    ("size", "number", false),
                ],
            )
        };
        let matches = matches_of(&with_flags("[index: string]"), &with_flags("enabled"));
        assert_eq!(matches.len(), 2, "index signature must not match a concrete property");

        let matches = matches_of(&with_flags("[index: string]"), &with_flags("[index: string]"));
        assert_eq!(matches.len(), 3);

        let matches = matches_of(&with_flags("[index: string]"), &with_flags("[index: number]"));
        assert_eq!(matches.len(), 2, "string-keyed and number-keyed signatures must not pair");
    }

    #[test]
    fn rename_matches_need_shape_evidence() {
        let start = create_test_type("LSServerStart", vec![("version", "string", false)]);
        let error =
            create_test_type("LSConnectionError", vec![("resultingAction", "string", false)]);
        let matches = matches_of(&start, &error);
        assert!(matches.is_empty(), "a single renamed property must not pair: {matches:?}");

        let package = create_test_type(
            "PackageInfo",
            vec![("name", "string", false), ("version", "string", false)],
        );
        let marker = create_test_type(
            "KindMarkerInfo",
            vec![("name", "string", false), ("value", "string", false)],
        );
        let matches = matches_of(&package, &marker);
        let renamed =
            matches.iter().find(|m| m.prop1 == "version").expect("version pairs with value");
        assert!(
            (renamed.overall_similarity - 0.475).abs() < 1e-9,
            "got {}",
            renamed.overall_similarity
        );

        let address = create_test_type(
            "ShippingAddress",
            vec![("street", "string", false), ("city", "string", false), ("zip", "string", false)],
        );
        let location = create_test_type(
            "MailingLocation",
            vec![("line", "string", false), ("town", "string", false), ("postal", "string", false)],
        );
        let matches = matches_of(&address, &location);
        assert_eq!(matches.len(), 3);
        assert!(matches.iter().all(|m| (m.overall_similarity - 0.95).abs() < 1e-9));
    }

    #[test]
    fn renamed_members_are_matched_as_a_whole() {
        let first = create_test_type(
            "First",
            vec![
                ("count", "number", false),
                ("names", "string", false),
                ("titled", "string", true),
            ],
        );
        let second = create_test_type(
            "Second",
            vec![("count", "number", false), ("name", "string", true), ("label", "string", false)],
        );
        for (left, right) in [(&first, &second), (&second, &first)] {
            let matches = matches_of(left, right);
            assert_eq!(matches.len(), 3);
            let worst = matches.iter().map(|m| m.overall_similarity).fold(1.0, f64::min);
            assert!((worst - 0.95).abs() < 1e-9, "{matches:?}");
        }
        let one = create_test_type(
            "One",
            vec![("userId", "string", false), ("orderId", "string", false), ("at", "Date", false)],
        );
        let other = create_test_type(
            "Other",
            vec![("orderID", "string", false), ("userID", "string", false), ("at", "Date", false)],
        );
        let matches = matches_of(&one, &other);
        assert!(matches.iter().all(|m| m.prop1.eq_ignore_ascii_case(&m.prop2)), "{matches:?}");
    }

    #[test]
    fn any_typed_markers_never_pair_by_rename() {
        let expression = create_test_type(
            "ExpressionBase",
            vec![
                ("_expressionBrand", "any", false),
                ("pos", "number", false),
                ("end", "number", false),
            ],
        );
        let statement = create_test_type(
            "StatementBase",
            vec![
                ("_statementBrand", "any", false),
                ("pos", "number", false),
                ("end", "number", false),
            ],
        );
        let matches = matches_of(&expression, &statement);
        assert_eq!(matches.len(), 2, "only the exact-name members pair: {matches:?}");
    }
}
