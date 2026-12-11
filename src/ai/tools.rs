//! Capability-gated tools with schema validation and deterministic limits.
//!
//! A model never inherits the host's permissions. A tool runs only when its
//! required capabilities are present in the caller's set, its arguments match
//! the declared schema, and its policy allows the call.

use super::json::Json;
use super::provider::{AI_E_CAPABILITY, AI_E_SCHEMA, AiError, ToolSpec};
use super::schema;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capability {
    NetworkConnect(String),
    FsRead(PathBuf),
    FsWrite(PathBuf),
    EnvRead(String),
    SecretUse(String),
    ProcessSpawn,
    ShellExec,
    ToolCall(String),
}

#[derive(Clone, Debug, Default)]
pub struct CapabilitySet {
    entries: Vec<Capability>,
}

impl CapabilitySet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allow(&mut self, capability: Capability) -> &mut Self {
        if !self.entries.contains(&capability) {
            self.entries.push(capability);
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Capability] {
        &self.entries
    }

    pub fn covers(&self, required: &Capability) -> bool {
        self.entries.iter().any(|granted| covers(granted, required))
    }

    pub fn allows_tool(&self, name: &str) -> bool {
        self.covers(&Capability::ToolCall(name.to_string()))
    }

    pub fn allows_network(&self, endpoint: &str) -> bool {
        self.covers(&Capability::NetworkConnect(endpoint.to_string()))
    }

    pub fn allows_env(&self, name: &str) -> bool {
        self.covers(&Capability::EnvRead(name.to_string()))
    }

    pub fn allows_secret(&self, name: &str) -> bool {
        self.covers(&Capability::SecretUse(name.to_string()))
    }

    pub fn allows_read(&self, path: &Path) -> bool {
        self.entries.iter().any(|entry| match entry {
            Capability::FsRead(root) => path_within(root, path, true),
            _ => false,
        })
    }

    pub fn allows_write(&self, path: &Path) -> bool {
        self.entries.iter().any(|entry| match entry {
            Capability::FsWrite(root) => path_within(root, path, false),
            _ => false,
        })
    }
}

fn covers(granted: &Capability, required: &Capability) -> bool {
    match (granted, required) {
        (Capability::FsRead(granted), Capability::FsRead(required)) => {
            canonical_prefix(granted, required)
        }
        (Capability::FsWrite(granted), Capability::FsWrite(required)) => {
            canonical_prefix(granted, required)
        }
        (Capability::NetworkConnect(granted), Capability::NetworkConnect(required)) => {
            granted == required
        }
        (Capability::EnvRead(granted), Capability::EnvRead(required)) => granted == required,
        (Capability::SecretUse(granted), Capability::SecretUse(required)) => granted == required,
        (Capability::ToolCall(granted), Capability::ToolCall(required)) => granted == required,
        (Capability::ProcessSpawn, Capability::ProcessSpawn) => true,
        (Capability::ShellExec, Capability::ShellExec) => true,
        _ => false,
    }
}

fn canonical_prefix(granted: &Path, required: &Path) -> bool {
    let Ok(granted) = std::fs::canonicalize(granted) else {
        return false;
    };
    let required = if required.exists() {
        std::fs::canonicalize(required).map_err(|_| ())
    } else {
        required
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .map(|parent| parent.join(required.file_name().unwrap_or_default()))
            .ok_or(())
    };
    match required {
        Ok(required) => required.starts_with(granted),
        Err(()) => false,
    }
}

fn path_within(root: &Path, path: &Path, must_exist: bool) -> bool {
    resolve_within(root, path, must_exist).is_some()
}

/// Resolves `path` and returns it only when the canonical target stays under
/// the canonical `root`. Callers must use the returned path for the actual
/// filesystem operation; re-resolving the original argument would reintroduce
/// a symlink race between the check and the use.
fn resolve_within(root: &Path, path: &Path, must_exist: bool) -> Option<PathBuf> {
    let root = std::fs::canonicalize(root).ok()?;
    let candidate = if must_exist || path.exists() {
        std::fs::canonicalize(path).ok()?
    } else {
        let parent = std::fs::canonicalize(path.parent()?).ok()?;
        parent.join(path.file_name()?)
    };
    candidate.starts_with(&root).then_some(candidate)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    Auto,
    Ask,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolPolicy {
    pub approval: Approval,
    pub max_calls: u32,
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            approval: Approval::Auto,
            max_calls: 4,
        }
    }
}

