//! Minimal, dependency-free Language Server Protocol foundation.
//!
//! The server speaks JSON-RPC 2.0 over stdio with `Content-Length` framing.
//! It deliberately implements a small, useful subset rather than returning
//! empty responses:
//!
//! - `initialize`, `initialized`, `shutdown`, `exit`
//! - full-document `textDocument/didOpen`, `didChange`, `didClose`
//! - diagnostics from the compiler and linter
//! - `textDocument/formatting` through the native formatter
//! - `textDocument/documentSymbol` for top-level declarations
//! - `textDocument/completion` for keywords, builtins, declarations, and
//!   identifiers in the buffer
//! - `textDocument/hover` for builtins and top-level declarations
//! - `textDocument/definition` for top-level declarations
//! - `textDocument/references`, `textDocument/prepareRename`, and
//!   `textDocument/rename` for lexically resolved bindings in this buffer
//!
//! It does not implement semantic tokens, incremental sync, workspace folders,
//! or cross-file navigation. Rename is conservative: it refuses a new name
//! that is a keyword, a builtin, or used by any other binding in the file,
//! even in a disjoint scope. Imported modules are
//! loaded by the CLI, not by this single-buffer server, so `E0510` ("imports
//! are only supported when compiling a file") is suppressed in editor
//! diagnostics.

use crate::ai::json::{Json, parse as parse_json};
use crate::ast::{FnDecl, Item, LetPattern, Program, StmtKind, TypeExpr};
use crate::checker::BUILTINS;
use crate::diagnostic::{Diagnostic, Severity};
use crate::lexer;
use crate::lsp_resolve;
use crate::parser;
use crate::span::Span;
use crate::{compile_with_options, fmt};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, BufReader, Write};

const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 100;

const KEYWORDS: &[&str] = &[
    "and", "break", "continue", "elif", "else", "enum", "false", "fn", "for", "from", "if",
    "import", "in", "let", "match", "not", "or", "return", "struct", "true", "var", "while",
];

/// Type names the checker reserves (`E0202`). A rename to one of these would
/// produce a program that no longer compiles, so the server refuses it.
const BUILTIN_TYPES: &[&str] = &["Int", "Float", "Bool", "Str", "Unit", "Any", "List", "Map"];

#[derive(Debug)]
struct Document {
    text: String,
}

/// The mutable state of one editor session.
#[derive(Debug, Default)]
pub struct Server {
    documents: BTreeMap<String, Document>,
    shutdown: bool,
}

impl Server {
    pub fn new() -> Self {
        Self::default()
    }

    /// Handles one decoded JSON-RPC message and returns every outgoing message.
    ///
    /// Requests produce one response; notifications may produce a diagnostics
    /// publication. Unknown notifications are ignored.
    pub fn handle(&mut self, message: &Json) -> Vec<Json> {
        let Some(method) = message.get("method").and_then(Json::as_str) else {
            return Vec::new();
        };
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Json::Null);

        match method {
            "initialize" => reply(
                id,
                obj(vec![
                    ("capabilities", capabilities()),
                    (
                        "serverInfo",
                        obj(vec![
                            ("name", s("vantyx-lsp")),
                            ("version", s(env!("CARGO_PKG_VERSION"))),
                        ]),
                    ),
                ]),
            ),
            "initialized" => Vec::new(),
            "shutdown" => {
                self.shutdown = true;
                reply(id, Json::Null)
            }
            "exit" => Vec::new(),
            "textDocument/didOpen" => {
                let Some(document) = params.get("textDocument") else {
                    return Vec::new();
                };
                let Some(uri) = document.get("uri").and_then(Json::as_str) else {
                    return Vec::new();
                };
                let Some(text) = document.get("text").and_then(Json::as_str) else {
                    return Vec::new();
                };
                let version = document.get("version").and_then(Json::as_i64).unwrap_or(0);
                self.documents.insert(
                    uri.to_string(),
                    Document {
                        text: text.to_string(),
                    },
                );
                vec![publish(uri, Some(version), text)]
            }
            "textDocument/didChange" => {
                let Some(uri) = text_document_uri(&params) else {
                    return Vec::new();
                };
                let Some(text) = params
                    .get("contentChanges")
                    .and_then(Json::as_array)
                    .and_then(|changes| changes.last())
                    .and_then(|change| change.get("text"))
                    .and_then(Json::as_str)
                else {
                    return Vec::new();
                };
                let version = params
                    .get("textDocument")
                    .and_then(|document| document.get("version"))
                    .and_then(Json::as_i64)
                    .unwrap_or(0);
                let Some(document) = self.documents.get_mut(uri) else {
                    return Vec::new();
                };
                document.text.clear();
                document.text.push_str(text);
                let source = document.text.clone();
                vec![publish(uri, Some(version), &source)]
            }
            "textDocument/didClose" => {
                let Some(uri) = text_document_uri(&params) else {
                    return Vec::new();
                };
                self.documents.remove(uri);
                vec![notification(
                    "textDocument/publishDiagnostics",
                    obj(vec![
                        ("uri", s(uri)),
                        ("diagnostics", Json::Array(Vec::new())),
                    ]),
                )]
            }
            "textDocument/formatting" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Null);
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Null);
                };
                reply(id, formatting(&document.text))
            }
            "textDocument/documentSymbol" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Array(Vec::new()));
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Array(Vec::new()));
                };
                reply(id, Json::Array(document_symbols(&document.text)))
            }
            "textDocument/completion" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, completion(""));
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, completion(""));
                };
                reply(id, completion(&document.text))
            }
            "textDocument/hover" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Null);
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Null);
                };
                let offset = position_offset(&params, &document.text);
                reply(id, hover(&document.text, offset))
            }
            "textDocument/definition" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Null);
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Null);
                };
                let offset = position_offset(&params, &document.text);
                reply(id, definition(uri, &document.text, offset))
            }
            "textDocument/references" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Null);
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Null);
                };
                let offset = position_offset(&params, &document.text);
                reply(id, references(uri, &document.text, offset, &params))
            }
            "textDocument/prepareRename" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Null);
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Null);
                };
                let offset = position_offset(&params, &document.text);
                reply(id, prepare_rename(&document.text, offset))
            }
            "textDocument/rename" => {
                let Some(uri) = text_document_uri(&params) else {
                    return reply(id, Json::Null);
                };
                let Some(document) = self.documents.get(uri) else {
                    return reply(id, Json::Null);
                };
                let offset = position_offset(&params, &document.text);
                let new_name = params
                    .get("newName")
                    .and_then(Json::as_str)
                    .unwrap_or_default();
                reply(id, rename(uri, &document.text, offset, new_name))
            }
            _ => {
                if let Some(id) = id {
                    vec![error_response(&id, -32601, "method not found")]
                } else {
                    Vec::new()
                }
            }
        }
    }
}

