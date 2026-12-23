//! Class comparison: member-by-member structural similarity of two class
//! shapes, and the pairwise scan.

use std::collections::{BTreeMap, HashMap, HashSet};

use oxc_allocator::Allocator;

use crate::assignment::best_assignment;
use crate::class_extractor::{ClassDefinition, ClassMethod, ClassProperty};
use crate::module_scope::unqualified_name;
use crate::text::levenshtein_similarity;
use crate::type_normalizer::Similarities;
use crate::type_syntax::without_class_names;

/// A class prepared for comparison: its members keyed for lookup, with the
/// spellings the matching passes compare computed once.
#[derive(Debug, Clone)]
pub struct NormalizedClass {
    pub name: String,
    /// Members keyed by [`member_key`]: a static member and an instance
    /// member may share a name, and keying by the bare name let one
    /// silently overwrite the other.
    pub properties: BTreeMap<String, NormalizedProperty>,
    pub methods: BTreeMap<String, NormalizedMethod>,
    pub constructor_wiring: Vec<(String, String)>,
    pub extends: Option<String>,
    pub implements: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NormalizedProperty {
    pub property: ClassProperty,
    /// The type with class-shaped names replaced by a placeholder (see
    /// [`without_class_names`]).
    rename_tolerant_type: String,
}

#[derive(Debug, Clone)]
pub struct NormalizedMethod {
    pub method: ClassMethod,
    /// The signature with class-shaped names replaced by a placeholder: a
    /// method whose body references the surrounding class also exposes that
    /// class in its parameters or its return type, and two methods with the
    /// same structural signature in renamed classes are to be recognised
    /// as matching.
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

/// Map key of a class member: the bare name for instance members,
/// `static <name>` for static ones.
fn member_key(name: &str, is_static: bool) -> String {
    if is_static {
        format!("static {name}")
    } else {
        name.to_string()
    }
}

/// The same member name on the other runtime surface (`static x` ⇔ `x`).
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

    // `implements A, B` and `implements B, A` promise the same contract.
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

/// [`compare_classes`] for classes that are already normalized — a scan
/// normalizes each class once, not once per pair it takes part in — with
/// the similarities of signatures taken from `similarities`.
fn compare_normalized_classes<'a>(
    class1: &'a NormalizedClass,
    class2: &'a NormalizedClass,
    similarities: &mut Similarities<'a>,
) -> ClassComparisonResult {
    // Namespace qualifiers stay out of name similarity: `Legacy.Pager` vs
    // `Pager` is the same name, and two unrelated classes in the same
    // namespace must not read as lexically related because they share its
    // prefix.
    let naming_similarity =
        calculate_name_similarity(unqualified_name(&class1.name), unqualified_name(&class2.name));

    let structural_similarity = calculate_structural_similarity(class1, class2, similarities);

    // Combined similarity (weighted average). Structural evidence
    // dominates, mirroring the type comparator's 0.85/0.15 rebalance: a
    // fully-renamed twin (class, fields, AND method names changed) keeps
    // no lexical overlap, and the old 0.3 naming weight pushed such pairs
    // below threshold even when every canonical method body matched. The
    // agreement factors inside the structural score already discount
    // same-name/different-body lookalikes, so naming adds little there.
    let similarity = 0.15 * naming_similarity + 0.85 * structural_similarity;

    ClassComparisonResult { similarity, structural_similarity, naming_similarity }
}

fn calculate_name_similarity(name1: &str, name2: &str) -> f64 {
    if name1 == name2 {
        return 1.0;
    }
    levenshtein_similarity(name1, name2)
}

/// A member as `this.<name>` finds it: on the class itself in a static
/// method (`true`), on the instance in any other.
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

/// Which member of one class is which of the other.
#[derive(Default)]
struct MemberPairing<'a> {
    /// The members each class declares itself.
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

