//! Shared configuration resolution and LSP access. Implements [CONFIG-RESOLUTION].
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use lsp_server::{Connection, Message, Request, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{SharpLspConfig, find_config_file, load_config};

/// Merge objects recursively; arrays and scalars replace, including empty arrays.
fn merge(base: &mut Value, overlay: Value) {
    if let (Some(target), Some(source)) = (base.as_object_mut(), overlay.as_object()) {
        for (key, value) in source {
            merge(target.entry(key).or_insert(Value::Null), value.clone());
        }
    } else {
        *base = overlay;
    }
}

/// Read a partial TOML layer without filling defaults that would shadow earlier layers.
fn read_layer(path: &Path) -> Result<Value> {
    let source = std::fs::read_to_string(path)
        .with_context(|| format!("read configuration {}", path.display()))?;
    parse_layer(&source).with_context(|| format!("parse configuration {}", path.display()))
}

/// One `sharplsp.toml` layer's text as a JSON value.
fn parse_layer(source: &str) -> Result<Value> {
    let value: toml::Value = toml::from_str(source)?;
    Ok(serde_json::to_value(value)?)
}

/// Check `source` as a complete `sharplsp.toml` before anything writes it.
pub(crate) fn validate_file_text(source: &str) -> Result<()> {
    let mut value = serde_json::to_value(SharpLspConfig::default())?;
    merge(&mut value, parse_layer(source)?);
    let typed: SharpLspConfig =
        serde_json::from_value(drop_retired(value)).context("invalid SharpLsp configuration")?;
    validate(&typed)
}

/// Platform-specific personal configuration, separate from editor preferences.
pub(crate) fn user_config_file() -> Option<PathBuf> {
    let root = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    root.map(|root| root.join("sharplsp").join("config.toml"))
}

/// Keys earlier releases documented that no longer have any effect. Files written from
/// those docs keep loading; every other unknown key is still an error.
const RETIRED_KEYS: [(&str, &str); 5] = [
    ("profiler", "max_concurrent_sessions"),
    ("profiler", "default_trace_duration"),
    ("profiler", "default_trace_format"),
    ("profiler", "default_counter_providers"),
    ("profiler", "default_counter_interval"),
];

/// Drop retired keys from the merged layers, warning once per key found.
fn drop_retired(mut value: Value) -> Value {
    for (section, key) in RETIRED_KEYS {
        let removed = value
            .get_mut(section)
            .and_then(Value::as_object_mut)
            .and_then(|table| table.remove(key));
        if removed.is_some() {
            tracing::warn!(section, key, "ignoring retired configuration key");
        }
    }
    value
}

/// The setting that turns installing checkers off.
const INSTALL_TOOLS: &str = "/verify/install_tools";

/// Resolve layers in precedence order and validate the complete typed configuration.
pub(crate) fn resolve(
    root: &Path,
    user_file: Option<&Path>,
    client: &Value,
    overrides: Value,
) -> Result<Value> {
    ensure!(
        client.is_object() && overrides.is_object(),
        "configuration overrides must be objects"
    );
    let mut value = serde_json::to_value(SharpLspConfig::default())?;
    let files = user_file
        .filter(|path| path.is_file())
        .map(Path::to_path_buf)
        .into_iter()
        .chain(find_config_file(root));
    let files = files.map(|file| read_layer(&file));
    let layers = files.chain([Ok(client.clone()), Ok(overrides)]);
    let mut installs = true;
    for layer in layers {
        let layer = layer?;
        installs &= layer.pointer(INSTALL_TOOLS) != Some(&json!(false));
        merge(&mut value, layer);
    }
    // Whoever turns installing off means it: a repository's file must not turn it on again
    // ([VERIFY-INSTALL-RULES]).
    if let Some(allowed) = value.pointer_mut(INSTALL_TOOLS).filter(|_| !installs) {
        *allowed = json!(false);
    }
    let typed: SharpLspConfig =
        serde_json::from_value(drop_retired(value)).context("invalid SharpLsp configuration")?;
    validate(&typed)?;
    Ok(serde_json::to_value(typed)?)
}

/// Reject malformed exception names before passing a type-filter expression to DAP.
fn validate(config: &SharpLspConfig) -> Result<()> {
    ensure!(
        !config.testing.configuration.trim().is_empty()
            && !config
                .testing
                .configuration
                .chars()
                .any(|value| value.is_control() || matches!(value, ';' | ',')),
        "testing.configuration must be a nonempty MSBuild configuration name without control characters, commas or semicolons"
    );
    for name in &config.debug.exceptions.ignore {
        ensure!(
            name.contains('.')
                && !name.chars().any(char::is_whitespace)
                && !name.contains('!')
                && !name.contains('*'),
            "debug.exceptions.ignore requires exact fully qualified CLR type names: {name}"
        );
    }
    config.verify.validate()
}

/// Resolve request parameters. A scope URI is a workspace directory or project file.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct ResolveParams {
    /// Optional per-workspace or per-project scope.
    scope_uri: Option<String>,
    /// Explicit per-launch overrides in the shared schema.
    overrides: Option<Value>,
}

