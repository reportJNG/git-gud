//! Text clean-up for everything WORK shows or stores that came from a model or from the user.
//!
//! Responsibility, two pure jobs:
//!
//! * [`strip_ansi`] removes terminal escape sequences and control characters, so a model's output
//!   can never move the cursor, retitle the window or hide text when printed.
//! * [`redact`] removes secrets before text is written to a history file or the database: private
//!   key blocks, well-known token formats, `NAME=value` / `"name": "value"` pairs whose name looks
//!   like a credential, and the values of secret-looking environment variables of this process.
//!
//! Redaction is a safety net, not a guarantee: it is line-based and heuristic, and it prefers
//! keeping placeholders such as `DB_PASSWORD=<your password>` readable. WORK additionally never
//! reads `.env` files itself and tells Claude not to copy secrets into its answer.
//!
//! Callers: `services::history`, `services::claude_runner`, `services::registry` (prompt storage).

/// Replacement text for a removed secret.
pub const REDACTED: &str = "[REDACTED]";

/// Remove terminal escape sequences and control characters (CR is dropped, so CRLF becomes LF),
/// keeping text, tabs and newlines.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: ESC [ ... final byte in '@'..='~'
                Some('[') => {
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... BEL  or  ESC \
                Some(']') => {
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' {
                            chars.next();
                            break;
                        }
                    }
                }
                // any other two-character escape is dropped
                _ => {}
            },
            '\r' => {}
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// Words that make a name look like a credential (compared lower-case, `-` and `_` removed).
const SECRET_WORDS: [&str; 9] = [
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "privatekey",
    "credential",
    "accesskey",
    "authorization",
];

/// Whether `name` (a variable or JSON key) looks like it holds a credential.
pub fn looks_secret_name(name: &str) -> bool {
    let flat: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    SECRET_WORDS.iter().any(|w| flat.contains(w))
}

/// Prefixes of well-known token formats and the minimum total length of a token to count.
const TOKEN_PREFIXES: [(&str, usize); 11] = [
    ("sk-ant-", 20),
    ("sk-", 24),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghs_", 20),
    ("ghu_", 20),
    ("github_pat_", 30),
    ("glpat-", 20),
    ("xoxb-", 20),
    ("xoxp-", 20),
    ("npm_", 30),
];

/// A token is a run of characters that can appear in an API key.
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

/// Whether one token is a known secret format (AWS, Google, GitHub, Slack, Anthropic ...).
fn is_secret_token(token: &str) -> bool {
    if TOKEN_PREFIXES
        .iter()
        .any(|(p, min)| token.starts_with(p) && token.len() >= *min)
    {
        return true;
    }
    // AWS access key id: AKIA + 16 upper-case letters or digits
    if token.len() == 20
        && token.starts_with("AKIA")
        && token
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return true;
    }
    // Google API key: AIza + 35 url-safe characters
    token.len() == 39 && token.starts_with("AIza")
}

/// Replace known token formats and the value after `Bearer ` in one line.
fn redact_tokens(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut token = String::new();
    let mut after_bearer = false;
    let flush = |token: &mut String, out: &mut String, after_bearer: &mut bool| {
        if token.is_empty() {
            return;
        }
        if is_secret_token(token) || (*after_bearer && token.len() >= 16) {
            out.push_str(REDACTED);
        } else {
            out.push_str(token);
        }
        *after_bearer = token.eq_ignore_ascii_case("bearer");
        token.clear();
    };
    for c in line.chars() {
        if is_token_char(c) {
            token.push(c);
        } else {
            flush(&mut token, &mut out, &mut after_bearer);
            out.push(c);
        }
    }
    flush(&mut token, &mut out, &mut after_bearer);
    out
}

/// A value that is obviously a placeholder and carries no secret.
fn is_placeholder(value: &str) -> bool {
    let v = value.trim().to_lowercase();
    v.is_empty()
        || v.starts_with('<')
        || v.starts_with('$')
        || v.starts_with('{')
        || v.starts_with("...")
        || v.starts_with("your")
        || v.starts_with("xxx")
        || v.starts_with("changeme")
        || v.starts_with("[redacted")
        || v.contains("example")
        || v.contains("placeholder")
}