impl ToolPolicy {
    pub fn auto(max_calls: u32) -> Self {
        Self {
            approval: Approval::Auto,
            max_calls,
        }
    }

    pub fn ask(max_calls: u32) -> Self {
        Self {
            approval: Approval::Ask,
            max_calls,
        }
    }

    pub fn deny() -> Self {
        Self {
            approval: Approval::Deny,
            max_calls: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    pub code: String,
    pub message: String,
}

impl ToolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn capability(message: impl Into<String>) -> Self {
        Self::new(AI_E_CAPABILITY, message)
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ToolError {}

impl From<ToolError> for AiError {
    fn from(error: ToolError) -> Self {
        AiError::new(error.code, error.message)
    }
}

pub struct ToolContext<'a> {
    pub capabilities: &'a CapabilitySet,
    pub approved: &'a [String],
    pub deadline: Option<Instant>,
}

impl ToolContext<'_> {
    pub fn check_deadline(&self) -> Result<(), ToolError> {
        if let Some(deadline) = self.deadline
            && Instant::now() >= deadline
        {
            return Err(ToolError::new("AI_E_TIMEOUT", "tool deadline exceeded"));
        }
        Ok(())
    }
}

pub trait Tool {
    fn spec(&self) -> ToolSpec;
    fn required_capabilities(&self) -> Vec<Capability>;
    fn call(&self, arguments: &Json, context: &ToolContext<'_>) -> Result<Json, ToolError>;
}

struct RegisteredTool {
    tool: Box<dyn Tool>,
    policy: ToolPolicy,
    calls: u32,
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: Vec<RegisteredTool>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Box<dyn Tool>, policy: ToolPolicy) -> Option<()> {
        let spec = tool.spec();
        if self
            .tools
            .iter()
            .any(|registered| registered.tool.spec().name == spec.name)
        {
            return None;
        }
        self.tools.push(RegisteredTool {
            tool,
            policy,
            calls: 0,
        });
        Some(())
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Returns specs whose required capabilities are all granted.
    pub fn specs_for(&self, capabilities: &CapabilitySet) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .filter(|registered| {
                registered
                    .tool
                    .required_capabilities()
                    .iter()
                    .all(|required| capabilities.covers(required))
            })
            .map(|registered| registered.tool.spec())
            .collect()
    }

    pub fn call(
        &mut self,
        name: &str,
        arguments: &Json,
        context: &ToolContext<'_>,
    ) -> Result<Json, ToolError> {
        context.check_deadline()?;
        let index = self
            .tools
            .iter()
            .position(|registered| registered.tool.spec().name == name)
            .ok_or_else(|| ToolError::capability(format!("unknown tool `{name}`")))?;

        let registered = &self.tools[index];
        match registered.policy.approval {
            Approval::Deny => {
                return Err(ToolError::capability(format!(
                    "tool `{name}` is denied by policy"
                )));
            }
            Approval::Ask if !context.approved.iter().any(|approved| approved == name) => {
                return Err(ToolError::capability(format!(
                    "tool `{name}` requires explicit approval"
                )));
            }
            Approval::Auto | Approval::Ask => {}
        }
        if registered.calls >= registered.policy.max_calls {
            return Err(ToolError::capability(format!(
                "tool `{name}` reached its call limit of {}",
                registered.policy.max_calls
            )));
        }
        for required in registered.tool.required_capabilities() {
            if !context.capabilities.covers(&required) {
                return Err(ToolError::capability(format!(
                    "tool `{name}` requires capability {required:?}"
                )));
            }
        }
        let spec = registered.tool.spec();
        schema::check_schema(&spec.parameters).map_err(|error| {
            ToolError::new(
                AI_E_SCHEMA,
                format!("tool `{name}` has an invalid parameter schema: {error}"),
            )
        })?;
        schema::validate(&spec.parameters, arguments)
            .map_err(|error| ToolError::new(AI_E_SCHEMA, error.to_string()))?;
        // Count the invocation even when the tool fails: `max_calls` bounds
        // attempts, so a repeatedly failing tool cannot bypass its policy.
        let result = self.tools[index].tool.call(arguments, context);
        self.tools[index].calls += 1;
        result
    }

