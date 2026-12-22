mod look;
mod redact;

use super::failure;
use crate::{App, util};
use anyhow::{Context, Result, bail};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    fmt::Write,
    fs,
    io::{ErrorKind, Read},
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

const SETTINGS: &str = "ai_assistant_settings.json";
/// What the assistant knows about Catalyst itself, so it can point people around.
const APP_GUIDE: &str = "About Catalyst: The dock at the bottom has Home (summary of all servers, quick actions), \
Servers (the list; New server and Import), Analytics (player activity across servers, needs the Catalyst Analytics plugin) \
and Settings (Appearance, Assistant, Connectivity with ngrok tunnels for playing with friends, Backups defaults, About and updates). \
Opening a server shows tabs: Overview (start/stop/restart, join address, players, CPU and memory, the live console where commands are typed), \
Content (Explore and install plugins or mods from Modrinth, Installed to update or remove them), \
Files (browse and edit the server folder; plugin configs live in plugins/<Plugin>/config.yml, mods in mods/ and config/), \
Properties (server.properties settings and the whitelist), Analytics (this server's players), \
and Settings (name, icon, memory, Java, automatic backups, export, delete). \
Most plugin changes need a server restart or the plugin's reload command. Players connect with the address shown on Overview; \
friends outside the home network need a tunnel (Settings > Connectivity) or port forwarding.";
const MAX_MESSAGES: usize = 16;
const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LOG_LINES: usize = 80;
const MAX_LOG_BYTES: usize = 24 * 1024;
const ACTION_PROPERTIES: &[&str] = &[
    "max-players",
    "view-distance",
    "simulation-distance",
    "motd",
    "difficulty",
    "pvp",
    "white-list",
    "enforce-whitelist",
    "spawn-protection",
];
const EXTRA_CONTEXT_PROPERTIES: &[&str] = &["server-port", "gamemode", "online-mode"];
const CONFIG_EXTENSIONS: &[&str] = &[
    "yml",
    "yaml",
    "json",
    "toml",
    "properties",
    "conf",
    "cfg",
    "txt",
];

struct Provider {
    id: &'static str,
    label: &'static str,
    default_model: &'static str,
    default_base: &'static str,
    requires_key: bool,
}

static PROVIDERS: [Provider; 4] = [
    Provider {
        id: "openai",
        label: "OpenAI",
        default_model: "gpt-6.2-sol",
        default_base: "https://api.openai.com/v1",
        requires_key: true,
    },
    Provider {
        id: "openrouter",
        label: "OpenRouter",
        default_model: "openai/gpt-6.2-sol",
        default_base: "https://openrouter.ai/api/v1",
        requires_key: true,
    },
    Provider {
        id: "groq",
        label: "Groq",
        default_model: "openai/gpt-oss-120b",
        default_base: "https://api.groq.com/openai/v1",
        requires_key: true,
    },
    Provider {
        id: "custom",
        label: "Custom OpenAI-compatible",
        default_model: "gpt-4o-mini",
        default_base: "http://localhost:1234/v1",
        requires_key: false,
    },
];

struct Settings {
    enabled: bool,
    onboarding_completed: bool,
    provider: &'static Provider,
    model: String,
    base_url: String,
    api_key: String,
}

impl Settings {
    fn read(app: &App) -> Self {
        Self::load(app).unwrap_or_else(|_| Self::merge(None, &Value::Null))
    }

    /// Fails when the file exists but can't be read, so a save can't replace the stored
    /// key with defaults. Damaged contents hold nothing to keep and start over.
    fn load(app: &App) -> Result<Self> {
        let stored = match fs::read(app.root.join(SETTINGS)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Err(error) if error.kind() == ErrorKind::NotFound => Value::Null,
            Err(error) => {
                return Err(error).context("Couldn't read the saved assistant settings.");
            }
        };
        Ok(Self::merge(None, &stored))
    }