/// A value that plausibly is a secret: one token of 8+ characters that is not plain prose
/// (it has a digit, a symbol, or mixed case).
fn looks_like_secret_value(value: &str) -> bool {
    if value.len() < 8 || value.chars().any(char::is_whitespace) || is_placeholder(value) {
        return false;
    }
    let has_digit = value.chars().any(|c| c.is_ascii_digit());
    let has_symbol = value.chars().any(|c| !c.is_alphanumeric());
    let has_upper = value.chars().any(|c| c.is_uppercase());
    let has_lower = value.chars().any(|c| c.is_lowercase());
    has_digit || has_symbol || (has_upper && has_lower)
}

/// Redact `NAME=value`, `NAME: value` and `"name": "value"` pairs (anywhere in the line) when the
/// name looks like a credential and the value looks like a real secret. Only the value is
/// replaced; the name, the separator and the surrounding text are kept.
fn redact_pairs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    let mut search_from = 0usize;
    while let Some(rel) = line[search_from..].find(['=', ':']) {
        let sep = search_from + rel;
        search_from = sep + 1;
        // the name: the run of name characters just before the separator
        let key_start = line[..sep]
            .char_indices()
            .rev()
            .take_while(|(_, c)| {
                c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '"' | '\'' | '`')
            })
            .last()
            .map(|(i, _)| i)
            .unwrap_or(sep);
        let key =
            line[key_start..sep].trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '-' | '.'));
        if key.is_empty() || !looks_secret_name(key) {
            continue;
        }
        // the value: optional spaces, then a quoted string or a run up to whitespace
        let after = &line[sep + 1..];
        let spaces = after.len() - after.trim_start().len();
        let value_start = sep + 1 + spaces;
        let rest = &line[value_start..];
        let (token_len, quoted) = match rest.chars().next() {
            Some(q @ ('"' | '\'' | '`')) => match rest[1..].find(q) {
                Some(end) => (end + 2, true),
                None => (rest.len(), true),
            },
            _ => (rest.find(char::is_whitespace).unwrap_or(rest.len()), false),
        };
        let token = &rest[..token_len];
        let inner = if quoted {
            token.trim_matches(|c: char| matches!(c, '"' | '\'' | '`'))
        } else {
            token.trim_end_matches([',', ';'])
        };
        if !looks_like_secret_value(inner) {
            continue;
        }
        let kept_tail = if quoted { "" } else { &token[inner.len()..] };
        out.push_str(&line[cursor..value_start]);
        out.push_str(REDACTED);
        out.push_str(kept_tail);
        cursor = value_start + token_len;
        search_from = cursor.max(search_from);
    }
    out.push_str(&line[cursor..]);
    out
}

/// Replace every `-----BEGIN ... PRIVATE KEY-----` block (through its END line, or the end of the
/// text when the block is cut off) with one marker line.
fn redact_private_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for line in text.split_inclusive('\n') {
        if inside {
            if line.contains("-----END") && line.contains("PRIVATE KEY") {
                inside = false;
            }
            continue;
        }
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            out.push_str("[REDACTED PRIVATE KEY]");
            if line.ends_with('\n') {
                out.push('\n');
            }
            inside = !(line.contains("-----END") && line.contains("PRIVATE KEY"));
            continue;
        }
        out.push_str(line);
    }
    out
}

/// Replace the values of this process's secret-looking environment variables wherever they occur.
fn redact_env_values(text: &str) -> String {
    let mut out = text.to_string();
    for (name, value) in std::env::vars() {
        if value.len() >= 8 && looks_secret_name(&name) && out.contains(&value) {
            out = out.replace(&value, REDACTED);
        }
    }
    out
}

