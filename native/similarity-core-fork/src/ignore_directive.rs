use std::collections::HashSet;

use oxc_ast::ast::Program;

const DIRECTIVE: &str = "similarity-ignore";

#[derive(Debug, Default)]
pub(crate) struct IgnoreDirectives {
    tokens: HashSet<u32>,
}

impl IgnoreDirectives {
    pub(crate) fn of(program: &Program) -> Self {
        let tokens = program
            .comments
            .iter()
            .filter(|comment| {
                comment.is_leading()
                    && comment.content_span().source_text(program.source_text).contains(DIRECTIVE)
            })
            .map(|comment| comment.attached_to)
            .collect();
        Self { tokens }
    }

    pub(crate) fn above(&self, offset: u32) -> bool {
        self.tokens.contains(&offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::with_checked_program;

    fn directive_above(source: &str, declaration: &str) -> bool {
        let offset = u32::try_from(source.find(declaration).expect("the declaration")).unwrap();
        with_checked_program("test.ts", source, |program| {
            IgnoreDirectives::of(program).above(offset)
        })
        .unwrap()
    }

    #[test]
    fn every_kind_of_comment_carries_the_directive() {
        for comment in [
            "// similarity-ignore",
            "// similarity-ignore: generated twin",
            "/* similarity-ignore */",
            "/**\n * similarity-ignore\n */",
            "/**\n * Docs.\n * similarity-ignore */",
        ] {
            for end in ["\n", "\r\n", "\n\n", " "] {
                if comment.starts_with("//") && end == " " {
                    continue;
                }
                let source = format!("{comment}{end}function test() {{}}\n");
                assert!(directive_above(&source, "function"), "{source}");
            }
        }
        assert!(!directive_above("// similarity\nfunction test() {}\n", "function"));
    }

    #[test]
    fn a_directive_applies_to_the_next_declaration_only() {
        let source = "// similarity-ignore\nfunction first() {}\nfunction second() {}\n";
        assert!(directive_above(source, "function first"));
        assert!(!directive_above(source, "function second"));
        let source = "const marker = 1; // similarity-ignore\nfunction next() {}\n";
        assert!(!directive_above(source, "function"));
        let source =
            "class A {\n  // similarity-ignore\n  *first() { yield 1; }\n  second() {}\n}\n";
        assert!(directive_above(source, "*first"));
        assert!(!directive_above(source, "second"));
    }

    #[test]
    fn other_comments_between_the_directive_and_the_declaration_are_skipped() {
        let source =
            "// similarity-ignore\n/**\n * Docs.\n */\n// note\nfunction documented() {}\n";
        assert!(directive_above(source, "function"));
    }

    #[test]
    fn text_that_only_quotes_the_directive_is_none() {
        let source = "const help = `\n// similarity-ignore\n`;\nfunction next() {}\n";
        assert!(!directive_above(source, "function"));
    }
}
