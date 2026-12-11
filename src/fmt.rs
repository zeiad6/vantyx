//! Deterministic, token-aware source formatting.
//!
//! The formatter never rewrites token text. It uses the lexer for token
//! boundaries and spans, preserves comments by scanning the original line for
//! the first `#` outside a string, normalizes indentation from the lexer's
//! `Indent`/`Dedent` structure, and normalizes spacing between tokens.
//!
//! Line breaks are preserved. Lines inside brackets are re-indented from the
//! bracket stack, so a multi-line list, map, or call stays multi-line and an
//! expression written on one line stays on one line. This conservative policy
//! avoids reflowing string literals or comments and keeps the formatter
//! idempotent.
//!
//! Syntax errors are reported and no formatted text is produced. Semantic
//! errors are not the formatter's concern; a syntactically valid program is
//! formatted even if the checker would reject it.

use crate::diagnostic::Diagnostics;
use crate::lexer;
use crate::parser;
use crate::token::{Token, TokenKind};

/// A formatting failure carrying the lexer or parser diagnostics.
pub struct FormatError {
    pub diagnostics: Diagnostics,
}

impl FormatError {
    pub fn render(&self, source_name: &str, source: &str) -> String {
        self.diagnostics.render(source_name, source)
    }
}

/// Formats one complete source file.
///
/// A leading UTF-8 byte-order mark is preserved. CRLF line endings are
/// normalized to LF. The returned text always ends with exactly one newline
/// unless the input has no non-blank content.
pub fn format_source(source: &str) -> Result<String, FormatError> {
    let (bom, body) = match source.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", source),
    };

    let lexed = lexer::lex(body);
    if lexed.diagnostics.has_errors() {
        return Err(FormatError {
            diagnostics: lexed.diagnostics,
        });
    }
    let tokens = lexed.tokens;
    let (_, parse_diagnostics) = parser::parse(body, tokens.clone());
    if parse_diagnostics.has_errors() {
        return Err(FormatError {
            diagnostics: parse_diagnostics,
        });
    }

    let formatted = Formatter::new(body, &tokens).format();
    Ok(format!("{bom}{formatted}"))
}

struct Line {
    /// Byte offset of the first character of the line.
    start: usize,
    /// Byte offset just past the line, excluding `\n` and `\r`.
    end: usize,
    /// Original leading-space count.
    indent: usize,
    /// Indices into the formatter's token slice, in source order.
    code: Vec<usize>,
    /// Byte offset of `#` relative to `start`, when the line has a comment.
    comment: Option<usize>,
}

struct Formatter<'a> {
    source: &'a str,
    tokens: &'a [Token],
    line_starts: Vec<usize>,
    lines: Vec<Line>,
    /// `true` for an `=` that separates a named call argument from its value.
    /// Named arguments keep the compact `Point(x=1)` spelling used by the
    /// language documentation, while assignments keep `x = 1`.
    named_eq: Vec<bool>,
}

impl<'a> Formatter<'a> {
    fn new(source: &'a str, tokens: &'a [Token]) -> Self {
        let mut line_starts = vec![0usize];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }

        let mut lines = Vec::with_capacity(line_starts.len());
        for (index, &start) in line_starts.iter().enumerate() {
            let next = line_starts.get(index + 1).copied().unwrap_or(source.len());
            let mut end = next;
            if end > start && source.as_bytes()[end - 1] == b'\n' {
                end -= 1;
            }
            if end > start && source.as_bytes()[end - 1] == b'\r' {
                end -= 1;
            }
            let text = &source[start..end];
            let indent = text.len() - text.trim_start_matches(' ').len();
            lines.push(Line {
                start,
                end,
                indent,
                code: Vec::new(),
                comment: find_comment(text),
            });
        }