/// Runs the server on stdin/stdout until `exit` or EOF.
pub fn run_stdio() -> i32 {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    let mut server = Server::new();

    loop {
        let message = match read_message(&mut reader) {
            Ok(Some(message)) => message,
            Ok(None) => return 0,
            Err(error) => {
                eprintln!("lsp: {error}");
                return 1;
            }
        };
        let method = message.get("method").and_then(Json::as_str).unwrap_or("");
        if method == "exit" {
            return if server.shutdown { 0 } else { 1 };
        }
        for outgoing in server.handle(&message) {
            if let Err(error) = write_message(&mut writer, &outgoing) {
                eprintln!("lsp: cannot write response: {error}");
                return 1;
            }
        }
        if let Err(error) = writer.flush() {
            eprintln!("lsp: cannot flush response: {error}");
            return 1;
        }
    }
}

fn capabilities() -> Json {
    obj(vec![
        (
            "textDocumentSync",
            obj(vec![
                ("openClose", Json::from(true)),
                ("change", Json::from(1i64)),
            ]),
        ),
        ("hoverProvider", Json::from(true)),
        ("definitionProvider", Json::from(true)),
        ("referencesProvider", Json::from(true)),
        (
            "renameProvider",
            obj(vec![("prepareProvider", Json::from(true))]),
        ),
        (
            "completionProvider",
            obj(vec![(
                "triggerCharacters",
                Json::Array(vec![s("."), s(":")]),
            )]),
        ),
        ("documentSymbolProvider", Json::from(true)),
        ("documentFormattingProvider", Json::from(true)),
        ("positionEncoding", s("utf-16")),
    ])
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Json>> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        match trimmed.split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("Content-Length") => {
                content_length = value.trim().parse::<usize>().ok();
            }
            _ => {}
        }
    }

    let length = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;
    if length > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message exceeds the 16 MiB limit",
        ));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let text = String::from_utf8(body)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let message = parse_json(&text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    Ok(Some(message))
}

