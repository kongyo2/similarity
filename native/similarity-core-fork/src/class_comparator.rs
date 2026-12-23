use std::collections::{BTreeMap, HashMap, HashSet};

use oxc_allocator::Allocator;

use crate::assignment::best_assignment;
use crate::class_extractor::{ClassDefinition, ClassMethod, ClassProperty};
use crate::module_scope::unqualified_name;
use crate::text::levenshtein_similarity;
use crate::type_normalizer::Similarities;
use crate::type_syntax::without_class_names;

#[derive(Debug, Clone)]
pub struct NormalizedClass {
    pub name: String,
    pub properties: BTreeMap<String, NormalizedProperty>,
    pub methods: BTreeMap<String, NormalizedMethod>,
    pub constructor_wiring: Vec<(String, String)>,
    pub extends: Option<String>,
    pub implements: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NormalizedProperty {
    pub property: ClassProperty,
    rename_tolerant_type: String,
}

#[derive(Debug, Clone)]
pub struct NormalizedMethod {
    pub method: ClassMethod,
    rename_tolerant_signature: String,
}

#[derive(Debug, Clone)]
pub struct ClassComparisonResult {
    pub similarity: f64,
    pub structural_similarity: f64,
    pub naming_similarity: f64,
}

#[derive(Debug, Clone)]
pub struct SimilarClassPair {
    pub class1: ClassDefinition,
    pub class2: ClassDefinition,
    pub result: ClassComparisonResult,
}

fn member_key(name: &str, is_static: bool) -> String {
    if is_static {
        format!("static {name}")
    } else {
        name.to_string()
    }
}

fn opposite_surface_key(key: &str) -> String {
    match key.strip_prefix("static ") {
        Some(name) => name.to_string(),
        None => format!("static {key}"),
    }
}

#[must_use]
pub fn normalize_class(class: &ClassDefinition) -> NormalizedClass {
    let properties = class
        .properties
        .iter()
        .map(|property| {
            (
                member_key(&property.name, property.is_static),
                NormalizedProperty {
                    rename_tolerant_type: without_class_names(&property.type_annotation),
                    property: property.clone(),
                },
            )
        })
        .collect();

    let methods = class
        .methods
        .iter()
        .map(|method| {
            (
                member_key(&method.name, method.is_static),
                NormalizedMethod {
                    rename_tolerant_signature: without_class_names(&method.signature),
                    method: method.clone(),
                },
            )
        })
        .collect();

    let mut implements = class.implements.clone();
    implements.sort();
    implements.dedup();

    NormalizedClass {
        name: class.name.clone(),
        properties,
        methods,
        constructor_wiring: class.constructor_wiring.clone(),
        extends: class.extends.clone(),
        implements,
    }
}

#[cfg(test)]
#[must_use]
pub fn compare_classes(
    class1: &ClassDefinition,
    class2: &ClassDefinition,
) -> ClassComparisonResult {
    let (class1, class2) = (normalize_class(class1), normalize_class(class2));
    let arena = Allocator::default();
    compare_normalized_classes(&class1, &class2, &mut Similarities::new(&arena))
}

fn compare_normalized_classes<'a>(
    class1: &'a NormalizedClass,
    class2: &'a NormalizedClass,
    similarities: &mut Similarities<'a>,
) -> ClassComparisonResult {
    let naming_similarity =
        calculate_name_similarity(unqualified_name(&class1.name), unqualified_name(&class2.name));

    let structural_similarity = calculate_structural_similarity(class1, class2, similarities);

    let similarity = 0.15 * naming_similarity + 0.85 * structural_similarity;

    ClassComparisonResult { similarity, structural_similarity, naming_similarity }
}

fn calculate_name_similarity(name1: &str, name2: &str) -> f64 {
    if name1 == name2 {
        return 1.0;
    }
    levenshtein_similarity(name1, name2)
}

type Member<'a> = (bool, &'a str);

impl ClassProperty {
    fn member(&self) -> Member<'_> {
        (self.is_static, &self.name)
    }
}

impl ClassMethod {
    fn member(&self) -> Member<'_> {
        (self.is_static, &self.name)
    }
}

#[derive(Default)]
struct MemberPairing<'a> {
    own1: HashSet<Member<'a>>,
    own2: HashSet<Member<'a>>,
    pairs: HashSet<(Member<'a>, Member<'a>)>,
    paired1: HashSet<Member<'a>>,
    paired2: HashSet<Member<'a>>,
}

