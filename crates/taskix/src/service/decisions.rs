use agentix_task::environment::{TaskixDecisionCredential, taskix_decision_credential};
use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};

const BODY_LIMIT: usize = 24_000;
const REPLY_LIMIT: usize = 1024 * 1024;

fn configured_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn decision_http_client(endpoint: &reqwest::Url) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    let proxy = match endpoint.scheme() {
        "https" => configured_value("https_proxy").or_else(|| configured_value("HTTPS_PROXY")),
        _ => configured_value("http_proxy").or_else(|| configured_value("HTTP_PROXY")),
    };
    if let Some(proxy) = proxy {
        let bypass = configured_value("no_proxy").or_else(|| configured_value("NO_PROXY"));
        builder = builder.proxy(
            reqwest::Proxy::all(proxy)
                .map_err(|_| anyhow!("invalid decision proxy configuration"))?
                .no_proxy(bypass.as_deref().and_then(reqwest::NoProxy::from_string)),
        );
    }
    builder
        .build()
        .map_err(|_| anyhow!("could not configure decision HTTP client"))
}

pub(super) struct Decisions {
    provider: String,
    protocol: String,
    model: String,
    min_confidence: f64,
    endpoint: reqwest::Url,
    credential: Credential,
    client: reqwest::Client,
    requests: Semaphore,
    pass: Mutex<PassState>,
}

enum Credential {
    Direct(String, &'static str),
    Pass(String),
}

#[derive(Default)]
enum PassState {
    #[default]
    Cold,
    Ready(String),
    RetryAfter(Instant),
}

#[derive(Deserialize)]
pub(super) struct Evaluation {
    protocol: String,
    model: String,
    body: Value,
}

impl Decisions {
    pub(super) fn load(config: &Path) -> Result<Option<Self>> {
        let get = configured_value;
        if !matches!(
            get("TASKIX_DECISION_ENABLED").as_deref(),
            Some("true" | "1")
        ) {
            return Ok(None);
        }
        let provider = get("TASKIX_DECISION_PROVIDER").unwrap_or_else(|| "typesafe".into());
        let protocol = get("TASKIX_DECISION_PROTOCOL")
            .or_else(|| match provider.as_str() {
                "typesafe" | "gemini" => Some(provider.clone()),
                "openai" => Some("openai_decisions".into()),
                _ => None,
            })
            .context("decision protocol required")?;
        ensure!(
            matches!(
                protocol.as_str(),
                "typesafe" | "openai_decisions" | "gemini"
            ),
            "invalid decision protocol"
        );
        let defaults = match (provider.as_str(), protocol.as_str()) {
            ("typesafe", "typesafe") => {
                Some(("jev-latest", "https://api.typesafe.ai/v1/systemone", None))
            }
            ("openai", "openai_decisions") => Some((
                "gpt-6-luna",
                "https://api.openai.com/v1/decisions",
                Some("OPENAI_"),
            )),
            ("gemini", "gemini") => Some((
                "gemini-3.8-flash",
                "https://generativelanguage.googleapis.com/v1beta/models/",
                Some("GEMINI_"),
            )),
            _ => None,
        };
        let model = get("TASKIX_DECISION_MODEL")
            .or_else(|| defaults.map(|(model, _, _)| model.into()))
            .context("decision model required")?;
        let min_confidence = get("TASKIX_DECISION_MIN_CONFIDENCE").map_or(Ok(0.65), |value| {
            value.parse::<f64>().context("invalid decision confidence")
        })?;
        ensure!(
            (0.5..=1.0).contains(&min_confidence),
            "invalid decision confidence"
        );
        let endpoint = if let Some(endpoint) = get("TASKIX_DECISION_URL") {
            endpoint
        } else if let Some((_, endpoint, _)) = defaults {
            if protocol == "gemini" {
                let model = model.strip_prefix("models/").unwrap_or(&model);
                ensure!(
                    model
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
                    "invalid Gemini decision model"
                );
                format!("{endpoint}{model}:generateContent")
            } else {
                endpoint.into()
            }
        } else {
            anyhow::bail!("decision URL required");
        };
        let endpoint =
            reqwest::Url::parse(&endpoint).map_err(|_| anyhow!("invalid decision URL"))?;
        ensure!(
            matches!(endpoint.scheme(), "http" | "https")
                && endpoint.has_host()
                && endpoint.username().is_empty()
                && endpoint.password().is_none(),
            "invalid decision URL"
        );
        let credential = |prefix: &str| {
            get(&format!("{prefix}API_KEY"))
                .map(|key| Credential::Direct(key, "environment"))
                .or_else(|| get(&format!("{prefix}API_KEY_PASS")).map(Credential::Pass))
        };
        let credential = taskix_decision_credential(config)?
            .map(|credential| match credential {
                TaskixDecisionCredential::Key(key) => Credential::Direct(key, "config"),
                TaskixDecisionCredential::Pass(entry) => Credential::Pass(entry),
            })
            .or_else(|| credential("TASKIX_DECISION_"))
            .or_else(|| {
                defaults
                    .and_then(|(_, _, prefix)| prefix)
                    .and_then(credential)
            })
            .context("decision credential required")?;
        match &credential {
            Credential::Direct(key, _) => ensure!(
                !key.trim().is_empty() && key.bytes().all(|byte| (0x20..=0x7e).contains(&byte)),
                "invalid decision credential"
            ),
            Credential::Pass(entry) => agentix_secrets::validate_entry(entry)?,
        }
        let client = decision_http_client(&endpoint)?;
        Ok(Some(Self {
            provider,
            protocol,
            model,
            min_confidence,
            endpoint,
            credential,
            client,
            requests: Semaphore::new(8),
            pass: Mutex::default(),
        }))
    }

