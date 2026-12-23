use oxc_ast::ast::TSModuleDeclarationName;

pub(crate) fn module_qualifier(id: &TSModuleDeclarationName, outer: &str) -> String {
    match id {
        TSModuleDeclarationName::Identifier(ident) if ident.name.as_str() != "global" => {
            qualified_name(outer, ident.name.as_str())
        }
        _ => outer.to_string(),
    }
}

pub(crate) fn qualified_name(qualifier: &str, name: &str) -> String {
    if qualifier.is_empty() {
        name.to_string()
    } else {
        format!("{qualifier}.{name}")
    }
}

pub(crate) fn unqualified_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_qualify_and_unqualify() {
        assert_eq!(qualified_name("", "Options"), "Options");
        assert_eq!(qualified_name("Legacy.Inner", "Options"), "Legacy.Inner.Options");
        assert_eq!(unqualified_name("Legacy.Inner.Options"), "Options");
        assert_eq!(unqualified_name("Options"), "Options");
    }
}
