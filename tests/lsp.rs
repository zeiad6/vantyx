//! End-to-end tests for the stdio language server.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use vantyx::ai::json::{Json, parse};

struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Session {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_vantyx"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start vantyx lsp");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = BufReader::new(child.stdout.take().expect("child stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, message: &str) {
        write!(
            self.stdin,
            "Content-Length: {}\r\n\r\n{}",
            message.len(),
            message
        )
        .expect("write message");
        self.stdin.flush().expect("flush message");
    }

    fn receive(&mut self) -> Json {
        let mut content_length = None;
        loop {
            let mut line = String::new();
            let read = self.stdout.read_line(&mut line).expect("read header");
            assert!(read > 0, "server closed stdout");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            match trimmed.split_once(':') {
                Some((name, value)) if name.eq_ignore_ascii_case("Content-Length") => {
                    content_length = Some(value.trim().parse::<usize>().expect("length"));
                }
                _ => {}
            }
        }
        let length = content_length.expect("Content-Length");
        let mut body = vec![0u8; length];
        self.stdout.read_exact(&mut body).expect("read body");
        parse(std::str::from_utf8(&body).expect("utf-8 body")).expect("valid JSON")
    }

    fn finish(mut self) {
        self.send(r#"{"jsonrpc":"2.0","method":"exit"}"#);
        let status = self.child.wait().expect("wait for server");
        assert!(status.success(), "server exited with {status}");
    }

    fn finish_without_shutdown(mut self) {
        self.send(r#"{"jsonrpc":"2.0","method":"exit"}"#);
        let status = self.child.wait().expect("wait for server");
        assert_eq!(
            status.code(),
            Some(1),
            "exit before shutdown must return status 1"
        );
    }
}

fn result(message: &Json) -> &Json {
    message.get("result").expect("response result")
}

#[test]
fn lsp_initializes_diagnoses_formats_and_completes() {
    let mut session = Session::start();

    session.send(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    );
    let initialize = session.receive();
    let capabilities = result(&initialize)
        .get("capabilities")
        .expect("capabilities");
    assert_eq!(
        capabilities
            .get("textDocumentSync")
            .and_then(|sync| sync.get("change"))
            .and_then(Json::as_i64),
        Some(1)
    );
    assert_eq!(
        capabilities
            .get("documentFormattingProvider")
            .and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        capabilities
            .get("referencesProvider")
            .and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        capabilities
            .get("renameProvider")
            .and_then(|rename| rename.get("prepareProvider"))
            .and_then(Json::as_bool),
        Some(true)
    );
    session.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);

    let source = "fn main():\n    let unused=1\n";
    session.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///test.vtx","languageId":"vantyx","version":1,"text":{}}}}}}}"#,
        Json::from(source)
    ));
    let published = session.receive();
    assert_eq!(
        published.get("method").and_then(Json::as_str),
        Some("textDocument/publishDiagnostics")
    );
    let diagnostics = published
        .get("params")
        .and_then(|params| params.get("diagnostics"))
        .and_then(Json::as_array)
        .expect("diagnostics array");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.get("code").and_then(Json::as_str) == Some("L0001") }),
        "expected L0001 in {published}"
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///test.vtx"},"options":{"tabSize":4,"insertSpaces":true}}}"#,
    );
    let formatting = session.receive();
    let edits = result(&formatting).as_array().expect("edit array");
    assert_eq!(edits.len(), 1);
    let new_text = edits[0]
        .get("newText")
        .and_then(Json::as_str)
        .expect("new text");
    assert!(new_text.contains("let unused = 1"), "{new_text}");

    session.send(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///test.vtx"}}}"#,
    );
    let symbols = session.receive();
    let names = result(&symbols)
        .as_array()
        .expect("symbol array")
        .iter()
        .filter_map(|symbol| symbol.get("name").and_then(Json::as_str))
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["main"]);

    session.send(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///test.vtx"},"position":{"line":1,"character":4}}}"#,
    );
    let completion = session.receive();
    let labels = result(&completion)
        .get("items")
        .and_then(Json::as_array)
        .expect("completion items")
        .iter()
        .filter_map(|item| item.get("label").and_then(Json::as_str))
        .collect::<Vec<_>>();
    assert!(labels.contains(&"print"));
    assert!(labels.contains(&"main"));

    session.send(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#);
    let shutdown = session.receive();
    assert_eq!(result(&shutdown).to_string(), "null");

    session.finish();
}