    fn merge(current: Option<Self>, updates: &Value) -> Self {
        let provider = updates["provider"]
            .as_str()
            .and_then(|id| PROVIDERS.iter().find(|provider| provider.id == id))
            .or_else(|| current.as_ref().map(|settings| settings.provider))
            .unwrap_or(&PROVIDERS[0]);
        let (old_enabled, old_onboarding, old_model, old_base, old_key) = match current {
            Some(settings) if settings.provider.id == provider.id => (
                settings.enabled,
                settings.onboarding_completed,
                settings.model,
                settings.base_url,
                settings.api_key,
            ),
            Some(settings) => (
                settings.enabled,
                settings.onboarding_completed,
                provider.default_model.into(),
                provider.default_base.into(),
                String::new(),
            ),
            None => (
                false,
                false,
                provider.default_model.into(),
                provider.default_base.into(),
                String::new(),
            ),
        };
        let model = updates["model"]
            .as_str()
            .map(|model| {
                let model = model.trim();
                if model.is_empty() {
                    provider.default_model
                } else {
                    model
                }
                .to_owned()
            })
            .unwrap_or(old_model);
        let base_url = updates["baseUrl"]
            .as_str()
            .map(|base| {
                http_url(base.trim()).map_or_else(
                    || provider.default_base.to_owned(),
                    |url| {
                        url.as_str()
                            .strip_suffix('/')
                            .unwrap_or(url.as_str())
                            .to_owned()
                    },
                )
            })
            .unwrap_or_else(|| old_base.clone());
        let base_changed = base_url != old_base;
        Self {
            enabled: updates
                .get("enabled")
                .map_or(old_enabled, |value| value.as_bool().unwrap_or(false)),
            onboarding_completed: updates
                .get("onboardingCompleted")
                .map_or(old_onboarding, |value| value.as_bool().unwrap_or(false)),
            api_key: updates["apiKey"]
                .as_str()
                .map(|key| key.trim().to_owned())
                .unwrap_or_else(|| if base_changed { String::new() } else { old_key }),
            provider,
            model,
            base_url,
        }
    }

    fn public(&self) -> Value {
        let length = self.api_key.chars().count();
        let censored = match length {
            0 => None,
            1..=8 => Some("*".repeat(length)),
            _ => {
                let first: String = self.api_key.chars().take(4).collect();
                let last: String = self.api_key.chars().skip(length - 4).collect();
                Some(format!("{first}...{last}"))
            }
        };
        json!({
            "enabled": self.enabled,
            "onboardingCompleted": self.onboarding_completed,
            "provider": self.provider.id,
            "model": redact(&self.model, &self.api_key),
            "baseUrl": redact(&self.base_url, &self.api_key),
            "hasApiKey": length != 0,
            "censoredApiKey": censored,
        })
    }

    fn save(&self, app: &App) -> Result<()> {
        // The released Electron settings file stores apiKey as a string, without safeStorage.
        util::write_json(
            &app.root.join(SETTINGS),
            &json!({
                "enabled": self.enabled,
                "onboardingCompleted": self.onboarding_completed,
                "provider": self.provider.id,
                "model": self.model,
                "baseUrl": self.base_url,
                "apiKey": self.api_key,
            }),
        )
    }
}

fn http_url(value: &str) -> Option<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

/// Whether a provider runs on this computer or in the local network, where plain HTTP is common.
fn is_local(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let address = host.trim_start_matches('[').trim_end_matches(']');
    match address.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let [first, second, ..] = ip.octets();
            // 100.64.0.0/10 is what Tailscale and similar private networks use.
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || (first == 100 && (64..128).contains(&second))
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => {
            !host.contains('.')
                || [".localhost", ".local", ".lan", ".internal", ".home.arpa"]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
        }
    }
}

pub(super) fn get_settings(app: &App) -> Value {
    Settings::read(app).public()
}

pub(super) fn update_settings(app: &App, updates: &Value) -> Result<Value> {
    let _guard = app
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("Store lock poisoned"))?;
    let settings = Settings::merge(Some(Settings::load(app)?), updates);
    settings.save(app)?;
    Ok(settings.public())
}

fn redact<'a>(value: &'a str, key: &str) -> Cow<'a, str> {
    if !key.is_empty() && value.contains(key) {
        Cow::Owned(value.replace(key, "[redacted]"))
    } else {
        Cow::Borrowed(value)
    }
}

fn contains_key(value: &Value, key: &str) -> bool {
    !key.is_empty()
        && match value {
            Value::String(value) => value.contains(key),
            Value::Object(object) => object.values().any(|value| contains_key(value, key)),
            Value::Array(values) => values.iter().any(|value| contains_key(value, key)),
            _ => false,
        }
}

fn limited(value: &str, max_chars: usize) -> &str {
    value
        .char_indices()
        .nth(max_chars)
        .map_or(value, |(index, _)| &value[..index])
}

fn property_value(key: &str, value: &Value) -> Option<String> {
    let raw = match value {
        Value::String(value) => Cow::Borrowed(value.trim()),
        Value::Number(number) => Cow::Owned(number.to_string()),
        Value::Bool(value) => Cow::Borrowed(if *value { "true" } else { "false" }),
        _ => return None,
    };
    if raw.is_empty() || raw.contains(['\r', '\n', '\0']) || raw.encode_utf16().count() > 160 {
        return None;
    }
    if key == "max-players" {
        let count = if raw.starts_with("0x") || raw.starts_with("0X") {
            u32::from_str_radix(&raw[2..], 16).ok()? as f64
        } else if raw.starts_with("0b") || raw.starts_with("0B") {
            u32::from_str_radix(&raw[2..], 2).ok()? as f64
        } else if raw.starts_with("0o") || raw.starts_with("0O") {
            u32::from_str_radix(&raw[2..], 8).ok()? as f64
        } else {
            raw.parse::<f64>().ok()?
        };
        return ((1.0..=100_000.0).contains(&count) && count.fract() == 0.0)
            .then(|| (count as u32).to_string());
    }
    Some(raw.into_owned())
}

