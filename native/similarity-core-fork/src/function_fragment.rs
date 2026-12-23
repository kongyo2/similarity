use std::collections::HashSet;

use oxc_syntax::identifier::is_identifier_name;
use oxc_syntax::keyword::is_reserved_keyword;

use crate::function_extractor::{FunctionDefinition, FunctionType, MethodKind, SourceForm};
use crate::parser::{parse_canonical_views, CanonicalViews};
use crate::tree::TreeNode;

pub(crate) struct NormalizedFragment {
    pub(crate) text: String,
    pub(crate) binding: String,
}

pub(crate) const CLASS_WRAPPER_NAME: &str = "__C__";

pub(crate) const METHOD_FRAGMENT_NAME: &str = "__m__";

const ANONYMOUS_FRAGMENT_NAME: &str = "__sim__";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FragmentPlace {
    #[default]
    Outside,
    Contract,
    Body,
}

#[derive(Debug)]
pub(crate) struct FragmentPlaces<'t> {
    parameters: HashSet<&'t str>,
}

impl<'t> FragmentPlaces<'t> {
    pub(crate) fn of(tree: &'t TreeNode) -> Self {
        fn function_of(node: &TreeNode) -> Option<&TreeNode> {
            if is_function_like_node(node.kind) {
                return Some(node);
            }
            node.children.iter().find_map(|child| function_of(child))
        }
        fn named(target: &TreeNode) -> Option<&str> {
            match target.kind {
                "BindingIdentifier" => Some(&target.label),
                "AssignmentPattern" => named(target.children.first()?),
                _ => None,
            }
        }
        let children = function_of(tree).into_iter().flat_map(|function| &function.children);
        let parameters = children.filter(|child| child.kind == "Parameter");
        let parameters =
            parameters.filter_map(|parameter| named(parameter.children.first()?)).collect();
        Self { parameters }
    }

    pub(crate) fn of_child(
        &self,
        place: FragmentPlace,
        node: &TreeNode,
        child: &TreeNode,
    ) -> FragmentPlace {
        match place {
            FragmentPlace::Outside if is_function_like_node(node.kind) => match child.kind {
                "Parameter" => FragmentPlace::Contract,
                _ => FragmentPlace::Body,
            },
            FragmentPlace::Body if node.kind == "VariableDeclarator" => {
                match node.children.as_slice() {
                    [pattern, value]
                        if std::ptr::eq(pattern.as_ref(), child)
                            && value.kind == "Identifier"
                            && self.parameters.contains(value.label.as_str()) =>
                    {
                        FragmentPlace::Contract
                    }
                    _ => place,
                }
            }
            _ => place,
        }
    }
}

pub(crate) fn is_function_like_node(kind: &str) -> bool {
    matches!(
        kind,
        "FunctionDeclaration"
            | "FunctionExpression"
            | "ArrowFunctionExpression"
            | "MethodDefinition"
    )
}