    pub fn calls(&self, name: &str) -> u32 {
        self.tools
            .iter()
            .find(|registered| registered.tool.spec().name == name)
            .map_or(0, |registered| registered.calls)
    }
}

fn text_argument(arguments: &Json, name: &str) -> Result<String, ToolError> {
    arguments
        .get(name)
        .and_then(Json::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| ToolError::new(AI_E_SCHEMA, format!("missing string argument `{name}`")))
}

fn text_schema() -> Json {
    Json::object([
        ("type", Json::from("object")),
        (
            "properties",
            Json::object([("text", Json::object([("type", Json::from("string"))]))]),
        ),
        ("required", Json::Array(vec![Json::from("text")])),
        ("additionalProperties", Json::from(false)),
    ])
}

/// Returns its `text` argument unchanged. It requires no host capability.
pub struct EchoTool;

impl Tool for EchoTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "echo".into(),
            description: "Return the supplied text unchanged.".into(),
            parameters: text_schema(),
        }
    }

    fn required_capabilities(&self) -> Vec<Capability> {
        Vec::new()
    }

    fn call(&self, arguments: &Json, _context: &ToolContext<'_>) -> Result<Json, ToolError> {
        Ok(Json::object([(
            "text",
            Json::from(text_argument(arguments, "text")?),
        )]))
    }
}

/// Counts words and characters. It requires no host capability.
pub struct WordCountTool;

impl Tool for WordCountTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "word_count".into(),
            description: "Count words and characters in the supplied text.".into(),
            parameters: text_schema(),
        }
    }

    fn required_capabilities(&self) -> Vec<Capability> {
        Vec::new()
    }

    fn call(&self, arguments: &Json, _context: &ToolContext<'_>) -> Result<Json, ToolError> {
        let text = text_argument(arguments, "text")?;
        let words = text.split_whitespace().count();
        let characters = text.chars().count();
        Ok(Json::object([
            ("words", Json::from(words as u64)),
            ("characters", Json::from(characters as u64)),
        ]))
    }
}

/// Reads a UTF-8 text file under an explicit root. The capability check is
/// enforced both by the registry and by this tool.
pub struct ReadTextFileTool {
    root: PathBuf,
    max_bytes: usize,
}

impl ReadTextFileTool {
    pub fn new(root: impl Into<PathBuf>, max_bytes: usize) -> Self {
        Self {
            root: root.into(),
            max_bytes,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Tool for ReadTextFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_text_file".into(),
            description: "Read a UTF-8 text file under the configured root.".into(),
            parameters: Json::object([
                ("type", Json::from("object")),
                (
                    "properties",
                    Json::object([("path", Json::object([("type", Json::from("string"))]))]),
                ),
                ("required", Json::Array(vec![Json::from("path")])),
                ("additionalProperties", Json::from(false)),
            ]),
        }
    }

    fn required_capabilities(&self) -> Vec<Capability> {
        vec![Capability::FsRead(self.root.clone())]
    }

    fn call(&self, arguments: &Json, context: &ToolContext<'_>) -> Result<Json, ToolError> {
        context.check_deadline()?;
        let path = text_argument(arguments, "path")?;
        // Relative paths are resolved against the configured root, not the
        // process working directory. Absolute paths are still confined to the
        // root by `resolve_within`.
        let requested = PathBuf::from(&path);
        let requested = if requested.is_absolute() {
            requested
        } else {
            self.root.join(requested)
        };
        let candidate = resolve_within(&self.root, &requested, true).ok_or_else(|| {
            ToolError::capability(format!("path `{path}` is outside the allowed root"))
        })?;
        let file = std::fs::File::open(&candidate)
            .map_err(|error| ToolError::new("AI_E_IO", format!("cannot open `{path}`: {error}")))?;
        // Read through the canonical path and cap the read itself. Checking
        // metadata first and then reading the original path would allow a
        // symlink swap or a file that grows past the limit.
        let limit = u64::try_from(self.max_bytes).unwrap_or(u64::MAX);
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| ToolError::new("AI_E_IO", format!("cannot read `{path}`: {error}")))?;
        if bytes.len() as u64 > limit {
            return Err(ToolError::new(
                "AI_E_RESPONSE_TOO_LARGE",
                format!("file exceeds the {} byte limit", self.max_bytes),
            ));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| ToolError::new("AI_E_IO", format!("`{path}` is not valid UTF-8")))?;
        Ok(Json::object([
            ("path", Json::from(path)),
            ("text", Json::from(text)),
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::json::parse;

    fn context<'a>(capabilities: &'a CapabilitySet, approved: &'a [String]) -> ToolContext<'a> {
        ToolContext {
            capabilities,
            approved,
            deadline: None,
        }
    }

    struct InvalidSchemaTool;

    impl Tool for InvalidSchemaTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "invalid".into(),
                description: "A tool whose declared schema is malformed.".into(),
                parameters: Json::object([("allOf", Json::Array(Vec::new()))]),
            }
        }

        fn required_capabilities(&self) -> Vec<Capability> {
            Vec::new()
        }

        fn call(&self, _arguments: &Json, _context: &ToolContext<'_>) -> Result<Json, ToolError> {
            panic!("a tool with an invalid schema must never run");
        }
    }