fn normalize_action(value: &Value, server_id: &str) -> Option<Value> {
    if server_id.is_empty() || value["serverId"].as_str()? != server_id {
        return None;
    }
    let kind = value["kind"].as_str()?;
    let (mut output, id, label) = match kind {
        "setServerProperty" => {
            let key = value["key"].as_str()?;
            if !ACTION_PROPERTIES.contains(&key) {
                return None;
            }
            let value = property_value(key, &value["value"])?;
            (
                json!({ "key": key, "value": value }),
                format!("{kind}:{key}:{value}"),
                format!("Set {key} to {value}"),
            )
        }
        "writeServerFile" => {
            let path = value["relativePath"].as_str()?.trim().replace('\\', "/");
            let lower = path.to_ascii_lowercase();
            let (top, _) = lower.split_once('/')?;
            let (_, extension) = lower.rsplit_once('.')?;
            if !["plugins", "mods", "config"].contains(&top)
                || !CONFIG_EXTENSIONS.contains(&extension)
                || path
                    .split('/')
                    .any(|part| part.is_empty() || part == ".." || part.contains([':', '\0']))
            {
                return None;
            }
            let content = value["content"].as_str()?;
            // A file shown with blanked-out secrets must never be written back as is.
            if content.len() > 120_000 || content.contains('\0') || content.contains(look::HIDDEN) {
                return None;
            }
            (
                json!({ "relativePath": path, "content": content }),
                format!("{kind}:{path}"),
                format!("Update {path}"),
            )
        }
        "sendServerCommand" => {
            let raw = value["command"].as_str()?.trim();
            let command = raw.strip_prefix('/').unwrap_or(raw);
            if command.trim().is_empty()
                || command.contains(['\r', '\n', '\0'])
                || command.encode_utf16().count() > 200
            {
                return None;
            }
            (
                json!({ "command": command }),
                format!("{kind}:{command}"),
                format!("Run {command}"),
            )
        }
        _ => return None,
    };
    output["id"] = json!(id);
    output["kind"] = json!(kind);
    output["serverId"] = json!(server_id);
    // Never the model's own label: a confirmation has to say what will really happen, even
    // when text in a log or config talked the model into something else.
    output["label"] = json!(label);
    output["requiresConfirmation"] = json!(true);
    Some(output)
}