pub(crate) fn build_normalized_fragment(
    func: &FunctionDefinition,
    source: &str,
) -> NormalizedFragment {
    let text_of = |span| crate::source::slice(source, span).unwrap_or("");

    let params_text = {
        let raw = text_of(func.params_span).trim();
        if raw.starts_with('(') && raw.ends_with(')') {
            raw.to_string()
        } else if raw.is_empty() {
            "()".to_string()
        } else {
            format!("({raw})")
        }
    };

    let raw_body_text = text_of(func.body_span);
    let body_text: String = if func.is_arrow_expression {
        format!("{{ return {raw_body_text}; }}")
    } else {
        raw_body_text.to_string()
    };
    let spliced = format!("{params_text} {body_text} {}", func.display_name);

    let function_keyword = || {
        let mut keyword = String::new();
        if func.is_async {
            keyword.push_str("async ");
        }
        keyword.push_str("function");
        if func.is_generator {
            keyword.push('*');
        }
        keyword
    };

    match func.function_type {
        FunctionType::Method | FunctionType::Constructor => {
            if method_normalizes_to_function(func) {
                let name_text = unused_synthetic_name(METHOD_FRAGMENT_NAME, &spliced);
                return NormalizedFragment {
                    text: format!("{} {name_text}{params_text} {body_text}", function_keyword()),
                    binding: name_text,
                };
            }
            let mut prefix = String::new();
            if func.is_static {
                prefix.push_str("static ");
            }
            match func.method_kind {
                MethodKind::Getter => prefix.push_str("get "),
                MethodKind::Setter => prefix.push_str("set "),
                MethodKind::Normal => {
                    if func.is_async {
                        prefix.push_str("async ");
                    }
                    if func.is_generator {
                        prefix.push('*');
                    }
                }
            }
            let method_name_text = if func.display_name.is_empty() {
                ANONYMOUS_FRAGMENT_NAME
            } else {
                func.display_name.as_str()
            };
            let wrapper = unused_synthetic_name(CLASS_WRAPPER_NAME, &spliced);
            NormalizedFragment {
                text: format!(
                    "class {wrapper} {{ {prefix}{method_name_text}{params_text} {body_text} }}"
                ),
                binding: wrapper,
            }
        }
        FunctionType::Function | FunctionType::Arrow => {
            let mut name_text = sanitize_function_name(&func.display_name);
            if name_text != func.display_name {
                name_text = unused_synthetic_name(&name_text, &spliced);
            }
            NormalizedFragment {
                text: format!("{} {name_text}{params_text} {body_text}", function_keyword()),
                binding: name_text,
            }
        }
    }
}

pub(crate) fn unused_synthetic_name(base: &str, text: &str) -> String {
    let mut name = base.to_string();
    let mut suffix = 0u32;
    while text.contains(name.as_str()) {
        suffix += 1;
        name = format!("{base}{suffix}");
    }
    name
}

fn method_normalizes_to_function(func: &FunctionDefinition) -> bool {
    func.function_type == FunctionType::Method
        && func.method_kind == MethodKind::Normal
        && !func.is_static
        && is_identifier_name(&func.display_name)
}

fn sanitize_function_name(name: &str) -> String {
    if !is_identifier_name(name) {
        ANONYMOUS_FRAGMENT_NAME.to_string()
    } else if is_reserved_keyword(name) {
        format!("__f_{name}")
    } else {
        name.to_string()
    }
}

pub(crate) struct StandaloneSource {
    pub(crate) text: String,
    pub(crate) offset: u32,
}

pub(crate) fn standalone_source(
    func: &FunctionDefinition,
    source: &str,
) -> Option<StandaloneSource> {
    let text = crate::source::slice(source, func.span)?;
    let (prefix, suffix) = match func.form {
        SourceForm::Statement => (String::new(), ""),
        SourceForm::Expression => ("(".to_string(), ")"),
        SourceForm::ClassMember => {
            (format!("class {} {{ ", unused_synthetic_name(CLASS_WRAPPER_NAME, text)), " }")
        }
        SourceForm::ObjectMember => ("({ ".to_string(), " })"),
    };
    Some(StandaloneSource {
        offset: u32::try_from(prefix.len()).ok()?,
        text: format!("{prefix}{text}{suffix}"),
    })
}

pub(crate) fn parse_function_for_comparison(
    filename: &str,
    func: &FunctionDefinition,
    source: &str,
) -> Result<CanonicalViews, String> {
    let fragment = build_normalized_fragment(func, source);
    let parsed = match &func.self_alias {
        Some(alias) => {
            parse_canonical_views(filename, &fragment.text, &[(alias.clone(), fragment.binding)])
        }
        None => parse_canonical_views(filename, &fragment.text, &[]),
    };
    parsed.or_else(|error| {
        let standalone = standalone_source(func, source).ok_or(error)?;
        parse_canonical_views(filename, &standalone.text, &[])
    })
}
