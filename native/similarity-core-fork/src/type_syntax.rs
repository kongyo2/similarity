use std::collections::{BTreeMap, HashMap, HashSet};

use oxc_allocator::{Allocator, TakeIn, Vec as ArenaVec};
use oxc_ast::ast::{
    BindingIdentifier, BindingPattern, FormalParameters, IdentifierReference, NumericLiteral,
    Program, PropertyKey, Statement, StringLiteral, TSCallSignatureDeclaration, TSConditionalType,
    TSConstructSignatureDeclaration, TSImportType, TSIndexSignatureName, TSInferType, TSLiteral,
    TSMappedType, TSMethodSignature, TSMethodSignatureKind, TSPropertySignature, TSSignature,
    TSTemplateLiteralType, TSThisParameter, TSTupleElement, TSType, TSTypeAnnotation, TSTypeName,
    TSTypeOperatorOperator, TSTypeParameter, TSTypeParameterDeclaration,
    TSTypeParameterInstantiation, TSTypePredicate, TSTypePredicateName, TSTypeQuery,
    TSTypeReference,
};
use oxc_ast::{AstBuilder, AstKind};
use oxc_ast_visit::{walk, walk_mut, Visit, VisitMut};
use oxc_codegen::{Codegen, CodegenOptions, CommentOptions, Context, Gen};
use oxc_parser::Parser;
use oxc_semantic::{ScopeId, Semantic, SemanticBuilder, SymbolFlags, SymbolId};
use oxc_span::{ContentEq, GetSpan, SourceType, Span, SPAN};
use oxc_syntax::identifier::{is_identifier_name, is_identifier_part};

use crate::assignment::best_assignment;
use crate::source::slice;
use crate::typeof_values::{path_to, value_of_type};

pub(crate) const BUILTIN_TYPES: [&str; 7] =
    ["Array", "ReadonlyArray", "Record", "String", "Number", "Boolean", "Object"];

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Names<'s> {
    pub(crate) declared: &'s [String],
    pub(crate) shadowed: Option<&'s HashSet<String>>,
    pub(crate) values: Option<&'s HashMap<String, String>>,
    pub(crate) is_asked_about: bool,
}

impl Names<'_> {
    fn is_builtin(&self, name: &str) -> bool {
        self.shadowed.is_none_or(|shadowed| !shadowed.contains(name))
    }
}

pub(crate) fn spell(text: &str, names: Names) -> String {
    let arena = Allocator::default();
    match parse(&arena, text, names) {
        Some(ts_type) if !infers(&ts_type) => print(&ts_type),
        Some(ts_type) => {
            let sorted = print(&ts_type);
            let names = Names { shadowed: names.shadowed, ..Names::default() };
            parse(&arena, &sorted, names).map_or(sorted, |ts_type| print(&ts_type))
        }
        None => spell_base_expression(&arena, text, names)
            .unwrap_or_else(|| text.split_whitespace().collect::<Vec<_>>().join(" ")),
    }
}

fn infers(ts_type: &TSType) -> bool {
    struct Inferred(bool);
    impl<'a> Visit<'a> for Inferred {
        fn visit_ts_infer_type(&mut self, _: &TSInferType<'a>) {
            self.0 = true;
        }
    }
    let mut inferred = Inferred(false);
    inferred.visit_ts_type(ts_type);
    inferred.0
}

pub(crate) fn optional_member(spelling: String, optional: bool) -> (String, bool) {
    match without_undefined(&spelling) {
        Some(rest) => (rest, true),
        None => (spelling, optional),
    }
}

fn without_undefined(spelling: &str) -> Option<String> {
    let arena = Allocator::default();
    let mut ts_type = parse(&arena, spelling, Names::default())?;
    drop_undefined_arm(&mut ts_type).then(|| print(&ts_type))
}

pub(crate) fn without_class_names(spelling: &str) -> String {
    struct ClassNames<'a> {
        ast: AstBuilder<'a>,
    }
    impl<'a> VisitMut<'a> for ClassNames<'a> {
        fn visit_ts_type_reference(&mut self, reference: &mut TSTypeReference<'a>) {
            if let TSTypeName::IdentifierReference(name) = &mut reference.type_name {
                let is_class_shaped = name.name.starts_with(|c: char| c.is_uppercase())
                    && name.name.contains(char::is_lowercase);
                if is_class_shaped {
                    name.name = self.ast.ident("$T");
                }
            }
            walk_mut::walk_ts_type_reference(self, reference);
        }
    }
    let arena = Allocator::default();
    let Some(mut ts_type) = parse(&arena, spelling, Names::default()) else {
        return spelling.to_string();
    };
    ClassNames { ast: AstBuilder::new(&arena) }.visit_ts_type(&mut ts_type);
    print(&ts_type)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TypeTraits {
    pub(crate) is_atom: bool,
    pub(crate) is_literal: bool,
    pub(crate) qualifier: Option<String>,
}

impl TypeTraits {
    pub(crate) fn of(spelling: &str) -> Self {
        let arena = Allocator::default();
        let Some(ts_type) = parse(&arena, spelling, Names::default()) else {
            return Self::default();
        };
        let qualifier = match &ts_type {
            TSType::TSTypeReference(reference) if reference.type_arguments.is_none() => {
                match &reference.type_name {
                    TSTypeName::QualifiedName(name) => Some(name.left.to_string()),
                    _ => None,
                }
            }
            _ => None,
        };
        Self { is_atom: is_atom(&ts_type), is_literal: is_literal(&ts_type), qualifier }
    }

    pub(crate) fn discriminates(&self, other: &Self) -> bool {
        (self.is_literal && other.is_literal)
            || (self.qualifier.is_some() && self.qualifier == other.qualifier)
    }
}

pub(crate) struct TypeTrees<'a> {
    arena: &'a Allocator,
    trees: HashMap<&'a str, Option<TSType<'a>>>,
}

impl<'a> TypeTrees<'a> {
    pub(crate) fn new(arena: &'a Allocator) -> Self {
        Self { arena, trees: HashMap::new() }
    }

    pub(crate) fn similarity(&mut self, left: &'a str, right: &'a str) -> f64 {
        if left == right {
            return 1.0;
        }
        for spelling in [left, right] {
            let arena = self.arena;
            self.trees.entry(spelling).or_insert_with(|| parse(arena, spelling, Names::default()));
        }
        match (&self.trees[left], &self.trees[right]) {
            (Some(left), Some(right)) => similarity(left, right),
            _ => UNRELATED,
        }
    }
}

fn parse<'a>(arena: &'a Allocator, text: &str, names: Names) -> Option<TSType<'a>> {
    let source =
        arena.alloc_str(&format!("type _{} = () => {text}\n;", type_parameters(names.declared)));
    let mut parsed = Parser::new(arena, source, SourceType::ts()).parse();
    if !parsed.errors.is_empty() {
        return None;
    }
    let mut canonicalizer = Canonicalizer::new(arena, &parsed.program, names);
    let [Statement::TSTypeAliasDeclaration(alias)] = parsed.program.body.as_mut_slice() else {
        return None;
    };
    let TSType::TSFunctionType(function) = &mut alias.type_annotation else {
        return None;
    };
    let mut ts_type = function.return_type.type_annotation.take_in(arena);
    canonicalizer.visit_ts_type(&mut ts_type);
    Some(ts_type)
}