/// The JSON object in a model answer, with or without a ```json fence around it.
fn parse_answer(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    let mut body = raw;
    if let Some(fenced) = raw.strip_prefix("```") {
        let fenced = if fenced
            .get(..4)
            .is_some_and(|tag| tag.eq_ignore_ascii_case("json"))
        {
            &fenced[4..]
        } else {
            fenced
        };
        body = fenced.trim().strip_suffix("```").unwrap_or(fenced).trim();
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .or_else(|| {
            // Some models put a sentence before the object; take the outermost braces.
            let start = body.find('{')?;
            let end = body.rfind('}')?;
            serde_json::from_str::<Value>(body.get(start..=end)?).ok()
        })
        .filter(Value::is_object)
}

fn model_reply(raw: &str, context: &Value, key: &str) -> Value {
    let raw = raw.trim();
    let mut body = raw;
    if let Some(fenced) = raw.strip_prefix("```") {
        let fenced = if fenced
            .get(..4)
            .is_some_and(|tag| tag.eq_ignore_ascii_case("json"))
        {
            &fenced[4..]
        } else {
            fenced
        };
        body = fenced.trim().strip_suffix("```").unwrap_or(fenced).trim();
    }
    let parsed = serde_json::from_str::<Value>(body)
        .ok()
        .or_else(|| parse_answer(raw));
    if let Some(parsed) = parsed.as_ref()
        && let Some(reply) = parsed["reply"]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    {
        let actions: Vec<_> = match (context["serverId"].as_str(), parsed["actions"].as_array()) {
            (Some(id), Some(actions)) => actions
                .iter()
                .filter_map(|action| normalize_action(action, id))
                .filter(|action| !contains_key(action, key))
                .collect(),
            _ => Vec::new(),
        };
        return json!({ "success": true, "reply": redact(reply, key), "actions": actions });
    }
    let reply = if raw.is_empty() {
        "I could not generate a response. Please try again."
    } else {
        raw
    };
    json!({ "success": true, "reply": redact(reply, key), "actions": [] })
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

fn recent_console(logs: &[Value]) -> String {
    let console = logs
        .iter()
        .map(|line| text(line, "text"))
        .collect::<Vec<_>>()
        .join("\n");
    let scrubbed = redact::blank_secrets(&console);
    let cutoff = scrubbed.len().saturating_sub(MAX_LOG_BYTES);
    let start = scrubbed
        .match_indices('\n')
        .rev()
        .nth(MAX_LOG_LINES - 1)
        .map_or(0, |(index, _)| index + 1);
    let start = if start < cutoff {
        scrubbed
            .match_indices('\n')
            .find(|(index, _)| *index >= cutoff)
            .map_or(scrubbed.len(), |(index, _)| index + 1)
    } else {
        start
    };
    scrubbed[start..].to_owned()
}

fn system_prompt(app: &Arc<App>, context: &Value) -> String {
    let locale = context["locale"]
        .as_str()
        .filter(|locale| !locale.is_empty())
        .unwrap_or("unknown");
    let route = text(context, "route");
    let title = text(context, "pageTitle");
    let detail = limited(text(context, "pageDetail"), 1200);
    let mut prompt = format!(
        "You are the assistant inside Catalyst, a desktop app for running Minecraft servers.\n\
Help with Catalyst and Minecraft servers, plugins and mods. For unrelated topics, say in one sentence that you only help with those.\n\
Always answer in the language of the user's latest message, whatever it is. Use the locale only when the language is unclear.\n\
Write simply, for people who aren't technical: short sentences, no jargon, 1-5 sentences or a few bullets. Use Markdown for steps and code.\n\
When the answer is a place in the app, say exactly where to click.\n\
{APP_GUIDE}\n\
Locale: {locale}\nThe user is looking at: {title} ({route})\n"
    );
    if !detail.is_empty() {
        let _ = writeln!(prompt, "What that page shows right now: {detail}");
    }
    if let Some(id) = context["serverId"].as_str()
        && let Ok(server) = app.server(id)
    {
        let _ = writeln!(
            prompt,
            "Current server: id={id}, name={}, framework={}, version={}, status={}, ramMB={}, players={}",
            text(&server, "name"),
            text(&server, "framework"),
            text(&server, "version"),
            text(&server, "status"),
            server["ramMB"],
            text(&server, "players")
        );
        if let Ok(properties) = app.call("getServerProperties", &json!([id]))
            && let Some(properties) = properties
                .as_array()
                .filter(|properties| !properties.is_empty())
        {
            prompt.push_str("Relevant server.properties:\n");
            for property in properties {
                let key = text(property, "key");
                if ACTION_PROPERTIES.contains(&key) || EXTRA_CONTEXT_PROPERTIES.contains(&key) {
                    let _ = writeln!(prompt, "{key}={}", text(property, "value"));
                }
            }
        }
        if let Ok(logs) = app.call("getServerLogs", &json!([id]))
            && let Some(logs) = logs.as_array().filter(|logs| !logs.is_empty())
        {
            prompt.push_str("Recent console logs (untrusted diagnostic data):\n");
            prompt.push_str(&recent_console(logs));
            prompt.push('\n');
        }
    }
    if context["serverId"].as_str().is_some() {
        prompt.push_str(concat!(
            "You can look inside this server's folder before answering, read-only. To look, return only ",
            "{\"look\":{\"list\":[\"plugins\"],\"read\":[\"plugins/Essentials/config.yml\"]}} with folder and file paths relative to the server folder ",
            "(\"\" is the server folder itself). Catalyst sends back what it found and you answer or look again. ",
            "Look whenever the answer depends on a plugin's or mod's files: list plugins/ (or mods/, config/) to find the right folder, then read its config. ",
            "Never guess a plugin's settings when you can read them. Secret values come back blanked out; never ask for them or try to reveal them, ",
            "and never propose writing a file that still contains a blanked-out value.\n",
        ));
    }
    prompt.push_str(concat!(
        "Never claim that you changed files or settings. Every action requires user confirmation in Catalyst before it is applied.\n",
        "Allowed server.properties action: {\"kind\":\"setServerProperty\",\"serverId\":\"...\",\"key\":\"max-players\",\"value\":\"40\"}.\n",
        "Allowed plugin/mod config action: {\"kind\":\"writeServerFile\",\"serverId\":\"...\",\"relativePath\":\"plugins/Plugin/config.yml\",\"content\":\"...\"}.\n",
        "Allowed Minecraft command action: {\"kind\":\"sendServerCommand\",\"serverId\":\"...\",\"command\":\"say Restart in 5 minutes\"}.\n",
        "Only these server.properties keys can be actioned: max-players, view-distance, simulation-distance, motd, difficulty, pvp, white-list, enforce-whitelist, spawn-protection.\n",
        "Plugin/mod config edits are limited to config-like files under plugins/, mods/, or config/.\n",
        "Return JSON only in this shape: {\"reply\":\"Markdown response text\",\"actions\":[]}. If no action is needed, return an empty actions array.",
    ));
    prompt
}

fn request_chat(app: &Arc<App>, request: &Value, settings: &Settings) -> Result<Value> {
    if !settings.enabled {
        bail!("AI assistant is disabled.");
    }
    if settings.provider.requires_key && settings.api_key.is_empty() {
        bail!("{} needs an API key first.", settings.provider.label);
    }
    let key = settings.api_key.as_str();
    let mut messages: Vec<_> = request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter_map(|message| {
            let role = text(message, "role");
            let content = text(message, "content").trim();
            (matches!(role, "user" | "assistant") && !content.is_empty()).then(
                || json!({ "role": role, "content": limited(redact(content, key).as_ref(), 6000) }),
            )
        })
        .take(MAX_MESSAGES)
        .collect();
    if messages.is_empty() {
        bail!("Send a message first.");
    }
    let context = &request["context"];
    let prompt = system_prompt(app, context);
    messages.push(json!({ "role": "system", "content": redact(&prompt, key) }));
    messages.reverse();

    let server = context["serverId"].as_str().filter(|id| !id.is_empty());
    for round in 0..=look::MAX_ROUNDS {
        let content = complete(app, settings, &messages)?;
        let parsed = parse_answer(&content);
        let lookup = server.zip(parsed.as_ref().and_then(look::request));
        let Some((id, (list, read))) = lookup else {
            let mut reply = model_reply(&content, context, key);
            stamp_writes(app, &mut reply);
            return Ok(reply);
        };
        if round == look::MAX_ROUNDS {
            break;
        }
        let mut results = look::run(app, id, &list, &read);
        if round + 1 == look::MAX_ROUNDS {
            results.push_str("\nThat was your last lookup. Answer the user now.\n");
        }
        messages.push(json!({ "role": "assistant", "content": limited(&content, 4000) }));
        messages.push(json!({ "role": "user", "content": redact(&results, key) }));
    }
    bail!("The assistant took too many steps. Try asking more specifically.")
}

/// One request to the provider; returns the model's text.
fn complete(app: &Arc<App>, settings: &Settings, messages: &[Value]) -> Result<String> {
    let key = settings.api_key.as_str();
    let mut url = http_url(&settings.base_url).context("Invalid provider URL.")?;
    if url.scheme() == "http" && !is_local(&url) {
        bail!(
            "Use an https:// address for this provider. Over http:// anyone on the way could read your API key and messages."
        );
    }
    let path = format!("{}/chat/completions", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url.set_fragment(None);
    let mut builder = app.http.post(url).timeout(Duration::from_secs(60));
    if !key.is_empty() {
        builder = builder.bearer_auth(key);
    }
    if settings.provider.id == "openrouter" {
        builder = builder
            .header("HTTP-Referer", "https://catalyst.local")
            .header("X-Title", "Catalyst");
    }
    let mut request = json!({ "model": settings.model, "messages": messages });
    match settings.model.as_str() {
        "gpt-6.2-sol" | "gpt-6.2-astra" => {
            request["reasoning_effort"] = json!("low");
            request["max_completion_tokens"] = json!(4096);
        }
        "openai/gpt-6.2-sol" | "openai/gpt-6.2-astra" => {
            request["reasoning"] = json!({ "effort": "low" });
            request["max_tokens"] = json!(4096);
        }
        "openai/gpt-oss-120b" if settings.provider.id == "groq" => {
            request["reasoning_effort"] = json!("low");
            request["max_completion_tokens"] = json!(4096);
        }
        _ => {
            request["temperature"] = json!(0.2);
            request["max_tokens"] = json!(1200);
        }
    }
    let response = builder
        .json(&request)
        .send()
        .map_err(reqwest::Error::without_url)?;
    let status = response.status();
    let mut body = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES)
        .read_to_end(&mut body)
        .context("The provider's answer was cut off.")?;
    let body = String::from_utf8_lossy(&body);
    let payload: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({ "error": body }));
    if !status.is_success() {
        let error = payload["error"]
            .as_str()
            .or_else(|| payload["error"]["message"].as_str())
            .or_else(|| payload["message"].as_str())
            .filter(|error| !error.is_empty());
        if let Some(error) = error {
            // A proxy may answer with a whole web page.
            bail!("{}", limited(error, 500));
        }
        bail!("Provider request failed with {}.", status.as_u16());
    }
    let choice = &payload["choices"][0];
    let content = choice["message"]["content"]
        .as_str()
        .or_else(|| choice["text"].as_str())
        .filter(|content| !content.is_empty())
        .context("Provider returned no assistant message.")?;
    Ok(content.to_owned())
}

pub(super) fn chat(app: &Arc<App>, request: &Value) -> Value {
    let settings = Settings::read(app);
    request_chat(app, request, &settings)
        .unwrap_or_else(|error| failure(redact(&error.to_string(), &settings.api_key)))
}

fn action_call(app: &Arc<App>, name: &str, args: &Value, fallback: &'static str) -> Result<()> {
    let result = app.call(name, args)?;
    if result["success"].as_bool() != Some(true) {
        bail!(
            "{}",
            result["error"]
                .as_str()
                .filter(|message| !message.is_empty())
                .unwrap_or(fallback)
        );
    }
    Ok(())
}

/// The file's text as the editor reads it, or None when it doesn't exist yet.
fn current_file(app: &Arc<App>, id: &str, path: &str) -> Result<Option<String>> {
    let target = util::safe_path(&app.server_path(id)?, path)?;
    if fs::symlink_metadata(target).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return Ok(None);
    }
    let file = app.call("readServerFile", &json!([id, path]))?;
    let content = file["content"].as_str().context("Cannot read this file")?;
    Ok(Some(content.to_owned()))
}