        let mut formatter = Self {
            source,
            tokens,
            line_starts,
            lines,
            named_eq: classify_named_arguments(tokens),
        };
        for (index, token) in tokens.iter().enumerate() {
            if is_structural(&token.kind) {
                continue;
            }
            let line = formatter.line_of(token.span.start as usize);
            formatter.lines[line].code.push(index);
        }
        formatter
    }

    fn format(&self) -> String {
        let line_depths = self.compute_line_depths();
        let depths = self.resolve_comment_depths(&line_depths);
        let levels = self.compute_indent_levels(&depths);

        let mut output: Vec<String> = Vec::new();
        let mut blank_run = 0usize;
        for (index, line) in self.lines.iter().enumerate() {
            let text = &self.source[line.start..line.end];
            let blank = text.trim().is_empty() && line.comment.is_none();
            if blank {
                if output.is_empty() {
                    continue;
                }
                blank_run += 1;
                if blank_run <= 2 {
                    output.push(String::new());
                }
                continue;
            }
            blank_run = 0;
            output.push(self.render_line(line, levels[index].unwrap_or(0)));
        }

        while output.last().is_some_and(|line| line.is_empty()) {
            output.pop();
        }
        if output.is_empty() {
            return String::new();
        }
        let mut formatted = output.join("\n");
        formatted.push('\n');
        formatted
    }

    fn render_line(&self, line: &Line, level: usize) -> String {
        let mut out = String::new();
        out.push_str(&"    ".repeat(level));

        if line.code.is_empty() {
            if let Some(offset) = line.comment {
                out.push_str(self.source[line.start + offset..line.end].trim_end());
            }
            return out;
        }

        let mut previous: Option<usize> = None;
        let mut previous_previous: Option<usize> = None;
        for &token_index in &line.code {
            let token = &self.tokens[token_index];
            if let Some(previous_index) = previous {
                let previous_token = &self.tokens[previous_index];
                let before_previous = previous_previous.map(|index| &self.tokens[index].kind);
                let named = self.named_eq[token_index] || self.named_eq[previous_index];
                if !named && needs_space(before_previous, &previous_token.kind, &token.kind) {
                    out.push(' ');
                }
            }
            out.push_str(&self.source[token.span.start as usize..token.span.end as usize]);
            previous_previous = previous;
            previous = Some(token_index);
        }

        if let Some(offset) = line.comment {
            let comment = self.source[line.start + offset..line.end].trim_end();
            if !comment.is_empty() {
                out.push_str("  ");
                out.push_str(comment);
            }
        }
        out
    }

    /// Block depth for every line that contains a non-structural token.
    fn compute_line_depths(&self) -> Vec<Option<usize>> {
        let mut depths = vec![None; self.lines.len()];
        let mut depth = 0usize;
        for token in self.tokens {
            match &token.kind {
                TokenKind::Indent => depth += 1,
                TokenKind::Dedent => depth = depth.saturating_sub(1),
                TokenKind::Newline | TokenKind::Eof => {}
                _ => {
                    let line = self.line_of(token.span.start as usize);
                    depths[line].get_or_insert(depth);
                }
            }
        }
        depths
    }

    /// Assigns a depth to comment-only lines from the surrounding code
    /// indentation. Comment lines inside brackets are overridden later.
    fn resolve_comment_depths(&self, line_depths: &[Option<usize>]) -> Vec<Option<usize>> {
        let mut depths = line_depths.to_vec();
        let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
        for (index, line) in self.lines.iter().enumerate() {
            if line.code.is_empty() {
                if line.comment.is_none() {
                    continue;
                }
                let width = line.indent;
                while stack.len() > 1 && stack.last().is_some_and(|(w, _)| *w > width) {
                    stack.pop();
                }
                let depth = match stack.last().copied() {
                    Some((top_width, top_depth)) if top_width == width => top_depth,
                    Some((_, top_depth)) => top_depth + 1,
                    None => 0,
                };
                depths[index] = Some(depth);
                continue;
            }

            let width = line.indent;
            let depth = line_depths[index].unwrap_or(0);
            while stack.len() > 1 && stack.last().is_some_and(|(w, _)| *w > width) {
                stack.pop();
            }
            match stack.last().copied() {
                Some((top_width, _)) if top_width == width => {
                    if let Some(top) = stack.last_mut() {
                        top.1 = depth;
                    }
                }
                Some((top_width, _)) if top_width < width => stack.push((width, depth)),
                _ => {
                    stack.clear();
                    stack.push((0, 0));
                    if width > 0 {
                        stack.push((width, depth));
                    }
                }
            }
        }
        depths
    }

    /// Re-indents lines inside brackets. Each line that opens one or more
    /// brackets contributes one continuation level, so `foo([` adds one level
    /// rather than two. Closing lines align with the line that opened their
    /// group.
    fn compute_indent_levels(&self, depths: &[Option<usize>]) -> Vec<Option<usize>> {
        let mut levels = depths.to_vec();
        // Group ids are line indices. Every bracket opened on one line shares
        // the same id, so several delimiters on one line add one level.
        let mut stack: Vec<usize> = Vec::new();
        for (index, line) in self.lines.iter().enumerate() {
            let block = depths[index].unwrap_or(0);
            let mut position = 0usize;
            while position < line.code.len() && is_close(&self.tokens[line.code[position]].kind) {
                stack.pop();
                position += 1;
            }

            if !stack.is_empty() || line.code.is_empty() {
                let groups = open_groups(&stack);
                levels[index] = Some(block + groups);
            }

            for token_index in &line.code[position..] {
                match &self.tokens[*token_index].kind {
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                        stack.push(index);
                    }
                    TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                        stack.pop();
                    }
                    _ => {}
                }
            }
        }
        levels
    }

    fn line_of(&self, offset: usize) -> usize {
        let line = match self.line_starts.binary_search(&offset) {
            Ok(index) => index,
            Err(0) => 0,
            Err(index) => index - 1,
        };
        line.min(self.lines.len().saturating_sub(1))
    }
}

