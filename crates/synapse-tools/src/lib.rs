//! Workspace-scoped tools. Inputs are treated as untrusted; authorization precedes dispatch.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};
use synapse_sandbox::DockerSandbox;
use synapse_security::{DiscordScope, Permission, Policy, safe_path};
use thiserror::Error;

#[derive(Clone, Debug, Serialize)]
pub struct ToolSchema {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
    pub permission: &'static str,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolResult {
    pub ok: bool,
    pub output: String,
    pub data: Option<Value>,
}
const MAX_TOOL_OUTPUT_CHARS: usize = 12_000;
fn bounded_output(mut result: ToolResult) -> ToolResult {
    if result.output.chars().count() > MAX_TOOL_OUTPUT_CHARS {
        let end = result
            .output
            .char_indices()
            .nth(MAX_TOOL_OUTPUT_CHARS)
            .map(|(i, _)| i)
            .unwrap_or(result.output.len());
        result.output.truncate(end);
        result.output.push_str("\n[output truncated by Synapse]");
        if let Some(data) = result.data.as_mut() {
            *data = Value::Null;
        }
    }
    result
}
#[derive(Debug, Error)]
pub enum ToolError {
    #[error("tool is not registered")]
    Unknown,
    #[error("tool arguments are invalid")]
    InvalidArguments,
    #[error("authorization denied")]
    Denied,
    #[error("workspace operation failed")]
    Io,
    #[error("sandbox operation failed: {0}")]
    Sandbox(String),
}
#[async_trait]
pub trait Tool: Send + Sync {
    fn schema(&self) -> ToolSchema;
    async fn execute(&self, workspace: &Path, args: &Value) -> Result<ToolResult, ToolError>;
}
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
    policy: Arc<Policy>,
}
impl ToolRegistry {
    pub fn new(policy: Arc<Policy>) -> Self {
        Self {
            tools: HashMap::new(),
            policy,
        }
    }
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.schema().name.into(), tool);
    }
    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.tools.values().map(|t| t.schema()).collect()
    }
    pub async fn execute(
        &self,
        scope: DiscordScope,
        workspace: &Path,
        name: &str,
        args: Value,
    ) -> Result<ToolResult, ToolError> {
        let tool = self.tools.get(name).ok_or(ToolError::Unknown)?;
        let p = Permission::new(tool.schema().permission).ok_or(ToolError::Denied)?;
        self.policy
            .authorize_tool(scope, &p)
            .map_err(|_| ToolError::Denied)?;
        validate(&tool.schema(), &args)?;
        let started = std::time::Instant::now();
        let result = tool.execute(workspace, &args).await.map(bounded_output);
        tracing::info!(
            tool = name,
            elapsed_ms = started.elapsed().as_millis() as u64,
            success = result.is_ok(),
            "tool call finished"
        );
        result
    }
}
fn validate(s: &ToolSchema, args: &Value) -> Result<(), ToolError> {
    let obj = args.as_object().ok_or(ToolError::InvalidArguments)?;
    let required = s.parameters["required"]
        .as_array()
        .ok_or(ToolError::InvalidArguments)?;
    if required
        .iter()
        .any(|r| r.as_str().is_none_or(|k| !obj.contains_key(k)))
    {
        return Err(ToolError::InvalidArguments);
    }
    let allowed = s.parameters["properties"]
        .as_object()
        .ok_or(ToolError::InvalidArguments)?;
    if obj.keys().any(|k| !allowed.contains_key(k)) {
        return Err(ToolError::InvalidArguments);
    }
    Ok(())
}
fn schema(
    name: &'static str,
    desc: &'static str,
    permission: &'static str,
    props: Value,
    required: &[&str],
) -> ToolSchema {
    ToolSchema {
        name,
        description: desc,
        permission,
        parameters: json!({"type":"object","properties":props,"required":required,"additionalProperties":false}),
    }
}
fn path(root: &Path, args: &Value) -> Result<PathBuf, ToolError> {
    let rel = args["path"].as_str().ok_or(ToolError::InvalidArguments)?;
    safe_path(root, Path::new(rel)).map_err(|_| ToolError::Io)
}
fn ok(output: String, data: Option<Value>) -> ToolResult {
    ToolResult {
        ok: true,
        output,
        data,
    }
}
#[derive(Clone, Debug)]
struct CachedFile {
    modified: Option<SystemTime>,
    size: u64,
    content: Arc<str>,
}
#[derive(Default)]
pub struct ProjectIndex {
    files: Mutex<HashMap<PathBuf, CachedFile>>,
    lru: Mutex<VecDeque<PathBuf>>,
    cached_bytes: Mutex<usize>,
}
impl ProjectIndex {
    const MAX_FILES: usize = 4000;
    const MAX_FILE_BYTES: u64 = 256 * 1024;
    const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;
    pub async fn search(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(PathBuf, String)>, ToolError> {
        let root = root.canonicalize().map_err(|_| ToolError::Io)?;
        let query = query.to_lowercase();
        let root_for_scan = root.clone();
        let paths = tokio::task::spawn_blocking(move || {
            ignore::WalkBuilder::new(root_for_scan)
                .hidden(true)
                .git_ignore(true)
                .git_exclude(true)
                .build()
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
                .take(Self::MAX_FILES)
                .map(|e| e.into_path())
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| ToolError::Io)?;
        let mut matches = Vec::new();
        for file in paths {
            let Ok(meta) = tokio::fs::metadata(&file).await else {
                continue;
            };
            if meta.len() > Self::MAX_FILE_BYTES {
                continue;
            }
            let modified = meta.modified().ok();
            let cached = {
                self.files
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&file)
                    .filter(|c| c.size == meta.len() && c.modified == modified)
                    .cloned()
            };
            let entry = if let Some(c) = cached {
                c
            } else {
                let Ok(content) = tokio::fs::read_to_string(&file).await else {
                    continue;
                };
                let bytes = content.len();
                if bytes > Self::MAX_FILE_BYTES as usize {
                    continue;
                }
                let c = CachedFile {
                    modified,
                    size: meta.len(),
                    content: Arc::from(content),
                };
                let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
                let mut used = self.cached_bytes.lock().unwrap_or_else(|p| p.into_inner());
                while *used + bytes > Self::MAX_CACHE_BYTES {
                    let Some(old) = self
                        .lru
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .pop_front()
                    else {
                        break;
                    };
                    if let Some(v) = files.remove(&old) {
                        *used = used.saturating_sub(v.content.len())
                    }
                }
                if files.len() < Self::MAX_FILES && *used + bytes <= Self::MAX_CACHE_BYTES {
                    *used += bytes;
                    files.insert(file.clone(), c.clone());
                    self.lru
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_back(file.clone());
                }
                c
            };
            let relative = file.strip_prefix(&root).unwrap_or(&file).to_path_buf();
            for (line_no, line) in entry.content.lines().enumerate() {
                if line.to_lowercase().contains(&query) {
                    matches.push((relative.clone(), format!("{}:{}", line_no + 1, line.trim())));
                    if matches.len() >= limit.clamp(1, 200) {
                        return Ok(matches);
                    }
                }
            }
        }
        Ok(matches)
    }
    pub async fn files(&self, root: &Path) -> Result<Vec<PathBuf>, ToolError> {
        let root = root.to_path_buf();
        tokio::task::spawn_blocking(move || {
            ignore::WalkBuilder::new(&root)
                .hidden(true)
                .git_ignore(true)
                .git_exclude(true)
                .build()
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
                .take(Self::MAX_FILES)
                .filter_map(|e| e.path().strip_prefix(&root).ok().map(Path::to_path_buf))
                .collect()
        })
        .await
        .map_err(|_| ToolError::Io)
    }
}
pub struct WorkspaceTools {
    index: Arc<ProjectIndex>,
}
impl WorkspaceTools {
    pub fn new(_sandbox: Arc<DockerSandbox>) -> Self {
        Self {
            index: Arc::new(ProjectIndex::default()),
        }
    }
    pub fn with_index(index: Arc<ProjectIndex>) -> Self {
        Self { index }
    }
    pub fn index(&self) -> Arc<ProjectIndex> {
        self.index.clone()
    }
}
#[async_trait]
impl Tool for WorkspaceTools {
    fn schema(&self) -> ToolSchema {
        schema(
            "list_directory",
            "List directory entries",
            "workspace.read",
            json!({"path":{"type":"string"}}),
            &["path"],
        )
    }
    async fn execute(&self, w: &Path, a: &Value) -> Result<ToolResult, ToolError> {
        let p = path(w, a)?;
        let mut entries = tokio::fs::read_dir(p).await.map_err(|_| ToolError::Io)?;
        let mut names = Vec::new();
        while let Some(e) = entries.next_entry().await.map_err(|_| ToolError::Io)? {
            names.push(e.file_name().to_string_lossy().into_owned())
        }
        names.sort();
        names.truncate(500);
        Ok(ok(names.join("\n"), Some(json!(names))))
    }
}
pub struct ReadFile;
#[async_trait]
impl Tool for ReadFile {
    fn schema(&self) -> ToolSchema {
        schema(
            "read_file",
            "Read a UTF-8 file",
            "workspace.read",
            json!({"path":{"type":"string"}}),
            &["path"],
        )
    }
    async fn execute(&self, w: &Path, a: &Value) -> Result<ToolResult, ToolError> {
        let file = path(w, a)?;
        let meta = tokio::fs::metadata(&file)
            .await
            .map_err(|_| ToolError::Io)?;
        if meta.len() > ProjectIndex::MAX_FILE_BYTES {
            return Err(ToolError::InvalidArguments);
        }
        let text = tokio::fs::read_to_string(file)
            .await
            .map_err(|_| ToolError::Io)?;
        Ok(ok(text, None))
    }
}

pub struct WriteFile;
#[async_trait]
impl Tool for WriteFile {
    fn schema(&self) -> ToolSchema {
        schema(
            "write_file",
            "Write a file in the workspace",
            "workspace.write",
            json!({"path":{"type":"string"},"content":{"type":"string"}}),
            &["path", "content"],
        )
    }
    async fn execute(&self, w: &Path, a: &Value) -> Result<ToolResult, ToolError> {
        let p = path(w, a)?;
        let c = a["content"].as_str().ok_or(ToolError::InvalidArguments)?;
        tokio::fs::write(p, c).await.map_err(|_| ToolError::Io)?;
        Ok(ok("File written".into(), None))
    }
}
pub struct CreateDirectory;
#[async_trait]
impl Tool for CreateDirectory {
    fn schema(&self) -> ToolSchema {
        schema(
            "create_directory",
            "Create workspace directory",
            "workspace.write",
            json!({"path":{"type":"string"}}),
            &["path"],
        )
    }
    async fn execute(&self, w: &Path, a: &Value) -> Result<ToolResult, ToolError> {
        tokio::fs::create_dir_all(path(w, a)?)
            .await
            .map_err(|_| ToolError::Io)?;
        Ok(ok("Directory created".into(), None))
    }
}
pub struct RunCommand {
    sandbox: Arc<DockerSandbox>,
}
impl RunCommand {
    pub fn new(s: Arc<DockerSandbox>) -> Self {
        Self { sandbox: s }
    }
}
#[async_trait]
impl Tool for RunCommand {
    fn schema(&self) -> ToolSchema {
        schema(
            "run_command",
            "Run a command in an isolated container",
            "workspace.execute",
            json!({"command":{"type":"string"},"args":{"type":"array","items":{"type":"string"}}}),
            &["command", "args"],
        )
    }
    async fn execute(&self, w: &Path, a: &Value) -> Result<ToolResult, ToolError> {
        let cmd = a["command"].as_str().ok_or(ToolError::InvalidArguments)?;
        let args = a["args"]
            .as_array()
            .ok_or(ToolError::InvalidArguments)?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or(ToolError::InvalidArguments)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let out = self
            .sandbox
            .run(w, cmd, &args)
            .await
            .map_err(|e| ToolError::Sandbox(e.to_string()))?;
        Ok(ok(out, None))
    }
}

/// Explicitly unimplemented operations fail closed rather than pretending to succeed.
pub struct DeferredTool {
    schema: ToolSchema,
}
impl DeferredTool {
    pub fn new(
        name: &'static str,
        permission: &'static str,
        properties: Value,
        required: &[&str],
    ) -> Self {
        Self {
            schema: schema(
                name,
                "Not yet implemented",
                permission,
                properties,
                required,
            ),
        }
    }
}
#[async_trait]
impl Tool for DeferredTool {
    fn schema(&self) -> ToolSchema {
        self.schema.clone()
    }
    async fn execute(&self, _: &Path, _: &Value) -> Result<ToolResult, ToolError> {
        Err(ToolError::Unknown)
    }
}
pub fn standard_registry(policy: Arc<Policy>, sandbox: Arc<DockerSandbox>) -> ToolRegistry {
    let mut r = ToolRegistry::new(policy);
    let index = Arc::new(ProjectIndex::default());
    r.register(Arc::new(WorkspaceTools::with_index(index.clone())));
    r.register(Arc::new(ReadFile));
    r.register(Arc::new(WriteFile));
    r.register(Arc::new(DeferredTool::new(
        "apply_patch",
        "workspace.write",
        json!({"path":{"type":"string"},"patch":{"type":"string"}}),
        &["path", "patch"],
    )));
    r.register(Arc::new(DeferredTool::new(
        "search_files",
        "workspace.read",
        json!({"pattern":{"type":"string"}}),
        &["pattern"],
    )));
    r.register(Arc::new(DeferredTool::new(
        "search_content",
        "workspace.read",
        json!({"query":{"type":"string"}}),
        &["query"],
    )));
    r.register(Arc::new(CreateDirectory));
    r.register(Arc::new(RunCommand::new(sandbox.clone())));
    r.register(Arc::new(DeferredTool::new(
        "inspect_project",
        "workspace.read",
        json!({}),
        &[],
    )));
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use synapse_security::Policy;
    fn registry() -> ToolRegistry {
        let p = Permission::new("workspace.read").unwrap();
        let policy = Arc::new(Policy::new([1], [2], [3], [(1, p)]));
        ToolRegistry::new(policy)
    }
    #[tokio::test]
    async fn blocks_unauthorized_execution() {
        let r = registry();
        let w = std::env::temp_dir();
        let scope = DiscordScope {
            user_id: 9,
            guild_id: Some(2),
            channel_id: 3,
        };
        assert!(matches!(
            r.execute(scope, &w, "read_file", json!({"path":"x"})).await,
            Err(ToolError::Unknown)
        ));
    }
    #[test]
    fn schema_rejects_extra_arguments() {
        let s = schema("x", "x", "x", json!({"path":{"type":"string"}}), &["path"]);
        assert!(validate(&s, &json!({"path":"x","evil":true})).is_err());
    }
    #[test]
    fn path_guard_rejects_escape() {
        assert!(path(Path::new("."), &json!({"path":"../../secret"})).is_err());
    }
}
