use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

use super::look::HIDDEN;

fn secret_key(key: &str) -> bool {
    let suffix = key.rsplit(['.', '_', '-']).next().unwrap_or_default();
    if suffix.eq_ignore_ascii_case("pass") || suffix.eq_ignore_ascii_case("pwd") {
        return true;
    }
    let key: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(key.as_str(), "dbpass" | "auth" | "key")
        || [
            "password",
            "passwd",
            "passphrase",
            "secret",
            "token",
            "apikey",
            "accesskey",
            "privatekey",
            "licensekey",
            "authkey",
            "webhook",
            "authorization",
            "credential",
            "sessionid",
            "cookie",
        ]
        .iter()
        .any(|word| key.contains(word))
}

pub(super) fn blank_secrets(text: &str) -> String {
    if text.trim_start().starts_with(['{', '['])
        && let Ok(mut value) = serde_json::from_str::<Value>(text)
        && scrub_json(&mut value)
    {
        return value.to_string();
    }
    scrub_text(text)
}

fn scrub_json(value: &mut Value) -> bool {
    let mut changed = false;
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                if secret_key(key) {
                    *value = Value::String(HIDDEN.into());
                    changed = true;
                } else {
                    changed |= scrub_json(value);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                changed |= scrub_json(value);
            }
        }
        Value::String(value) => {
            let scrubbed = scrub_text(value);
            if *value != scrubbed {
                *value = scrubbed;
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

fn scrub_text(text: &str) -> String {
    static PEM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)")
            .expect("valid private key pattern")
    });
    static PEM_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)\A.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
            .expect("valid private key end pattern")
    });
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)([a-z][a-z0-9+.-]*://)[^/\s<>"]+@"#)
            .expect("valid URL credential pattern")
    });
    static ANSI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|§[0-9a-fk-orA-FK-OR]")
            .expect("valid console formatting pattern")
    });
    static ESCAPED_ASCII: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\(?:u00|x)([0-7][a-fA-F0-9])").expect("valid escape pattern")
    });
    let text = ANSI.replace_all(text, "");
    let text = ESCAPED_ASCII.replace_all(&text, |caps: &Captures| {
        let c = u8::from_str_radix(&caps[1], 16).expect("matched hex digits");
        if c.is_ascii_graphic() || c == b' ' {
            char::from(c).to_string()
        } else {
            caps[0].to_owned()
        }
    });
    let text = text.replace(r"\/", "/");
    let text = PEM.replace_all(&text, HIDDEN);
    let text = PEM_END.replace(&text, HIDDEN);
    let text = URL.replace_all(&text, |caps: &Captures| format!("{}{HIDDEN}@", &caps[1]));

    static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix)
            (?: \\? " (?P<double>[^"\r\n\\]+) \\? "
              | \\? ' (?P<single>[^'\r\n\\]+) \\? '
              | \b (?P<bare>[\w.-]+(?:[\x20\t]+(?:key|token))?) )
            [\x20\t]* [:=] [\x20\t]*
        "#,
        )
        .expect("valid secret assignment pattern")
    });
    static INLINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)
            (?: ^[\x20\t]* | -- | \b )
            (?: [\w.-]*(?:password|passwd|passphrase|token|apikey|privatekey|secret)
              | (?:api|private|access)[\x20\t_-]+(?:key|token)
              | (?:proxy-)?authorization | credentials | pwd | pass )
            [\x20\t]+ (?: [:=] [\x20\t]* )?
        ",
        )
        .expect("valid inline credential pattern")
    });
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:bearer|basic)[\x20\t]+[A-Za-z0-9._~+/-]+=*")
            .expect("valid authorization pattern")
    });

    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?x)\b(?:
            eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+
            | sk-[A-Za-z0-9_-]{16,}
            | gh[pousr]_[A-Za-z0-9]{20,}
            | xox[baprs]-[A-Za-z0-9-]{12,}
            | [A-Za-z0-9_-]{23,28}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}
            | (?:discord(?:app)?\.com/api/(?:v\d+/)?webhooks|hooks\.slack\.com/services)/[A-Za-z0-9_/-]+
        )",
        )
        .expect("valid standalone token pattern")
    });
    // Login plugins take the player's password as a command, which the server logs.
    static LOGIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?im)(issued server command: /(?:\w+:)?(?:login|log|l|register|reg|changepassword|changepass|cp|unregister)[\x20\t]+)[^\r\n]+",
        )
        .expect("valid login command pattern")
    });
    let text = LOGIN.replace_all(&text, |caps: &Captures| format!("{}{HIDDEN}", &caps[1]));
    let text = TOKEN.replace_all(&text, HIDDEN);

    static TABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[ \t]*\[\[?([^\]\r\n]+)\]\]?[ \t]*(?:#.*)?\r?\n?$")
            .expect("valid config table pattern")
    });
    static LOG_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\[\d{2}:\d{2}:\d{2}[^\]\r\n]*\](?:[\x20\t]+\[[^\]\r\n]+\])?:?[\x20\t]?")
            .expect("valid console prefix pattern")
    });
    static TRACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s+(?:at [\w.$/@<>-]+\(|\.\.\. \d+ more)").expect("valid stack trace pattern")
    });
    static SETTING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\s*(?:#|["']?[\w.-]{1,64}["']?[ \t]*(?:=|:(?:\s|$)))"#)
            .expect("valid setting pattern")
    });
    static PADDED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*\w{16,}={1,2}\s*$").expect("valid base64 pattern"));
    let body = |line: &str| LOG_PREFIX.find(line).map_or(0, |m| m.end());

    let mut out = String::new();
    let mut skip_indent = None;
    let mut skip_table = false;
    let mut continued = false;
    let mut lines = text.split_inclusive('\n');
    while let Some(line) = lines.next() {
        let content = &line[body(line)..];
        let indent = content.len() - content.trim_start_matches([' ', '\t']).len();
        if continued {
            continued = continued_property(line);
            continue;
        }
        if let Some(parent) = skip_indent {
            if content.trim().is_empty() || (indent > parent && !TRACE.is_match(content)) {
                continue;
            }
            skip_indent = None;
        }
        if let Some(table) = TABLE.captures(content) {
            skip_table = secret_key(&table[1]);
            if skip_table {
                out.push_str(HIDDEN);
                out.push('\n');
            }
        }
        if skip_table {
            continue;
        }

        let assignment = ASSIGNMENT.captures_iter(line).find_map(|caps| {
            let key = ["double", "single", "bare"]
                .iter()
                .find_map(|name| caps.name(name))?;
            secret_key(key.as_str()).then(|| caps.get(0).expect("full match").end())
        });
        let inline = INLINE.find(line).map(|m| m.end());
        let Some(value_start) = assignment.into_iter().chain(inline).min() else {
            out.push_str(&AUTH.replace_all(line, HIDDEN));
            continue;
        };
        let value = line[value_start..].trim();
        let unset = match value {
            "''" | "\"\"" | "''," | "\"\"," => true,
            // Nothing follows, or the next line is a setting of its own.
            "" => lines
                .clone()
                .map(|next| &next[body(next)..])
                .find(|next| !next.trim().is_empty())
                .is_none_or(|next| {
                    next.len() - next.trim_start_matches([' ', '\t']).len() <= indent
                        && SETTING.is_match(next)
                        && !PADDED.is_match(next)
                }),
            _ => false,
        };
        if unset {
            out.push_str(&AUTH.replace_all(line, HIDDEN));
            continue;
        }
        out.push_str(&AUTH.replace_all(&line[..value_start], HIDDEN));
        out.push_str(HIDDEN);
        if line.ends_with('\n') {
            out.push('\n');
        }
        continued = continued_property(line);
        skip_indent = Some(indent);
        if !continued
            && (open_value(value)
                || ((matches!(value.to_ascii_lowercase().as_str(), "" | "bearer" | "basic")
                    || value.starts_with(['|', '>']))
                    && lines
                        .clone()
                        .map(|next| &next[body(next)..])
                        .find(|next| !next.trim().is_empty())
                        .is_some_and(|next| !next.starts_with([' ', '\t']))))
        {
            break;
        }
    }
    out
}