#[test]
fn lsp_hover_definition_and_did_change() {
    let mut session = Session::start();
    session.send(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    );
    let _ = session.receive();
    session.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);

    let source =
        "fn helper(value: Int) -> Int:\n    return value\n\nfn main():\n    return helper(1)\n";
    session.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///edit.vtx","languageId":"vantyx","version":1,"text":{}}}}}}}"#,
        Json::from(source)
    ));
    let published = session.receive();
    assert_eq!(
        published
            .get("params")
            .and_then(|params| params.get("diagnostics"))
            .and_then(Json::as_array)
            .map(|diagnostics| diagnostics.len()),
        Some(0),
        "expected a clean buffer in {published}"
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///edit.vtx"},"position":{"line":4,"character":12}}}"#,
    );
    let hover = session.receive();
    let hover_text = result(&hover)
        .get("contents")
        .and_then(|contents| contents.get("value"))
        .and_then(Json::as_str)
        .expect("hover contents");
    assert!(
        hover_text.contains("fn helper(value: Int) -> Int"),
        "{hover_text}"
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///edit.vtx"},"position":{"line":4,"character":12}}}"#,
    );
    let definition = session.receive();
    assert_eq!(
        result(&definition).get("uri").and_then(Json::as_str),
        Some("file:///edit.vtx")
    );
    assert!(result(&definition).get("range").is_some());

    session.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"file:///edit.vtx","version":2}},"contentChanges":[{{"text":{}}}]}}}}"#,
        Json::from("fn main():\n    let = 1\n")
    ));
    let published = session.receive();
    let diagnostics = published
        .get("params")
        .and_then(|params| params.get("diagnostics"))
        .and_then(Json::as_array)
        .expect("diagnostics array");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.get("severity").and_then(Json::as_i64) == Some(1)),
        "expected a syntax error in {published}"
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///edit.vtx"},"options":{}}}"#,
    );
    assert_eq!(result(&session.receive()).to_string(), "null");

    session.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"file:///edit.vtx","version":3}},"contentChanges":[{{"text":{}}}]}}}}"#,
        Json::from("fn main():\n    let x=1\n")
    ));
    let published = session.receive();
    assert!(
        published
            .get("params")
            .and_then(|params| params.get("diagnostics"))
            .and_then(Json::as_array)
            .is_some_and(|diagnostics| diagnostics.iter().any(|diagnostic| {
                diagnostic.get("code").and_then(Json::as_str) == Some("L0001")
            })),
        "expected L0001 after the change in {published}"
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":5,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///edit.vtx"},"options":{}}}"#,
    );
    let formatting = session.receive();
    let edits = result(&formatting).as_array().expect("edit array");
    assert_eq!(edits.len(), 1);
    assert_eq!(
        edits[0].get("newText").and_then(Json::as_str),
        Some("fn main():\n    let x = 1\n")
    );

    session.send(
        r#"{"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":"file:///edit.vtx"}}}"#,
    );
    let closed = session.receive();
    assert_eq!(
        closed
            .get("params")
            .and_then(|params| params.get("diagnostics"))
            .and_then(Json::as_array)
            .map(|diagnostics| diagnostics.len()),
        Some(0)
    );

    session.send(r#"{"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}"#);
    assert_eq!(result(&session.receive()).to_string(), "null");
    session.finish();
}

#[test]
fn lsp_references_and_rename_respect_shadowing() {
    let mut session = Session::start();
    session.send(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
    );
    let _ = session.receive();
    session.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);

    let source = "fn main():\n    let value = 1\n    if value > 0:\n        let value = 2\n        print(value)\n    print(value)\n";
    session.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///rename.vtx","languageId":"vantyx","version":1,"text":{}}}}}}}"#,
        Json::from(source)
    ));
    let published = session.receive();
    assert_eq!(
        published
            .get("params")
            .and_then(|params| params.get("diagnostics"))
            .and_then(Json::as_array)
            .map(|diagnostics| diagnostics.len()),
        Some(0),
        "expected a clean buffer in {published}"
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/references","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":1,"character":8},"context":{"includeDeclaration":true}}}"#,
    );
    let references = session.receive();
    let locations = result(&references).as_array().expect("locations");
    assert_eq!(locations.len(), 3, "{references}");
    assert!(locations.iter().all(|location| {
        location.get("uri").and_then(Json::as_str) == Some("file:///rename.vtx")
    }));

    session.send(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/prepareRename","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":1,"character":8}}}"#,
    );
    let prepare = session.receive();
    assert_eq!(
        result(&prepare).get("placeholder").and_then(Json::as_str),
        Some("value")
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/rename","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":1,"character":8},"newName":"outer"}}"#,
    );
    let rename = session.receive();
    let edits = result(&rename)
        .get("changes")
        .and_then(|changes| changes.get("file:///rename.vtx"))
        .and_then(Json::as_array)
        .expect("rename edits");
    assert_eq!(edits.len(), 3, "{rename}");
    assert!(
        edits
            .iter()
            .all(|edit| { edit.get("newText").and_then(Json::as_str) == Some("outer") })
    );

    session.send(
        r#"{"jsonrpc":"2.0","id":5,"method":"textDocument/rename","params":{"textDocument":{"uri":"file:///rename.vtx"},"position":{"line":1,"character":8},"newName":"print"}}"#,
    );
    let refused = session.receive();
    assert_eq!(result(&refused).to_string(), "null");

    session.send(r#"{"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}"#);
    assert_eq!(result(&session.receive()).to_string(), "null");
    session.finish();
}

#[test]
fn lsp_exit_before_shutdown_returns_one() {
    let session = Session::start();
    session.finish_without_shutdown();
}