    struct FailingTool;

    impl Tool for FailingTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "failing".into(),
                description: "A tool that always reports an I/O failure.".into(),
                parameters: text_schema(),
            }
        }

        fn required_capabilities(&self) -> Vec<Capability> {
            Vec::new()
        }

        fn call(&self, _arguments: &Json, _context: &ToolContext<'_>) -> Result<Json, ToolError> {
            Err(ToolError::new("AI_E_IO", "simulated failure"))
        }
    }

    #[test]
    fn failed_tool_calls_consume_the_policy_limit() {
        let mut registry = ToolRegistry::new();
        assert!(
            registry
                .register(Box::new(FailingTool), ToolPolicy::auto(1))
                .is_some()
        );
        let capabilities = CapabilitySet::new();
        let approved = [];
        let ctx = context(&capabilities, &approved);
        let arguments = parse(r#"{"text":"x"}"#).unwrap();

        let first = registry.call("failing", &arguments, &ctx).unwrap_err();
        assert_eq!(first.message, "simulated failure");
        assert_eq!(registry.calls("failing"), 1);

        let second = registry.call("failing", &arguments, &ctx).unwrap_err();
        assert!(
            second.message.contains("call limit"),
            "second call must be rejected by the policy, got {}",
            second.message
        );
        assert_eq!(registry.calls("failing"), 1);
    }

    #[test]
    fn rejects_invalid_tool_schemas_before_running() {
        let mut registry = ToolRegistry::new();
        registry
            .register(Box::new(InvalidSchemaTool), ToolPolicy::auto(1))
            .unwrap();
        let capabilities = CapabilitySet::new();
        let approved = [];
        let ctx = context(&capabilities, &approved);
        let error = registry
            .call("invalid", &Json::Object(Vec::new()), &ctx)
            .unwrap_err();
        assert_eq!(error.code, AI_E_SCHEMA);
        assert!(
            error.message.contains("invalid parameter schema"),
            "{error}"
        );
        assert_eq!(registry.calls("invalid"), 0);
    }

    #[test]
    fn echo_tool_validates_and_returns_text() {
        let mut registry = ToolRegistry::new();
        assert!(
            registry
                .register(Box::new(EchoTool), ToolPolicy::auto(2))
                .is_some()
        );
        let capabilities = CapabilitySet::new();
        let approved = [];
        let ctx = context(&capabilities, &approved);
        let result = registry
            .call("echo", &parse(r#"{"text":"hi"}"#).unwrap(), &ctx)
            .unwrap();
        assert_eq!(result.get("text").unwrap().as_str(), Some("hi"));
        assert!(
            registry
                .call("echo", &parse(r#"{"text":1}"#).unwrap(), &ctx)
                .is_err()
        );
    }

    #[test]
    fn registry_filters_tools_by_capability() {
        // Use a real directory on every host: `/tmp` does not exist on the
        // Windows CI runner, and capability roots must resolve consistently.
        let root = std::env::temp_dir();
        let mut registry = ToolRegistry::new();
        registry
            .register(Box::new(EchoTool), ToolPolicy::auto(1))
            .unwrap();
        registry
            .register(
                Box::new(ReadTextFileTool::new(&root, 1024)),
                ToolPolicy::auto(1),
            )
            .unwrap();
        let empty = CapabilitySet::new();
        assert_eq!(registry.specs_for(&empty).len(), 1);
        let mut with_read = CapabilitySet::new();
        with_read.allow(Capability::FsRead(root));
        assert_eq!(registry.specs_for(&with_read).len(), 2);
    }

    #[test]
    fn denies_read_outside_the_root() {
        let root = std::env::temp_dir();
        let mut registry = ToolRegistry::new();
        registry
            .register(
                Box::new(ReadTextFileTool::new(&root, 1024)),
                ToolPolicy::auto(1),
            )
            .unwrap();
        let mut capabilities = CapabilitySet::new();
        capabilities.allow(Capability::FsRead(root.clone()));
        let approved = [];
        let ctx = context(&capabilities, &approved);
        let result = registry.call(
            "read_text_file",
            &parse(r#"{"path":"/etc/passwd"}"#).unwrap(),
            &ctx,
        );
        assert!(result.is_err());
    }

    fn temp_root(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "vantyx-tools-{}-{stamp}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn read_tool_bounds_file_reads_and_rejects_invalid_utf8() {
        let root = temp_root("read-bounds");
        std::fs::write(root.join("ok.txt"), "hello").unwrap();
        std::fs::write(root.join("edge.txt"), "x".repeat(16)).unwrap();
        std::fs::write(root.join("big.txt"), "x".repeat(17)).unwrap();
        std::fs::write(root.join("bad.txt"), [0xff, 0xfe]).unwrap();

        let mut registry = ToolRegistry::new();
        registry
            .register(
                Box::new(ReadTextFileTool::new(&root, 16)),
                ToolPolicy::auto(4),
            )
            .unwrap();
        let mut capabilities = CapabilitySet::new();
        capabilities.allow(Capability::FsRead(root.clone()));
        let approved = [];
        let ctx = context(&capabilities, &approved);

        let mut read = |path: &str| {
            registry.call(
                "read_text_file",
                &parse(&format!(r#"{{"path":"{path}"}}"#)).unwrap(),
                &ctx,
            )
        };
        assert_eq!(
            read("ok.txt").unwrap().get("text").unwrap().as_str(),
            Some("hello")
        );
        assert_eq!(
            read("edge.txt")
                .unwrap()
                .get("text")
                .unwrap()
                .as_str()
                .map(str::len),
            Some(16)
        );
        let big = read("big.txt").unwrap_err();
        assert_eq!(big.code, "AI_E_RESPONSE_TOO_LARGE");
        let bad = read("bad.txt").unwrap_err();
        assert_eq!(bad.code, "AI_E_IO");
        assert!(bad.message.contains("UTF-8"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn read_tool_rejects_a_symlink_that_escapes_the_root() {
        let root = temp_root("symlink-root");
        let outside = root.with_extension("outside");
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link.txt")).unwrap();

        let mut registry = ToolRegistry::new();
        registry
            .register(
                Box::new(ReadTextFileTool::new(&root, 1024)),
                ToolPolicy::auto(1),
            )
            .unwrap();
        let mut capabilities = CapabilitySet::new();
        capabilities.allow(Capability::FsRead(root.clone()));
        let approved = [];
        let ctx = context(&capabilities, &approved);
        let error = registry
            .call(
                "read_text_file",
                &parse(r#"{"path":"link.txt"}"#).unwrap(),
                &ctx,
            )
            .unwrap_err();
        assert_eq!(error.code, "AI_E_CAPABILITY");
        std::fs::remove_file(&outside).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn requires_approval_when_policy_asks() {
        let mut registry = ToolRegistry::new();
        registry
            .register(Box::new(EchoTool), ToolPolicy::ask(1))
            .unwrap();
        let capabilities = CapabilitySet::new();
        let no_approval = [];
        let ctx = context(&capabilities, &no_approval);
        assert!(
            registry
                .call("echo", &parse(r#"{"text":"hi"}"#).unwrap(), &ctx)
                .is_err()
        );
        let approved = ["echo".to_string()];
        let ctx = context(&capabilities, &approved);
        assert!(
            registry
                .call("echo", &parse(r#"{"text":"hi"}"#).unwrap(), &ctx)
                .is_ok()
        );
    }

    #[test]
    fn enforces_per_tool_call_limits() {
        let mut registry = ToolRegistry::new();
        registry
            .register(Box::new(WordCountTool), ToolPolicy::auto(1))
            .unwrap();
        let capabilities = CapabilitySet::new();
        let approved = [];
        let ctx = context(&capabilities, &approved);
        let args = parse(r#"{"text":"one two"}"#).unwrap();
        assert!(registry.call("word_count", &args, &ctx).is_ok());
        assert!(registry.call("word_count", &args, &ctx).is_err());
        assert_eq!(registry.calls("word_count"), 1);
    }
}