    /// Whether `member1` of the first class may be `member2` of the second.
    /// What a class does not declare it inherits, and that is known by its
    /// name.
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

/// Whether two methods do the same, as far as `pairing` tells which member
/// is which: `this.width / this.height` is not `this.height / this.width`.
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

/// Multiplier applied to a matched method pair's credit reflecting how
/// much the two methods actually agree beyond their names/signatures:
///
/// * canonical bodies disagree → they compute different things (`0.55`)
///   — signatures alone used to hide this entirely;
/// * `static` mismatch → different runtime surface (`0.4`);
/// * accessor-kind mismatch (getter/setter vs plain method) → different
///   call contract (`0.5`);
/// * optionality mismatch (`f?(): T` vs `f(): T`) → one side may lack the
///   method (`0.5`, the type comparator's optionality discount).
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

/// What two matched methods add to the score: twice — once for each side —
/// how alike they are, as far as they agree in what they do.
fn method_credit(
    similarity: f64,
    normalized1: &NormalizedMethod,
    normalized2: &NormalizedMethod,
    pairing: &MemberPairing,
) -> f64 {
    2.0 * similarity * method_agreement_factor(&normalized1.method, &normalized2.method, pairing)
}

/// Discount for a matched property pair that lives on different runtime
/// surfaces (`static` vs instance, `0.4` — the method pass applies the same
/// rule through its agreement factor) or disagrees on optionality (`x?: T`
/// vs `x: T`, `0.5` — the type comparator's optionality discount).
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

/// The members of two classes, sorted into those one key matches and the
/// rest.
struct KeyedMembers<'a, T> {
    /// Matched by key, or by the same name on the other runtime surface.
    pairs: Vec<(&'a T, &'a T)>,
    /// Everything left over goes to the best assignment.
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

/// Constructor-wiring positions on which the two classes disagree: the
/// same parameter stored into fields the property pass did not pair, or
/// into different `super(…)` slots. Counted only when both constructors
/// wire something — a class without a constructor is not "missing" one.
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
            // A parameter only one constructor wires is an extra (or
            // missing) parameter or field, which the member tally already
            // counts; only a parameter both sides store somewhere
            // DIFFERENT is miswired.
            let Some(list2) = targets2.get(*parameter) else {
                return false;
            };
            // (A `super(…)` slot is no field.)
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

/// What says that a field of one class is a field of the other under
/// another name.
#[derive(Clone, Copy)]
struct SharedUses {
    /// How many constructor parameters both are filled from. Two unrelated
    /// records of two numbers agree on that much.
    wired: usize,
    /// How many methods of one name do the same with them.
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

/// Whether two fields may be one under two names, and how alike the pair
/// is: only fields of the same type on the same terms, a little less so the
/// less their names have in common.
fn renamed_field_similarity(prop1: &ClassProperty, prop2: &ClassProperty) -> Option<f64> {
    (prop1.type_annotation == prop2.type_annotation
        && prop1.is_static == prop2.is_static
        && prop1.is_optional == prop2.is_optional)
        .then(|| 0.8 + 0.2 * calculate_name_similarity(&prop1.name, &prop2.name))
}

/// Whether two methods may be one under two names, and how alike the pair
/// is.
fn renamed_method_similarity<'a>(
    normalized1: &'a NormalizedMethod,
    normalized2: &'a NormalizedMethod,
    pairing: &MemberPairing,
    similarities: &mut Similarities<'a>,
) -> Option<f64> {
    let (method1, method2) = (&normalized1.method, &normalized2.method);
    // Tiered signature match: exact > shape-only > what they share. The
    // shape tier leaves out what the parameters and the surrounding class
    // are called, so methods that genuinely have the same shape but sit in
    // renamed classes (UserBuilder.withName vs CustomerBuilder.withLabel)
    // still register as similar.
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
    // Identical canonical body fingerprints are the strongest duplicate
    // signal there is: a full method rename (`addSample` → `recordPoint`)
    // leaves no lexical overlap for the name term, but two methods that
    // parse to the same canonical tree DO the same thing. Let the body
    // evidence dominate the name evidence instead of averaging with it —
    // but only when the signatures agree (exactly or in shape): the
    // fingerprint tree carries no TypeScript type annotations, so `(input:
    // string) => string` and `(input: number) => string` around the same
    // body hash identically while exposing different public contracts.
    if signatures >= 0.85 && is_same_body(method1, method2, pairing) {
        similarity = similarity.max(0.95);
    }
    // Threshold tuned so a same-shape method whose name has some lexical
    // overlap with the original (`withName` vs `withLabel` share a `with`
    // prefix) registers, but a structurally different method with a
    // tangentially similar name does not.
    (similarity >= 0.65).then_some(similarity)
}

#[allow(clippy::cast_precision_loss)]
fn calculate_structural_similarity<'a>(
    class1: &'a NormalizedClass,
    class2: &'a NormalizedClass,
    similarities: &mut Similarities<'a>,
) -> f64 {
    // class1 field → class2 field, for the constructor-wiring check.
    let mut field_pairing: HashMap<&str, &str> = HashMap::new();
    // The same for every member, for what the methods do with them.
    let mut pairing = MemberPairing::between(class1, class2);

    // Properties: two-phase matching.
    //
    // Phase 1 — strict by name. A property keeps its name across most
    // refactors so this is the primary signal. Members are keyed by name
    // and runtime surface; a same-named static/instance pair still matches
    // here, at the surface discount.
    let mut property_score = 0.0;
    let properties = KeyedMembers::of(&class1.properties, &class2.properties);
    for (normalized1, normalized2) in &properties.pairs {
        let (prop1, prop2) = (&normalized1.property, &normalized2.property);
        // Class-reference types tolerate renames: `repo: InvoiceRepo`
        // and `repo: ReceiptRepo` are the same dependency slot in two
        // renamed class families (the same placeholdering the fuzzy
        // method matcher applies to signatures). Primitive types are
        // untouched — `count: number` vs `count: string` stays a
        // genuine mismatch, worth a partial match.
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

    // Phase 2 — by type for the leftovers. A common refactor pattern is
    // renaming a private storage field (`store` → `items` between two
    // cache classes); strict-name matching scores those as a full mismatch
    // which then drowns out an otherwise-identical method surface. Pairing
    // unmatched properties by type — and crediting them as partial matches
    // — recovers that signal without falsely matching properties of
    // unrelated types.
    //
    // Fields that the two constructors fill from the same parameter, or that
    // methods of one name use in the same places, are the same field
    // whatever they are called: among fields of one type that decides
    // first, the names second.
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
        // Credit it as a rename match — both sides count. Where a method
        // shows that the two are one, their names take nothing off it.
        let similarity = renamed_field_similarity(prop1, prop2).unwrap_or_default();
        let shown = if uses[left][right].used > 0 { 0.95 } else { 0.0 };
        property_score += 2.0 * similarity.max(shown);
        pairing.pair(prop1.member(), prop2.member());
        if !prop1.is_static && !prop2.is_static {
            field_pairing.insert(&prop1.name, &prop2.name);
        }
    }

    // Methods — same two-phase matching strategy so renamed methods
    // (e.g. `findById` → `lookupById`) still register as related. The
    // leftovers first: which of them are one says what a call of
    // `this.lookupById` in the others is.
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
        // Parameter renames (`findById(id)` vs `findById(key)`) are
        // neutral refactors — a signature carries no names, and when the
        // method's own matches and the signatures agree, it is a full
        // match instead of a partial one.
        let agree = left.rename_tolerant_signature == right.rename_tolerant_signature;
        method_score += method_credit(if agree { 1.0 } else { 0.7 }, left, right, &pairing);
    }
    for (left, right) in renamed {
        let similarity = alike[left][right].unwrap_or_default();
        let (method1, method2) = (methods.leftovers1[left], methods.leftovers2[right]);
        method_score += method_credit(similarity, method1, method2, &pairing);
    }

    // `implements` clauses are declared elements of the class shape: an
    // interface one side promises and the other does not is one edit's
    // worth of difference, so unmatched clauses join the denominator.
    // Matched clauses add nothing — sharing an interface is what unrelated
    // implementations of it do, not evidence of duplication (two one-method
    // `implements I` classes with different bodies must not pass on the
    // strength of the clause).
    let unmatched_implements =
        class1.implements.iter().filter(|name| !class2.implements.contains(name)).count()
            + class2.implements.iter().filter(|name| !class1.implements.contains(name)).count();

    // Constructor wiring: the same fields filled from different parameters
    // (`this.x = y; this.y = x` vs `this.x = x; this.y = y`) initialize
    // differently, and wiring-only constructors are not members, so nothing
    // else would notice. A miswired parameter is wired on both sides, both
    // entries disagree, and it counts like a member present on both sides
    // with nothing matching: two unmatched elements.
    let miswired =
        wiring_mismatches(&class1.constructor_wiring, &class2.constructor_wiring, &field_pairing);

    // Calculate overall structural similarity. Each side counts once, so
    // a "complete match" pair contributes 2 to the score and 2 to the
    // denominator — leaving the ratio at 1.0 for an exact match.
    let member_count = (class1.properties.len()
        + class2.properties.len()
        + class1.methods.len()
        + class2.methods.len()) as f64;
    let total_elements = member_count + unmatched_implements as f64 + 2.0 * miswired as f64;
    let matched_elements = property_score + method_score;

    if total_elements > 0.0 {
        let mut ratio = (matched_elements / total_elements).min(1.0);
        // A single member carries about as much evidence as none: `class
        // Foo { x = 1 }` and `class Bar { x = 1 }` agree on one field and
        // nothing else, so — like the member-less case below — a tiny shape
        // needs naming agreement to clear the default threshold.
        if member_count <= 2.0 {
            ratio = ratio.min(0.85);
        }
        // The base class is a contract the other side lacks or draws from
        // elsewhere (inherited members, `super` dispatch, `instanceof`
        // identity): `class AuditLog extends EventEmitter { … }` is not a
        // duplicate of a standalone class with the same own members, nor
        // of one that extends `Readable`. Only the same base — type
        // arguments included — leaves the score alone.
        if class1.extends != class2.extends {
            ratio *= 0.7;
        }
        ratio
    } else {
        // Two member-less classes: everything they DO comes from their
        // heritage, so "identical" is only justified when the heritage
        // matches (`class NotFoundError extends HttpError {}` vs
        // `class RateLimitError extends OtherBase {}` share nothing).
        if class1.extends == class2.extends && class1.implements == class2.implements {
            0.85
        } else {
            0.3
        }
    }
}