fn spell_base_expression(arena: &Allocator, text: &str, names: Names) -> Option<String> {
    let source = arena
        .alloc_str(&format!("class _{} extends {text}\n{{}}", type_parameters(names.declared)));
    let mut parsed = Parser::new(arena, source, SourceType::ts()).parse();
    if !parsed.errors.is_empty() {
        return None;
    }
    let mut canonicalizer = Canonicalizer::new(arena, &parsed.program, names);
    let [Statement::ClassDeclaration(class)] = parsed.program.body.as_mut_slice() else {
        return None;
    };
    let base = class.super_class.as_mut()?;
    canonicalizer.visit_expression(base);
    let mut codegen = printer();
    codegen.print_expression(base);
    if let Some(arguments) = &mut class.super_type_arguments {
        canonicalizer.visit_ts_type_parameter_instantiation(arguments);
        arguments.print(&mut codegen, Context::empty());
    }
    Some(codegen.into_source_text())
}

fn type_parameters(names: &[String]) -> String {
    match names {
        [] => String::new(),
        names => format!("<{}>", names.join(", ")),
    }
}

fn spellings_of_parameters(
    program: &Program,
    semantic: &Semantic,
    names: Names,
    generics: &HashMap<u32, String>,
) -> HashMap<u32, String> {
    let source_text = program.source_text;
    let text_of = |span: Span| {
        let text = slice(source_text, span).unwrap_or_default();
        let mut respelled = String::new();
        let mut rest = 0;
        for (offset, _) in text.char_indices() {
            let written =
                u32::try_from(offset).ok().and_then(|at| generics.get(&(span.start + at)));
            if let Some(spelling) = written {
                let length = text[offset..].find(|c| !is_identifier_part(c));
                respelled.push_str(&text[rest..offset]);
                respelled.push_str(spelling);
                rest = length.map_or(text.len(), |length| offset + length);
            }
        }
        respelled + &text[rest..]
    };
    let scoping = semantic.scoping();
    let mut spellings = HashMap::new();
    for symbol in scoping.symbol_ids() {
        let declaration = semantic.nodes().get_node(scoping.symbol_declaration(symbol)).kind();
        let (pattern, annotation, is_optional) = match declaration {
            AstKind::FormalParameter(parameter) => {
                (&parameter.pattern, &parameter.type_annotation, parameter.optional)
            }
            AstKind::FormalParameterRest(rest) => {
                (&rest.rest.argument, &rest.type_annotation, false)
            }
            _ => continue,
        };
        let mut references = scoping.get_resolved_references(symbol).peekable();
        if references.peek().is_none() {
            continue;
        }
        let text = annotation
            .as_ref()
            .map_or("any".to_string(), |written| text_of(written.type_annotation.span()));
        let text = if is_optional { format!("({text}) | undefined") } else { text };
        let picked = path_to(scoping.symbol_span(symbol), pattern, source_text);
        let spelling = value_of_type(&spell(&text, names), &picked.unwrap_or_default());
        for reference in references {
            let mention = semantic.nodes().get_node(reference.node_id()).kind().span();
            spellings.insert(mention.start, spelling.clone());
        }
    }
    spellings
}

fn spellings_of_type_parameters(semantic: &Semantic, names: Names) -> HashMap<u32, String> {
    let scoping = semantic.scoping();
    let mut parameters: Vec<_> = scoping
        .symbol_ids()
        .filter(|&symbol| scoping.symbol_flags(symbol).contains(SymbolFlags::TypeParameter))
        .collect();
    parameters.sort_by_key(|&symbol| scoping.symbol_span(symbol).start);

    let declared = names.declared.len();
    let mut by_scope: HashMap<ScopeId, Vec<SymbolId>> = HashMap::new();
    for &symbol in parameters.iter().skip(declared) {
        by_scope.entry(scoping.symbol_scope_id(symbol)).or_default().push(symbol);
    }
    let mut spellings: HashMap<u32, String> = HashMap::new();
    for (position, &symbol) in parameters.iter().enumerate() {
        let spelling = if position < declared {
            format!("${position}")
        } else {
            let scope = scoping.symbol_scope_id(symbol);
            let around: usize = scoping
                .scope_ancestors(scope)
                .skip(1)
                .filter_map(|outer| by_scope.get(&outer))
                .map(Vec::len)
                .sum();
            let name = scoping.symbol_name(symbol);
            let within = by_scope[&scope].iter().position(|&s| scoping.symbol_name(s) == name);
            format!("$f{}", around + within.unwrap_or_default())
        };
        for reference in scoping.get_resolved_references(symbol) {
            let mention = semantic.nodes().get_node(reference.node_id()).kind().span();
            spellings.insert(mention.start, spelling.clone());
        }
        for declaration in scoping.symbol_redeclarations(symbol) {
            spellings.insert(declaration.span.start, spelling.clone());
        }
        spellings.insert(scoping.symbol_span(symbol).start, spelling);
    }
    spellings
}

fn printer<'a>() -> Codegen<'a> {
    let options =
        CodegenOptions { comments: CommentOptions::disabled(), ..CodegenOptions::default() };
    Codegen::new().with_options(options)
}

