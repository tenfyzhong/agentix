use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderProtocol {
    OpenaiResponses,
    #[default]
    OpenaiChatCompletions,
    Anthropic,
    Google,
    Ollama,
}

impl ProviderProtocol {
    pub(crate) fn is_openai(self) -> bool {
        matches!(self, Self::OpenaiResponses | Self::OpenaiChatCompletions)
    }
}

/// Forwarded to the configured provider; supported levels depend on its model.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    #[serde(default)]
    pub protocol: ProviderProtocol,
    pub base_url: String,
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub api_key_pass: Option<String>,
    #[serde(default = "provider_concurrency")]
    pub max_in_flight: usize,
}
impl ProviderConfig {
    pub fn validate_credentials(&self) -> Result<()> {
        ensure!(
            [
                self.api_key.as_ref(),
                self.api_key_env.as_ref(),
                self.api_key_pass.as_ref()
            ]
            .into_iter()
            .flatten()
            .count()
                <= 1,
            "api_key, api_key_env, and api_key_pass are mutually exclusive"
        );
        if let Some(key) = &self.api_key {
            ensure!(
                !key.trim().is_empty() && key.bytes().all(|byte| (0x20..=0x7e).contains(&byte)),
                "invalid provider api_key"
            );
        }
        if let Some(entry) = &self.api_key_pass {
            crate::providers::pass::validate_entry(entry)?;
        }
        Ok(())
    }
}
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderConfig")
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("api_key_env", &self.api_key_env)
            .field("api_key_pass", &self.api_key_pass)
            .field("max_in_flight", &self.max_in_flight)
            .finish_non_exhaustive()
    }
}
fn provider_concurrency() -> usize {
    8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    pub max_concurrent_loops: usize,
    pub max_extraction_loops_per_project: usize,
    pub max_steps: usize,
    pub max_tool_calls: usize,
    pub max_context_bytes: usize,
    pub max_output_tokens: usize,
    pub request_timeout_seconds: u64,
    pub task_timeout_seconds: u64,
    pub lease_seconds: u64,
    pub max_attempts: u32,
    pub extraction_debounce_ms: u64,
    pub repository_review_interval_seconds: u64,
    pub compaction_enabled: bool,
    pub compaction_debounce_seconds: u64,
}
impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            provider: "openai".into(),
            model: "gpt-6-astra".into(),
            reasoning_effort: None,
            max_concurrent_loops: 4,
            max_extraction_loops_per_project: 2,
            max_steps: 12,
            max_tool_calls: 24,
            max_context_bytes: 128 * 1024,
            max_output_tokens: 8192,
            request_timeout_seconds: 90,
            task_timeout_seconds: 240,
            lease_seconds: 300,
            max_attempts: 3,
            extraction_debounce_ms: 1000,
            repository_review_interval_seconds: 86400,
            compaction_enabled: true,
            compaction_debounce_seconds: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmbeddingConfig {
    pub enabled: bool,
    pub max_concurrent_projects: usize,
    pub provider: String,
    pub model: String,
    pub dimensions: Option<usize>,
    pub query_prefix: String,
    pub document_prefix: String,
    pub request_timeout_seconds: u64,
    pub batch_size: usize,
}
impl Default for EmbeddingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "openai".into(),
            model: "text-embedding-3-small".into(),
            max_concurrent_projects: 4,
            dimensions: None,
            query_prefix: String::new(),
            document_prefix: String::new(),
            request_timeout_seconds: 10,
            batch_size: 16,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServiceConfig {
    pub poll_interval_ms: u64,
    pub max_query_concurrency: usize,
    pub max_deep_queries: usize,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
}
impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            poll_interval_ms: 500,
            max_query_concurrency: 16,
            max_deep_queries: 2,
            max_request_bytes: 256 * 1024,
            max_response_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetrievalConfig {
    pub max_items: usize,
    pub max_context_bytes: usize,
    pub query_timeout_ms: u64,
}
impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            max_items: 8,
            max_context_bytes: 6400,
            query_timeout_ms: 1500,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryStorage {
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectionConfig {
    pub enabled: bool,
    pub reconcile_interval_seconds: u64,
    pub poll_interval_ms: u64,
    pub batch_size: i64,
}
impl Default for ProjectionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_ms: 5000,
            batch_size: 20,
            reconcile_interval_seconds: 300,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    #[serde(skip)]
    pub enabled: bool,
    pub storage: MemoryStorage,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub agent: AgentConfig,
    pub embedding: EmbeddingConfig,
    pub service: ServiceConfig,
    pub retrieval: RetrievalConfig,
    pub projection: ProjectionConfig,
}