impl<'a> MemberPairing<'a> {
    fn between(class1: &'a NormalizedClass, class2: &'a NormalizedClass) -> Self {
        let own = |class: &'a NormalizedClass| {
            let fields = class.properties.values().map(|field| field.property.member());
            let methods = class.methods.values().map(|method| method.method.member());
            fields.chain(methods).collect()
        };
        Self { own1: own(class1), own2: own(class2), ..Self::default() }
    }

    fn pair(&mut self, member1: Member<'a>, member2: Member<'a>) {
        self.pairs.insert((member1, member2));
        self.paired1.insert(member1);
        self.paired2.insert(member2);
    }

    fn allows(&self, member1: Member, member2: Member) -> bool {
        match (self.own1.contains(&member1), self.own2.contains(&member2)) {
            (true, true) => {
                self.pairs.contains(&(member1, member2))
                    || !(self.paired1.contains(&member1) || self.paired2.contains(&member2))
            }
            (false, false) => member1 == member2,
            _ => false,
        }
    }
}

fn is_same_body(method1: &ClassMethod, method2: &ClassMethod, pairing: &MemberPairing) -> bool {
    matches!(
        (&method1.body, &method2.body),
        (Some(body1), Some(body2))
            if body1.fingerprint == body2.fingerprint
                && body1
                    .this_members
                    .iter()
                    .zip(&body2.this_members)
                    .all(|(member1, member2)| {
                        pairing.allows((method1.is_static, member1), (method2.is_static, member2))
                    })
    )
}

fn method_agreement_factor(
    method1: &ClassMethod,
    method2: &ClassMethod,
    pairing: &MemberPairing,
) -> f64 {
    let mut factor = 1.0;
    if method1.body.is_some() && method2.body.is_some() && !is_same_body(method1, method2, pairing)
    {
        factor *= 0.55;
    }
    if method1.is_static != method2.is_static {
        factor *= 0.4;
    }
    if method1.kind != method2.kind {
        factor *= 0.5;
    }
    if method1.is_optional != method2.is_optional {
        factor *= 0.5;
    }
    factor
}

fn method_credit(
    similarity: f64,
    normalized1: &NormalizedMethod,
    normalized2: &NormalizedMethod,
    pairing: &MemberPairing,
) -> f64 {
    2.0 * similarity * method_agreement_factor(&normalized1.method, &normalized2.method, pairing)
}

fn property_modifier_factor(prop1: &ClassProperty, prop2: &ClassProperty) -> f64 {
    let mut factor = 1.0;
    if prop1.is_static != prop2.is_static {
        factor *= 0.4;
    }
    if prop1.is_optional != prop2.is_optional {
        factor *= 0.5;
    }
    factor
}

struct KeyedMembers<'a, T> {
    pairs: Vec<(&'a T, &'a T)>,
    leftovers1: Vec<&'a T>,
    leftovers2: Vec<&'a T>,
}

impl<'a, T> KeyedMembers<'a, T> {
    fn of(members1: &'a BTreeMap<String, T>, members2: &'a BTreeMap<String, T>) -> Self {
        let mut matched2: HashSet<&str> = HashSet::new();
        let mut pairs = Vec::new();
        let mut unmatched1 = Vec::new();
        for (key, member1) in members1 {
            if let Some((key2, member2)) = members2.get_key_value(key) {
                matched2.insert(key2);
                pairs.push((member1, member2));
            } else {
                unmatched1.push((key, member1));
            }
        }
        let mut leftovers1 = Vec::new();
        for (key, member1) in unmatched1 {
            match members2.get_key_value(&opposite_surface_key(key)) {
                Some((key2, member2)) if matched2.insert(key2) => pairs.push((member1, member2)),
                _ => leftovers1.push(member1),
            }
        }
        let leftovers2 = members2
            .iter()
            .filter(|(key, _)| !matched2.contains(key.as_str()))
            .map(|(_, member)| member)
            .collect();
        Self { pairs, leftovers1, leftovers2 }
    }
}

fn wiring_mismatches(
    wiring1: &[(String, String)],
    wiring2: &[(String, String)],
    field_pairing: &HashMap<&str, &str>,
) -> usize {
    let targets = |wiring: &[(String, String)]| -> HashMap<String, Vec<String>> {
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for (parameter, target) in wiring {
            map.entry(parameter.clone()).or_default().push(target.clone());
        }
        for list in map.values_mut() {
            list.sort();
        }
        map
    };
    let targets1 = targets(wiring1);
    let targets2 = targets(wiring2);
    targets1
        .iter()
        .filter(|(parameter, list1)| {
            let Some(list2) = targets2.get(*parameter) else {
                return false;
            };
            let mut translated: Vec<String> = list1
                .iter()
                .map(|target| {
                    field_pairing.get(target.as_str()).map_or(target.as_str(), |field| field)
                })
                .map(str::to_string)
                .collect();
            translated.sort();
            translated != *list2
        })
        .count()
}

#[derive(Clone, Copy)]
struct SharedUses {
    wired: usize,
    used: usize,
}