/// Compare every pair of classes and return those at or above `threshold`,
/// most similar first. Classes under a `// similarity-ignore` directive
/// take no part.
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
        // `this.foo` is the field of `Base` in both.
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
        // A static method that reads the static field does something else.
        let count = |read: &str| {
            format!("class Count {{ static a = 0; a = 0; b = 0; {read}(): number {{ return this.a; }} }}")
        };
        let surfaces = compare_sources(&count("get"), &count("static get"));
        assert!(surfaces.similarity < 0.85, "got {}", surfaces.similarity);
    }

    #[test]
    fn renamed_method_names_do_not_hide_equal_bodies() {
        // XC-P04 shape: class, field, AND method names all renamed, but
        // every signature and canonical method body matches.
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
        // The fingerprint tree carries no TypeScript type annotations, so
        // two same-body methods over DIFFERENT parameter types hash
        // identically — the boost must not fire when the (annotation-
        // aware) signatures disagree, because the public contracts
        // differ.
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
        // Same field name and type, but one lives on the class and the
        // other on instances — with unrelated class names this must not
        // report as a duplicate on the property signal alone.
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
        // Same member counts and signature shapes, but the bodies compute
        // different things — the fingerprint fast-path must not fire.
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
        // XC-N07 shape: same field and method, but one constructor also
        // schedules a refill timer.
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
        // XC-N08 shape.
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
        // Same own members, different bases: different contracts.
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

        // A qualified base is still a base.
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
        // Four members matched on both sides: 8 of 10 elements.
        assert!(
            (one_sided.structural_similarity - 0.8).abs() < 1e-9,
            "two unmatched clauses are two edits, got {}",
            one_sided.structural_similarity
        );

        // Sharing an interface is not evidence of duplication: two
        // one-method implementations of `I` with different bodies (the
        // conformance suite's `symbolProperty23`/`symbolProperty24`) stay
        // apart.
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
        // Literal, enum-member, qualified-generic and payload types used to
        // collapse onto `any`/`unknown`/bare names in class mode.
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
        // A renamed class reference in an otherwise equal family still
        // matches (`repo: InvoiceRepo` vs `repo: ReceiptRepo`).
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
        // A concrete instantiation is still a different base.
        let concrete = compare_sources(
            "export class A extends Base<string> { add(item: string): void { this.items.push(item); } all(): string[] { return [...this.items]; } }",
            "export class B extends Base<number> { add(item: string): void { this.items.push(item); } all(): string[] { return [...this.items]; } }",
        );
        assert!(concrete.structural_similarity < 0.8, "got {}", concrete.structural_similarity);
    }

    #[test]
    fn reordered_type_parameters_keep_compound_annotations_equal() {
        // `T | U` is `#0 | #1` in `Alpha<T, U>` and `#1 | #0` in
        // `Beta<U, T>` until it is normalized again after substitution.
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
        // Positions still matter: `T` is the first parameter of `Alpha<T, U>`
        // but the second of `Beta<U, T>`, so a field typed `T` alone differs.
        let asymmetric = compare_sources(
            "export class Alpha<T, U> { x: T | U; first: T; }",
            "export class Beta<U, T> { x: T | U; first: T; }",
        );
        assert!(
            asymmetric.structural_similarity < 1.0 - 1e-9,
            "got {}",
            asymmetric.structural_similarity
        );
        // Heritage type arguments are normalized like annotations.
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

        // Forwarding to `super` in a different order is miswiring too.
        let forward = compare_sources(
            "export class NamedA extends Entity { label = ''; constructor(name: string, id: string) { super(id, name); } describe(): string { return this.label; } }",
            "export class NamedB extends Entity { label = ''; constructor(name: string, id: string) { super(name, id); } describe(): string { return this.label; } }",
        );
        assert!(forward.structural_similarity < 0.8, "got {}", forward.structural_similarity);

        // A parameter only one side wires is an extra field, counted once
        // by the member tally, not miswiring.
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
        // Keyed by bare name, the static `current`/`create` overwrote the
        // instance ones and this pair scored structural 1.0.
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
        // The three instance members match; the two static ones have no
        // partner: 6 of 8 elements.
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
        // XC-N09 shape.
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

    /// Two classes of two fields and a constructor that stores both.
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
        // A method body used to be compared with every `this.<field>` alike:
        // a ratio and its reciprocal were one method.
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

        // One field in the place of two.
        let square = frame(
            "Square",
            ("width", "height"),
            "ratio(): number { return this.width / this.width; }
             area(): number { return this.width * this.height; }",
        );
        assert!(compare_sources(&ratio, &square).structural_similarity < 0.95);

        // Inherited members are known by their names.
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
        // The names say nothing — or the wrong thing: `heightPx` is the
        // first of the two, the way `width` is.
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
            // Less than one for the names alone: every body agrees.
            assert!(
                result.structural_similarity > 0.88,
                "{fields:?}: got {}",
                result.structural_similarity
            );
        }
        // Without a constructor, the methods alone tell.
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
        // One after the other, `load` took `reload` — the closest name —
        // and left `loadAll` with a method that returns something else.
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