#[derive(Debug, Clone)]
pub struct MemoryLocation {
    pub enabled: bool,
    pub path: PathBuf,
    pub task_path: PathBuf,
    pub service: ServiceConfig,
    pub retrieval: RetrievalConfig,
}

fn document(path: &Path) -> Result<toml::Value> {
    let source = std::fs::read_to_string(expand(path)?)?;
    toml::from_str(&source).map_err(|_| anyhow::anyhow!("invalid Memory TOML document"))
}
fn expand(path: &Path) -> Result<PathBuf> {
    Ok(if let Ok(relative) = path.strip_prefix("~") {
        dirs::home_dir()
            .context("home directory unavailable")?
            .join(relative)
    } else {
        path.to_owned()
    })
}

impl MemoryLocation {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_env(path, |key| std::env::var(key).ok())
    }

    /// Load using the environment supplied by the caller.
    pub fn load_with_env(path: &Path, get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        Self::from_value(
            &document(path)?,
            memory_enabled(get("TASKIX_MEMORY_ENABLED").as_deref()),
        )
    }

    fn from_value(value: &toml::Value, enabled: bool) -> Result<Self> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct MemorySection {
            storage: MemoryStorage,
            service: ServiceConfig,
            retrieval: RetrievalConfig,
        }
        ensure!(
            value
                .get("schema_version")
                .and_then(toml::Value::as_integer)
                == Some(1),
            "unsupported task config schema_version"
        );
        let task: MemoryStorage = value
            .get("storage")
            .context("missing task storage")?
            .clone()
            .try_into()?;
        let task_path = expand(&task.path.context("missing task storage.path")?)?;
        let memory: MemorySection = value
            .get("memory")
            .cloned()
            .unwrap_or_else(|| toml::Value::Table(toml::map::Map::default()))
            .try_into()?;
        let path = expand(
            &memory
                .storage
                .path
                .unwrap_or_else(|| task_path.with_file_name("memory.sqlite3")),
        )?;
        ensure!(
            task_path.is_absolute() && path.is_absolute() && path.file_name().is_some(),
            "memory and task storage paths must be absolute files"
        );
        ensure!(
            path != task_path
                && (!path.exists()
                    || !task_path.exists()
                    || path.canonicalize()? != task_path.canonicalize()?),
            "memory storage must differ from task storage"
        );
        ensure!(
            (1..=100).contains(&memory.retrieval.max_items)
                && (128..=65536).contains(&memory.retrieval.max_context_bytes)
                && (1..=30000).contains(&memory.retrieval.query_timeout_ms),
            "invalid: retrieval budgets"
        );
        Ok(Self {
            enabled,
            path,
            task_path,
            service: memory.service,
            retrieval: memory.retrieval,
        })
    }
}

