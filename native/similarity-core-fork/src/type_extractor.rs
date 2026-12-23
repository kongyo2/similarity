use std::collections::{HashMap, HashSet};

use oxc_ast::ast::{
    BindingIdentifier, FormalParameters, Program, TSGlobalDeclaration, TSInterfaceDeclaration,
    TSMethodSignatureKind, TSSignature, TSType, TSTypeAliasDeclaration, TSTypeAnnotation,
    TSTypeName, TSTypeParameterDeclaration, TSTypeReference,
};
use oxc_ast_visit::Visit;
use oxc_span::{GetSpan, Span};

#[cfg(test)]
use crate::declarations::{extract_declarations, DeclarationKinds};
use crate::function_extractor::member_name;
use crate::source::{slice, LineIndex};
use crate::type_syntax::{optional_member, spell, Names, BUILTIN_TYPES};
use crate::typeof_values::TypeofValues;

#[derive(Debug, Clone)]
pub struct TypeDefinition {
    pub name: String,
    pub kind: TypeKind,
    pub properties: Vec<PropertyDefinition>,
    pub extends: Vec<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub file_path: String,
    pub has_ignore_directive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Interface,
    TypeAlias,
    TypeLiteral,
}

#[derive(Debug, Clone)]
pub struct PropertyDefinition {
    pub name: String,
    pub type_annotation: String,
    pub optional: bool,
}

impl PropertyDefinition {
    fn new(name: String, spelling: String, optional: bool) -> Self {
        let (type_annotation, optional) = optional_member(spelling, optional);
        Self { name, type_annotation, optional }
    }
}

#[derive(Debug, Clone)]
pub struct TypeLiteralDefinition {
    pub name: String,
    pub properties: Vec<PropertyDefinition>,
    pub start_line: usize,
    pub end_line: usize,
    pub file_path: String,
    pub has_ignore_directive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeLiteralContext {
    FunctionReturn(String),
    FunctionParameter(String, String),
    VariableDeclaration(String),
    ArrowFunctionReturn(String),
}

impl TypeLiteralContext {
    #[must_use]
    pub fn display_name(&self) -> String {
        match self {
            TypeLiteralContext::FunctionReturn(name) => format!("{name} (return type)"),
            TypeLiteralContext::FunctionParameter(func_name, param_name) => {
                format!("{func_name} (parameter: {param_name})")
            }
            TypeLiteralContext::VariableDeclaration(name) => format!("{name} (variable)"),
            TypeLiteralContext::ArrowFunctionReturn(name) => format!("{name} (arrow function)"),
        }
    }
}

pub(crate) struct TypeExtractor<'s> {
    pub(crate) source_text: &'s str,
    pub(crate) file_path: &'s str,
    shadowed: HashSet<String>,
    values: TypeofValues,
    lines: &'s LineIndex,
}

pub(crate) struct Scope {
    generics: Vec<String>,
    values: HashMap<String, String>,
}

impl<'s> TypeExtractor<'s> {
    #[must_use]
    pub(crate) fn new(
        program: &Program,
        source_text: &'s str,
        file_path: &'s str,
        lines: &'s LineIndex,
    ) -> Self {
        struct Bindings {
            shadowed: HashSet<String>,
        }
        impl<'a> Visit<'a> for Bindings {
            fn visit_binding_identifier(&mut self, name: &BindingIdentifier<'a>) {
                if BUILTIN_TYPES.contains(&name.name.as_str()) {
                    self.shadowed.insert(name.name.to_string());
                }
            }

            fn visit_ts_global_declaration(&mut self, _: &TSGlobalDeclaration<'a>) {}
        }
        let mut bindings = Bindings { shadowed: HashSet::new() };
        bindings.visit_program(program);
        Self {
            source_text,
            file_path,
            shadowed: bindings.shadowed,
            values: TypeofValues::of(program, source_text, file_path),
            lines,
        }
    }

    pub(crate) fn scope(
        &self,
        span: Span,
        type_parameters: Option<&TSTypeParameterDeclaration>,
    ) -> Scope {
        let generics = type_parameters.map_or_else(Vec::new, |declared| {
            declared.params.iter().map(|parameter| parameter.name.name.to_string()).collect()
        });
        Scope { generics, values: self.values.within(span) }
    }

    pub(crate) fn line_of(&self, offset: u32) -> usize {
        self.lines.line_of(offset) as usize
    }

    pub(crate) fn text(&self, span: Span) -> &'s str {
        slice(self.source_text, span).unwrap_or_default()
    }

