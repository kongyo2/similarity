use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTarget, BindingPattern, Expression, JSXElement, JSXFragment, JSXMemberExpression,
    Program, Statement, TSModuleDeclaration, TSType, TSTypeName,
};
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};

pub const MAX_BRACKET_DEPTH: usize = 256;

pub const MAX_AST_DEPTH: usize = 512;

#[must_use]
pub fn source_type_for(path: &str) -> SourceType {
    SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx())
}

pub fn with_program<T>(
    path: &str,
    source_text: &str,
    visit: impl FnOnce(&Program<'_>) -> T,
) -> Result<T, String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source_text, source_type_for(path)).parse();
    if !parsed.errors.is_empty() {
        let messages: Vec<String> =
            parsed.errors.iter().map(|error| error.message.to_string()).collect();
        return Err(format!("Parse errors: {}", messages.join(", ")));
    }
    Ok(visit(&parsed.program))
}

pub fn with_checked_program<T>(
    path: &str,
    source_text: &str,
    visit: impl FnOnce(&Program<'_>) -> T,
) -> Result<T, String> {
    if bracket_depth_exceeds(source_text, MAX_BRACKET_DEPTH) {
        return Err(format!("brackets are nested more than {MAX_BRACKET_DEPTH} levels deep"));
    }
    with_program(path, source_text, |program| {
        if ast_depth_exceeds(program, MAX_AST_DEPTH) {
            return Err(format!("code is nested more than {MAX_AST_DEPTH} levels deep"));
        }
        Ok(visit(program))
    })?
}

pub fn check_source(path: &str, source_text: &str) -> Result<(), String> {
    with_checked_program(path, source_text, |_| ())
}

#[must_use]
pub fn slice(source_text: &str, span: Span) -> Option<&str> {
    let (start, end) = (span.start as usize, span.end as usize);
    if start < end {
        source_text.get(start..end)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<u32>,
}

impl LineIndex {
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut line_starts = Vec::with_capacity(text.len() / 24 + 1);
        line_starts.push(0);
        for (position, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                #[allow(clippy::cast_possible_truncation)]
                line_starts.push(position as u32 + 1);
            }
        }
        Self { line_starts }
    }

    #[must_use]
    pub fn line_of(&self, byte_offset: u32) -> u32 {
        let index = self.line_starts.partition_point(|&start| start <= byte_offset);
        #[allow(clippy::cast_possible_truncation)]
        let line = index.max(1) as u32;
        line
    }

    #[cfg(test)]
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }
}

fn bracket_depth_exceeds(source_text: &str, limit: usize) -> bool {
    let bytes = source_text.as_bytes();
    let mut depth = 0usize;
    let mut interpolations: Vec<usize> = Vec::new();
    let mut index = 0;

    let skip_template_text = |start: usize| -> (usize, bool) {
        let mut cursor = start;
        while cursor < bytes.len() {
            match bytes[cursor] {
                b'\\' => cursor += 2,
                b'`' => return (cursor + 1, false),
                b'$' if bytes.get(cursor + 1) == Some(&b'{') => return (cursor + 2, true),
                _ => cursor += 1,
            }
        }
        (bytes.len(), false)
    };

    while index < bytes.len() {
        match bytes[index] {
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index < bytes.len()
                    && !(bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/'))
                {
                    index += 1;
                }
                index += 2;
            }
            quote @ (b'"' | b'\'') => {
                index += 1;
                while index < bytes.len() && bytes[index] != quote && bytes[index] != b'\n' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
                index += 1;
            }
            b'`' => {
                let (next, interpolation) = skip_template_text(index + 1);
                index = next;
                if interpolation {
                    interpolations.push(depth);
                    depth += 1;
                    if depth > limit {
                        return true;
                    }
                }
            }
            b'\\' => index += 2,
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > limit {
                    return true;
                }
                index += 1;
            }
            b')' | b']' => {
                depth = depth.saturating_sub(1);
                index += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                index += 1;
                if interpolations.last() == Some(&depth) {
                    interpolations.pop();
                    let (next, interpolation) = skip_template_text(index);
                    index = next;
                    if interpolation {
                        interpolations.push(depth);
                        depth += 1;
                    }
                }
            }
            _ => index += 1,
        }
    }
    false
}

fn ast_depth_exceeds(program: &Program<'_>, limit: usize) -> bool {
    let mut probe = NestingProbe { depth: 0, limit, exceeded: false };
    probe.visit_program(program);
    probe.exceeded
}

struct NestingProbe {
    depth: usize,
    limit: usize,
    exceeded: bool,
}

impl NestingProbe {
    fn descend(&mut self, walk: impl FnOnce(&mut Self)) {
        if self.exceeded {
            return;
        }
        if self.depth >= self.limit {
            self.exceeded = true;
            return;
        }
        self.depth += 1;
        walk(self);
        self.depth -= 1;
    }
}