    pub(super) fn status(&self) -> Value {
        let credential = match &self.credential {
            Credential::Direct(_, source) => *source,
            Credential::Pass(_) => "pass",
        };
        let cache = self
            .pass
            .try_lock()
            .map_or("loading", |state| match &*state {
                PassState::Cold => "cold",
                PassState::Ready(_) => "ready",
                PassState::RetryAfter(_) => "retrying",
            });
        json!({"enabled":true,"configured":true,"provider":self.provider,
            "protocol":self.protocol,"model":self.model,"credential_source":credential,
            "credential_cache":if credential == "pass" { Some(cache) } else { None }})
    }

    pub(super) fn host_settings(&self) -> Value {
        json!({"provider":self.provider,"protocol":self.protocol,"model":self.model,
            "min_confidence":self.min_confidence})
    }

    async fn key(&self) -> Result<String> {
        let entry = match &self.credential {
            Credential::Direct(key, _) => return Ok(key.clone()),
            Credential::Pass(entry) => entry,
        };
        let mut pass = self.pass.lock().await;
        match &*pass {
            PassState::Ready(key) => return Ok(key.clone()),
            PassState::RetryAfter(when) if Instant::now() < *when => {
                anyhow::bail!("decision credential temporarily unavailable");
            }
            _ => {}
        }
        let entry = entry.clone();
        let started = Instant::now();
        let resolved = tokio::task::spawn_blocking(move || {
            agentix_secrets::decrypt(&entry, Duration::from_secs(2))
        })
        .await?;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            ok = resolved.is_ok(),
            "Decision pass lookup"
        );
        match resolved {
            Ok(key) => {
                *pass = PassState::Ready(key.clone());
                Ok(key)
            }
            Err(error) => {
                *pass = PassState::RetryAfter(Instant::now() + Duration::from_secs(5));
                Err(error)
            }
        }
    }

    pub(super) async fn evaluate(&self, request: Evaluation) -> Result<Value> {
        ensure!(
            request.protocol == self.protocol && request.model == self.model,
            "Taskix Decision configuration differs from the plugin"
        );
        let body = serde_json::to_vec(&request.body)?;
        ensure!(
            request.body.is_object() && body.len() <= BODY_LIMIT,
            "invalid decision payload size"
        );
        let _permit = self
            .requests
            .try_acquire()
            .context("Taskix Decisions is busy")?;
        let key = self.key().await?;
        let outgoing = self
            .client
            .post(self.endpoint.clone())
            .header("Content-Type", "application/json")
            .body(body);
        let outgoing = if self.protocol == "gemini" {
            let mut header = reqwest::header::HeaderValue::from_str(&key)?;
            header.set_sensitive(true);
            outgoing.header("x-goog-api-key", header)
        } else {
            outgoing.bearer_auth(key)
        };
        let mut reply = outgoing
            .send()
            .await
            .map_err(|_| anyhow!("decision provider unavailable"))?;
        ensure!(
            reply.status().is_success(),
            "decision provider returned {}",
            reply.status()
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = reply
            .chunk()
            .await
            .map_err(|_| anyhow!("decision provider response unavailable"))?
        {
            ensure!(
                bytes.len() + chunk.len() <= REPLY_LIMIT,
                "decision provider response too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid decision provider response"))
    }
}