impl SharedUses {
    fn of(
        (field1, field2): (&ClassProperty, &ClassProperty),
        (class1, class2): (&NormalizedClass, &NormalizedClass),
        methods: &[(&NormalizedMethod, &NormalizedMethod)],
    ) -> Self {
        let filled_from = |class: &NormalizedClass, field: &ClassProperty| -> HashSet<String> {
            let wiring = class
                .constructor_wiring
                .iter()
                .filter(|(_, target)| !field.is_static && *target == field.name);
            wiring.map(|(parameter, _)| parameter.clone()).collect()
        };
        let wired = filled_from(class1, field1).intersection(&filled_from(class2, field2)).count();
        let used = methods
            .iter()
            .filter(|(method1, method2)| match (&method1.method.body, &method2.method.body) {
                (Some(body1), Some(body2)) if body1.fingerprint == body2.fingerprint => {
                    let mut members = body1.this_members.iter().zip(&body2.this_members);
                    members.any(|(member1, member2)| {
                        (method1.method.is_static, member1.as_str()) == field1.member()
                            && (method2.method.is_static, member2.as_str()) == field2.member()
                    })
                }
                _ => false,
            })
            .count();
        Self { wired, used }
    }
}

fn renamed_field_similarity(prop1: &ClassProperty, prop2: &ClassProperty) -> Option<f64> {
    (prop1.type_annotation == prop2.type_annotation
        && prop1.is_static == prop2.is_static
        && prop1.is_optional == prop2.is_optional)
        .then(|| 0.8 + 0.2 * calculate_name_similarity(&prop1.name, &prop2.name))
}

fn renamed_method_similarity<'a>(
    normalized1: &'a NormalizedMethod,
    normalized2: &'a NormalizedMethod,
    pairing: &MemberPairing,
    similarities: &mut Similarities<'a>,
) -> Option<f64> {
    let (method1, method2) = (&normalized1.method, &normalized2.method);
    let (shape1, shape2) =
        (&normalized1.rename_tolerant_signature, &normalized2.rename_tolerant_signature);
    let signatures = if method1.signature == method2.signature
        && method1.parameter_names == method2.parameter_names
    {
        1.0
    } else if shape1 == shape2 {
        0.85
    } else {
        0.4 + 0.4 * similarities.of_types(shape1, shape2)
    };
    let names = calculate_name_similarity(&method1.name, &method2.name);
    let mut similarity = 0.6 * signatures + 0.4 * names;
    if signatures >= 0.85 && is_same_body(method1, method2, pairing) {
        similarity = similarity.max(0.95);
    }
    (similarity >= 0.65).then_some(similarity)
}