impl MemoryConfig {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_env(path, |key| std::env::var(key).ok())
    }

    /// Load using the environment supplied by the caller.
    pub fn load_with_env(path: &Path, get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let value = document(path)?;
        let location = MemoryLocation::from_value(
            &value,
            memory_enabled(get("TASKIX_MEMORY_ENABLED").as_deref()),
        )?;
        let mut config: Self = value
            .get("memory")
            .cloned()
            .unwrap_or_else(|| toml::Value::Table(toml::map::Map::default()))
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid [memory] configuration"))?;
        config.enabled = location.enabled;
        config.storage.path = Some(location.path);
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        for provider in self.providers.values() {
            provider.validate_credentials()?;
            let url = reqwest::Url::parse(&provider.base_url)?;
            ensure!(
                matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "invalid: provider base_url must be HTTP(S) without credentials, query or fragment"
            );
            ensure!(
                (1..=64).contains(&provider.max_in_flight),
                "invalid: provider concurrency"
            );
        }
        let provider = self
            .providers
            .get(&self.agent.provider)
            .context("missing memory Agent provider")?;
        self.agent.validate_provider(provider.protocol)?;
        ensure!(
            (1..=32).contains(&self.agent.max_concurrent_loops)
                && (1..=32).contains(&self.agent.max_extraction_loops_per_project),
            "invalid: Agent concurrency"
        );
        ensure!(
            (1..=64).contains(&self.agent.max_steps)
                && (1..=128).contains(&self.agent.max_tool_calls)
                && (4096..=1024 * 1024).contains(&self.agent.max_context_bytes)
                && (1..=32768).contains(&self.agent.max_output_tokens),
            "invalid: Agent budgets"
        );
        ensure!(
            (1..=600).contains(&self.agent.request_timeout_seconds)
                && (1..=1800).contains(&self.agent.task_timeout_seconds)
                && self.agent.extraction_debounce_ms <= 60000
                && self.agent.lease_seconds
                    > self.agent.task_timeout_seconds
                        + self.agent.extraction_debounce_ms.div_ceil(1000)
                && self.agent.lease_seconds <= 3600
                && (1..=10).contains(&self.agent.max_attempts),
            "invalid: Agent timeouts or retries"
        );
        ensure!(
            (1..=64).contains(&self.service.max_query_concurrency)
                && (1..=16).contains(&self.service.max_deep_queries)
                && (10..=60000).contains(&self.service.poll_interval_ms)
                && (1024..=4 * 1024 * 1024).contains(&self.service.max_request_bytes)
                && (1024..=8 * 1024 * 1024).contains(&self.service.max_response_bytes),
            "invalid: service limits"
        );
        ensure!(
            (100..=60000).contains(&self.projection.poll_interval_ms)
                && (1..=86400).contains(&self.projection.reconcile_interval_seconds)
                && (1..=100).contains(&self.projection.batch_size),
            "invalid projection limits"
        );
        if self.embedding.enabled {
            let provider = self
                .providers
                .get(&self.embedding.provider)
                .context("missing memory embedding provider")?;
            self.embedding.validate_provider(provider.protocol)?;
            ensure!(
                !self.embedding.model.trim().is_empty()
                    && self
                        .embedding
                        .dimensions
                        .is_none_or(|n| (1..=16384).contains(&n))
                    && (1..=64).contains(&self.embedding.batch_size)
                    && (1..=32).contains(&self.embedding.max_concurrent_projects)
                    && (1..=120).contains(&self.embedding.request_timeout_seconds),
                "invalid: embedding settings"
            );
        }
        Ok(())
    }
}

fn memory_enabled(value: Option<&str>) -> bool {
    matches!(value, Some("true" | "1"))
}

impl AgentConfig {
    pub(crate) fn validate_provider(&self, protocol: ProviderProtocol) -> Result<()> {
        ensure!(
            protocol != ProviderProtocol::Ollama,
            "Ollama is supported only for embeddings"
        );
        ensure!(!self.model.trim().is_empty(), "missing memory Agent model");
        ensure!(
            !(self.model == "gpt-6-astra" || self.model.starts_with("gpt-6-astra-"))
                || protocol == ProviderProtocol::OpenaiResponses,
            "GPT-6 Astra tool calling requires the Responses API"
        );
        ensure!(
            protocol.is_openai() || self.reasoning_effort.is_none(),
            "memory Agent reasoning_effort requires an OpenAI protocol"
        );
        if protocol == ProviderProtocol::Google {
            crate::providers::google_model_resource(&self.model)?;
        }
        Ok(())
    }
}

impl EmbeddingConfig {
    pub(crate) fn validate_provider(&self, protocol: ProviderProtocol) -> Result<()> {
        ensure!(
            protocol != ProviderProtocol::Anthropic,
            "Anthropic does not provide an embedding API"
        );
        if protocol == ProviderProtocol::Google {
            crate::providers::google_model_resource(&self.model)?;
        }
        Ok(())
    }
}