fn is_structural(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
    )
}

/// Marks `=` tokens that separate a named call argument from its value.
///
/// The parser accepts a named argument only as `Ident = expr` inside a call's
/// parentheses, so this purely lexical classification matches the grammar.
fn classify_named_arguments(tokens: &[Token]) -> Vec<bool> {
    let mut named = vec![false; tokens.len()];
    let mut paren_depth = 0usize;
    let mut previous: Option<usize> = None;
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::LParen => paren_depth += 1,
            TokenKind::RParen => paren_depth = paren_depth.saturating_sub(1),
            TokenKind::Eq if paren_depth > 0 => {
                if let Some(previous) = previous
                    && matches!(tokens[previous].kind, TokenKind::Ident(_))
                {
                    named[index] = true;
                }
            }
            _ => {}
        }
        if !is_structural(&token.kind) {
            previous = Some(index);
        }
    }
    named
}

fn is_close(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
    )
}

/// Counts contiguous runs of bracket-opening lines. All brackets opened on one
/// line share a group id, so a line such as `foo([` adds one indent level.
fn open_groups(stack: &[usize]) -> usize {
    let mut groups = 0usize;
    let mut previous = None;
    for &group in stack {
        if previous != Some(group) {
            groups += 1;
            previous = Some(group);
        }
    }
    groups
}

fn is_operand_end(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident(_)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::Str(_)
            | TokenKind::True
            | TokenKind::False
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::Question
    )
}

fn is_word(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident(_)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::Str(_)
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Fn
            | TokenKind::Let
            | TokenKind::Var
            | TokenKind::If
            | TokenKind::Elif
            | TokenKind::Else
            | TokenKind::While
            | TokenKind::For
            | TokenKind::In
            | TokenKind::Return
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::Struct
            | TokenKind::Enum
            | TokenKind::Import
            | TokenKind::From
            | TokenKind::Match
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::Not
    )
}