#[allow(clippy::cast_precision_loss)]
fn calculate_structural_similarity<'a>(
    class1: &'a NormalizedClass,
    class2: &'a NormalizedClass,
    similarities: &mut Similarities<'a>,
) -> f64 {
    let mut field_pairing: HashMap<&str, &str> = HashMap::new();
    let mut pairing = MemberPairing::between(class1, class2);

    let mut property_score = 0.0;
    let properties = KeyedMembers::of(&class1.properties, &class2.properties);
    for (normalized1, normalized2) in &properties.pairs {
        let (prop1, prop2) = (&normalized1.property, &normalized2.property);
        let types_agree = normalized1.rename_tolerant_type == normalized2.rename_tolerant_type;
        let credit = if types_agree { 2.0 } else { 1.4 };
        property_score += credit * property_modifier_factor(prop1, prop2);
        pairing.pair(prop1.member(), prop2.member());
        if !prop1.is_static && !prop2.is_static {
            field_pairing.insert(&prop1.name, &prop2.name);
        }
    }
    let methods = KeyedMembers::of(&class1.methods, &class2.methods);
    for (normalized1, normalized2) in &methods.pairs {
        pairing.pair(normalized1.method.member(), normalized2.method.member());
    }

    let uses: Vec<Vec<SharedUses>> = properties
        .leftovers1
        .iter()
        .map(|field1| {
            let fields2 = properties.leftovers2.iter();
            fields2
                .map(|field2| {
                    let fields = (&field1.property, &field2.property);
                    SharedUses::of(fields, (class1, class2), &methods.pairs)
                })
                .collect()
        })
        .collect();
    let pairs =
        best_assignment(properties.leftovers1.len(), properties.leftovers2.len(), |left, right| {
            let prop1 = &properties.leftovers1[left].property;
            let prop2 = &properties.leftovers2[right].property;
            let SharedUses { wired, used } = uses[left][right];
            renamed_field_similarity(prop1, prop2)
                .map_or(0.0, |similarity| similarity + (wired + used) as f64)
        });
    for (left, right) in pairs {
        let prop1 = &properties.leftovers1[left].property;
        let prop2 = &properties.leftovers2[right].property;
        let similarity = renamed_field_similarity(prop1, prop2).unwrap_or_default();
        let shown = if uses[left][right].used > 0 { 0.95 } else { 0.0 };
        property_score += 2.0 * similarity.max(shown);
        pairing.pair(prop1.member(), prop2.member());
        if !prop1.is_static && !prop2.is_static {
            field_pairing.insert(&prop1.name, &prop2.name);
        }
    }

    let alike: Vec<Vec<Option<f64>>> = methods
        .leftovers1
        .iter()
        .map(|left| {
            let rights = methods.leftovers2.iter();
            rights
                .map(|right| renamed_method_similarity(left, right, &pairing, similarities))
                .collect()
        })
        .collect();
    let renamed =
        best_assignment(methods.leftovers1.len(), methods.leftovers2.len(), |left, right| {
            let (method1, method2) = (methods.leftovers1[left], methods.leftovers2[right]);
            alike[left][right]
                .map_or(0.0, |similarity| method_credit(similarity, method1, method2, &pairing))
        });
    for &(left, right) in &renamed {
        let (method1, method2) =
            (&methods.leftovers1[left].method, &methods.leftovers2[right].method);
        pairing.pair(method1.member(), method2.member());
    }

    let mut method_score = 0.0;
    for (left, right) in &methods.pairs {
        let agree = left.rename_tolerant_signature == right.rename_tolerant_signature;
        method_score += method_credit(if agree { 1.0 } else { 0.7 }, left, right, &pairing);
    }
    for (left, right) in renamed {
        let similarity = alike[left][right].unwrap_or_default();
        let (method1, method2) = (methods.leftovers1[left], methods.leftovers2[right]);
        method_score += method_credit(similarity, method1, method2, &pairing);
    }

    let unmatched_implements =
        class1.implements.iter().filter(|name| !class2.implements.contains(name)).count()
            + class2.implements.iter().filter(|name| !class1.implements.contains(name)).count();

    let miswired =
        wiring_mismatches(&class1.constructor_wiring, &class2.constructor_wiring, &field_pairing);

    let member_count = (class1.properties.len()
        + class2.properties.len()
        + class1.methods.len()
        + class2.methods.len()) as f64;
    let total_elements = member_count + unmatched_implements as f64 + 2.0 * miswired as f64;
    let matched_elements = property_score + method_score;

    if total_elements > 0.0 {
        let mut ratio = (matched_elements / total_elements).min(1.0);
        if member_count <= 2.0 {
            ratio = ratio.min(0.85);
        }
        if class1.extends != class2.extends {
            ratio *= 0.7;
        }
        ratio
    } else {
        if class1.extends == class2.extends && class1.implements == class2.implements {
            0.85
        } else {
            0.3
        }
    }
}