fn write_message<W: Write>(writer: &mut W, message: &Json) -> io::Result<()> {
    let body = message.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn reply(id: Option<Json>, result: Json) -> Vec<Json> {
    match id {
        Some(id) => vec![obj(vec![
            ("jsonrpc", s("2.0")),
            ("id", id),
            ("result", result),
        ])],
        None => Vec::new(),
    }
}

fn error_response(id: &Json, code: i64, message: &str) -> Json {
    obj(vec![
        ("jsonrpc", s("2.0")),
        ("id", id.clone()),
        (
            "error",
            obj(vec![("code", Json::from(code)), ("message", s(message))]),
        ),
    ])
}

fn notification(method: &str, params: Json) -> Json {
    obj(vec![
        ("jsonrpc", s("2.0")),
        ("method", s(method)),
        ("params", params),
    ])
}

fn text_document_uri(params: &Json) -> Option<&str> {
    params
        .get("textDocument")
        .and_then(|document| document.get("uri"))
        .and_then(Json::as_str)
}

fn position_offset(params: &Json, source: &str) -> u32 {
    let Some(position) = params.get("position") else {
        return 0;
    };
    let line = position
        .get("line")
        .and_then(Json::as_i64)
        .unwrap_or(0)
        .max(0) as usize;
    let character = position
        .get("character")
        .and_then(Json::as_i64)
        .unwrap_or(0)
        .max(0) as usize;
    offset_at(source, line, character) as u32
}

fn obj(entries: Vec<(&str, Json)>) -> Json {
    Json::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn s(value: impl Into<String>) -> Json {
    Json::String(value.into())
}

fn n(value: usize) -> Json {
    Json::from(value as i64)
}

fn position(source: &str, offset: u32) -> Json {
    let mut offset = (offset as usize).min(source.len());
    while offset > 0 && !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &source[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let line_start = prefix.rfind('\n').map(|index| index + 1).unwrap_or(0);
    let character = source[line_start..offset].encode_utf16().count();
    obj(vec![("line", n(line)), ("character", n(character))])
}

fn offset_at(source: &str, line: usize, character: usize) -> usize {
    let mut current_line = 0;
    let mut line_start = 0;
    for (index, byte) in source.bytes().enumerate() {
        if current_line == line {
            break;
        }
        if byte == b'\n' {
            current_line += 1;
            line_start = index + 1;
        }
    }
    if current_line < line {
        return source.len();
    }

    let mut units = 0;
    for (index, ch) in source[line_start..].char_indices() {
        if ch == '\n' || units >= character {
            return line_start + index;
        }
        units += ch.len_utf16();
        if units > character {
            return line_start + index;
        }
    }
    source.len()
}

fn span_range(source: &str, span: Span) -> Json {
    obj(vec![
        ("start", position(source, span.start)),
        ("end", position(source, span.end)),
    ])
}

fn full_range(source: &str) -> Json {
    obj(vec![
        ("start", position(source, 0)),
        ("end", position(source, source.len() as u32)),
    ])
}

fn diagnostics(source: &str) -> Vec<Json> {
    let result = compile_with_options(source, false);
    let mut items = Vec::new();
    for diagnostic in &result.diagnostics.items {
        // A single unsaved buffer cannot resolve imports. The CLI/module
        // loader handles those; reporting E0510 in the editor would be noise.
        if diagnostic.code == "E0510" {
            continue;
        }
        items.push(diagnostic_json(source, diagnostic));
        if items.len() >= MAX_DIAGNOSTICS {
            return items;
        }
    }

    match result.program.as_ref() {
        Some(program) if !result.diagnostics.has_errors() => {
            for diagnostic in &crate::lint::lint(program).items {
                items.push(diagnostic_json(source, diagnostic));
                if items.len() >= MAX_DIAGNOSTICS {
                    break;
                }
            }
        }
        _ => {}
    }
    items
}

fn diagnostic_json(source: &str, diagnostic: &Diagnostic) -> Json {
    let mut message = diagnostic.message.clone();
    for note in &diagnostic.notes {
        message.push('\n');
        message.push_str(note);
    }
    obj(vec![
        ("range", span_range(source, diagnostic.span)),
        ("severity", Json::from(severity(diagnostic.severity))),
        ("code", s(diagnostic.code.clone())),
        ("source", s("vantyx")),
        ("message", s(message)),
    ])
}

fn severity(severity: Severity) -> i64 {
    match severity {
        Severity::Error => 1,
        Severity::Warning => 2,
    }
}

fn publish(uri: &str, version: Option<i64>, source: &str) -> Json {
    let mut params = vec![
        ("uri", s(uri)),
        ("diagnostics", Json::Array(diagnostics(source))),
    ];
    if let Some(version) = version {
        params.push(("version", Json::from(version)));
    }
    notification("textDocument/publishDiagnostics", obj(params))
}

fn formatting(source: &str) -> Json {
    match fmt::format_source(source) {
        Ok(formatted) if formatted != source => Json::Array(vec![obj(vec![
            ("range", full_range(source)),
            ("newText", s(formatted)),
        ])]),
        Ok(_) => Json::Array(Vec::new()),
        Err(_) => Json::Null,
    }
}

fn parse_program(source: &str) -> Option<Program> {
    let lexed = lexer::lex(source);
    if lexed.diagnostics.has_errors() {
        return None;
    }
    let (program, diagnostics) = parser::parse(source, lexed.tokens);
    if diagnostics.has_errors() {
        return None;
    }
    Some(program)
}

fn document_symbols(source: &str) -> Vec<Json> {
    let Some(program) = parse_program(source) else {
        return Vec::new();
    };
    let mut symbols = Vec::new();
    for item in &program.items {
        match item {
            Item::Fn(function) => {
                let children = function
                    .params
                    .iter()
                    .flat_map(|parameter| {
                        parameter
                            .pattern
                            .names()
                            .into_iter()
                            .map(|(name, name_span)| {
                                symbol(name, 13, source, parameter.span, name_span, Vec::new())
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                symbols.push(symbol(
                    &function.name,
                    12,
                    source,
                    function.span,
                    function.name_span,
                    children,
                ));
            }
            Item::Struct(declaration) => {
                let children = declaration
                    .fields
                    .iter()
                    .map(|field| {
                        symbol(
                            &field.name,
                            8,
                            source,
                            field.span,
                            field.name_span,
                            Vec::new(),
                        )
                    })
                    .collect();
                symbols.push(symbol(
                    &declaration.name,
                    23,
                    source,
                    declaration.span,
                    declaration.name_span,
                    children,
                ));
            }
            Item::Enum(declaration) => {
                let children = declaration
                    .variants
                    .iter()
                    .map(|variant| {
                        let fields = variant
                            .fields
                            .iter()
                            .map(|field| {
                                symbol(
                                    &field.name,
                                    8,
                                    source,
                                    field.span,
                                    field.name_span,
                                    Vec::new(),
                                )
                            })
                            .collect();
                        symbol(
                            &variant.name,
                            22,
                            source,
                            variant.span,
                            variant.name_span,
                            fields,
                        )
                    })
                    .collect();
                symbols.push(symbol(
                    &declaration.name,
                    10,
                    source,
                    declaration.span,
                    declaration.name_span,
                    children,
                ));
            }
            Item::Import(import) => {
                let name = if import.path.is_empty() {
                    "import"
                } else {
                    import.path.as_str()
                };
                symbols.push(symbol(
                    name,
                    2,
                    source,
                    import.span,
                    import.path_span,
                    Vec::new(),
                ));
            }
            Item::Stmt(statement) => match &statement.kind {
                StmtKind::Let {
                    name, name_span, ..
                } => symbols.push(symbol(
                    name,
                    13,
                    source,
                    statement.span,
                    *name_span,
                    Vec::new(),
                )),
                StmtKind::LetPattern { pattern, .. } => {
                    for (name, span) in pattern_names(pattern) {
                        symbols.push(symbol(name, 13, source, *span, *span, Vec::new()));
                    }
                }
                _ => {}
            },
        }
    }
    symbols
}

fn symbol(
    name: &str,
    kind: i64,
    source: &str,
    range: Span,
    selection: Span,
    children: Vec<Json>,
) -> Json {
    let mut fields = vec![
        ("name", s(name)),
        ("kind", Json::from(kind)),
        ("range", span_range(source, range)),
        ("selectionRange", span_range(source, selection)),
    ];
    if !children.is_empty() {
        fields.push(("children", Json::Array(children)));
    }
    obj(fields)
}

fn pattern_names(pattern: &LetPattern) -> Vec<(&str, &Span)> {
    match pattern {
        LetPattern::Name { name, name_span } => vec![(name.as_str(), name_span)],
        LetPattern::Wildcard { .. } => Vec::new(),
        LetPattern::Tuple { elements, .. } => elements.iter().flat_map(pattern_names).collect(),
    }
}

fn completion(source: &str) -> Json {
    let mut items: BTreeMap<String, Json> = BTreeMap::new();
    for keyword in KEYWORDS {
        items.insert(
            (*keyword).to_string(),
            completion_item(keyword, 14, "keyword", None),
        );
    }
    for builtin in BUILTINS {
        items.insert(
            (*builtin).to_string(),
            completion_item(builtin, 3, "builtin function", None),
        );
    }

    if let Some(program) = parse_program(source) {
        for item in &program.items {
            match item {
                Item::Fn(function) => {
                    items.insert(
                        function.name.clone(),
                        completion_item(
                            &function.name,
                            3,
                            "function",
                            Some(function_signature(function)),
                        ),
                    );
                }
                Item::Struct(declaration) => {
                    items.insert(
                        declaration.name.clone(),
                        completion_item(&declaration.name, 23, "struct", None),
                    );
                }
                Item::Enum(declaration) => {
                    items.insert(
                        declaration.name.clone(),
                        completion_item(&declaration.name, 10, "enum", None),
                    );
                }
                Item::Stmt(statement) => match &statement.kind {
                    StmtKind::Let { name, .. } => {
                        items.insert(name.clone(), completion_item(name, 6, "binding", None));
                    }
                    StmtKind::LetPattern { pattern, .. } => {
                        for (name, _) in pattern_names(pattern) {
                            items.insert(
                                name.to_string(),
                                completion_item(name, 6, "binding", None),
                            );
                        }
                    }
                    _ => {}
                },
                Item::Import(_) => {}
            }
        }
    }

    // Include identifiers from the current buffer so locals, fields, and
    // pattern names appear even when a full semantic scope map is unavailable.
    let lexed = lexer::lex(source);
    let mut seen = BTreeSet::new();
    for token in lexed.tokens {
        match token.kind {
            crate::token::TokenKind::Ident(name) if seen.insert(name.clone()) => {
                items
                    .entry(name.clone())
                    .or_insert_with(|| completion_item(&name, 6, "identifier in this file", None));
            }
            _ => {}
        }
    }

    obj(vec![
        ("isIncomplete", Json::from(false)),
        ("items", Json::Array(items.into_values().collect())),
    ])
}

fn completion_item(label: &str, kind: i64, detail: &str, documentation: Option<String>) -> Json {
    let mut fields = vec![
        ("label", s(label)),
        ("kind", Json::from(kind)),
        ("detail", s(detail)),
    ];
    if let Some(documentation) = documentation {
        fields.push((
            "documentation",
            obj(vec![("kind", s("markdown")), ("value", s(documentation))]),
        ));
    }
    obj(fields)
}

fn hover(source: &str, offset: u32) -> Json {
    let Some((name, span)) = identifier_at(source, offset) else {
        return Json::Null;
    };
    let Some(program) = parse_program(source) else {
        return Json::Null;
    };
    let mut value = None;
    if BUILTINS.contains(&name.as_str()) {
        value = Some(format!(
            "**`{name}`** — builtin function\n\nSee `docs/language_specification.md` §6 for the signature and behavior."
        ));
    }
    for item in &program.items {
        match item {
            Item::Fn(function) if function.name == name => {
                value = Some(format!(
                    "```vtx\n{}\n```\n\nFunction declared in this file.",
                    function_signature(function)
                ));
            }
            Item::Struct(declaration) if declaration.name == name => {
                let mut text = format!("```vtx\nstruct {}", declaration.name);
                for field in &declaration.fields {
                    text.push_str(&format!("\n  {}: {}", field.name, type_name(&field.ty)));
                }
                text.push_str("\n```");
                value = Some(text);
            }
            Item::Enum(declaration) if declaration.name == name => {
                let mut text = format!("```vtx\nenum {}", declaration.name);
                for variant in &declaration.variants {
                    if variant.fields.is_empty() {
                        text.push_str(&format!("\n  {}", variant.name));
                    } else {
                        let fields = variant
                            .fields
                            .iter()
                            .map(|field| format!("{}: {}", field.name, type_name(&field.ty)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        text.push_str(&format!("\n  {}({fields})", variant.name));
                    }
                }
                text.push_str("\n```");
                value = Some(text);
            }
            _ => {}
        }
    }
    let Some(value) = value else {
        return Json::Null;
    };
    obj(vec![
        (
            "contents",
            obj(vec![("kind", s("markdown")), ("value", s(value))]),
        ),
        ("range", span_range(source, span)),
    ])
}

fn definition(uri: &str, source: &str, offset: u32) -> Json {
    let Some(program) = parse_program(source) else {
        return Json::Null;
    };
    let resolution = lsp_resolve::resolve(&program);
    let Some(binding) = resolution.binding_at(offset) else {
        return Json::Null;
    };
    let Some(target) = resolution.binding(binding) else {
        return Json::Null;
    };
    obj(vec![
        ("uri", s(uri)),
        ("range", span_range(source, target.declaration)),
    ])
}

fn references(uri: &str, source: &str, offset: u32, params: &Json) -> Json {
    let Some(program) = parse_program(source) else {
        return Json::Null;
    };
    let resolution = lsp_resolve::resolve(&program);
    let Some(binding) = resolution.binding_at(offset) else {
        return Json::Null;
    };
    let include_declaration = params
        .get("context")
        .and_then(|context| context.get("includeDeclaration"))
        .and_then(Json::as_bool)
        .unwrap_or(true);
    let locations = lsp_resolve::references(&resolution, binding, include_declaration)
        .into_iter()
        .map(|span| obj(vec![("uri", s(uri)), ("range", span_range(source, span))]))
        .collect();
    Json::Array(locations)
}

fn prepare_rename(source: &str, offset: u32) -> Json {
    let Some(program) = parse_program(source) else {
        return Json::Null;
    };
    let resolution = lsp_resolve::resolve(&program);
    let Some(binding) = resolution.binding_at(offset) else {
        return Json::Null;
    };
    let Some(occurrence) = resolution.occurrence_at(offset) else {
        return Json::Null;
    };
    let Some(target) = resolution.binding(binding) else {
        return Json::Null;
    };
    obj(vec![
        ("range", span_range(source, occurrence.span)),
        ("placeholder", s(&target.name)),
    ])
}

fn rename(uri: &str, source: &str, offset: u32, new_name: &str) -> Json {
    let Some(program) = parse_program(source) else {
        return Json::Null;
    };
    let resolution = lsp_resolve::resolve(&program);
    let Some(binding) = resolution.binding_at(offset) else {
        return Json::Null;
    };
    if !lsp_resolve::is_valid_identifier(new_name)
        || KEYWORDS.contains(&new_name)
        || BUILTINS.contains(&new_name)
        || BUILTIN_TYPES.contains(&new_name)
        || resolution.has_other_occurrence_named(new_name, binding)
    {
        return Json::Null;
    }
    let edits = lsp_resolve::references(&resolution, binding, true)
        .into_iter()
        .map(|span| {
            obj(vec![
                ("range", span_range(source, span)),
                ("newText", s(new_name)),
            ])
        })
        .collect();
    obj(vec![("changes", obj(vec![(uri, Json::Array(edits))]))])
}

fn identifier_at(source: &str, offset: u32) -> Option<(String, Span)> {
    let lexed = lexer::lex(source);
    let mut fallback = None;
    for token in lexed.tokens {
        let inside = token.span.start <= offset && offset < token.span.end;
        let at_end = token.span.start < offset && offset == token.span.end;
        if !inside && !at_end {
            continue;
        }
        if let crate::token::TokenKind::Ident(name) = token.kind {
            if inside {
                return Some((name, token.span));
            }
            fallback = Some((name, token.span));
        }
    }
    fallback
}

fn function_signature(function: &FnDecl) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| {
            format!(
                "{}: {}",
                parameter.pattern.label(),
                parameter
                    .ty
                    .as_ref()
                    .map(type_name)
                    .unwrap_or_else(|| "Any".to_string())
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    match &function.ret {
        Some(ret) => format!("fn {}({params}) -> {}", function.name, type_name(ret)),
        None => format!("fn {}({params})", function.name),
    }
}

fn type_name(ty: &TypeExpr) -> String {
    match &ty.kind {
        crate::ast::TypeExprKind::Name { name, args } if args.is_empty() => name.clone(),
        crate::ast::TypeExprKind::Name { name, args } => format!(
            "{}[{}]",
            name,
            args.iter().map(type_name).collect::<Vec<_>>().join(", ")
        ),
        crate::ast::TypeExprKind::Tuple(elements) => format!(
            "({})",
            elements
                .iter()
                .map(type_name)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_use_utf16_code_units() {
        let source = "aé😀b\ncd";
        assert_eq!(
            position(source, 0).to_string(),
            r#"{"line":0,"character":0}"#
        );
        assert_eq!(
            position(source, 1).to_string(),
            r#"{"line":0,"character":1}"#
        );
        assert_eq!(
            position(source, 3).to_string(),
            r#"{"line":0,"character":2}"#
        );
        assert_eq!(
            position(source, 7).to_string(),
            r#"{"line":0,"character":4}"#
        );
        assert_eq!(
            position(source, 9).to_string(),
            r#"{"line":1,"character":0}"#
        );
        assert_eq!(
            position(source, source.len() as u32).to_string(),
            r#"{"line":1,"character":2}"#
        );
    }

    #[test]
    fn offsets_round_trip_across_lines() {
        let source = "let x = 1\nlet y = \"é😀\"\n";
        for offset in [0, 3, 10, 12, source.len()] {
            let point = position(source, offset as u32);
            let line = point.get("line").and_then(Json::as_i64).unwrap() as usize;
            let character = point.get("character").and_then(Json::as_i64).unwrap() as usize;
            assert_eq!(offset_at(source, line, character), offset);
        }
    }

    #[test]
    fn formatting_returns_a_full_document_edit() {
        let edit = formatting("let x=1\n");
        let array = edit.as_array().expect("edit array");
        assert_eq!(array.len(), 1);
        assert_eq!(
            array[0].get("newText").and_then(Json::as_str),
            Some("let x = 1\n")
        );
    }

    #[test]
    fn formatting_returns_no_edit_when_already_formatted() {
        let edit = formatting("let x = 1\n");
        assert_eq!(edit.as_array().map(|items| items.len()), Some(0));
    }

    #[test]
    fn formatting_returns_null_on_invalid_syntax() {
        assert_eq!(formatting("fn broken(\n").to_string(), "null");
    }

    #[test]
    fn diagnostics_report_syntax_errors() {
        let items = diagnostics("let = 1\n");
        assert!(!items.is_empty());
        assert!(
            items
                .iter()
                .any(|item| { item.get("severity").and_then(Json::as_i64) == Some(1) })
        );
    }

    #[test]
    fn diagnostics_include_lint_warnings() {
        let items = diagnostics("fn main():\n    let unused = 1\n");
        assert!(
            items
                .iter()
                .any(|item| { item.get("code").and_then(Json::as_str) == Some("L0001") })
        );
    }

    #[test]
    fn document_symbols_list_functions_structs_and_enums() {
        let source = "struct Point:\n    x: Int\n\nenum Shape:\n    Circle(radius: Float)\n    Empty\n\nfn area(s: Shape) -> Float:\n    return 0.0\n\nfn main():\n    return\n";
        let symbols = document_symbols(source);
        let names = symbols
            .iter()
            .filter_map(|symbol| symbol.get("name").and_then(Json::as_str))
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["Point", "Shape", "area", "main"]);
        assert!(
            symbols[0]
                .get("children")
                .and_then(Json::as_array)
                .is_some_and(|children| children.len() == 1)
        );
    }

    #[test]
    fn document_symbols_and_signature_support_tuple_parameters() {
        let source = "fn sum((left, right): (Int, Int)) -> Int:\n    return left + right\n";
        let program = parse_program(source).expect("parse tuple parameter");
        let function = match &program.items[0] {
            Item::Fn(function) => function,
            other => panic!("expected function, got {other:?}"),
        };
        assert_eq!(
            function_signature(function),
            "fn sum((left, right): (Int, Int)) -> Int"
        );

        let symbols = document_symbols(source);
        let children = symbols[0]
            .get("children")
            .and_then(Json::as_array)
            .expect("tuple parameter children");
        let names = children
            .iter()
            .filter_map(|child| child.get("name").and_then(Json::as_str))
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["left", "right"]);
    }

    #[test]
    fn completion_contains_keywords_builtins_and_declarations() {
        let source = "fn helper(value: Int) -> Int:\n    return value\n\nfn main():\n    let local = helper(1)\n";
        let result = completion(source);
        let labels = result
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|item| item.get("label").and_then(Json::as_str))
            .collect::<Vec<_>>();
        assert!(labels.contains(&"fn"));
        assert!(labels.contains(&"print"));
        assert!(labels.contains(&"helper"));
        assert!(labels.contains(&"local"));
    }

    #[test]
    fn definition_finds_a_top_level_function() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let offset = source.find("helper()").unwrap() as u32;
        let location = definition("file:///test.vtx", source, offset);
        assert_eq!(
            location.get("uri").and_then(Json::as_str),
            Some("file:///test.vtx")
        );
        assert!(location.get("range").is_some());
    }

    #[test]
    fn definition_finds_a_local_binding_and_respects_shadowing() {
        let source = "fn main():\n    let value = 1\n    if value > 0:\n        let value = 2\n        print(value)\n    print(value)\n";
        let inner_use = (source.find("print(value)").unwrap() + "print(".len()) as u32;
        let inner = definition("file:///test.vtx", source, inner_use);
        assert_eq!(
            inner
                .get("range")
                .and_then(|range| range.get("start"))
                .and_then(|start| start.get("line"))
                .and_then(Json::as_i64),
            Some(3)
        );
        let outer_use = source.find("value > 0").unwrap() as u32;
        let outer = definition("file:///test.vtx", source, outer_use);
        assert_eq!(
            outer
                .get("range")
                .and_then(|range| range.get("start"))
                .and_then(|start| start.get("line"))
                .and_then(Json::as_i64),
            Some(1)
        );
    }

    #[test]
    fn references_include_declaration_and_uses() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let offset = source.rfind("helper").unwrap() as u32;
        let params = parse_json(r#"{"context":{"includeDeclaration":true}}"#).unwrap();
        let result = references("file:///test.vtx", source, offset, &params);
        let locations = result.as_array().expect("locations");
        assert_eq!(locations.len(), 2);
        assert!(locations.iter().all(|location| {
            location.get("uri").and_then(Json::as_str) == Some("file:///test.vtx")
        }));

        let params = parse_json(r#"{"context":{"includeDeclaration":false}}"#).unwrap();
        let result = references("file:///test.vtx", source, offset, &params);
        assert_eq!(result.as_array().map(|locations| locations.len()), Some(1));
    }

    #[test]
    fn prepare_rename_reports_the_identifier_under_the_cursor() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let offset = source.rfind("helper").unwrap() as u32;
        let result = prepare_rename(source, offset);
        assert_eq!(
            result.get("placeholder").and_then(Json::as_str),
            Some("helper")
        );
        assert!(result.get("range").is_some());
        assert_eq!(prepare_rename(source, 0).to_string(), "null");
    }

    #[test]
    fn rename_updates_the_declaration_and_every_use() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let offset = source.rfind("helper").unwrap() as u32;
        let result = rename("file:///test.vtx", source, offset, "compute");
        let edits = result
            .get("changes")
            .and_then(|changes| changes.get("file:///test.vtx"))
            .and_then(Json::as_array)
            .expect("edits");
        assert_eq!(edits.len(), 2);
        assert!(
            edits
                .iter()
                .all(|edit| { edit.get("newText").and_then(Json::as_str) == Some("compute") })
        );
    }

    #[test]
    fn rename_respects_shadowed_bindings() {
        let source = "fn main():\n    let value = 1\n    if true:\n        let value = 2\n        print(value)\n    print(value)\n";
        let outer = source.find("value").unwrap() as u32;
        let result = rename("file:///test.vtx", source, outer, "outer");
        let edits = result
            .get("changes")
            .and_then(|changes| changes.get("file:///test.vtx"))
            .and_then(Json::as_array)
            .expect("edits");
        assert_eq!(edits.len(), 2);
        let ranges = edits
            .iter()
            .map(|edit| edit.get("range").unwrap().to_string())
            .collect::<Vec<_>>();
        assert!(ranges.iter().all(|range| !range.contains("\"line\":3")));
    }

    #[test]
    fn rename_refuses_keywords_builtins_collisions_and_invalid_names() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn other() -> Int:\n    return 2\n\nfn main():\n    return helper()\n";
        let offset = source.rfind("helper").unwrap() as u32;
        for name in [
            "fn",
            "print",
            "Int",
            "List",
            "other",
            "two words",
            "2name",
            "",
        ] {
            assert_eq!(
                rename("file:///test.vtx", source, offset, name).to_string(),
                "null",
                "rename to {name:?} must be refused"
            );
        }
    }

    #[test]
    fn rename_refuses_shadowing_an_imported_name() {
        let source =
            "import \"lib.vtx\"\n\nfn main():\n    let value = helper()\n    print(value)\n";
        let offset = source.find("value").unwrap() as u32;
        assert_eq!(
            rename("file:///test.vtx", source, offset, "helper").to_string(),
            "null"
        );
        let result = rename("file:///test.vtx", source, offset, "renamed");
        let edits = result
            .get("changes")
            .and_then(|changes| changes.get("file:///test.vtx"))
            .and_then(Json::as_array)
            .expect("edits");
        assert_eq!(edits.len(), 2);
    }

    #[test]
    fn rename_updates_struct_types_and_constructors() {
        let source = "struct Point:\n    x: Int\n\nfn make() -> Point:\n    return Point(x=1)\n";
        let offset = source.find("Point").unwrap() as u32;
        let result = rename("file:///test.vtx", source, offset, "Coordinate");
        let edits = result
            .get("changes")
            .and_then(|changes| changes.get("file:///test.vtx"))
            .and_then(Json::as_array)
            .expect("edits");
        assert_eq!(edits.len(), 3);
        assert!(
            edits
                .iter()
                .all(|edit| { edit.get("newText").and_then(Json::as_str) == Some("Coordinate") })
        );
    }

    #[test]
    fn hover_shows_a_function_signature() {
        let source =
            "fn helper(value: Int) -> Int:\n    return value\n\nfn main():\n    return helper(1)\n";
        let offset = source.find("helper(1)").unwrap() as u32;
        let result = hover(source, offset);
        let value = result
            .get("contents")
            .and_then(|contents| contents.get("value"))
            .and_then(Json::as_str)
            .unwrap();
        assert!(value.contains("fn helper(value: Int) -> Int"));
    }

    #[test]
    fn hover_describes_a_builtin() {
        let source = "fn main():\n    print(1)\n";
        let offset = source.find("print").unwrap() as u32;
        let result = hover(source, offset);
        assert!(
            result
                .get("contents")
                .and_then(|contents| contents.get("value"))
                .and_then(Json::as_str)
                .unwrap()
                .contains("builtin function")
        );
    }

    #[test]
    fn did_open_publishes_diagnostics_and_formatting_works() {
        let mut server = Server::new();
        let open = parse_json(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a.vtx","version":1,"text":"fn main():\n    let x=1\n"}}}"#,
        )
        .unwrap();
        let output = server.handle(&open);
        assert_eq!(output.len(), 1);
        assert_eq!(
            output[0].get("method").and_then(Json::as_str),
            Some("textDocument/publishDiagnostics")
        );
        let request = parse_json(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///a.vtx"},"options":{}}}"#,
        )
        .unwrap();
        let output = server.handle(&request);
        assert_eq!(output.len(), 1);
        assert!(output[0].get("result").and_then(Json::as_array).is_some());
    }

    #[test]
    fn server_handles_references_prepare_rename_and_rename() {
        let mut server = Server::new();
        let source =
            "fn helper(value: Int) -> Int:\n    return value\n\nfn main():\n    return helper(1)\n";
        let open = parse_json(&format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///rename.vtx","version":1,"text":{}}}}}}}"#,
            Json::from(source)
        ))
        .unwrap();
        assert_eq!(server.handle(&open).len(), 1);

        let references_request = parse_json(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/references","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":4,"character":12},"context":{"includeDeclaration":true}}}"#,
        )
        .unwrap();
        let output = server.handle(&references_request);
        assert_eq!(
            output[0]
                .get("result")
                .and_then(Json::as_array)
                .map(|locations| locations.len()),
            Some(2)
        );

        let prepare_request = parse_json(
            r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/prepareRename","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":4,"character":12}}}"#,
        )
        .unwrap();
        let output = server.handle(&prepare_request);
        assert_eq!(
            output[0]
                .get("result")
                .and_then(|result| result.get("placeholder"))
                .and_then(Json::as_str),
            Some("helper")
        );

        let rename_request = parse_json(
            r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/rename","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":4,"character":12},"newName":"compute"}}"#,
        )
        .unwrap();
        let output = server.handle(&rename_request);
        let edits = output[0]
            .get("result")
            .and_then(|result| result.get("changes"))
            .and_then(|changes| changes.get("file:///rename.vtx"))
            .and_then(Json::as_array)
            .expect("rename edits");
        assert_eq!(edits.len(), 2);
    }

    #[test]
    fn shutdown_and_exit_are_tracked() {
        let mut server = Server::new();
        let shutdown =
            parse_json(r#"{"jsonrpc":"2.0","id":1,"method":"shutdown","params":null}"#).unwrap();
        let output = server.handle(&shutdown);
        assert_eq!(output.len(), 1);
        assert!(server.shutdown);
    }

    #[test]
    fn framing_round_trips() {
        let mut buffer = Vec::new();
        write_message(&mut buffer, &Json::from("hello")).unwrap();
        let mut reader = BufReader::new(&buffer[..]);
        let message = read_message(&mut reader).unwrap().unwrap();
        assert_eq!(message, Json::from("hello"));
    }

    #[test]
    fn oversized_content_length_is_rejected() {
        let mut reader = BufReader::new(&b"Content-Length: 999999999\r\n\r\n"[..]);
        assert!(read_message(&mut reader).is_err());
    }
}