    pub(crate) fn annotation_text(&self, annotation: Option<&TSTypeAnnotation>) -> &'s str {
        annotation.map_or("any", |annotation| self.text(annotation.type_annotation.span()))
    }

    pub(crate) fn spell(&self, text: &str, scope: &Scope) -> String {
        let names = Names {
            declared: &scope.generics,
            shadowed: Some(&self.shadowed),
            values: Some(&scope.values),
            ..Names::default()
        };
        spell(text, names)
    }

    pub(crate) fn interface(
        &self,
        interface: &TSInterfaceDeclaration,
        name: String,
        ignored: bool,
    ) -> TypeDefinition {
        let scope = self.scope(interface.span, interface.type_parameters.as_deref());
        TypeDefinition {
            name,
            kind: TypeKind::Interface,
            properties: self.members(&interface.body.body, &scope),
            extends: interface
                .extends
                .iter()
                .map(|base| self.spell(self.text(base.span), &scope))
                .collect(),
            start_line: self.line_of(interface.span.start),
            end_line: self.line_of(interface.span.end),
            file_path: self.file_path.to_string(),
            has_ignore_directive: ignored,
        }
    }

    pub(crate) fn alias(
        &self,
        alias: &TSTypeAliasDeclaration,
        name: String,
        ignored: bool,
    ) -> TypeDefinition {
        let scope = self.scope(alias.span, alias.type_parameters.as_deref());
        let (properties, extends) =
            self.alias_shape(&alias.type_annotation, &scope).unwrap_or_else(|| {
                let body = self.spell(self.text(alias.type_annotation.span()), &scope);
                (vec![PropertyDefinition::new("<type-body>".to_string(), body, false)], Vec::new())
            });
        TypeDefinition {
            name,
            kind: TypeKind::TypeAlias,
            properties,
            extends,
            start_line: self.line_of(alias.span.start),
            end_line: self.line_of(alias.span.end),
            file_path: self.file_path.to_string(),
            has_ignore_directive: ignored,
        }
    }

    pub(crate) fn literal(
        &self,
        annotation: &TSTypeAnnotation,
        type_parameters: Option<&TSTypeParameterDeclaration>,
        context: &TypeLiteralContext,
        ignored: bool,
    ) -> Option<TypeLiteralDefinition> {
        let TSType::TSTypeLiteral(literal) = annotation.type_annotation.without_parenthesized()
        else {
            return None;
        };
        let scope = self.scope(annotation.span, type_parameters);
        Some(TypeLiteralDefinition {
            name: context.display_name(),
            properties: self.members(&literal.members, &scope),
            start_line: self.line_of(literal.span.start),
            end_line: self.line_of(literal.span.end),
            file_path: self.file_path.to_string(),
            has_ignore_directive: ignored,
        })
    }

    fn alias_shape(
        &self,
        ts_type: &TSType,
        scope: &Scope,
    ) -> Option<(Vec<PropertyDefinition>, Vec<String>)> {
        let spelled = |ts_type: &TSType| self.spell(self.text(ts_type.span()), scope);
        let only = |name: String, spelling: String| {
            Some((vec![PropertyDefinition::new(name, spelling, false)], Vec::new()))
        };
        match ts_type.without_parenthesized() {
            TSType::TSTypeLiteral(literal) => {
                Some((self.members(&literal.members, scope), Vec::new()))
            }
            TSType::TSFunctionType(_) => only("<call>".to_string(), spelled(ts_type)),
            TSType::TSConstructorType(_) => only("<new>".to_string(), spelled(ts_type)),
            TSType::TSTypeReference(reference) => {
                let (key, value) = self.record_arguments(reference)?;
                only(format!("[index: {key}]"), spelled(value))
            }
            TSType::TSIntersectionType(intersection) => {
                let mut properties = Vec::new();
                let mut bases = Vec::new();
                for constituent in &intersection.types {
                    match constituent.without_parenthesized() {
                        TSType::TSTypeLiteral(literal) => {
                            properties.extend(self.members(&literal.members, scope));
                        }
                        TSType::TSTypeReference(_) => bases.push(spelled(constituent)),
                        _ => return None,
                    }
                }
                let mut names = HashSet::new();
                if !properties.iter().all(|property| names.insert(property.name.as_str())) {
                    return None;
                }
                (!properties.is_empty()).then_some((properties, bases))
            }
            _ => None,
        }
    }

    fn record_arguments<'t, 'a>(
        &self,
        reference: &'t TSTypeReference<'a>,
    ) -> Option<(&'static str, &'t TSType<'a>)> {
        let TSTypeName::IdentifierReference(name) = &reference.type_name else {
            return None;
        };
        let [key, value] = reference.type_arguments.as_ref()?.params.as_slice() else {
            return None;
        };
        if name.name != "Record" || self.shadowed.contains("Record") {
            return None;
        }
        match key.without_parenthesized() {
            TSType::TSStringKeyword(_) => Some(("string", value)),
            TSType::TSNumberKeyword(_) => Some(("number", value)),
            _ => None,
        }
    }

    fn members(&self, signatures: &[TSSignature], scope: &Scope) -> Vec<PropertyDefinition> {
        let mut properties: Vec<PropertyDefinition> = Vec::new();
        let mut accessors: HashSet<String> = HashSet::new();
        let mut declarations: HashMap<String, usize> = HashMap::new();
        for signature in signatures {
            let mut property = self.member(signature, scope);
            let is_accessor = matches!(
                signature,
                TSSignature::TSMethodSignature(method)
                    if method.kind != TSMethodSignatureKind::Method
            );
            if is_accessor && !accessors.insert(property.name.clone()) {
                continue;
            }
            let count = declarations.entry(property.name.clone()).or_insert(0);
            *count += 1;
            if *count > 1 {
                property.name = format!("{}#{count}", property.name);
            }
            properties.push(property);
        }
        properties
    }

    fn member(&self, signature: &TSSignature, scope: &Scope) -> PropertyDefinition {
        let property = |name: String, text: &str, optional: bool| {
            PropertyDefinition::new(name, self.spell(text, scope), optional)
        };
        match signature {
            TSSignature::TSPropertySignature(member) => property(
                member_name(&member.key, member.computed, self.source_text),
                self.annotation_text(member.type_annotation.as_deref()),
                member.optional,
            ),
            TSSignature::TSMethodSignature(method) => {
                let name = member_name(&method.key, method.computed, self.source_text);
                let text = match method.kind {
                    TSMethodSignatureKind::Method => self.function_type_text(
                        method.type_parameters.as_deref(),
                        &method.params,
                        method.return_type.as_deref(),
                    ),
                    TSMethodSignatureKind::Get => {
                        self.annotation_text(method.return_type.as_deref()).to_string()
                    }
                    TSMethodSignatureKind::Set => self
                        .annotation_text(
                            method
                                .params
                                .items
                                .first()
                                .and_then(|value| value.type_annotation.as_deref()),
                        )
                        .to_string(),
                };
                property(name, &text, method.optional)
            }
            TSSignature::TSIndexSignature(index) => {
                let key = index.parameters.first().map_or_else(
                    || "string".to_string(),
                    |key| self.spell(self.annotation_text(Some(&key.type_annotation)), scope),
                );
                property(
                    format!("[index: {key}]"),
                    self.annotation_text(Some(&index.type_annotation)),
                    false,
                )
            }
            TSSignature::TSCallSignatureDeclaration(call) => property(
                "<call>".to_string(),
                &self.function_type_text(
                    call.type_parameters.as_deref(),
                    &call.params,
                    call.return_type.as_deref(),
                ),
                false,
            ),
            TSSignature::TSConstructSignatureDeclaration(construct) => {
                let constructed = self.function_type_text(
                    construct.type_parameters.as_deref(),
                    &construct.params,
                    construct.return_type.as_deref(),
                );
                property("<new>".to_string(), &format!("new {constructed}"), false)
            }
        }
    }

    fn function_type_text(
        &self,
        type_parameters: Option<&TSTypeParameterDeclaration>,
        parameters: &FormalParameters,
        return_type: Option<&TSTypeAnnotation>,
    ) -> String {
        format!(
            "{}{} => {}",
            type_parameters.map_or("", |declared| self.text(declared.span)),
            self.text(parameters.span),
            return_type.map_or("void", |returned| self.text(returned.type_annotation.span())),
        )
    }
}