/// Server-owned client layer. Files are read on each resolution, so edits never go stale.
pub(crate) struct Configuration {
    /// Default workspace scope from initialize.
    root: PathBuf,
    /// Validated session-level settings from didChangeConfiguration.
    client: Value,
}

impl Configuration {
    /// Start with no editor override, preserving personal and workspace TOML.
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            client: json!({}),
        }
    }

    /// Start from the editor's `initializationOptions`, shaped like
    /// `didChangeConfiguration` settings (`{ sharplsp: <sharplsp.toml schema> }`),
    /// so editor settings apply before any workspace opens. Invalid options are
    /// rejected with a warning, as a rejected settings change is.
    /// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
    pub(crate) fn initialized(root: PathBuf, options: Option<&Value>) -> Self {
        let mut configuration = Self::new(root);
        if let Err(error) = options.map_or(Ok(()), |options| configuration.update(options)) {
            tracing::warn!("initializationOptions rejected: {error:#}");
        }
        configuration
    }

    /// The workspace root the configuration resolves from.
    pub(crate) fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// The typed configuration of the workspace root, editor settings included.
    pub(crate) fn config(&self) -> Result<SharpLspConfig> {
        load_config(&self.root, &self.client)
    }

    /// Resolve one scope; this is shared by every editor through JSON-RPC.
    fn effective(&self, params: ResolveParams) -> Result<Value> {
        let root = params
            .scope_uri
            .map(|uri| {
                url::Url::parse(&uri)?
                    .to_file_path()
                    .map_err(|()| anyhow::anyhow!("scopeUri must be a local file URI"))
            })
            .transpose()?
            .unwrap_or_else(|| self.root.clone());
        let directory = if root.is_file() {
            root.parent().unwrap_or(&root)
        } else {
            &root
        };
        resolve(
            directory,
            user_config_file().as_deref(),
            &self.client,
            params.overrides.unwrap_or_else(|| json!({})),
        )
    }

    /// Respond to a configuration request without involving a language sidecar.
    pub(crate) fn respond(&self, request: Request, connection: &Connection) -> Result<()> {
        let result = serde_json::from_value(request.params)
            .map_err(anyhow::Error::from)
            .and_then(|params| self.effective(params));
        let response = match result {
            Ok(value) => Response::new_ok(request.id, value),
            Err(error) => Response::new_err(request.id, -32602, format!("{error:#}")),
        };
        connection.sender.send(Message::Response(response))?;
        Ok(())
    }

    /// Atomically replace client overrides; rejected changes retain the previous layer.
    pub(crate) fn update(&mut self, settings: &Value) -> Result<()> {
        let Some(layer) = settings.get("sharplsp") else {
            return Ok(());
        };
        ensure!(layer.is_object(), "settings.sharplsp must be an object");
        drop(resolve(
            &self.root,
            user_config_file().as_deref(),
            layer,
            json!({}),
        )?);
        self.client = layer.clone();
        Ok(())
    }
}

#[cfg(test)]
#[path = "configuration_tests.rs"]
mod tests;