fn print(node: &impl Gen) -> String {
    let mut codegen = printer();
    node.print(&mut codegen, Context::empty());
    codegen.into_source_text()
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct SortKey {
    unnumbered: String,
    spelling: String,
}

impl SortKey {
    fn of(part: &impl Gen) -> Self {
        let spelling = print(part);
        let mut pieces = spelling.split("$f");
        let mut unnumbered = pieces.next().unwrap_or_default().to_string();
        for piece in pieces {
            unnumbered.push_str("$f");
            unnumbered.push_str(piece.trim_start_matches(|c: char| c.is_ascii_digit()));
        }
        Self { unnumbered, spelling }
    }
}

fn drop_undefined_arm(ts_type: &mut TSType) -> bool {
    let TSType::TSUnionType(union) = ts_type else {
        return false;
    };
    let is_undefined = |arm: &TSType| matches!(arm, TSType::TSUndefinedKeyword(_));
    if !union.types.iter().any(is_undefined) || union.types.iter().all(is_undefined) {
        return false;
    }
    union.types.retain(|arm| !is_undefined(arm));
    if union.types.len() == 1 {
        *ts_type = union.types.pop().expect("one arm is left");
    }
    true
}

struct Canonicalizer<'a, 's> {
    ast: AstBuilder<'a>,
    names: Names<'s>,
    spellings: HashMap<u32, String>,
    parameters: Vec<String>,
}

impl<'a, 's> Canonicalizer<'a, 's> {
    fn new(arena: &'a Allocator, program: &Program, names: Names<'s>) -> Self {
        let semantic = SemanticBuilder::new().build(program).semantic;
        let mut spellings = spellings_of_type_parameters(&semantic, names);
        if !names.is_asked_about {
            let names = Names { is_asked_about: true, ..names };
            let parameters = spellings_of_parameters(program, &semantic, names, &spellings);
            spellings.extend(parameters);
        }
        Self { ast: AstBuilder::new(arena), names, spellings, parameters: Vec::new() }
    }

    fn sort_arms(
        &self,
        arms: &mut ArenaVec<'a, TSType<'a>>,
        nested: impl Fn(TSType<'a>) -> Result<ArenaVec<'a, TSType<'a>>, TSType<'a>>,
    ) -> Option<TSType<'a>> {
        let mut keyed: Vec<(SortKey, TSType<'a>)> = Vec::with_capacity(arms.len());
        for arm in arms.take_in(self.ast.allocator) {
            match nested(arm) {
                Ok(inner) => keyed.extend(inner.into_iter().map(|arm| (SortKey::of(&arm), arm))),
                Err(arm) => keyed.push((SortKey::of(&arm), arm)),
            }
        }
        keyed.sort_by(|(left, _), (right, _)| left.cmp(right));
        keyed.dedup_by(|(left, _), (right, _)| left == right);
        if keyed.len() == 1 {
            return keyed.pop().map(|(_, arm)| arm);
        }
        arms.extend(keyed.into_iter().map(|(_, arm)| arm));
        None
    }

    fn sort_union(&self, arms: &mut ArenaVec<'a, TSType<'a>>) -> Option<TSType<'a>> {
        self.sort_arms(arms, |arm| match arm {
            TSType::TSUnionType(union) => Ok(union.unbox().types),
            other => Err(other),
        })
    }

    fn sort_intersection(&self, arms: &mut ArenaVec<'a, TSType<'a>>) -> Option<TSType<'a>> {
        self.sort_arms(arms, |arm| match arm {
            TSType::TSIntersectionType(intersection) => Ok(intersection.unbox().types),
            other => Err(other),
        })
    }

    fn builtin(&self, name: &'static str, arguments: Vec<TSType<'a>>) -> TSType<'a> {
        let arguments = self.ast.vec_from_iter(arguments);
        self.ast.ts_type_type_reference(
            SPAN,
            self.ast.ts_type_name_identifier_reference(SPAN, name),
            Some(self.ast.alloc_ts_type_parameter_instantiation(SPAN, arguments)),
        )
    }

    fn respelled_builtin(&self, reference: &mut TSTypeReference<'a>) -> Option<TSType<'a>> {
        let TSTypeName::IdentifierReference(name) = &reference.type_name else {
            return None;
        };
        if !self.names.is_builtin(name.name.as_str()) {
            return None;
        }
        match (name.name.as_str(), &mut reference.type_arguments) {
            ("Array", Some(arguments)) if arguments.params.len() == 1 => {
                let element = arguments.params.pop().expect("one argument");
                Some(self.ast.ts_type_array_type(SPAN, element))
            }
            ("String", None) => Some(self.ast.ts_type_string_keyword(SPAN)),
            ("Number", None) => Some(self.ast.ts_type_number_keyword(SPAN)),
            ("Boolean", None) => Some(self.ast.ts_type_boolean_keyword(SPAN)),
            ("Object", None) => Some(self.ast.ts_type_object_keyword(SPAN)),
            _ => None,
        }
    }

    fn dictionary(&self, members: &mut [TSSignature<'a>]) -> Option<TSType<'a>> {
        let [TSSignature::TSIndexSignature(signature)] = members else {
            return None;
        };
        let [parameter] = signature.parameters.as_mut_slice() else {
            return None;
        };
        let key = &mut parameter.type_annotation.type_annotation;
        if !matches!(key, TSType::TSStringKeyword(_) | TSType::TSNumberKeyword(_))
            || !self.names.is_builtin("Record")
        {
            return None;
        }
        let key = key.take_in(self.ast.allocator);
        let value = signature.type_annotation.type_annotation.take_in(self.ast.allocator);
        Some(self.builtin("Record", vec![key, value]))
    }

    fn property_of(&self, method: &mut TSMethodSignature<'a>) -> TSSignature<'a> {
        let annotation = |ts_type| Some(self.ast.alloc_ts_type_annotation(SPAN, ts_type));
        let returned = method.return_type.take();
        let type_annotation = match method.kind {
            TSMethodSignatureKind::Method => {
                let function = self.ast.ts_type_function_type(
                    SPAN,
                    method.type_parameters.take(),
                    method.this_param.take(),
                    method.params.take_in_box(self.ast.allocator),
                    returned.unwrap_or_else(|| {
                        self.ast.alloc_ts_type_annotation(SPAN, self.ast.ts_type_void_keyword(SPAN))
                    }),
                );
                annotation(function)
            }
            TSMethodSignatureKind::Get => returned,
            TSMethodSignatureKind::Set => {
                method.params.items.first_mut().and_then(|value| value.type_annotation.take())
            }
        };
        self.ast.ts_signature_property_signature(
            SPAN,
            method.computed,
            method.optional,
            false,
            method.key.take_in(self.ast.allocator),
            type_annotation,
        )
    }

    fn void_unless_declared(
        &self,
        return_type: &mut Option<oxc_allocator::Box<'a, TSTypeAnnotation<'a>>>,
    ) {
        return_type.get_or_insert_with(|| {
            self.ast.alloc_ts_type_annotation(SPAN, self.ast.ts_type_void_keyword(SPAN))
        });
    }
}

impl<'a> VisitMut<'a> for Canonicalizer<'a, '_> {
    fn visit_ts_type(&mut self, ts_type: &mut TSType<'a>) {
        while let TSType::TSParenthesizedType(parenthesized) = ts_type {
            *ts_type = parenthesized.type_annotation.take_in(self.ast.allocator);
        }
        walk_mut::walk_ts_type(self, ts_type);
        let replacement = match ts_type {
            TSType::TSTypeReference(reference) => self.respelled_builtin(reference),
            TSType::TSUnionType(union) => self.sort_union(&mut union.types),
            TSType::TSIntersectionType(intersection) => {
                self.sort_intersection(&mut intersection.types)
            }
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Readonly
                    && self.names.is_builtin("ReadonlyArray") =>
            {
                match &mut operator.type_annotation {
                    TSType::TSArrayType(array) => {
                        let element = array.element_type.take_in(self.ast.allocator);
                        Some(self.builtin("ReadonlyArray", vec![element]))
                    }
                    _ => None,
                }
            }
            TSType::TSTypeLiteral(literal) => self.dictionary(&mut literal.members),
            TSType::TSNamedTupleMember(member) => {
                Some(member.element_type.take_in(self.ast.allocator).into_ts_type())
            }
            _ => None,
        };
        if let Some(replacement) = replacement {
            *ts_type = replacement;
        }
    }

    fn visit_ts_tuple_element(&mut self, element: &mut TSTupleElement<'a>) {
        if let TSTupleElement::TSNamedTupleMember(member) = element {
            let is_optional = member.optional;
            let labeled = member.element_type.take_in(self.ast.allocator);
            *element = if is_optional {
                self.ast.ts_tuple_element_optional_type(SPAN, labeled.into_ts_type())
            } else {
                labeled
            };
        }
        walk_mut::walk_ts_tuple_element(self, element);
    }

    fn visit_ts_type_query(&mut self, query: &mut TSTypeQuery<'a>) {
        walk_mut::walk_ts_type_query(self, query);
        let Some(mut name) = query.expr_name.as_ts_type_name_mut() else {
            return;
        };
        while let TSTypeName::QualifiedName(qualified) = name {
            name = &mut qualified.left;
        }
        if let TSTypeName::IdentifierReference(root) = name {
            let value = self.names.values.and_then(|values| values.get(root.name.as_str()));
            if let Some(value) = value {
                root.name = self.ast.ident(value);
            }
        }
    }

    fn visit_binding_identifier(&mut self, name: &mut BindingIdentifier<'a>) {
        if let Some(spelling) = self.spellings.get(&name.span.start) {
            name.name = self.ast.ident(spelling);
        }
    }

    fn visit_identifier_reference(&mut self, name: &mut IdentifierReference<'a>) {
        if let Some(spelling) = self.spellings.get(&name.span.start) {
            name.name = self.ast.ident(spelling);
        }
    }

    fn visit_string_literal(&mut self, literal: &mut StringLiteral<'a>) {
        literal.raw = None;
    }

    fn visit_numeric_literal(&mut self, literal: &mut NumericLiteral<'a>) {
        literal.raw = None;
    }

    fn visit_property_key(&mut self, key: &mut PropertyKey<'a>) {
        walk_mut::walk_property_key(self, key);
        if let PropertyKey::StringLiteral(literal) = key {
            if is_identifier_name(literal.value.as_str()) {
                *key = self.ast.property_key_static_identifier(SPAN, literal.value.as_str());
            }
        }
    }

    fn visit_ts_signatures(&mut self, members: &mut ArenaVec<'a, TSSignature<'a>>) {
        let mut accessors: HashSet<String> = HashSet::new();
        members.retain_mut(|member| {
            let TSSignature::TSMethodSignature(method) = member else {
                return true;
            };
            let is_accessor = method.kind != TSMethodSignatureKind::Method;
            let is_new = !is_accessor || accessors.insert(print(&method.key));
            *member = self.property_of(method);
            is_new
        });
        walk_mut::walk_ts_signatures(self, members);

        let mut keyed: Vec<(SortKey, TSSignature<'a>)> = members
            .take_in(self.ast.allocator)
            .into_iter()
            .map(|member| (SortKey::of(&member), member))
            .collect();
        keyed.sort_by(|(left, _), (right, _)| left.cmp(right));
        members.extend(keyed.into_iter().map(|(_, member)| member));
    }

    fn visit_ts_property_signature(&mut self, property: &mut TSPropertySignature<'a>) {
        walk_mut::walk_ts_property_signature(self, property);
        property.computed &= !matches!(
            property.key,
            PropertyKey::StaticIdentifier(_) | PropertyKey::StringLiteral(_)
        );
        property.readonly = false;
        let annotation = property.type_annotation.get_or_insert_with(|| {
            self.ast.alloc_ts_type_annotation(SPAN, self.ast.ts_type_any_keyword(SPAN))
        });
        property.optional |= drop_undefined_arm(&mut annotation.type_annotation);
    }

    fn visit_ts_call_signature_declaration(
        &mut self,
        signature: &mut TSCallSignatureDeclaration<'a>,
    ) {
        self.void_unless_declared(&mut signature.return_type);
        walk_mut::walk_ts_call_signature_declaration(self, signature);
    }

    fn visit_ts_construct_signature_declaration(
        &mut self,
        signature: &mut TSConstructSignatureDeclaration<'a>,
    ) {
        self.void_unless_declared(&mut signature.return_type);
        walk_mut::walk_ts_construct_signature_declaration(self, signature);
    }

    fn visit_ts_index_signature_name(&mut self, name: &mut TSIndexSignatureName<'a>) {
        walk_mut::walk_ts_index_signature_name(self, name);
        name.name = self.ast.str("_");
    }

    fn visit_ts_type_predicate(&mut self, predicate: &mut TSTypePredicate<'a>) {
        if let TSTypePredicateName::Identifier(name) = &mut predicate.parameter_name {
            let mut parameters = self.parameters.iter();
            if let Some(position) = parameters.position(|parameter| parameter == name.name.as_str())
            {
                name.name = self.ast.ident(&format!("_{position}"));
            }
        }
        walk_mut::walk_ts_type_predicate(self, predicate);
    }

    fn visit_formal_parameters(&mut self, parameters: &mut FormalParameters<'a>) {
        walk_mut::walk_formal_parameters(self, parameters);
        let names = parameters.items.iter().map(|parameter| match &parameter.pattern {
            BindingPattern::BindingIdentifier(name) => name.name.to_string(),
            _ => String::new(),
        });
        self.parameters = names.collect();
        for parameter in &mut parameters.items {
            parameter.pattern = self.ast.binding_pattern_binding_identifier(SPAN, "_");
            let annotation = parameter.type_annotation.get_or_insert_with(|| {
                self.ast.alloc_ts_type_annotation(SPAN, self.ast.ts_type_any_keyword(SPAN))
            });
            if std::mem::take(&mut parameter.optional) {
                let written = annotation.type_annotation.take_in(self.ast.allocator);
                let undefined = self.ast.ts_type_undefined_keyword(SPAN);
                let mut arms = self.ast.vec_from_iter([written, undefined]);
                annotation.type_annotation = self
                    .sort_union(&mut arms)
                    .unwrap_or_else(|| self.ast.ts_type_union_type(SPAN, arms));
            }
        }
        if let Some(rest) = &mut parameters.rest {
            rest.rest.argument = self.ast.binding_pattern_binding_identifier(SPAN, "_");
        }
    }
}

pub(crate) const UNRELATED: f64 = 0.2;

fn similarity(left: &TSType, right: &TSType) -> f64 {
    use TSType as T;
    if left.content_eq(right) {
        return 1.0;
    }
    match (left, right) {
        (T::TSUnionType(_), _) | (_, T::TSUnionType(_)) => {
            0.6 * shared_arms(union_arms(left), union_arms(right))
        }
        (T::TSIntersectionType(_), _) | (_, T::TSIntersectionType(_)) => {
            shared_arms(intersection_arms(left), intersection_arms(right))
        }
        (T::TSFunctionType(a), T::TSFunctionType(b)) => signature_similarity(
            &Signature {
                generics: a.type_parameters.as_deref(),
                this: a.this_param.as_deref(),
                is_abstract: false,
                parameters: &a.params,
                returns: &a.return_type.type_annotation,
            },
            &Signature {
                generics: b.type_parameters.as_deref(),
                this: b.this_param.as_deref(),
                is_abstract: false,
                parameters: &b.params,
                returns: &b.return_type.type_annotation,
            },
        ),
        (T::TSConstructorType(a), T::TSConstructorType(b)) => signature_similarity(
            &Signature {
                generics: a.type_parameters.as_deref(),
                this: None,
                is_abstract: a.r#abstract,
                parameters: &a.params,
                returns: &a.return_type.type_annotation,
            },
            &Signature {
                generics: b.type_parameters.as_deref(),
                this: None,
                is_abstract: b.r#abstract,
                parameters: &b.params,
                returns: &b.return_type.type_annotation,
            },
        ),
        (T::TSFunctionType(_) | T::TSConstructorType(_), _)
        | (_, T::TSFunctionType(_) | T::TSConstructorType(_)) => 0.15,
        (T::TSArrayType(a), T::TSArrayType(b)) => similarity(&a.element_type, &b.element_type),
        (T::TSTypeReference(a), T::TSTypeReference(b)) => reference_similarity(
            a.type_name.content_eq(&b.type_name),
            a.type_arguments.as_deref(),
            b.type_arguments.as_deref(),
        ),
        (T::TSImportType(a), T::TSImportType(b)) => reference_similarity(
            same_import(a, b),
            a.type_arguments.as_deref(),
            b.type_arguments.as_deref(),
        ),
        (T::TSTypePredicate(a), T::TSTypePredicate(b))
            if a.asserts == b.asserts && a.parameter_name.content_eq(&b.parameter_name) =>
        {
            annotation_similarity(a.type_annotation.as_deref(), b.type_annotation.as_deref())
        }
        (T::TSTupleType(a), T::TSTupleType(b)) => {
            if a.element_types.len() == b.element_types.len() {
                let mut elements = Parts::default();
                for (a, b) in a.element_types.iter().zip(&b.element_types) {
                    let size = size_of(|sizes| sizes.visit_ts_tuple_element(a))
                        + size_of(|sizes| sizes.visit_ts_tuple_element(b));
                    elements.add(tuple_element_similarity(a, b), size);
                }
                elements.similarity()
            } else {
                DIFFERENT_LENGTH
            }
        }
        (T::TSTypeLiteral(a), T::TSTypeLiteral(b)) => members_similarity(&a.members, &b.members),
        (T::TSTypeOperatorType(a), T::TSTypeOperatorType(b)) if a.operator == b.operator => {
            similarity(&a.type_annotation, &b.type_annotation)
        }
        (T::TSIndexedAccessType(a), T::TSIndexedAccessType(b)) => {
            similarity(&a.object_type, &b.object_type) * similarity(&a.index_type, &b.index_type)
        }
        (T::TSConditionalType(a), T::TSConditionalType(b)) => conditional_similarity(a, b),
        (T::TSMappedType(a), T::TSMappedType(b)) => mapped_similarity(a, b),
        (T::TSTemplateLiteralType(a), T::TSTemplateLiteralType(b)) => template_similarity(a, b),
        _ if is_literal(left) && is_literal(right) => 0.0,
        _ => UNRELATED,
    }
}

const DIFFERENT_LENGTH: f64 = 0.3;

fn is_literal(ts_type: &TSType) -> bool {
    matches!(
        ts_type,
        TSType::TSLiteralType(literal) if !matches!(literal.literal, TSLiteral::TemplateLiteral(_))
    )
}

fn is_atom(ts_type: &TSType) -> bool {
    ts_type.is_keyword()
        || is_literal(ts_type)
        || matches!(
            ts_type,
            TSType::TSTypeReference(reference) if reference.type_arguments.is_none()
        )
        || matches!(ts_type, TSType::TSTypeQuery(query) if query.type_arguments.is_none())
}

fn union_arms<'t, 'a>(ts_type: &'t TSType<'a>) -> &'t [TSType<'a>] {
    match ts_type {
        TSType::TSUnionType(union) => &union.types,
        other => std::slice::from_ref(other),
    }
}

fn intersection_arms<'t, 'a>(ts_type: &'t TSType<'a>) -> &'t [TSType<'a>] {
    match ts_type {
        TSType::TSIntersectionType(intersection) => &intersection.types,
        other => std::slice::from_ref(other),
    }
}

fn shared_arms(left: &[TSType], right: &[TSType]) -> f64 {
    let shared = left.iter().filter(|arm| right.iter().any(|other| arm.content_eq(other))).count();
    (shared * 2) as f64 / (left.len() + right.len()) as f64
}

fn mean(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len().max(1) as f64;
    values.sum::<f64>() / count
}

struct Signature<'t, 'a> {
    generics: Option<&'t TSTypeParameterDeclaration<'a>>,
    this: Option<&'t TSThisParameter<'a>>,
    is_abstract: bool,
    parameters: &'t FormalParameters<'a>,
    returns: &'t TSType<'a>,
}

impl<'t, 'a> Signature<'t, 'a> {
    fn passed(&self) -> Vec<Option<&'t TSTypeAnnotation<'a>>> {
        self.this
            .iter()
            .map(|this| this.type_annotation.as_deref())
            .chain(self.parameters.items.iter().map(|item| item.type_annotation.as_deref()))
            .chain(self.parameters.rest.iter().map(|rest| rest.type_annotation.as_deref()))
            .collect()
    }

    fn form(&self) -> (usize, bool, bool, bool, usize) {
        (
            self.parameters.items.len(),
            self.parameters.rest.is_some(),
            self.this.is_some(),
            self.is_abstract,
            self.generics.map_or(0, |generics| generics.params.len()),
        )
    }

    fn bounds(&self) -> Vec<Option<&'t TSType<'a>>> {
        let parameters: &[TSTypeParameter] = self.generics.map_or(&[], |generics| &generics.params);
        let bounds = parameters
            .iter()
            .flat_map(|parameter| [parameter.constraint.as_ref(), parameter.default.as_ref()]);
        bounds.collect()
    }
}

fn signature_similarity(left: &Signature, right: &Signature) -> f64 {
    let passed = if left.form() == right.form() {
        let types = left
            .passed()
            .into_iter()
            .zip(right.passed())
            .map(|(left, right)| annotation_similarity(left, right));
        let bounds = left.bounds().into_iter().zip(right.bounds()).filter_map(|pair| match pair {
            (None, None) => None,
            (Some(left), Some(right)) => Some(similarity(left, right)),
            _ => Some(UNRELATED),
        });
        let all: Vec<f64> = types.chain(bounds).collect();
        if all.is_empty() {
            1.0
        } else {
            mean(all.into_iter())
        }
    } else {
        DIFFERENT_LENGTH
    };
    0.35 * passed + 0.65 * similarity(left.returns, right.returns)
}

fn annotation_similarity(left: Option<&TSTypeAnnotation>, right: Option<&TSTypeAnnotation>) -> f64 {
    match (left, right) {
        (Some(left), Some(right)) => similarity(&left.type_annotation, &right.type_annotation),
        (None, None) => 1.0,
        _ => UNRELATED,
    }
}

fn reference_similarity(
    same_generic: bool,
    left: Option<&TSTypeParameterInstantiation>,
    right: Option<&TSTypeParameterInstantiation>,
) -> f64 {
    let (true, Some(left), Some(right)) = (same_generic, left, right) else {
        return UNRELATED;
    };
    let (left, right) = (&left.params, &right.params);
    if left.len() != right.len() {
        return UNRELATED;
    }
    let sorted = |arguments: &[TSType]| {
        let mut spellings: Vec<String> = arguments.iter().map(print).collect();
        spellings.sort();
        spellings
    };
    if left.len() >= 2 && sorted(left) == sorted(right) {
        return 0.25;
    }
    0.35 + 0.4 * mean(left.iter().zip(right.iter()).map(|(left, right)| similarity(left, right)))
}

fn same_import(left: &TSImportType, right: &TSImportType) -> bool {
    left.source.value == right.source.value && left.qualifier.content_eq(&right.qualifier)
}

fn tuple_element_similarity(left: &TSTupleElement, right: &TSTupleElement) -> f64 {
    use TSTupleElement as E;
    match (left, right) {
        (E::TSRestType(a), E::TSRestType(b)) => similarity(&a.type_annotation, &b.type_annotation),
        (E::TSOptionalType(a), E::TSOptionalType(b)) => {
            similarity(&a.type_annotation, &b.type_annotation)
        }
        _ => match (left.as_ts_type(), right.as_ts_type()) {
            (Some(left), Some(right)) => similarity(left, right),
            _ => UNRELATED,
        },
    }
}

fn members_similarity(left: &[TSSignature], right: &[TSSignature]) -> f64 {
    let alike = |left: &TSSignature, right: &TSSignature| match (left, right) {
        (TSSignature::TSPropertySignature(a), TSSignature::TSPropertySignature(b)) => {
            let types =
                annotation_similarity(a.type_annotation.as_deref(), b.type_annotation.as_deref());
            if a.optional == b.optional {
                types
            } else {
                types * 0.5
            }
        }
        _ => 1.0,
    };
    let mut named: BTreeMap<(bool, String), [Vec<&TSSignature>; 2]> = BTreeMap::new();
    for (side, members) in [left, right].into_iter().enumerate() {
        for member in members {
            let name = match member {
                TSSignature::TSPropertySignature(property) => {
                    (property.computed, print(&property.key))
                }
                other => (false, print(other)),
            };
            named.entry(name).or_default()[side].push(member);
        }
    }
    let matched = named.values().map(|[left, right]| -> f64 {
        let pairs = best_assignment(left.len(), right.len(), |a, b| alike(left[a], right[b]));
        pairs.into_iter().map(|(a, b)| alike(left[a], right[b])).sum()
    });
    2.0 * matched.sum::<f64>() / (left.len() + right.len()).max(1) as f64
}

fn conditional_similarity(left: &TSConditionalType, right: &TSConditionalType) -> f64 {
    let is_opposite = left.true_type.content_eq(&right.false_type)
        && left.false_type.content_eq(&right.true_type)
        && !left.true_type.content_eq(&left.false_type);
    if is_opposite {
        return UNRELATED;
    }
    let condition = similarity(&left.check_type, &right.check_type)
        * similarity(&left.extends_type, &right.extends_type);
    let mut branches = Parts::default();
    branches.compare(&left.true_type, &right.true_type);
    branches.compare(&left.false_type, &right.false_type);
    condition * branches.similarity()
}

fn mapped_similarity(left: &TSMappedType, right: &TSMappedType) -> f64 {
    let either = |left: Option<&TSType>, right: Option<&TSType>| match (left, right) {
        (Some(left), Some(right)) => similarity(left, right),
        (None, None) => 1.0,
        _ => UNRELATED,
    };
    let similarity = similarity(&left.constraint, &right.constraint)
        * either(left.name_type.as_ref(), right.name_type.as_ref())
        * either(left.type_annotation.as_ref(), right.type_annotation.as_ref());
    if left.optional == right.optional && left.readonly == right.readonly {
        similarity
    } else {
        similarity * 0.5
    }
}

fn template_similarity(left: &TSTemplateLiteralType, right: &TSTemplateLiteralType) -> f64 {
    let same_text = left.quasis.len() == right.quasis.len()
        && left.quasis.iter().zip(&right.quasis).all(|(a, b)| a.value.raw == b.value.raw);
    if !same_text {
        return UNRELATED;
    }
    let mut parts = Parts::default();
    for (left, right) in left.types.iter().zip(&right.types) {
        parts.compare(left, right);
    }
    parts.similarity()
}

#[derive(Default)]
struct Parts {
    similar: f64,
    total: f64,
}

impl Parts {
    fn add(&mut self, similarity: f64, size: f64) {
        self.similar += similarity * size;
        self.total += size;
    }

    fn compare(&mut self, left: &TSType, right: &TSType) {
        self.add(similarity(left, right), size(left) + size(right));
    }

    fn similarity(&self) -> f64 {
        if self.total > 0.0 {
            self.similar / self.total
        } else {
            1.0
        }
    }
}

#[derive(Default)]
struct Sizes {
    count: f64,
}

impl<'a> Visit<'a> for Sizes {
    fn visit_ts_type(&mut self, ts_type: &TSType<'a>) {
        self.count += 1.0;
        walk::walk_ts_type(self, ts_type);
    }

    fn visit_ts_signature(&mut self, member: &TSSignature<'a>) {
        self.count += 1.0;
        walk::walk_ts_signature(self, member);
    }
}

fn size_of(visit: impl FnOnce(&mut Sizes)) -> f64 {
    let mut sizes = Sizes::default();
    visit(&mut sizes);
    sizes.count
}

fn size(ts_type: &TSType) -> f64 {
    size_of(|sizes| sizes.visit_ts_type(ts_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spelled(text: &str) -> String {
        spell(text, Names::default())
    }

    fn compared(left: &str, right: &str) -> f64 {
        let (left, right) = (spelled(left), spelled(right));
        let arena = Allocator::default();
        let similarity = TypeTrees::new(&arena).similarity(&left, &right);
        let mirrored = TypeTrees::new(&arena).similarity(&right, &left);
        assert!((similarity - mirrored).abs() < 1e-12, "{left} / {right}");
        similarity
    }

    fn assert_same(left: &str, right: &str) {
        assert_eq!(spelled(left), spelled(right), "{left} / {right}");
    }

    fn assert_apart(left: &str, right: &str) {
        assert_ne!(spelled(left), spelled(right), "{left} / {right}");
        assert!(compared(left, right) < 0.8, "{left} / {right}: {}", compared(left, right));
    }

    #[test]
    fn parentheses_are_part_of_a_type() {
        assert_apart("(string | number)[]", "string | number[]");
        assert_apart("(() => User) | null", "() => User | null");
        assert_apart("(() => User)[]", "() => User[]");
        assert_apart("Base & (Left | Right)", "(Base & Left) | Right");
        assert_apart("keyof (User | Order)", "(keyof User) | Order");
        assert_apart("(new () => User)[]", "new () => User[]");
        assert_apart("Promise<(A | B)[]>", "Promise<A | B[]>");
        assert_same("((string)) | (number)", "string | number");
        assert_same("(A | (B | C))", "A | B | C");
    }

    #[test]
    fn spellings_of_one_type_agree() {
        assert_same("string | number", "number | string");
        assert_same("Array<string | number>", "(number | string)[]");
        assert_same("Array<Array<string>>", "string[][]");
        assert_same("readonly string[]", "ReadonlyArray<string>");
        assert_same("readonly (string | number)[]", "ReadonlyArray<number | string>");
        assert_same("{ [key: string]: User }", "Record<string, User>");
        assert_same("String", "string");
        assert_same("'open'", "\"open\"");
        assert_same("0x10", "16");
        assert_same("A | B | A", "B | A");
        assert_same("B & A", "A & B");
        assert_same("ns.Box<Array<string>>", "ns.Box<string[]>");
        assert_eq!(spelled("PhoneNumber"), "PhoneNumber");
        assert_same("[Array<A>, B | C]", "[A[], C | B]");
        assert_same("Promise<[x: number, y: A]>", "Promise<[number, second: A]>");
        assert_same("[x: number, y?: A, ...rest: B[]]", "[number, A?, ...B[]]");
        assert_ne!(spelled("[x: number, y?: A]"), spelled("[x: number, y: A]"));
        assert_same("T extends A | B ? X : Y", "T extends B | A ? X : Y");
        assert_same("() => User | null", "() => null | User");
        assert_same("| 'a'\n  | 'b'", "'a' | 'b'");
        assert_same("{ a: A, b: B }", "{\n  b: B; // second\n  a: A;\n}");
    }

    #[test]
    fn a_readonly_tuple_is_no_array_of_tuples() {
        assert_apart("readonly [number, number]", "ReadonlyArray<[number, number]>");
    }

    #[test]
    fn signatures_are_spelled_without_the_names_of_their_parameters() {
        assert_same(
            "(message: string, level?: Level, ...details: unknown[]) => void",
            "(text: string, severity: Level | undefined, ...rest: unknown[]) => void",
        );
        assert_same("(done: (error: Error) => void) => void", "(cb: (e: Error) => void) => void");
        assert_same("(value: unknown) => value is User", "(input: unknown) => input is User");
        assert_same("(a) => void", "(a: any) => void");
        assert_same("(value: number) => typeof value", "(size: number) => typeof size");
        assert_same("(a: A, b: A) => [typeof a, typeof b]", "(x: A, y: A) => [typeof y, typeof x]");
        assert_apart("(value: number) => typeof value", "(size: number) => typeof value");
        assert_same("(...all: A[]) => typeof all", "(...rest: A[]) => typeof rest");
        assert_same("(x?: A) => typeof x", "(y: A | undefined) => typeof y");
        assert_same("<T>(x: T[]) => typeof x", "<U>(y: U[]) => typeof y");
        let sized = "{ size: number; at: Date }";
        assert_same(
            &format!("({{ size }}: {sized}) => typeof size"),
            &format!("({{ size: rows }}: {sized}) => typeof rows"),
        );
        assert_apart(
            &format!("({{ size }}: {sized}) => typeof size"),
            &format!("({{ at }}: {sized}) => typeof at"),
        );
        assert_apart(
            &format!("({{ size }}: {sized}) => typeof size"),
            &format!("(all: {sized}) => typeof all"),
        );
        assert_same("(x: A, y: A) => x is B", "(one: A, two: A) => one is B");
        assert_same("(x: A) => (y: A) => y is B", "(y: A) => (x: A) => x is B");
        assert_apart("(x: A, y: A) => x is B", "(x: A, y: A) => y is B");
        assert_apart("(x: A) => asserts x is B", "(x: A) => x is B");
        assert_apart("(x: A) => asserts x is B", "(x: A) => asserts x");
        for text in ["(x: A, y: A) => y is B", "(x: A) => typeof x", "<T>(x: T) => T | null"] {
            assert_eq!(spelled(&spelled(text)), spelled(text));
        }
        assert_apart("(value: number) => typeof value", "(value: Date) => typeof value");
        assert_apart("(...parts: string[]) => string", "(parts: string[]) => string");
        assert_ne!(spelled("(level?: Level) => void"), spelled("(level: Level) => void"));
    }

    #[test]
    fn type_parameters_are_spelled_by_position() {
        let declared = |names: [&str; 2]| names.map(str::to_string);
        let names = declared(["T", "Key"]);
        let within = Names { declared: &names, ..Names::default() };
        assert_eq!(spell("Map<Key, T[]>", within), "Map<$1, $0[]>");
        assert_eq!(spell("<R>(item: T) => R", within), "<$f0>(_: $0) => $f0");
        assert_eq!(spell("ts.T | \"T\" | `${T}-T`", within), "\"T\" | `${$0}-T` | ts.T");
        let (straight, swapped) = (declared(["T", "U"]), declared(["U", "T"]));
        assert_eq!(
            spell("Box<T | U>", Names { declared: &straight, ..Names::default() }),
            spell("Box<T | U>", Names { declared: &swapped, ..Names::default() }),
        );

        assert_same("<T>(items: T[]) => T", "<Item>(list: Item[]) => Item");
        assert_same("{ [K in keyof A]: A[K] }", "{ [P in keyof A]: A[P] }");
        assert_same(
            "T extends Promise<infer Value> ? Value : never",
            "T extends Promise<infer R> ? R : never",
        );
        assert_same("{ map<U>(f: (x: A) => U): U[] }", "{ map<R>(g: (y: A) => R): R[] }");
        assert_same(
            "T extends Promise<infer V> | Array<infer V> ? V : T",
            "T extends Array<infer W> | Promise<infer W> ? W : T",
        );
        assert_same(
            "T extends { a: infer A; b: infer B } ? [A, B] : never",
            "T extends { b: infer X; a: infer Y } ? [Y, X] : never",
        );
        assert_apart(
            "T extends { a: infer A; b: infer B } ? [A, B] : never",
            "T extends { a: infer A; b: infer B } ? [B, A] : never",
        );
        assert_same(
            "{ pick<T>(from: T[]): T; map<A, B>(from: A, to: (a: A) => B): B }",
            "{ map<X, Y>(from: X, to: (x: X) => Y): Y; pick<Z>(from: Z[]): Z }",
        );
        assert_same(
            "(<T>(x: T) => T) | (<U>(y: U[]) => U)",
            "(<A>(y: A[]) => A) | (<B>(x: B) => B)",
        );
        assert_eq!(
            spell("<A, B>(a: A, b: <C>(c: C) => B) => A", within),
            "<$f0, $f1>(_: $f0, _: <$f2>(_: $f2) => $f1) => $f0"
                .replace("$f0, $f1>", "\n\t$f0,\n\t$f1\n>")
        );
        assert_eq!(spell("<T>(item: T) => T", within), "<$f0>(_: $f0) => $f0");
        assert_apart("<T extends A>(x: T) => B", "<T extends C>(x: T) => D");
    }

    #[test]
    fn names_the_file_declares_itself_are_no_builtins() {
        let shadowed: HashSet<String> = ["Record", "String"].map(str::to_string).into();
        let names = Names { shadowed: Some(&shadowed), ..Names::default() };
        assert_eq!(spell("String", names), "String");
        assert_eq!(spell("Number", names), "number");
        assert_ne!(spell("{ [key: string]: A }", names), spell("Record<string, A>", names));
    }

    #[test]
    fn members_of_an_object_type_have_one_spelling() {
        assert_same("{ run(x: string): number }", "{ run: (y: string) => number }");
        assert_same("{ get size(): number; set size(value: number) }", "{ size: number }");
        assert_same("{ readonly id: string }", "{ id: string }");
        assert_same("{ \"id\": string }", "{ id: string }");
        assert_same("{ [\"id\"]: string }", "{ id: string }");
        assert_same("{ [\"content-type\"]: string }", "{ 'content-type': string }");
        assert_ne!(spelled("{ [id]: string }"), spelled("{ id: string }"));
        assert_same("{ id: string | undefined }", "{ id?: string }");
        assert_same("{ note }", "{ note: any }");
        assert_ne!(spelled("{ id?: string }"), spelled("{ id: string }"));
        assert_ne!(spelled("{ \"content-type\": string }"), spelled("{ contentType: string }"));
    }

    #[test]
    fn a_union_loses_its_undefined_arm_only_at_the_top() {
        let split = |text: &str| without_undefined(&spelled(text));
        assert_eq!(split("User | undefined").as_deref(), Some("User"));
        assert_eq!(split("undefined | A | B").as_deref(), Some("A | B"));
        assert_eq!(split("(() => User) | undefined").as_deref(), Some("() => User"));
        assert_eq!(split("() => User | undefined"), None);
        assert_eq!(split("(User | undefined)[]"), None);
        assert_eq!(split("undefined"), None);
        assert_eq!(split("User"), None);
    }

    #[test]
    fn class_names_are_replaced_and_nothing_else() {
        let replaced = |text: &str| without_class_names(&spelled(text));
        assert_eq!(replaced("Map<string, InvoiceRepo>"), "$T<string, $T>");
        assert_eq!(replaced("InvoiceRepo"), replaced("ReceiptRepo"));
        assert_ne!(replaced("SyntaxKind.Block"), replaced("SyntaxKind.Identifier"));
        assert_ne!(replaced("React.ComponentType"), replaced("Preact.ComponentType"));
        assert_eq!(replaced("T | URL"), "T | URL");
        assert_ne!(replaced("'Open'"), replaced("'Closed'"));
    }

    #[test]
    fn traits_tell_atoms_and_discriminants() {
        let traits = |text: &str| TypeTraits::of(&spelled(text));
        for atom in
            ["string", "User", "ns.User", "'a'", "1", "-1", "1n", "true", "null", "typeof user"]
        {
            assert!(traits(atom).is_atom, "{atom}");
        }
        for compound in ["User[]", "Box<User>", "'a' | 'b'", "() => User", "`${A}`", "[A]"] {
            assert!(!traits(compound).is_atom, "{compound}");
        }
        for (left, right) in [("'a'", "'b'"), ("-1", "1"), ("1n", "2n"), ("true", "false")] {
            assert!(traits(left).discriminates(&traits(right)), "{left} / {right}");
        }
        assert!(traits("Kind.A").discriminates(&traits("Kind.B")));
        assert!(!traits("Kind.A").discriminates(&traits("Other.B")));
        assert!(!traits("'a'").discriminates(&traits("Kind.A")));
        assert!(!traits("'a' | 'b'").discriminates(&traits("'a' | 'c'")));
        assert!(traits(r#"'say "yes"'"#).is_literal);
    }

    #[test]
    fn different_types_are_as_alike_as_their_parts() {
        let about = |left: &str, right: &str, expected: f64| {
            let similarity = compared(left, right);
            assert!((similarity - expected).abs() < 1e-9, "{left} / {right}: {similarity}");
        };
        about("ShopUser", "ShopOrder", 0.2);
        about("SyntaxKind.Block", "SyntaxKind.Identifier", 0.2);
        about("\"mouse-enter\"", "\"mouse-leave\"", 0.0);
        about("1", "2", 0.0);
        about("typeof stringSource", "typeof numberSource", 0.2);
        about("ShopUser[]", "ShopOrder[]", 0.2);
        about("string[]", "string", 0.2);
        about("Promise<User>", "Promise<Order>", 0.43);
        about("React.ComponentType<Props>", "Preact.ComponentType<Props>", 0.2);
        about("Map<string, number>", "Map<number, string>", 0.25);
        about("Record<string, User>", "Record<string, Order>", 0.59);
        about("string | number", "string | boolean", 0.3);
        about("(User | Error)[]", "(Order | Error)[]", 0.3);
        about("A & B", "A & C", 0.5);
        about("(id: string) => User", "(id: string) => Order", 0.48);
        about("(id: string) => User", "(id: number) => User", 0.72);
        about("(id: string) => User", "() => User", 0.755);
        about("() => User", "User", 0.15);
        about("() => User", "new () => User", 0.15);
        about("abstract new () => User", "new () => User", 0.755);
        about("(v: unknown) => v is string", "(v: unknown) => v is number", 0.48);
        about("[ShopUser, number]", "[ShopOrder, number]", 0.6);
        about("[A, B]", "[A, B, C]", 0.3);
        about("{ id: string; user: ShopUser }", "{ id: string; user: ShopOrder }", 0.6);
        about("{ id: string }", "{ id?: string }", 0.5);
        about("{ [id]: string }", "{ id: string }", 0.0);
        about("{ f(x: A): B; f(x: C): B }", "{ f(x: A): B; g(x: C): B }", 0.5);
        about("{ f(x: A): B; g(x: C): B }", "{ f(x: A): B; f(x: C): B }", 0.5);
        about("{ f(x: A): B; f(x: C): D }", "{ f(x: C): D; f(x: A): B }", 1.0);
        about("{ f(x: A): B; f(x: C): D }", "{ f(x: A): B }", 2.0 / 3.0);
        about("{ f(x: A): B }", "{ f(x: A): B; f(x: C): D }", 2.0 / 3.0);
        about("<T = string>() => T", "<U = number>() => U", 0.72);
        about("<T = string>() => T", "<U>() => U", 0.72);
        about("keyof ShopUser", "keyof ShopOrder", 0.2);
        about("ShopUser['id']", "ShopOrder['id']", 0.2);
        about("ShopUser['id']", "ShopUser['name']", 0.0);
        about("T extends A ? B : C", "T extends A ? B : D", 0.6);
        about("T extends A ? B : C", "T extends D ? B : C", 0.2);
        about("T extends A ? B : C", "T extends A ? C : B", 0.2);
        about("T extends Box<infer V> ? V : never", "T extends Bag<infer V> ? V : never", 0.2);
        about("T extends A ? A[] : never", "T extends A ? A : never", 0.52);
        about("{ [K in keyof A]: A[K] }", "{ [K in keyof A]: B[K] }", 0.2);
        about("{ [K in keyof A]: A[K] }", "{ [K in keyof A]?: A[K] }", 0.5);
        about("{ [K in keyof A]: A[K] }", "{ -readonly [K in keyof A]: A[K] }", 0.5);
        about("`${A}px`", "`${B}px`", 0.2);
        about("`${A}px`", "`${A}em`", 0.2);
        about("[A, B]", "{ a: A; b: B }", 0.2);
    }

    #[test]
    fn a_base_class_need_not_be_a_type() {
        assert_same("Mixin( Base,\n  Other )", "Mixin(Base, Other)");
        assert_same("Mixin(Base)<Array<A>, B | C>", "Mixin(Base)<A[], C | B>");
        assert_same("(class {})", "class {}");
        assert_ne!(spelled("Mixin(Base)"), spelled("Mixin(Other)"));
        assert_ne!(spelled("Mixin(Base)<A>"), spelled("Mixin(Base)<B>"));
        let (left, right) = (["T".to_string()], ["Item".to_string()]);
        assert_eq!(
            spell("Mixin<T>(Base)<T[]>", Names { declared: &left, ..Names::default() }),
            spell("Mixin<Item>(Base)<Item[]>", Names { declared: &right, ..Names::default() }),
        );
        assert_eq!(without_undefined("Mixin(Base)"), None);
        assert_eq!(spelled("A; type B = C"), "A; type B = C");
    }

    #[test]
    fn a_spelling_spells_itself() {
        for text in [
            "Array<A | B> | undefined",
            "(a: A, b?: B) => (() => C) | null",
            "<T extends keyof A>(key: T) => A[T]",
            "{ b: B; a(x: X): Y; [Symbol.iterator](): Z; (n: N): M; new (o: O): P }",
            "{ b<T>(x: T): T; a<T, U>(x: T): U }",
            "{ [Key in keyof A]: { [Inner in Key]: Inner } }",
            "T extends (infer U)[] ? U : { [K in keyof T as `get${K}`]?: T[K] }",
            "T extends { b: infer B; a: infer A } | { c: infer C } ? [C, B, A] : never",
            "asserts value is User",
            "import(\"./user\").User<string>",
            "unique symbol",
        ] {
            let once = spelled(text);
            assert_eq!(spelled(&once), once, "{text}");
        }
    }
}