fn continued_property(line: &str) -> bool {
    line.trim_end()
        .bytes()
        .rev()
        .take_while(|b| *b == b'\\')
        .count()
        & 1
        == 1
}

fn open_value(value: &str) -> bool {
    if let Some(rest) = value
        .strip_prefix("\"\"\"")
        .or_else(|| value.strip_prefix("'''"))
    {
        return !rest.contains(&value[..3]);
    }
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0usize;
    if !value.starts_with(['[', '{', '"', '\'']) {
        return false;
    }
    for c in value.chars() {
        match (quote, c) {
            (Some(_), _) if escaped => escaped = false,
            (Some('"'), '\\') => escaped = true,
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '{' | '[') => depth += 1,
            (None, '}' | ']') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    quote.is_some() || depth != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_json_redacts_escaped_keys_and_entire_secret_values() {
        let text = r#"{"enabled":true,"nested":[{"p\u0061ssword":"fake-pass"}],"privateKey":{"pem":"fake-pem"},"api_key":["fake-api"],"endpoint":"https://fake-user:fake-url@host:8443/path","authorization":"Bearer fake-bearer"}"#;
        let scrubbed: Value = serde_json::from_str(&blank_secrets(text)).unwrap();
        assert_eq!(scrubbed["enabled"], true);
        assert_eq!(scrubbed["nested"][0]["password"], HIDDEN);
        assert_eq!(scrubbed["privateKey"], HIDDEN);
        assert_eq!(scrubbed["api_key"], HIDDEN);
        assert_eq!(scrubbed["authorization"], HIDDEN);
        assert_eq!(
            scrubbed["endpoint"],
            format!("https://{HIDDEN}@host:8443/path")
        );
    }

    #[test]
    fn redacts_inline_config_and_console_credentials() {
        for (line, secrets) in [
            ("db: {user: demo, password: fake-yaml}", "fake-yaml"),
            (
                r#"db = { "api-key" = "fake-toml", port = 123 }"#,
                "fake-toml",
            ),
            ("rcon.password=fake-properties", "fake-properties"),
            (r"rcon.p\u0061ssword fake-java", "fake-java"),
            (
                r#"[INFO] {"isReady":true,"accessToken":"fake-json"}"#,
                "fake-json",
            ),
            (
                r#"[INFO] payload={\"clientSecret\":\"fake-escaped\"}"#,
                "fake-escaped",
            ),
            ("[INFO] Authorization: Bearer fake-bearer", "fake-bearer"),
            ("[INFO] Proxy-Authorization: Basic ZmFrZQ==", "ZmFrZQ=="),
            (
                "[INFO] signing in with Bearer fake-standalone",
                "fake-standalone",
            ),
            (
                "[INFO] launching --password 'fake quoted value'",
                "fake quoted value",
            ),
            ("[INFO] API key = fake-env", "fake-env"),
            ("[INFO] PLUGIN_DB_PASS=fake-db", "fake-db"),
            (
                "[INFO] session eyJfixture.dummy.signature",
                "eyJfixture.dummy.signature",
            ),
            (
                "[INFO] sending sk-dummyApiKey123456789",
                "sk-dummyApiKey123456789",
            ),
            (
                "[INFO] endpoint jdbc:mysql://demo:fake%40dsn@db:3306/test",
                "demo:fake%40dsn",
            ),
            (
                "url: https://discord.com/api/webhooks/123456/fake-hook_value",
                "fake-hook_value",
            ),
            (
                // Split, because secret scanners take the whole made-up token for a real one.
                concat!(
                    "bot: MTIzNDU2Nzg5MDEyMzQ1Njc4.GfAkE1",
                    ".fakefakefakefakefakefakefakefake"
                ),
                "fakefakefake",
            ),
            (
                "[INFO]: Steve issued server command: /login fake-login",
                "fake-login",
            ),
            ("[INFO] \x1b[31mpass\x1b[0mword=fake-color", "fake-color"),
        ] {
            let input = format!("Starting server\n{line}\nCaused by: java.io.IOException\n");
            let result = blank_secrets(&input);
            assert!(!result.contains(secrets), "{result}");
            assert!(result.contains(HIDDEN), "{line}");
            assert!(
                result.contains("Caused by: java.io.IOException"),
                "{result}"
            );
        }
    }

    #[test]
    fn empty_secrets_and_stack_traces_stay_readable() {
        let properties = "motd=Hi\nrcon.password=\nserver-port=25565\nmax-players=20\n";
        assert_eq!(blank_secrets(properties), properties);
        let yaml = "database:\n  password:\n  port: 3306\n  token: ''\nprefix: '&7[Shop]'\n";
        assert_eq!(blank_secrets(yaml), yaml);
        let wrapped = blank_secrets("password:\nZmFrZXNlY3JldGZha2U=\n");
        assert!(!wrapped.contains("ZmFrZXNlY3JldGZha2U"), "{wrapped}");
        let trace = blank_secrets(
            "[ERROR] Invalid token fake-token\n\tat com.example.Shop.load(Shop.java:12)\n\t... 3 more\nCaused by: java.io.IOException\n",
        );
        assert!(!trace.contains("fake-token"));
        assert!(trace.contains("Shop.java:12"), "{trace}");
        assert!(trace.contains("... 3 more"));
        assert!(trace.contains("Caused by"));
    }

    #[test]
    fn redacts_multiline_values_and_private_keys() {
        for input in [
            "rcon.password=first\\\nsecond\\\nthird\nmax-players=10",
            "private-key: |-\n  first\n  second\nmax-players: 10",
            "credentials:\n  user: first\n  pass: second\nmax-players: 10",
            "privateKey = \"\"\"\nfirst\nsecond\"\"\"\nmax-players = 10",
            "password: [\"first\", \n\"second\"]",
            "[database.credentials]\nuser = \"first\"\nkey = \"second\"\n[server]\nmax-players = 10",
            "[INFO] Authorization: Bearer\n[INFO] first",
            "[12:10:01] [Server thread/INFO]: private-key: |\n[12:10:01] [Server thread/INFO]:   first\n[12:10:01] [Server thread/ERROR]: Crash",
            "[INFO] -----BEGIN OPENSSH PRIVATE KEY-----\nfirst\nsecond\n-----END OPENSSH PRIVATE KEY-----\n[WARN] crash",
            "[INFO] -----BEGIN PRIVATE KEY-----\nfirst\nsecond",
            "first\nsecond\n-----END PRIVATE KEY-----\n[WARN] crash",
        ] {
            let scrubbed = blank_secrets(input);
            assert!(scrubbed.contains(HIDDEN), "{input:?} produced {scrubbed:?}");
            for secret in ["first", "second", "third"] {
                assert!(!scrubbed.contains(secret), "{scrubbed}");
            }
            if input.contains("[WARN] crash") {
                assert!(scrubbed.contains("[WARN] crash"));
            }
        }
    }
}