impl<'a> Visit<'a> for NestingProbe {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        self.descend(|probe| walk::walk_expression(probe, it));
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        self.descend(|probe| walk::walk_statement(probe, it));
    }

    fn visit_ts_type(&mut self, it: &TSType<'a>) {
        self.descend(|probe| walk::walk_ts_type(probe, it));
    }

    fn visit_ts_type_name(&mut self, it: &TSTypeName<'a>) {
        self.descend(|probe| walk::walk_ts_type_name(probe, it));
    }

    fn visit_ts_module_declaration(&mut self, it: &TSModuleDeclaration<'a>) {
        self.descend(|probe| walk::walk_ts_module_declaration(probe, it));
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        self.descend(|probe| walk::walk_binding_pattern(probe, it));
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        self.descend(|probe| walk::walk_assignment_target(probe, it));
    }

    fn visit_jsx_element(&mut self, it: &JSXElement<'a>) {
        self.descend(|probe| walk::walk_jsx_element(probe, it));
    }

    fn visit_jsx_fragment(&mut self, it: &JSXFragment<'a>) {
        self.descend(|probe| walk::walk_jsx_fragment(probe, it));
    }

    fn visit_jsx_member_expression(&mut self, it: &JSXMemberExpression<'a>) {
        self.descend(|probe| walk::walk_jsx_member_expression(probe, it));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_index_maps_offsets_to_lines() {
        let text = "first\nsecond\r\n\nfourth";
        let index = LineIndex::new(text);
        assert_eq!(index.line_count(), 4);
        assert_eq!(index.line_of(0), 1);
        assert_eq!(index.line_of(5), 1, "the newline belongs to the line it ends");
        assert_eq!(index.line_of(6), 2);
        assert_eq!(index.line_of(14), 3);
        assert_eq!(index.line_of(15), 4);
        assert_eq!(index.line_of(1_000), 4, "offsets past the end stay on the last line");
    }

    #[test]
    fn slice_rejects_empty_and_out_of_range_spans() {
        let text = "héllo";
        assert_eq!(slice(text, Span::new(0, 1)), Some("h"));
        assert_eq!(slice(text, Span::new(2, 2)), None);
        assert_eq!(slice(text, Span::new(3, 99)), None);
        assert_eq!(slice(text, Span::new(0, 2)), None);
    }

    #[test]
    fn syntax_errors_are_reported() {
        let error = check_source("broken.ts", "export class {{{ nope").unwrap_err();
        assert!(error.starts_with("Parse errors: "), "{error}");
        assert!(check_source("fine.ts", "export const answer = 42;").is_ok());
    }

    #[test]
    fn bracket_depth_counts_code_only() {
        assert!(!bracket_depth_exceeds("f(a[b]{c})", 2));
        assert!(bracket_depth_exceeds("f(a[b{c}])", 2));
        assert!(!bracket_depth_exceeds("// (((((\n/* [[[[[ */ '(((((' \"[[[[[\" `{{{{{`", 0));
        assert!(!bracket_depth_exceeds(r#"'a\'(((' + "b\"((("#, 0));
        assert!(bracket_depth_exceeds("`a${f(g(h()))}b`", 3));
        assert!(!bracket_depth_exceeds("`a${f(g(h()))}b`", 4));
        assert!(!bracket_depth_exceeds("`a${`b${c}((((`}((((` + [0]", 2));
        let templates = format!("{}a{}", "`x${".repeat(5), "}`".repeat(5));
        assert!(bracket_depth_exceeds(&templates, 4));
        assert!(!bracket_depth_exceeds(&templates, 5));
        assert!(!bracket_depth_exceeds("`${a}${b}${c}${d}`", 1));
        assert!(!bracket_depth_exceeds(r"const open = /\(\[\{/; )))) f(x)", 1));
    }

    #[test]
    fn deep_bracket_nesting_is_rejected_before_parsing() {
        let nested = format!(
            "export const value = {}1{};\n",
            "[".repeat(MAX_BRACKET_DEPTH + 1),
            "]".repeat(MAX_BRACKET_DEPTH + 1)
        );
        let error = check_source("nested.ts", &nested).unwrap_err();
        assert!(error.contains("brackets are nested"), "{error}");

        let allowed = format!(
            "export const value = {}1{};\n",
            "[".repeat(MAX_BRACKET_DEPTH / 2),
            "]".repeat(MAX_BRACKET_DEPTH / 2)
        );
        assert!(check_source("nested.ts", &allowed).is_ok());
    }

    #[test]
    fn long_operator_and_call_chains_are_rejected_after_parsing() {
        let terms = vec!["a"; MAX_AST_DEPTH + 2].join(" + ");
        let error =
            check_source("sum.ts", &format!("export const total = {terms};\n")).unwrap_err();
        assert!(error.contains("code is nested"), "{error}");

        let calls = ".next()".repeat(MAX_AST_DEPTH / 2 + 2);
        let error =
            check_source("chain.ts", &format!("export const last = b{calls};\n")).unwrap_err();
        assert!(error.contains("code is nested"), "{error}");

        let terms = vec!["a"; 100].join(" + ");
        assert!(check_source("sum.ts", &format!("export const total = {terms};\n")).is_ok());
        let calls = ".option('x', 1)".repeat(60);
        assert!(check_source("chain.ts", &format!("export const cli = yargs{calls};\n")).is_ok());
    }
}