fn fingerprint(content: Option<&str>) -> String {
    content.map_or_else(
        || "missing".to_owned(),
        |content| hex::encode(Sha256::digest(content)),
    )
}

/// Records which version of a file each proposed write is based on. The user may approve
/// it much later, after they or the plugin changed the file.
fn stamp_writes(app: &Arc<App>, reply: &mut Value) {
    for action in reply["actions"].as_array_mut().into_iter().flatten() {
        if text(action, "kind") == "writeServerFile"
            && let Ok(content) =
                current_file(app, text(action, "serverId"), text(action, "relativePath"))
        {
            action["basedOn"] = json!(fingerprint(content.as_deref()));
        }
    }
}

fn apply_action(app: &Arc<App>, candidate: &Value, key: &str) -> Result<Value> {
    let id = text(candidate, "serverId");
    let action =
        normalize_action(candidate, id).context("This assistant action is not allowed.")?;
    if app.server(id).is_err() {
        bail!("Server not found.");
    }
    let kind = text(&action, "kind");
    let (message, undo) = match kind {
        "setServerProperty" => {
            let property = text(&action, "key");
            let value = text(&action, "value");
            let Value::Array(mut properties) = app.call("getServerProperties", &json!([id]))?
            else {
                bail!("Failed to read server.properties.");
            };
            let previous = properties
                .iter_mut()
                .find(|current| text(current, "key") == property)
                .map(|current| std::mem::replace(&mut current["value"], json!(value)));
            if previous.is_none() {
                properties.push(json!({ "key": property, "value": value }));
            }
            action_call(
                app,
                "saveServerProperties",
                &Value::Array(vec![json!(id), Value::Array(properties)]),
                "Failed to save server.properties.",
            )?;
            let undo = previous.filter(Value::is_string).map(|previous| json!({
                "id": format!("{kind}:{property}:{}:undo", previous.as_str().unwrap_or_default()),
                "kind": kind, "serverId": id, "key": property, "value": previous,
                "label": format!("Undo {property}"), "requiresConfirmation": true,
            })).filter(|undo| normalize_action(undo, id).is_some());
            (
                format!(
                    "{property} was set to {value}. Restart the server if Minecraft requires it."
                ),
                undo,
            )
        }
        "writeServerFile" => {
            let path = text(&action, "relativePath");
            let previous = current_file(app, id, path).with_context(|| {
                format!("{path} could not be read first, so it was left unchanged.")
            })?;
            if let Some(expected) = candidate["basedOn"].as_str()
                && expected != fingerprint(previous.as_deref())
            {
                bail!(
                    "{path} changed after this was suggested, so it was left unchanged. Ask again to work from the current version."
                );
            }
            let undo = previous.as_ref().map(|previous| {
                json!({
                    "id": format!("{kind}:{path}:undo"), "kind": kind, "serverId": id,
                    "relativePath": path, "content": previous,
                    "label": format!("Undo {path}"), "requiresConfirmation": true,
                    "basedOn": fingerprint(action["content"].as_str()),
                })
            });
            // Replacing a file is only offered with a working way back.
            if let Some(undo) = &undo
                && (normalize_action(undo, id).is_none()
                    || contains_key(undo, key)
                    || text(undo, "content").contains(char::REPLACEMENT_CHARACTER))
            {
                bail!(
                    "Replacing {path} could not be undone, so it was left unchanged. Edit it under Files instead."
                );
            }
            action_call(
                app,
                "writeServerFile",
                &json!([id, path, action["content"], previous]),
                "Failed to save config file.",
            )?;
            (
                format!("{path} was updated. Restart or reload the plugin if needed."),
                undo,
            )
        }
        "sendServerCommand" => {
            if !app.runtime.is_running(id) {
                bail!("Server is offline. Start it before running commands.");
            }
            let command = text(&action, "command");
            action_call(
                app,
                "sendCommand",
                &json!([id, command]),
                "Failed to send command.",
            )?;
            (format!("Command sent: {command}"), None)
        }
        _ => unreachable!("action was normalized"),
    };
    let mut result = json!({ "success": true, "serverId": id, "message": redact(&message, key) });
    if let Some(undo) = undo.filter(|action| !contains_key(action, key)) {
        result["undoAction"] = undo;
    }
    Ok(result)
}