#[must_use]
pub fn find_similar_classes(classes: &[ClassDefinition], threshold: f64) -> Vec<SimilarClassPair> {
    let candidates: Vec<(&ClassDefinition, NormalizedClass)> = classes
        .iter()
        .filter(|class| !class.has_ignore_directive)
        .map(|class| (class, normalize_class(class)))
        .collect();

    let arena = Allocator::default();
    let mut similarities = Similarities::new(&arena);
    let mut similar_pairs = Vec::new();
    for (i, (class1, normalized1)) in candidates.iter().enumerate() {
        for (class2, normalized2) in &candidates[i + 1..] {
            let result = compare_normalized_classes(normalized1, normalized2, &mut similarities);
            if result.similarity >= threshold {
                similar_pairs.push(SimilarClassPair {
                    class1: (*class1).clone(),
                    class2: (*class2).clone(),
                    result,
                });
            }
        }
    }

    similar_pairs.sort_by(|a, b| b.result.similarity.total_cmp(&a.result.similarity));
    similar_pairs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class_extractor::extract_classes_from_code;

    fn compare_sources(source1: &str, source2: &str) -> ClassComparisonResult {
        let classes1 = extract_classes_from_code(source1, "a.ts").unwrap();
        let classes2 = extract_classes_from_code(source2, "b.ts").unwrap();
        compare_classes(&classes1[0], &classes2[0])
    }

    #[test]
    fn a_static_member_is_not_what_an_instance_inherits() {
        let store = |own: &str| {
            format!(
                "class Store extends Base {{
                   private static {own} = 0;
                   read(): number {{ return this.foo; }}
                 }}"
            )
        };
        let same = compare_sources(&store("bar"), &store("bar"));
        let renamed = compare_sources(&store("foo"), &store("bar"));
        assert!((same.similarity - 1.0).abs() < 1e-9, "got {}", same.similarity);
        assert!(renamed.similarity > 0.9, "got {}", renamed.similarity);
        let count = |read: &str| {
            format!("class Count {{ static a = 0; a = 0; b = 0; {read}(): number {{ return this.a; }} }}")
        };
        let surfaces = compare_sources(&count("get"), &count("static get"));
        assert!(surfaces.similarity < 0.85, "got {}", surfaces.similarity);
    }

    #[test]
    fn renamed_method_names_do_not_hide_equal_bodies() {
        let result = compare_sources(
            r"
export class SampleWindow {
  private values: number[] = [];
  addSample(value: number): void {
    this.values.push(value);
    if (this.values.length > 50) this.values.shift();
  }
  averageOf(): number {
    if (this.values.length === 0) return 0;
    return this.values.reduce((acc, v) => acc + v, 0) / this.values.length;
  }
}
",
            r"
export class ReadingWindow {
  private points: number[] = [];
  recordPoint(point: number): void {
    this.points.push(point);
    if (this.points.length > 50) this.points.shift();
  }
  meanOf(): number {
    if (this.points.length === 0) return 0;
    return this.points.reduce((acc, p) => acc + p, 0) / this.points.length;
  }
}
",
        );
        assert!(
            result.similarity >= 0.8,
            "fully-renamed twin with equal bodies must clear the default threshold, got {}",
            result.similarity
        );
    }

    #[test]
    fn fingerprint_boost_requires_compatible_signatures() {
        let result = compare_sources(
            r"
export class TextNormalizer {
  private count: number = 0;
  read(input: string): string {
    this.count += 1;
    return String(input);
  }
}
",
            r"
export class CodeFormatter {
  private total: number = 0;
  parse(input: number): string {
    this.total += 1;
    return String(input);
  }
}
",
        );
        assert!(
            result.similarity < 0.8,
            "same-body methods with incompatible signatures must stay below threshold, got {}",
            result.similarity
        );
    }

    #[test]
    fn static_and_instance_fields_are_different_surfaces() {
        let result = compare_sources(
            r"
export class GlobalRegistry {
  static entries: Map<string, string> = new Map();
}
",
            r"
export class SessionScratch {
  entries: Map<string, string> = new Map();
}
",
        );
        assert!(
            result.similarity < 0.8,
            "static vs instance field lookalikes must stay below threshold, got {}",
            result.similarity
        );
    }

    #[test]
    fn renamed_methods_with_different_bodies_get_no_fingerprint_boost() {
        let result = compare_sources(
            r"
export class RollingMax {
  private values: number[] = [];
  record(value: number): void {
    this.values.push(value);
    if (this.values.length > 50) this.values.shift();
  }
  currentPeak(): number {
    if (this.values.length === 0) return 0;
    return Math.max(...this.values);
  }
}
",
            r"
export class GapTracker {
  private points: number[] = [];
  observe(point: number): void {
    if (this.points.length >= 50) this.points.pop();
    this.points.unshift(point);
  }
  widestGap(): number {
    if (this.points.length < 2) return 0;
    return Math.max(...this.points) - Math.min(...this.points);
  }
}
",
        );
        assert!(
            result.similarity < 0.8,
            "different-body lookalikes must stay below the default threshold, got {}",
            result.similarity
        );
    }

    #[test]
    fn constructor_work_counts() {
        let result = compare_sources(
            r"
export class RetryBudget {
  remaining: number;
  constructor(limit: number) {
    this.remaining = limit;
  }
  spend(): boolean {
    if (this.remaining <= 0) return false;
    this.remaining -= 1;
    return true;
  }
}
",
            r"
export class TokenBucket {
  remaining: number;
  constructor(limit: number, refillMs: number) {
    this.remaining = limit;
    setInterval(() => { this.remaining = limit; }, refillMs);
  }
  spend(): boolean {
    if (this.remaining <= 0) return false;
    this.remaining -= 1;
    return true;
  }
}
",
        );
        assert!(
            result.similarity < 0.8,
            "divergent constructors must stay below threshold, got {}",
            result.similarity
        );
    }

    #[test]
    fn one_sided_heritage_is_discounted() {
        let result = compare_sources(
            r"
export class AuditLog extends EventEmitter {
  private entries: string[] = [];
  record(entry: string): void { this.entries.push(entry); }
  snapshot(): string[] { return [...this.entries]; }
}
",
            r"
export class TraceLog {
  private entries: string[] = [];
  record(entry: string): void { this.entries.push(entry); }
  snapshot(): string[] { return [...this.entries]; }
}
",
        );
        assert!(
            result.similarity < 0.8,
            "one-sided extends must stay below threshold, got {}",
            result.similarity
        );
        let same_base = compare_sources(
            r"
export class AuditLog extends EventEmitter {
  private entries: string[] = [];
  record(entry: string): void { this.entries.push(entry); }
}
",
            r"
export class TraceLog extends EventEmitter {
  private entries: string[] = [];
  record(entry: string): void { this.entries.push(entry); }
}
",
        );
        assert!(
            same_base.similarity >= 0.9,
            "shared heritage must not be penalized, got {}",
            same_base.similarity
        );
    }

    #[test]
    fn heritage_values_are_compared() {
        let different_bases = compare_sources(
            r"
export class CsvExporter extends BaseExporter {
  private rows: string[] = [];
  push(row: string): void { this.rows.push(row); }
  flush(): string { return this.rows.join('\n'); }
}
",
            r"
export class JsonExporter extends StreamWriter {
  private rows: string[] = [];
  push(row: string): void { this.rows.push(row); }
  flush(): string { return this.rows.join('\n'); }
}
",
        );
        assert!(
            different_bases.similarity < 0.8,
            "different bases must stay below threshold, got {}",
            different_bases.similarity
        );

        let qualified = compare_sources(
            r"
export class Widget extends React.Component {
  private rows: string[] = [];
  push(row: string): void { this.rows.push(row); }
  flush(): string { return this.rows.join('\n'); }
}
",
            r"
export class Panel {
  private rows: string[] = [];
  push(row: string): void { this.rows.push(row); }
  flush(): string { return this.rows.join('\n'); }
}
",
        );
        assert!(
            qualified.similarity < 0.8,
            "a qualified base is heritage too, got {}",
            qualified.similarity
        );
    }

    #[test]
    fn implements_clauses_join_the_member_tally() {
        let shared = compare_sources(
            r"
export class FileCache implements Cache, Disposable {
  private items = new Map<string, string>();
  get(key: string): string | undefined { return this.items.get(key); }
  set(key: string, value: string): void { this.items.set(key, value); }
  dispose(): void { this.items.clear(); }
}
",
            r"
export class MemoryStore implements Disposable, Cache {
  private items = new Map<string, string>();
  get(key: string): string | undefined { return this.items.get(key); }
  set(key: string, value: string): void { this.items.set(key, value); }
  dispose(): void { this.items.clear(); }
}
",
        );
        assert!(
            (shared.structural_similarity - 1.0).abs() < 1e-9,
            "the same clauses in any order are a full match, got {}",
            shared.structural_similarity
        );

        let one_sided = compare_sources(
            r"
export class FileCache implements Cache, Disposable {
  private items = new Map<string, string>();
  get(key: string): string | undefined { return this.items.get(key); }
  set(key: string, value: string): void { this.items.set(key, value); }
  dispose(): void { this.items.clear(); }
}
",
            r"
export class MemoryStore {
  private items = new Map<string, string>();
  get(key: string): string | undefined { return this.items.get(key); }
  set(key: string, value: string): void { this.items.set(key, value); }
  dispose(): void { this.items.clear(); }
}
",
        );
        assert!(
            (one_sided.structural_similarity - 0.8).abs() < 1e-9,
            "two unmatched clauses are two edits, got {}",
            one_sided.structural_similarity
        );

        let same_interface = compare_sources(
            "export class C implements I { [Symbol.toPrimitive]() { return true; } }",
            "export class C implements I { [Symbol.toPrimitive]() { return ''; } }",
        );
        assert!(
            same_interface.similarity < 0.8,
            "a shared clause must not lift different bodies over the threshold, got {}",
            same_interface.similarity
        );
    }

    #[test]
    fn ignored_classes_are_not_reported() {
        let classes = extract_classes_from_code(
            r"
export class ActiveCache {
  private items = new Map<string, string>();
  get(key: string): string | undefined { return this.items.get(key); }
  set(key: string, value: string): void { this.items.set(key, value); }
}

// similarity-ignore
export class IgnoredCache {
  private items = new Map<string, string>();
  get(key: string): string | undefined { return this.items.get(key); }
  set(key: string, value: string): void { this.items.set(key, value); }
}
",
            "a.ts",
        )
        .unwrap();
        assert!(find_similar_classes(&classes, 0.5).is_empty());
    }

    #[test]
    fn member_types_keep_their_identity() {
        let result = compare_sources(
            r#"
export class Alpha {
  status: "active" | "inactive" = "active";
  kind: SyntaxKind.Block;
  render: React.ComponentType<Props>;
  load(): Promise<User> { return this.repo.load(); }
  ids: readonly string[] = [];
}
"#,
            r#"
export class Beta {
  status: "open" | "closed" = "open";
  kind: SyntaxKind.Identifier;
  render: Preact.ComponentType<Props>;
  load(): Promise<Order> { return this.repo.load(); }
  ids: Map<string, number>[] = [];
}
"#,
        );
        assert!(result.similarity < 0.8, "got {}", result.similarity);
        let family = compare_sources(
            "export class InvoiceService { repo: InvoiceRepo; load(id: string): Invoice { return this.repo.find(id); } total(): number { return 0; } }",
            "export class ReceiptService { repo: ReceiptRepo; load(id: string): Receipt { return this.repo.find(id); } total(): number { return 0; } }",
        );
        assert!(family.structural_similarity > 0.99, "got {}", family.structural_similarity);
    }

    #[test]
    fn generic_heritage_renames_are_neutral() {
        let result = compare_sources(
            r"
export class Alpha<TItem> extends Base<TItem> {
  private items: TItem[] = [];
  add(item: TItem): void { this.items.push(item); }
  all(): TItem[] { return [...this.items]; }
}
",
            r"
export class Beta<U> extends Base<U> {
  private items: U[] = [];
  add(item: U): void { this.items.push(item); }
  all(): U[] { return [...this.items]; }
}
",
        );
        assert!(
            (result.structural_similarity - 1.0).abs() < 1e-9,
            "got {}",
            result.structural_similarity
        );
        let concrete = compare_sources(
            "export class A extends Base<string> { add(item: string): void { this.items.push(item); } all(): string[] { return [...this.items]; } }",
            "export class B extends Base<number> { add(item: string): void { this.items.push(item); } all(): string[] { return [...this.items]; } }",
        );
        assert!(concrete.structural_similarity < 0.8, "got {}", concrete.structural_similarity);
    }

    #[test]
    fn reordered_type_parameters_keep_compound_annotations_equal() {
        let result = compare_sources(
            r"
export class Alpha<T, U> extends Base<T | U> {
  x: T | U;
  y: T & U;
  pick<A, B>(left: A | B, right: T | U): A | B { return left; }
}
",
            r"
export class Beta<U, T> extends Base<T | U> {
  x: T | U;
  y: T & U;
  pick<B, A>(left: A | B, right: T | U): A | B { return left; }
}
",
        );
        assert!(
            (result.structural_similarity - 1.0).abs() < 1e-9,
            "got {}",
            result.structural_similarity
        );
        let asymmetric = compare_sources(
            "export class Alpha<T, U> { x: T | U; first: T; }",
            "export class Beta<U, T> { x: T | U; first: T; }",
        );
        assert!(
            asymmetric.structural_similarity < 1.0 - 1e-9,
            "got {}",
            asymmetric.structural_similarity
        );
        let heritage = compare_sources(
            "export class A extends Base<string | number> { x: string; y: number; }",
            "export class B extends Base<number | string> { x: string; y: number; }",
        );
        assert!(
            (heritage.structural_similarity - 1.0).abs() < 1e-9,
            "got {}",
            heritage.structural_similarity
        );
    }

    #[test]
    fn swapped_constructor_wiring_is_a_difference() {
        let swapped = r"
export class PointA {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = y; this.y = x; }
  sum(): number { return this.x + this.y; }
  scale(k: number): number { return this.x * k; }
}
";
        let straight = r"