/// Remove secrets from `text` (see the module docs for what is recognised).
pub fn redact(text: &str) -> String {
    let without_keys = redact_private_keys(text);
    let mut out = String::with_capacity(without_keys.len());
    for line in without_keys.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        let pairs = redact_pairs(body);
        out.push_str(&redact_tokens(&pairs));
        out.push_str(newline);
    }
    redact_env_values(&out)
}

/// Remove `user:password@` from a URL so a remote with embedded credentials can be stored and
/// printed safely. Text without `://` is returned unchanged.
pub fn strip_url_credentials(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let (scheme, rest) = url.split_at(scheme_end + 3);
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    match authority.rfind('@') {
        Some(at) => format!("{scheme}{}{tail}", &authority[at + 1..]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_removes_escapes_and_keeps_text() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m text"), "red text");
        assert_eq!(strip_ansi("a\u{1b}]0;title\u{7}b"), "ab");
        assert_eq!(strip_ansi("line\r\nnext\ttab"), "line\nnext\ttab");
        assert_eq!(strip_ansi("bell\u{7}"), "bell");
    }

    #[test]
    fn well_known_tokens_are_redacted() {
        let text = "use ghp_abcdefghijklmnopqrstuvwxyz0123456789 and AKIAABCDEFGHIJKLMNOP now";
        assert_eq!(redact(text), "use [REDACTED] and [REDACTED] now");
        assert_eq!(
            redact("Authorization: Bearer abcdefghijklmnopqrstuv"),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(
            redact("key sk-ant-api03-abcdefghijklmnop"),
            "key [REDACTED]"
        );
    }

    #[test]
    fn secret_pairs_are_redacted_but_placeholders_and_prose_survive() {
        assert_eq!(
            redact("DB_PASSWORD=hunter2hunter2"),
            "DB_PASSWORD=[REDACTED]"
        );
        assert_eq!(
            redact("export API_KEY=\"abc123def456\""),
            "export API_KEY=[REDACTED]"
        );
        assert_eq!(
            redact("  \"token\": \"Zx9-secretvalue\","),
            "  \"token\": [REDACTED],"
        );
        assert_eq!(
            redact("DB_PASSWORD=<your password>"),
            "DB_PASSWORD=<your password>"
        );
        assert_eq!(
            redact("SECRET_KEY=${SECRET_KEY}"),
            "SECRET_KEY=${SECRET_KEY}"
        );
        assert_eq!(redact("DB_PASSWORD: required"), "DB_PASSWORD: required");
        assert_eq!(redact("PORT=3000"), "PORT=3000");
        assert_eq!(
            redact("The password: must be rotated monthly"),
            "The password: must be rotated monthly"
        );
    }

    #[test]
    fn private_key_blocks_are_removed() {
        let text = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nabc\n-----END RSA PRIVATE KEY-----\nafter\n";
        assert_eq!(redact(text), "before\n[REDACTED PRIVATE KEY]\nafter\n");
        let cut = "x\n-----BEGIN PRIVATE KEY-----\nMIIEow\n";
        assert_eq!(redact(cut), "x\n[REDACTED PRIVATE KEY]\n");
    }

    #[test]
    fn secret_environment_values_are_removed_everywhere() {
        std::env::set_var("WORK_TEST_SECRET_TOKEN", "plain-looking-value-123");
        assert_eq!(
            redact("it was plain-looking-value-123 in the log"),
            "it was [REDACTED] in the log"
        );
        std::env::remove_var("WORK_TEST_SECRET_TOKEN");
    }

    #[test]
    fn ordinary_text_is_unchanged() {
        let text =
            "Fixed player sync.\n- ran cargo test: 42 passed\nsrc/main.rs:12: use std::fs;\n";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn url_credentials_are_stripped() {
        assert_eq!(
            strip_url_credentials("https://user:tok@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            strip_url_credentials("https://github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            strip_url_credentials("git@github.com:a/b.git"),
            "git@github.com:a/b.git"
        );
        assert_eq!(
            strip_url_credentials("ssh://git@host.example/a/b.git"),
            "ssh://host.example/a/b.git"
        );
    }
}