#[cfg(test)]
pub fn extract_types_from_code(
    source_text: &str,
    file_path: &str,
) -> Result<Vec<TypeDefinition>, String> {
    let kinds = DeclarationKinds { types: true, ..DeclarationKinds::default() };
    extract_declarations(file_path, source_text, kinds).map(|declarations| declarations.types)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_interface() {
        let source = r#"
interface User {
    id: string;
    name: string;
    age?: number;
    readonly email: string;
}
"#;

        let types = extract_types_from_code(source, "test.ts").unwrap();
        assert_eq!(types.len(), 1);

        let user_type = &types[0];
        assert_eq!(user_type.name, "User");
        assert_eq!(user_type.kind, TypeKind::Interface);
        assert_eq!(user_type.properties.len(), 4);

        let id_prop = &user_type.properties[0];
        assert_eq!(id_prop.name, "id");
        assert_eq!(id_prop.type_annotation, "string");
        assert!(!id_prop.optional);

        let age_prop = &user_type.properties[2];
        assert_eq!(age_prop.name, "age");
        assert_eq!(age_prop.type_annotation, "number");
        assert!(age_prop.optional);

        let email_prop = &user_type.properties[3];
        assert_eq!(email_prop.name, "email");
        assert_eq!(email_prop.type_annotation, "string");
    }

    #[test]
    fn test_extract_type_alias() {
        let source = r#"
type Status = "active" | "inactive" | "pending";

type User = {
    id: string;
    name: string;
};
"#;

        let types = extract_types_from_code(source, "test.ts").unwrap();
        assert_eq!(types.len(), 2);

        let status_type = &types[0];
        assert_eq!(status_type.name, "Status");
        assert_eq!(status_type.kind, TypeKind::TypeAlias);

        let user_type = &types[1];
        assert_eq!(user_type.name, "User");
        assert_eq!(user_type.kind, TypeKind::TypeAlias);
        assert_eq!(user_type.properties.len(), 2);
    }

    #[test]
    fn test_extract_generic_interface() {
        let source = r#"
interface Container<T> {
    value: T;
}
"#;

        let types = extract_types_from_code(source, "test.ts").unwrap();
        assert_eq!(types.len(), 1);

        let container_type = &types[0];
        assert_eq!(container_type.name, "Container");
        assert_eq!(container_type.properties[0].type_annotation, "$0");
    }

    #[test]
    fn test_extract_interface_with_extends() {
        let source = r#"
interface BaseUser {
    id: string;
}

interface User extends BaseUser {
    name: string;
}
"#;

        let types = extract_types_from_code(source, "test.ts").unwrap();
        assert_eq!(types.len(), 2);

        let user_type = &types[1];
        assert_eq!(user_type.name, "User");
        assert_eq!(user_type.extends, vec!["BaseUser"]);
    }

    #[test]
    fn test_extract_types_marks_similarity_ignore_directives() {
        let source = r#"
// similarity-ignore
interface IgnoredUser {
    id: string;
}

type ActiveUser = {
    id: string;
};

/* similarity-ignore */
type IgnoredAlias = {
    value: number;
};
"#;

        let types = extract_types_from_code(source, "test.ts").unwrap();

        let ignored_user = types.iter().find(|t| t.name == "IgnoredUser").unwrap();
        assert!(ignored_user.has_ignore_directive);

        let active_user = types.iter().find(|t| t.name == "ActiveUser").unwrap();
        assert!(!active_user.has_ignore_directive);

        let ignored_alias = types.iter().find(|t| t.name == "IgnoredAlias").unwrap();
        assert!(ignored_alias.has_ignore_directive);
    }

    #[test]
    fn qualified_type_references_keep_their_namespace() {
        let code = r"
export interface WithQualified {
  view: React.FC;
}

export interface WithBare {
  view: FC;
}
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        let qualified = types.iter().find(|t| t.name == "WithQualified").unwrap();
        let bare = types.iter().find(|t| t.name == "WithBare").unwrap();
        assert_eq!(qualified.properties[0].type_annotation, "React.FC");
        assert_eq!(bare.properties[0].type_annotation, "FC");
        assert_ne!(qualified.properties[0].type_annotation, bare.properties[0].type_annotation);
    }

    #[test]
    fn generic_aliases_substitute_params_into_fallback_bodies() {
        let code = r"
export type Box<T> = T[];
export type Bag<U> = U[];
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        let bodies: Vec<&str> =
            types.iter().map(|t| t.properties[0].type_annotation.as_str()).collect();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0], bodies[1], "positional substitution must unify {bodies:?}");
        assert_eq!(bodies[0], "$0[]");
    }

    #[test]
    fn exotic_type_nodes_render_from_source() {
        let code = r"
export interface Channel {
  guard: (value: unknown) => value is string;
  source: typeof stringSource;
  mapped: { [K in keyof Options]?: Options[K] };
  conditional: T extends string ? 'text' : 'other';
  template: `${string}px`;
}
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        let channel = types.iter().find(|t| t.name == "Channel").unwrap();
        let annotation = |name: &str| {
            channel.properties.iter().find(|p| p.name == name).unwrap().type_annotation.clone()
        };
        assert_eq!(annotation("guard"), "(_: unknown) => _0 is string");
        assert_eq!(annotation("source"), "typeof stringSource");
        assert_eq!(annotation("mapped"), "{ [$f0 in keyof Options]? : Options[$f0] }");
        assert_eq!(annotation("conditional"), "T extends string ? \"text\" : \"other\"");
        assert_eq!(annotation("template"), "`${string}px`");
    }

    #[test]
    fn string_literals_take_one_canonical_spelling() {
        let code = r#"
export type SingleQuoted = '1';
export type DoubleQuoted = "1";
export type Quoted = 'say "yes"';
export type Apostrophe = 'it\'s';
export type Union = 'a' | "b";
export interface Consent {
  kind: 'say "yes"';
  note: "it's";
}
"#;
        let types = extract_types_from_code(code, "test.ts").unwrap();
        let body = |name: &str| {
            types.iter().find(|t| t.name == name).unwrap().properties[0].type_annotation.clone()
        };
        assert_eq!(body("SingleQuoted"), "\"1\"");
        assert_eq!(body("DoubleQuoted"), "\"1\"");
        assert_eq!(body("Quoted"), r#""say \"yes\"""#);
        assert_eq!(body("Apostrophe"), "\"it's\"");
        assert_eq!(body("Union"), "\"a\" | \"b\"");
        let consent = types.iter().find(|t| t.name == "Consent").unwrap();
        assert_eq!(consent.properties[0].type_annotation, r#""say \"yes\"""#);
        assert_eq!(consent.properties[1].type_annotation, "\"it's\"");
    }

    #[test]
    fn heritage_keeps_type_arguments_and_qualified_bases() {
        let code = r"
interface StringBox extends Box<string>, Legacy.Tagged { id: number; }
interface Generic<T> extends Box<T> { id: number; }
export default interface Marker { id: number; }
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        assert_eq!(types[0].extends, vec!["Box<string>", "Legacy.Tagged"]);
        assert_eq!(types[1].extends, vec!["Box<$0>"]);
        assert_eq!(types[2].name, "Marker");
    }

    #[test]
    fn heritage_is_sorted_by_the_positions_of_type_parameters() {
        let code = r"
interface A<T, U> extends Box<T | U> { id: number; }
interface B<U, T> extends Box<T | U> { id: number; }
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        assert_eq!(types[0].extends, vec!["Box<$0 | $1>"]);
        assert_eq!(types[0].extends, types[1].extends);
    }

    fn members(code: &str) -> Vec<(String, String, bool)> {
        let types = extract_types_from_code(code, "test.ts").unwrap();
        types[0].properties.iter().map(|p| (p.name.clone(), flat(p), p.optional)).collect()
    }

    fn flat(property: &PropertyDefinition) -> String {
        property.type_annotation.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn member(name: &str, annotation: &str) -> (String, String, bool) {
        (name.to_string(), annotation.to_string(), false)
    }

    #[test]
    fn call_and_construct_signatures_are_members() {
        assert_eq!(
            members("interface Handler { (request: Request): Response; new (options: Options): Handler; name: string }"),
            [
                member("<call>", "(_: Request) => Response"),
                member("<new>", "new (_: Options) => Handler"),
                member("name", "string"),
            ]
        );
        assert_eq!(
            members("type Factory = { new (options: Options): Widget }"),
            [member("<new>", "new (_: Options) => Widget")]
        );
    }

    #[test]
    fn overloads_keep_a_member_each() {
        assert_eq!(
            members(
                r#"interface Emitter {
    on(event: "open", listener: () => void): void;
    on(event: "close", listener: (code: number) => void): void;
    (strings: TemplateStringsArray): string;
    (content: string): string;
    (): string;
    off(event: string): void;
}"#
            ),
            [
                member("on", "(_: \"open\", _: () => void) => void"),
                member("on#2", "(_: \"close\", _: (_: number) => void) => void"),
                member("<call>", "(_: TemplateStringsArray) => string"),
                member("<call>#2", "(_: string) => string"),
                member("<call>#3", "() => string"),
                member("off", "(_: string) => void"),
            ]
        );
    }

    #[test]
    fn accessors_are_properties() {
        assert_eq!(
            members("interface Box { get size(): number; get label(): string; set label(value: string); set limit(value: number) }"),
            [
                member("size", "number"),
                member("label", "string"),
                member("limit", "number"),
            ]
        );
    }

    #[test]
    fn numeric_and_computed_keys_name_their_members() {
        assert_eq!(
            members("type Responses = { 200: Ok; 404: NotFound; [Symbol.iterator]: Iterate; [ BRAND ]: Tag; 'quoted-key': string }"),
            [
                member("200", "Ok"),
                member("404", "NotFound"),
                member("[Symbol.iterator]", "Iterate"),
                member("[BRAND]", "Tag"),
                member("quoted-key", "string"),
            ]
        );
    }

    #[test]
    fn signatures_keep_optional_and_rest_parameters() {
        assert_eq!(
            members("interface Logger { log(message: string, level?: Level, ...details: unknown[]): void; format: (...parts: string[]) => string; plain(): void }"),
            [
                member("log", "(_: string, _: Level | undefined, ..._: unknown[]) => void"),
                member("format", "(..._: string[]) => string"),
                member("plain", "() => void"),
            ]
        );
    }

    #[test]
    fn an_alias_of_a_shape_an_interface_can_declare_has_its_members() {
        assert_eq!(
            members("type Handler = (request: Request, context: Context) => Promise<Response>;"),
            members(
                "interface Handler { (request: Request, context: Context): Promise<Response> }"
            ),
        );
        assert_eq!(
            members("type Factory = new (options: Options) => Widget;"),
            members("interface Factory { new (options: Options): Widget }"),
        );
        assert_eq!(
            members("type Scores = Record<string, number>;"),
            members("interface Scores { [name: string]: number }"),
        );
        assert_eq!(
            members("interface Config { headers: Record<string, string> }"),
            members("interface Config { headers: { [key: string]: string } }"),
        );
        assert_eq!(
            members("type Flags = Record<Feature, boolean>;"),
            [member("<type-body>", "Record<Feature, boolean>")]
        );

        let types = |code: &str| extract_types_from_code(code, "test.ts").unwrap();
        let alias = &types("type Audited = Base & Timestamps<Date> & { version: number };")[0];
        let interface =
            &types("interface Audited extends Base, Timestamps<Date> { version: number }")[0];
        assert_eq!(alias.extends, interface.extends);
        assert_eq!(alias.extends, ["Base", "Timestamps<Date>"]);
        assert_eq!(
            members("type Audited = Base & { version: number };"),
            [member("version", "number")]
        );
        assert_eq!(members("type Both = Left & Right;"), [member("<type-body>", "Left & Right")]);
        assert_eq!(
            members("type Entity = { id: string } & { id?: string };"),
            [member("<type-body>", "{ id: string; } & { id?: string; }")]
        );
        assert_eq!(
            members("type Entity = { id?: string } & Base & { id: string; name: string };"),
            [member("<type-body>", "Base & { id: string; name: string; } & { id?: string; }")]
        );
        assert_eq!(
            members("type Entity = { id: string } & { name?: string };"),
            [member("id", "string"), ("name".to_string(), "string".to_string(), true)]
        );

        assert_eq!(
            members("type First = <T>(items: T[]) => T;"),
            [member("<call>", "<$f0>(_: $f0[]) => $f0")]
        );
        assert_eq!(
            members("type First = <T>(items: T[]) => T;"),
            members("interface First { <Item>(list: Item[]): Item }"),
        );
        assert_eq!(
            members("type Base = abstract new () => Widget;"),
            [member("<new>", "abstract new () => Widget")]
        );
    }

    #[test]
    fn a_dictionary_as_a_member_is_compared_by_what_it_holds() {
        let spelled = members("interface Config { data: { [key: string]: User } }");
        assert_eq!(spelled, [member("data", "Record<string, User>")]);
        assert_eq!(spelled, members("interface Config { data: Record<string, User> }"));
        assert_eq!(
            members("interface Config { data: { [key: string]: User; size: number } }"),
            [member("data", "{ [_: string]: User; size: number; }")]
        );
    }

    #[test]
    fn a_file_with_a_record_of_its_own_keeps_its_spellings() {
        let code = r"
type Record<K, V> = V[];
type Scores = Record<string, number>;
interface Config { data: { [key: string]: number }; rows: Record<string, number> }
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        let shape = |name: &str| -> Vec<(String, String)> {
            types
                .iter()
                .find(|definition| definition.name == name)
                .unwrap()
                .properties
                .iter()
                .map(|property| (property.name.clone(), flat(property)))
                .collect()
        };
        let pair = |name: &str, annotation: &str| (name.to_string(), annotation.to_string());
        assert_eq!(shape("Scores"), [pair("<type-body>", "Record<string, number>")]);
        assert_eq!(
            shape("Config"),
            [pair("data", "{ [_: string]: number; }"), pair("rows", "Record<string, number>")]
        );
        let imported = extract_types_from_code(
            "import { Record } from 'runtypes';\ntype Scores = Record<string, number>;",
            "test.ts",
        )
        .unwrap();
        assert_eq!(imported[0].properties[0].name, "<type-body>");
        assert_eq!(
            members(
                "type Rows = Array<string>;
                 declare global { interface Array<T> { last(): T } }
                 export {};"
            ),
            [member("<type-body>", "string[]")]
        );
    }

    #[test]
    fn namespace_scoped_types_are_extracted() {
        let code = r"
export namespace Legacy {
  export interface Options {
    host: string;
  }
  export namespace Inner {
    export type Mode = 'a' | 'b';
  }
}
declare namespace Ambient {
  interface Hidden {
    id: number;
  }
}
";
        let types = extract_types_from_code(code, "test.ts").unwrap();
        let names: Vec<&str> = types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["Legacy.Options", "Legacy.Inner.Mode", "Ambient.Hidden"]);
    }
}