fn is_binary(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Plus
            | TokenKind::Star
            | TokenKind::Slash
            | TokenKind::SlashSlash
            | TokenKind::Percent
            | TokenKind::StarStar
            | TokenKind::Eq
            | TokenKind::EqEq
            | TokenKind::NotEq
            | TokenKind::Lt
            | TokenKind::LtEq
            | TokenKind::Gt
            | TokenKind::GtEq
            | TokenKind::PlusEq
            | TokenKind::MinusEq
            | TokenKind::StarEq
            | TokenKind::SlashEq
            | TokenKind::SlashSlashEq
            | TokenKind::PercentEq
            | TokenKind::Arrow
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::In
            | TokenKind::Pipe
    )
}

fn needs_space(
    before_previous: Option<&TokenKind>,
    previous: &TokenKind,
    current: &TokenKind,
) -> bool {
    if is_close(current)
        || matches!(
            current,
            TokenKind::Comma
                | TokenKind::Colon
                | TokenKind::Dot
                | TokenKind::Question
                | TokenKind::DotDot
                | TokenKind::DotDotEq
        )
    {
        return false;
    }
    if matches!(
        previous,
        TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::LBrace
            | TokenKind::Dot
            | TokenKind::Question
            | TokenKind::DotDot
            | TokenKind::DotDotEq
    ) {
        return false;
    }

    if matches!(current, TokenKind::LParen) {
        if matches!(previous, TokenKind::Minus) {
            let unary = before_previous.is_none_or(|kind| !is_operand_end(kind));
            if unary {
                return false;
            }
        }
        return !is_operand_end(previous);
    }
    if matches!(current, TokenKind::LBracket) {
        return !(is_operand_end(previous)
            || matches!(
                previous,
                TokenKind::LParen
                    | TokenKind::LBracket
                    | TokenKind::LBrace
                    | TokenKind::Dot
                    | TokenKind::Question
                    | TokenKind::DotDot
                    | TokenKind::DotDotEq
            ));
    }
    if matches!(current, TokenKind::LBrace) {
        return !matches!(
            previous,
            TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::Dot
                | TokenKind::Question
                | TokenKind::DotDot
                | TokenKind::DotDotEq
        );
    }
    if matches!(previous, TokenKind::Comma | TokenKind::Colon) {
        return true;
    }

    if matches!(current, TokenKind::Minus) {
        let unary = !is_operand_end(previous);
        if unary {
            return !matches!(
                previous,
                TokenKind::LParen
                    | TokenKind::LBracket
                    | TokenKind::LBrace
                    | TokenKind::Dot
                    | TokenKind::Question
                    | TokenKind::DotDot
                    | TokenKind::DotDotEq
            );
        }
        return true;
    }
    if matches!(previous, TokenKind::Minus) {
        let unary = before_previous.is_none_or(|kind| !is_operand_end(kind));
        return !unary;
    }
    if matches!(current, TokenKind::Not) {
        return !matches!(
            previous,
            TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::Dot
                | TokenKind::Question
                | TokenKind::DotDot
                | TokenKind::DotDotEq
        );
    }
    if matches!(previous, TokenKind::Not) {
        return true;
    }

    if is_binary(previous) || is_binary(current) {
        return true;
    }
    if is_word(previous) && is_word(current) {
        return true;
    }
    if is_close(previous) && (is_word(current) || is_binary(current)) {
        return true;
    }
    false
}