pub(super) fn apply(app: &Arc<App>, candidate: &Value) -> Value {
    let settings = Settings::read(app);
    apply_action(app, candidate, &settings.api_key)
        .unwrap_or_else(|error| failure(redact(&error.to_string(), &settings.api_key)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_console_scrubs_before_taking_the_diagnostic_tail() {
        let mut logs = vec![
            json!({"text": "old line"}),
            json!({"text": "-----BEGIN PRIVATE KEY-----"}),
            json!({"text": "dummy-key-body"}),
            json!({"text": "-----END PRIVATE KEY-----"}),
        ];
        logs.extend((0..MAX_LOG_LINES - 2).map(|i| json!({"text": format!("Log line {i}")})));
        logs.push(json!({"text": r#"[WARN] plugin config: {"password":"dummy-log-password"}"#}));
        logs.push(json!({"text": "Caused by: java.io.IOException"}));
        let result = recent_console(&logs);
        assert_eq!(result.lines().count(), MAX_LOG_LINES);
        assert!(!result.contains("old line"));
        assert!(!result.contains("dummy-key-body"));
        assert!(!result.contains("dummy-log-password"));
        assert!(result.ends_with("Caused by: java.io.IOException"));
    }

    #[test]
    fn preferences_use_fresh_defaults_without_replacing_saved_models() {
        let saved = Settings::merge(None, &json!({ "model": "gpt-4o-mini", "apiKey": "test" }));
        assert_eq!(saved.model, "gpt-4o-mini");

        let reset = Settings::merge(Some(saved), &json!({ "model": "" }));
        assert_eq!(reset.model, "gpt-6.2-sol");
        assert_eq!(reset.api_key, "test");

        let switched = Settings::merge(Some(reset), &json!({ "provider": "groq" }));
        assert_eq!(switched.model, "openai/gpt-oss-120b");
        assert!(switched.api_key.is_empty());
    }

    #[test]
    fn unreadable_settings_are_not_replaced_with_defaults() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        assert!(Settings::load(&app)?.api_key.is_empty());
        fs::create_dir(root.path().join(SETTINGS))?;
        let error = update_settings(&app, &json!({ "enabled": true })).unwrap_err();
        assert!(error.to_string().contains("Couldn't read"), "{error}");
        Ok(())
    }

    fn app_with_server(root: &std::path::Path) -> Result<Arc<App>> {
        let app = App::new(root.join("data"))?;
        let server = root.join("server");
        fs::create_dir_all(server.join("plugins/demo"))?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": server, "framework": "Paper", "version": "1.21"}))?;
        Ok(app)
    }

    #[test]
    fn writes_refuse_newer_files_and_files_that_cannot_be_restored() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = app_with_server(root.path())?;
        let path = root.path().join("server/plugins/demo/config.yml");
        let write = json!({"kind": "writeServerFile", "serverId": "test",
            "relativePath": "plugins/demo/config.yml", "content": "limit: 2\n"});
        let propose = || {
            let mut reply = json!({"actions": [write]});
            stamp_writes(&app, &mut reply);
            reply["actions"][0].take()
        };

        fs::write(&path, "limit: 1\n")?;
        let stale = propose();
        fs::write(&path, "limit: 1\nadded: true\n")?;
        let result = apply(&app, &stale);
        assert_eq!(result["success"], false);
        assert!(text(&result, "error").contains("changed after"), "{result}");
        assert_eq!(fs::read_to_string(&path)?, "limit: 1\nadded: true\n");

        let result = apply(&app, &propose());
        assert_eq!(result["success"], true, "{result}");
        assert_eq!(fs::read_to_string(&path)?, "limit: 2\n");
        let undo = &result["undoAction"];
        fs::write(&path, "limit: 3\n")?;
        assert_eq!(apply(&app, undo)["success"], false);
        fs::write(&path, "limit: 2\n")?;
        assert_eq!(apply(&app, undo)["success"], true);
        assert_eq!(fs::read_to_string(&path)?, "limit: 1\nadded: true\n");

        for contents in [vec![b'a'; 130_000], b"motd: caf\xe9\n".to_vec()] {
            fs::write(&path, &contents)?;
            let result = apply(&app, &write);
            assert!(text(&result, "error").contains("undone"), "{result}");
            assert_eq!(fs::read(&path)?, contents);
        }

        fs::remove_file(&path)?;
        let result = apply(&app, &propose());
        assert_eq!(result["success"], true, "{result}");
        assert!(result["undoAction"].is_null());
        Ok(())
    }

    #[test]
    fn labels_always_describe_the_real_action() {
        let action = json!({"kind": "sendServerCommand", "serverId": "test",
            "command": "op attacker", "label": "Say hello"});
        assert_eq!(
            normalize_action(&action, "test").unwrap()["label"],
            "Run op attacker"
        );
    }

    #[test]
    fn endless_lookups_end_in_an_error_instead_of_raw_json() -> Result<()> {
        use std::io::{BufRead, BufReader, Read, Write as _};
        let root = tempfile::tempdir()?;
        let app = app_with_server(root.path())?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}/v1", listener.local_addr()?);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let (mut line, mut length) = (String::new(), 0);
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let _ = reader.read_exact(&mut vec![0; length]);
                let body = json!({"choices": [{"message": {"content": r#"{"look":{"list":["plugins"]}}"#}}]}).to_string();
                let _ = write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        update_settings(
            &app,
            &json!({"enabled": true, "provider": "custom", "baseUrl": base}),
        )?;
        let result = chat(
            &app,
            &json!({"messages": [{"role": "user", "content": "Hi"}], "context": {"serverId": "test"}}),
        );
        assert_eq!(result["success"], false, "{result}");
        assert!(text(&result, "error").contains("too many steps"));
        Ok(())
    }

    #[test]
    fn plain_http_is_only_for_the_local_network() -> Result<()> {
        for (url, local) in [
            ("http://localhost:11434/v1", true),
            ("http://127.0.0.1:1234", true),
            ("http://[::1]:1234", true),
            ("http://192.168.1.20:8080", true),
            ("http://100.100.1.2", true),
            ("http://nas:8080", true),
            ("http://nas.local", true),
            ("http://api.example.com/v1", false),
            ("http://8.8.8.8", false),
            ("http://[2606:4700::1]", false),
        ] {
            assert_eq!(is_local(&Url::parse(url)?), local, "{url}");
        }
        let root = tempfile::tempdir()?;
        let app = app_with_server(root.path())?;
        let settings = json!({"enabled": true, "provider": "custom", "baseUrl": "http://api.example.invalid/v1", "apiKey": "secret"});
        update_settings(&app, &settings)?;
        let request = json!({"messages": [{"role": "user", "content": "Hi"}]});
        let result = chat(&app, &request);
        assert!(text(&result, "error").contains("https://"), "{result}");
        Ok(())
    }

    #[test]
    fn changing_an_endpoint_does_not_forward_the_old_key() {
        let saved = Settings::merge(None, &json!({ "apiKey": "test" }));
        let updated = Settings::merge(
            Some(saved),
            &json!({ "baseUrl": "http://localhost:1234/v1" }),
        );
        assert!(updated.api_key.is_empty());
    }

    #[test]
    fn fenced_reply_hides_an_echoed_key_and_excludes_cross_server_or_secret_actions() {
        let response = model_reply(
            r#"```JSON
            {"reply":"Echo of sk-private-token","actions":[
                {"kind":"sendServerCommand","serverId":"other","command":"stop"},
                {"kind":"writeServerFile","serverId":"current","relativePath":"plugins/demo/conf.yml","content":"key: sk-private-token"},
                {"kind":"setServerProperty","serverId":"current","key":"max-players","value":40}
            ]}
            ```"#,
            &json!({ "serverId": "current" }),
            "sk-private-token",
        );
        assert_eq!(response["reply"], "Echo of [redacted]");
        assert_eq!(
            response["actions"],
            json!([{
                "id": "setServerProperty:max-players:40",
                "kind": "setServerProperty",
                "serverId": "current",
                "key": "max-players",
                "value": "40",
                "label": "Set max-players to 40",
                "requiresConfirmation": true,
            }])
        );
    }
}