export class PointB {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
  sum(): number { return this.x + this.y; }
  scale(k: number): number { return this.x * k; }
}
";
        let shorthand = r"
export class PointC {
  constructor(public x: number, public y: number) {}
  sum(): number { return this.x + this.y; }
  scale(k: number): number { return this.x * k; }
}
";
        assert!(compare_sources(swapped, straight).similarity < 0.8);
        assert!(compare_sources(swapped, shorthand).similarity < 0.8);
        let same = compare_sources(straight, shorthand);
        assert!(
            (same.structural_similarity - 1.0).abs() < 1e-9,
            "got {}",
            same.structural_similarity
        );

        let forward = compare_sources(
            "export class NamedA extends Entity { label = ''; constructor(name: string, id: string) { super(id, name); } describe(): string { return this.label; } }",
            "export class NamedB extends Entity { label = ''; constructor(name: string, id: string) { super(name, id); } describe(): string { return this.label; } }",
        );
        assert!(forward.structural_similarity < 0.8, "got {}", forward.structural_similarity);

        let extended = compare_sources(
            "export class Pair { a: string; b: string; constructor(a: string, b: string) { this.a = a; this.b = b; } join(): string { return this.a + this.b; } }",
            "export class Triple { a: string; b: string; c: string; constructor(a: string, b: string, c: string) { this.a = a; this.b = b; this.c = c; } join(): string { return this.a + this.b; } }",
        );
        assert!(
            (extended.structural_similarity - 6.0 / 7.0).abs() < 1e-9,
            "got {}",
            extended.structural_similarity
        );
    }

    #[test]
    fn static_and_instance_members_sharing_a_name_both_count() {
        let result = compare_sources(
            r"
export class SessionStore {
  static current: SessionStore | null = null;
  current: string | null = null;
  static create(): SessionStore { return new SessionStore(); }
  create(id: string): void { this.current = id; }
  clear(): void { this.current = null; }
}
",
            r"
export class DraftStore {
  current: string | null = null;
  create(id: string): void { this.current = id; }
  clear(): void { this.current = null; }
}
",
        );
        assert!(result.similarity < 0.8, "got {}", result.similarity);
        assert!(
            (result.structural_similarity - 0.75).abs() < 1e-9,
            "got {}",
            result.structural_similarity
        );
    }

    #[test]
    fn optional_members_differ_from_required_ones() {
        let result = compare_sources(
            r"
export class DraftStore {
  current: string | null = null;
  create(id: string): void { this.current = id; }
  clear(): void { this.current = null; }
}
",
            r"
export declare class OptionalStore {
  current?: string | null;
  create?(id: string): void;
  clear?(): void;
}
",
        );
        assert!(result.similarity < 0.8, "got {}", result.similarity);
    }

    #[test]
    fn single_member_classes_need_naming_agreement() {
        let unrelated =
            compare_sources("export class Marker { id = 0; }", "export class Slot { id = 0; }");
        assert!(
            unrelated.similarity < 0.8,
            "one shared field is not a duplicate class, got {}",
            unrelated.similarity
        );
        let related = compare_sources(
            "export class FeatureFlag { enabled = false; }",
            "export class FeatureFlagCopy { enabled = false; }",
        );
        assert!(
            related.similarity >= 0.8,
            "matching names plus the same member still pass, got {}",
            related.similarity
        );
    }

    fn frame(name: &str, fields: (&str, &str), methods: &str) -> String {
        let (first, second) = fields;
        format!(
            "export class {name} {{
               private {first}: number;
               private {second}: number;
               constructor(a: number, b: number) {{ this.{first} = a; this.{second} = b; }}
               {methods}
             }}"
        )
    }

    #[test]
    fn members_in_the_place_of_other_members_are_a_difference() {
        let ratio = frame(
            "Frame",
            ("width", "height"),
            "ratio(): number { return this.width / this.height; }
             area(): number { return this.width * this.height; }",
        );
        let reciprocal = frame(
            "Panel",
            ("width", "height"),
            "ratio(): number { return this.height / this.width; }
             area(): number { return this.width * this.height; }",
        );
        let twisted = compare_sources(&ratio, &reciprocal);
        assert!(twisted.structural_similarity < 0.95, "got {}", twisted.structural_similarity);
        assert!(twisted.structural_similarity > 0.8, "one method of four members");

        let square = frame(
            "Square",
            ("width", "height"),
            "ratio(): number { return this.width / this.width; }
             area(): number { return this.width * this.height; }",
        );
        assert!(compare_sources(&ratio, &square).structural_similarity < 0.95);

        let emits = |event: &str| {
            format!(
                "export class Source extends Emitter {{
                   private size = 0;
                   open(): void {{ this.size += 1; this.{event}(this.size); }}
                 }}"
            )
        };
        let same = compare_sources(&emits("emit"), &emits("emit"));
        assert!((same.structural_similarity - 1.0).abs() < 1e-9);
        assert!(compare_sources(&emits("emit"), &emits("off")).structural_similarity < 0.8);
    }

    #[test]
    fn renamed_members_are_told_apart_by_what_uses_them() {
        let named = frame(
            "Frame",
            ("width", "height"),
            "ratio(): number { return this.width / this.height; }
             scaled(k: number): number { return this.ratio() * k; }",
        );
        for fields in [("a", "b"), ("heightPx", "widthPx")] {
            let (first, second) = fields;
            let renamed = frame(
                "Panel",
                fields,
                &format!(
                    "aspect(): number {{ return this.{first} / this.{second}; }}
                     scaled(k: number): number {{ return this.aspect() * k; }}"
                ),
            );
            let result = compare_sources(&named, &renamed);
            assert!(
                result.structural_similarity > 0.88,
                "{fields:?}: got {}",
                result.structural_similarity
            );
        }
        let queue = |first: &str, second: &str| {
            format!(
                "export class Queue {{
                   private {first}: string[] = [];
                   private {second}: string[] = [];
                   push(item: string): void {{ this.{first}.push(item); }}
                   flip(): void {{ this.{second} = this.{first}; this.{first} = []; }}
                 }}"
            )
        };
        let result = compare_sources(&queue("inbox", "outbox"), &queue("outgoing", "incoming"));
        assert!(result.structural_similarity > 0.9, "got {}", result.structural_similarity);
    }

    #[test]
    fn members_are_matched_as_a_whole() {
        let left = "export class A {
            private at = 0;
            load(id: string): Row { return this.read(id); }
            loads(id: string): Row[] { return this.scan(id); }
        }";
        let right = "export class B {
            private at = 0;
            reload(id: string): Row { return this.read(id); }
            reloads(id: string): Row[] { return this.scan(id); }
        }";
        let (forward, backward) = (compare_sources(left, right), compare_sources(right, left));
        assert!((forward.similarity - backward.similarity).abs() < 1e-12);
        assert!(forward.structural_similarity > 0.8, "got {}", forward.structural_similarity);
    }
}