/// Returns the byte offset of the first `#` outside a string literal.
fn find_comment(line: &str) -> Option<usize> {
    let mut in_string = false;
    let mut escaped = false;
    for (offset, character) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
        } else if character == '"' {
            in_string = true;
        } else if character == '#' {
            return Some(offset);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn format(source: &str) -> String {
        format_source(source).unwrap_or_else(|error| {
            panic!("formatting failed:\n{}", error.render("<test>", source))
        })
    }

    fn compile_and_run(source: &str) -> (i32, String) {
        let result = crate::compile(source);
        if result.has_errors() {
            panic!("compile failed:\n{}", result.render("<test>", source));
        }
        let program = result.program.expect("program");
        let model = result.model.expect("model");
        let mut output = Vec::new();
        match crate::interp::run(&program, &model, &mut output) {
            Ok(()) => (0, String::from_utf8(output).expect("utf-8 output")),
            Err(error) => {
                let mut rendered = Vec::new();
                let _ = rendered
                    .write_all(crate::render_runtime_error(&error, "<test>", source).as_bytes());
                (2, String::from_utf8(output).expect("utf-8 output"))
            }
        }
    }

    #[test]
    fn formats_spacing_and_indentation() {
        let source = "fn main( ) :\n  let x=1+2\n  if x>2 :\n      print( \"x\" ,x )\n";
        let expected = "fn main():\n    let x = 1 + 2\n    if x > 2:\n        print(\"x\", x)\n";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn preserves_comments_strings_and_unicode() {
        let source = "\
# héader 🌍
fn main():
  # naïve body
  let text = \"héllo # not a comment 🌍\"
  print(text)  # trailing # comment
";
        let expected = "\
# héader 🌍
fn main():
    # naïve body
    let text = \"héllo # not a comment 🌍\"
    print(text)  # trailing # comment
";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn formats_structs_enums_patterns_and_guards() {
        let source = "\
struct Point :
  x:Int
  y:Int

enum Shape:
  Circle(r:Float)
  Empty

fn area(s:Shape)->Float:
  match s:
    Circle(r) if r>0.0:
      return 3.14*r*r
    Circle(_):
      return 0.0
    Empty():
      return 0.0

fn main():
  print(area(Circle(1.0)))
";
        let expected = "\
struct Point:
    x: Int
    y: Int

enum Shape:
    Circle(r: Float)
    Empty

fn area(s: Shape) -> Float:
    match s:
        Circle(r) if r > 0.0:
            return 3.14 * r * r
        Circle(_):
            return 0.0
        Empty():
            return 0.0

fn main():
    print(area(Circle(1.0)))
";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn keeps_named_arguments_compact_and_assignments_spaced() {
        let source = "\
struct Point:
    x: Int
    y: Int

fn main():
    let p = Point(x=1, y=2)
    let q = Point(x = 3, y = 4)
    var total = 0
    total = p.x + q.y
    print(p, q, total)
";
        let expected = "\
struct Point:
    x: Int
    y: Int

fn main():
    let p = Point(x=1, y=2)
    let q = Point(x=3, y=4)
    var total = 0
    total = p.x + q.y
    print(p, q, total)
";
        assert_eq!(format(source), expected);
        assert_eq!(format(expected), expected);
    }

    #[test]
    fn formats_multiline_brackets() {
        let source = "\
fn main():
  let xs = [
  1,
    2,
  ]
  let nested = [
    [
      3,
    ],
  ]
  print(xs, nested)
";
        let expected = "\
fn main():
    let xs = [
        1,
        2,
    ]
    let nested = [
        [
            3,
        ],
    ]
    print(xs, nested)
";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn multiple_brackets_opened_on_one_line_add_one_level() {
        let source = "\
fn first(values: List[Int]) -> Int:
  return values[0]

fn main():
  let xs = [
    first([
      1,
      2,
    ]),
  ]
  print(xs)
";
        let expected = "\
fn first(values: List[Int]) -> Int:
    return values[0]

fn main():
    let xs = [
        first([
            1,
            2,
        ]),
    ]
    print(xs)
";
        assert_eq!(format(source), expected);
        assert_eq!(format(expected), expected);
    }

    #[test]
    fn bracket_continuation_accepts_flat_indentation() {
        let source = "\
fn main():
  let xs = [
1,
  2,
  ]
  print(xs)
";
        let expected = "\
fn main():
    let xs = [
        1,
        2,
    ]
    print(xs)
";
        assert_eq!(format(source), expected);
        assert_eq!(format(expected), expected);
    }

    #[test]
    fn formats_imports_and_preserves_numeric_spelling() {
        let source = "\
import  \"math\"
from  \"util\"  import  add ,  sub

fn main():
  let a=0xFF
  let b=1_000
  let c=2.5e3
  print(a,b,c)
";
        let expected = "\
import \"math\"
from \"util\" import add, sub

fn main():
    let a = 0xFF
    let b = 1_000
    let c = 2.5e3
    print(a, b, c)
";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn formats_unary_operators() {
        let source = "\
fn main():
  let a=-1
  let b = - 2
  let c = 3 * -4
  let e = not true
  print(a,b,c,e)
";
        let expected = "\
fn main():
    let a = -1
    let b = -2
    let c = 3 * -4
    let e = not true
    print(a, b, c, e)
";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn keeps_range_patterns_compact() {
        let source = "\
fn classify(n: Int) -> Str:
  match n:
    1 .. 5:
      return \"low\"
    _:
      return \"high\"

fn main():
  print(classify(3))
";
        let expected = "\
fn classify(n: Int) -> Str:
    match n:
        1..5:
            return \"low\"
        _:
            return \"high\"

fn main():
    print(classify(3))
";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn is_idempotent_on_a_complete_program() {
        let source = "\
# header
import \"math\"

struct Point:
    x: Int
    y: Int

enum Shape:
    Circle(r: Float)
    Empty

fn area(s: Shape) -> Float:
    match s:
        Circle(r) if r > 0.0:
            return 3.14 * r * r
        Circle(_):
            return 0.0
        Empty():
            return 0.0

fn main():
    let points = [
        Point(1, 2),
        Point(3, 4),
    ]
    for point in points:
        if point.x > 0:
            print(point)
    print(area(Circle(1.0)))
";
        let once = format(source);
        let twice = format(&once);
        assert_eq!(once, twice);
    }

    #[test]
    fn formatted_output_parses_and_keeps_behavior() {
        let source = "\
fn greet(name: Str) -> Str:
  return \"hello, {name}!\"

fn main():
  var total=0
  for i in range(4):
    total+=i
  print(greet(\"vantyx\"),total)
";
        let formatted = format(source);
        let (status_before, output_before) = compile_and_run(source);
        let (status_after, output_after) = compile_and_run(&formatted);
        assert_eq!(status_before, 0);
        assert_eq!(status_after, 0);
        assert_eq!(output_before, output_after);
        assert_eq!(output_before, "hello, vantyx! 6\n");
    }

    #[test]
    fn rejects_invalid_syntax_without_panicking() {
        let source = "fn main(:\n    print(1)\n";
        let error = format_source(source).expect_err("syntax error must be rejected");
        assert!(error.diagnostics.has_errors());
        let rendered = error.render("<test>", source);
        assert!(rendered.contains("error["), "{rendered}");
    }

    #[test]
    fn rejects_tab_indentation() {
        let source = "fn main():\n\tprint(1)\n";
        let error = format_source(source).expect_err("tabs are invalid indentation");
        assert!(error.diagnostics.has_errors());
    }

    #[test]
    fn preserves_a_leading_bom() {
        let source = "\u{feff}fn main():\n  print(1)\n";
        let formatted = format(source);
        assert!(formatted.starts_with('\u{feff}'));
        assert_eq!(format(&formatted), formatted);
        assert!(formatted.ends_with("    print(1)\n"));
    }

    #[test]
    fn normalizes_crlf_and_trailing_whitespace() {
        let source = "fn main():\r\n  print(1)   \r\n\r\n\r\n";
        let formatted = format(source);
        assert_eq!(formatted, "fn main():\n    print(1)\n");
    }

    #[test]
    fn empty_and_comment_only_sources_are_stable() {
        assert_eq!(format(""), "");
        assert_eq!(format("\n\n"), "");
        assert_eq!(format("# only a comment\n"), "# only a comment\n");
        assert_eq!(format("# only a comment"), "# only a comment\n");
    }

    #[test]
    fn preserves_blank_line_runs_up_to_two() {
        let source = "fn main():\n  print(1)\n\n\n\n  print(2)\n";
        let expected = "fn main():\n    print(1)\n\n\n    print(2)\n";
        assert_eq!(format(source), expected);
    }
}
