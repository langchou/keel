use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Output of [`redact_secrets`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedactionResult {
    pub redacted_text: String,
    pub findings_count: usize,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct SecretSpan {
    start: usize,
    end: usize,
    category: &'static str,
    priority: u8,
}

const SENSITIVE_ENV_EXACT_OR_SUFFIXES: &[&str] = &[
    "API_KEY",
    "APIKEY",
    "SECRET_KEY",
    "SECRETKEY",
    "ACCESS_TOKEN",
    "AUTH_TOKEN",
    "REFRESH_TOKEN",
    "ID_TOKEN",
    "BEARER_TOKEN",
    "PRIVATE_KEY",
    "CLIENT_SECRET",
    "SIGNING_SECRET",
    "WEBHOOK_SECRET",
    "ENCRYPTION_KEY",
    "MASTER_KEY",
    "SESSION_SECRET",
    "JWT_SECRET",
    "PASSWORD",
    "PASSWD",
    "DB_PASS",
    "SECRET",
    "TOKEN",
];

const NON_SECRET_KEY_SUFFIXES: &[&str] = &[
    "_FILE",
    "_PATH",
    "_DIR",
    "_COUNT",
    "_LENGTH",
    "_LEN",
    "_LIMIT",
    "_MAX",
    "_MIN",
    "_TTL",
    "_TIMEOUT",
    "_MODE",
    "_ENABLED",
    "_DISABLE",
    "_DISABLED",
    "_NAME",
    "_HEADER",
    "_TYPE",
    "_FORMAT",
    "_ALGO",
    "_ALGORITHM",
    "_ISSUER",
    "_AUDIENCE",
    "_URL_PREFIX",
    "_PUBLIC_KEY",
    "PUBLIC_KEY",
    "MAX_TOKENS",
    "TOKEN_LIMIT",
    "TOKEN_COUNT",
];

const DB_URL_SCHEMES: &[&str] = &[
    "postgres://",
    "postgresql://",
    "mysql://",
    "mariadb://",
    "mongodb://",
    "mongodb+srv://",
    "redis://",
    "rediss://",
    "amqp://",
    "amqps://",
    "mssql://",
];

fn is_ascii_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_b64url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_aws_alnum(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

fn is_env_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn prev_byte(bytes: &[u8], idx: usize) -> Option<u8> {
    if idx == 0 {
        None
    } else {
        Some(bytes[idx - 1])
    }
}

fn next_byte(bytes: &[u8], idx: usize) -> Option<u8> {
    bytes.get(idx).copied()
}

const PEM_BEGIN_PREFIX: &str = concat!("-----", "BEGIN ");
const PEM_END_PREFIX: &str = concat!("-----", "END ");

fn scan_pem_private_keys(input: &str, spans: &mut Vec<SecretSpan>) {
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find(PEM_BEGIN_PREFIX) {
        let start = cursor + rel;
        let after_begin = start + PEM_BEGIN_PREFIX.len();
        let Some(header_end_rel) = input[after_begin..].find("-----") else {
            break;
        };
        let header_label = &input[after_begin..after_begin + header_end_rel];
        let header_close = after_begin + header_end_rel + "-----".len();

        let is_valid_label = !header_label.is_empty()
            && header_label.len() <= 64
            && header_label
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ' || b == b'-')
            && header_label.contains("PRIVATE KEY");

        if !is_valid_label {
            cursor = header_close;
            continue;
        }

        // Look for the matching PEM END footer (containing "PRIVATE KEY").
        let end = if let Some(end_marker_rel) = input[header_close..].find(PEM_END_PREFIX) {
            let end_marker_start = header_close + end_marker_rel;
            let after_end = end_marker_start + PEM_END_PREFIX.len();
            if let Some(footer_close_rel) = input[after_end..].find("-----") {
                let footer_label = &input[after_end..after_end + footer_close_rel];
                if footer_label.contains("PRIVATE KEY") {
                    after_end + footer_close_rel + "-----".len()
                } else {
                    scan_truncated_pem_body(input, header_close)
                }
            } else {
                input.len()
            }
        } else {
            scan_truncated_pem_body(input, header_close)
        };

        spans.push(SecretSpan {
            start,
            end,
            category: "pem_private_key",
            priority: 100,
        });
        cursor = end;
    }
}

fn scan_truncated_pem_body(input: &str, after_header: usize) -> usize {
    let mut end = after_header;
    let rest = &input[after_header..];
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            end += line.len();
            continue;
        }
        let looks_like_pem_line = trimmed.starts_with("Proc-Type:")
            || trimmed.starts_with("DEK-Info:")
            || trimmed.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=' || b == b'\\'
            });
        if looks_like_pem_line {
            end += line.len();
        } else {
            break;
        }
    }
    // Trim trailing newline so surrounding formatting stays intact.
    while end > after_header && matches!(input.as_bytes()[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    end
}

fn scan_aws_keys(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    if bytes.len() < 20 {
        return;
    }
    let mut i = 0usize;
    while i + 20 <= bytes.len() {
        let is_prefix = &bytes[i..i + 4] == b"AKIA" || &bytes[i..i + 4] == b"ASIA";
        if is_prefix
            && !prev_byte(bytes, i).is_some_and(is_ascii_word)
            && bytes[i + 4..i + 20].iter().all(|&b| is_aws_alnum(b))
            && !next_byte(bytes, i + 20).is_some_and(is_ascii_word)
        {
            spans.push(SecretSpan {
                start: i,
                end: i + 20,
                category: "aws_access_key",
                priority: 92,
            });
            i += 20;
            continue;
        }
        i += 1;
    }
}

fn scan_github_tokens(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    let prefixes: &[(&[u8], usize)] = &[
        (b"github_pat_", 20),
        (b"ghp_", 20),
        (b"gho_", 20),
        (b"ghu_", 20),
        (b"ghs_", 20),
        (b"ghr_", 20),
    ];

    let mut i = 0usize;
    while i < bytes.len() {
        let mut matched = false;
        for &(prefix, min_tail) in prefixes {
            if bytes[i..].starts_with(prefix) && !prev_byte(bytes, i).is_some_and(is_ascii_word) {
                let mut end = i + prefix.len();
                while end < bytes.len() && is_ascii_word(bytes[end]) {
                    end += 1;
                }
                if end - (i + prefix.len()) >= min_tail {
                    spans.push(SecretSpan {
                        start: i,
                        end,
                        category: "github_token",
                        priority: 92,
                    });
                    i = end;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            i += 1;
        }
    }
}

fn scan_anthropic_and_openai_keys(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i + 8 < bytes.len() {
        if prev_byte(bytes, i).is_some_and(is_token_char) {
            i += 1;
            continue;
        }

        // Anthropic: sk-ant-...
        if bytes[i..].starts_with(b"sk-ant-") {
            let mut end = i + "sk-ant-".len();
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            if end - (i + "sk-ant-".len()) >= 16 {
                spans.push(SecretSpan {
                    start: i,
                    end,
                    category: "anthropic_key",
                    priority: 94,
                });
                i = end;
                continue;
            }
        }

        // OpenAI project / service-account / admin keys: sk-proj-..., sk-svcacct-..., sk-admin-...
        let typed_openai = [
            b"sk-proj-".as_slice(),
            b"sk-svcacct-".as_slice(),
            b"sk-admin-".as_slice(),
        ];
        let mut matched_typed = false;
        for prefix in typed_openai {
            if bytes[i..].starts_with(prefix) {
                let mut end = i + prefix.len();
                while end < bytes.len() && is_token_char(bytes[end]) {
                    end += 1;
                }
                if end - (i + prefix.len()) >= 16 {
                    spans.push(SecretSpan {
                        start: i,
                        end,
                        category: "openai_key",
                        priority: 92,
                    });
                    i = end;
                    matched_typed = true;
                    break;
                }
            }
        }
        if matched_typed {
            continue;
        }

        // Classic OpenAI key: sk-[A-Za-z0-9]{20,}
        if bytes[i..].starts_with(b"sk-") && !bytes[i..].starts_with(b"sk-ant-") {
            let mut end = i + 3;
            while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                end += 1;
            }
            // Ensure it does not end in `-` followed by more word chars like `sk-foo-bar` unless long enough
            let tail_len = end - (i + 3);
            if tail_len >= 20 && !next_byte(bytes, end).is_some_and(is_ascii_word) {
                spans.push(SecretSpan {
                    start: i,
                    end,
                    category: "openai_key",
                    priority: 90,
                });
                i = end;
                continue;
            }
        }

        i += 1;
    }
}

fn scan_google_api_keys(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    if bytes.len() < 39 {
        return;
    }
    let mut i = 0usize;
    while i + 39 <= bytes.len() {
        if &bytes[i..i + 4] == b"AIza"
            && !prev_byte(bytes, i).is_some_and(is_token_char)
            && bytes[i + 4..i + 39].iter().all(|&b| is_token_char(b))
            && !next_byte(bytes, i + 39).is_some_and(is_token_char)
        {
            spans.push(SecretSpan {
                start: i,
                end: i + 39,
                category: "google_api_key",
                priority: 92,
            });
            i += 39;
            continue;
        }
        i += 1;
    }
}

fn scan_slack_tokens(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i + 15 <= bytes.len() {
        if bytes[i..].starts_with(b"xox")
            && matches!(bytes[i + 3], b'b' | b'a' | b'p' | b'r' | b's')
            && bytes[i + 4] == b'-'
            && !prev_byte(bytes, i).is_some_and(is_ascii_word)
        {
            let mut end = i + 5;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-') {
                end += 1;
            }
            if end - (i + 5) >= 10 {
                spans.push(SecretSpan {
                    start: i,
                    end,
                    category: "slack_token",
                    priority: 92,
                });
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

fn scan_stripe_keys(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    let prefixes: &[&[u8]] = &[b"sk_live_", b"rk_live_"];
    let mut i = 0usize;
    while i + 24 <= bytes.len() {
        let mut matched = false;
        for &prefix in prefixes {
            if bytes[i..].starts_with(prefix) && !prev_byte(bytes, i).is_some_and(is_ascii_word) {
                let mut end = i + prefix.len();
                while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                    end += 1;
                }
                if end - (i + prefix.len()) >= 16 {
                    spans.push(SecretSpan {
                        start: i,
                        end,
                        category: "stripe_key",
                        priority: 94,
                    });
                    i = end;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            i += 1;
        }
    }
}

fn scan_bearer_jwts(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i + 10 < bytes.len() {
        // Case-insensitive match on "bearer"
        let is_bearer = i + 7 <= bytes.len()
            && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
            && !prev_byte(bytes, i).is_some_and(is_ascii_word)
            && matches!(bytes[i + 6], b' ' | b'\t');
        if !is_bearer {
            i += 1;
            continue;
        }

        let mut token_start = i + 6;
        while token_start < bytes.len() && matches!(bytes[token_start], b' ' | b'\t') {
            token_start += 1;
        }
        if !bytes[token_start..].starts_with(b"eyJ") {
            i = token_start;
            continue;
        }

        // Parse 3 base64url segments: header.payload.signature
        let mut pos = token_start;
        while pos < bytes.len() && is_b64url_char(bytes[pos]) {
            pos += 1;
        }
        let header_len = pos - token_start;
        if header_len < 6 || pos >= bytes.len() || bytes[pos] != b'.' {
            i = pos;
            continue;
        }
        pos += 1; // skip first dot
        let payload_start = pos;
        while pos < bytes.len() && is_b64url_char(bytes[pos]) {
            pos += 1;
        }
        let payload_len = pos - payload_start;
        if payload_len < 6 || pos >= bytes.len() || bytes[pos] != b'.' {
            i = pos;
            continue;
        }
        pos += 1; // skip second dot
        while pos < bytes.len() && is_b64url_char(bytes[pos]) {
            pos += 1;
        }

        spans.push(SecretSpan {
            start: token_start,
            end: pos,
            category: "bearer_jwt",
            priority: 88,
        });
        i = pos;
    }
}

fn scan_database_urls(input: &str, spans: &mut Vec<SecretSpan>) {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    for &scheme in DB_URL_SCHEMES {
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find(scheme) {
            let start = cursor + rel;
            let auth_start = start + scheme.len();
            let mut url_end = auth_start;
            while url_end < bytes.len()
                && !matches!(
                    bytes[url_end],
                    b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b';' | b')' | b']' | b'}' | b'>' | b','
                )
            {
                url_end += 1;
            }
            let authority_and_rest = &input[auth_start..url_end];
            if let Some(at_rel) = authority_and_rest.find('@') {
                let userinfo = &authority_and_rest[..at_rel];
                if let Some(colon_rel) = userinfo.find(':') {
                    let pass_len = userinfo.len().saturating_sub(colon_rel + 1);
                    if pass_len > 0 && !userinfo.contains("[REDACTED:") {
                        spans.push(SecretSpan {
                            start: auth_start,
                            end: auth_start + at_rel,
                            category: "database_url",
                            priority: 86,
                        });
                    }
                }
            }
            cursor = url_end.max(auth_start);
        }
    }
}

fn is_sensitive_env_key(key: &str) -> Option<&'static str> {
    let upper = key.to_ascii_uppercase();
    if upper.len() < 4 {
        return None;
    }
    if NON_SECRET_KEY_SUFFIXES
        .iter()
        .any(|suf| upper == *suf || upper.ends_with(suf))
    {
        return None;
    }
    if upper == "DATABASE_URL"
        || upper.ends_with("_DATABASE_URL")
        || upper == "DB_URL"
        || upper.ends_with("_DB_URL")
        || upper == "CONNECTION_STRING"
        || upper.ends_with("_CONNECTION_STRING")
    {
        return Some("database_url");
    }
    for &pat in SENSITIVE_ENV_EXACT_OR_SUFFIXES {
        if upper == pat || upper.ends_with(&format!("_{pat}")) {
            return Some("env_secret");
        }
    }
    None
}

fn is_placeholder_value(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.len() < 3 {
        return true;
    }
    if trimmed.starts_with('$') || trimmed.starts_with("[REDACTED:") {
        return true;
    }
    if trimmed.starts_with('<') && trimmed.ends_with('>') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "true" | "false" | "null" | "none" | "nil" | "undefined" | "empty" | "redacted"
    )
}

fn scan_sensitive_env_assignments(input: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            i += 1;
            continue;
        }
        if prev_byte(bytes, i).is_some_and(is_env_key_char) {
            i += 1;
            continue;
        }

        let key_start = i;
        while i < bytes.len() && is_env_key_char(bytes[i]) {
            i += 1;
        }
        let key_end = i;
        let key = &input[key_start..key_end];

        let Some(category) = is_sensitive_env_key(key) else {
            continue;
        };

        // Allow optional horizontal whitespace before `=`
        let mut eq_pos = key_end;
        while eq_pos < bytes.len() && matches!(bytes[eq_pos], b' ' | b'\t') {
            eq_pos += 1;
        }
        if eq_pos >= bytes.len() || bytes[eq_pos] != b'=' {
            continue;
        }
        // Reject `==` comparison operators
        if next_byte(bytes, eq_pos + 1) == Some(b'=') {
            i = eq_pos + 2;
            continue;
        }

        let mut val_pos = eq_pos + 1;
        while val_pos < bytes.len() && matches!(bytes[val_pos], b' ' | b'\t') {
            val_pos += 1;
        }
        if val_pos >= bytes.len() {
            break;
        }

        let (val_start, val_end, next_i) = if matches!(bytes[val_pos], b'"' | b'\'') {
            let quote = bytes[val_pos];
            let inner_start = val_pos + 1;
            let mut p = inner_start;
            let mut esc = false;
            while p < bytes.len() {
                let b = bytes[p];
                if esc {
                    esc = false;
                } else if quote == b'"' && b == b'\\' {
                    esc = true;
                } else if b == quote || b == b'\n' || b == b'\r' {
                    break;
                }
                p += 1;
            }
            let after = if p < bytes.len() && bytes[p] == quote {
                p + 1
            } else {
                p
            };
            (inner_start, p, after)
        } else {
            let start = val_pos;
            let mut p = start;
            while p < bytes.len()
                && !matches!(
                    bytes[p],
                    b' ' | b'\t' | b'\n' | b'\r' | b';' | b',' | b')' | b']' | b'}'
                )
            {
                p += 1;
            }
            (start, p, p)
        };

        let val_slice = &input[val_start..val_end];
        if category == "database_url" {
            // Only redact DATABASE_URL if it contains embedded credentials (`://...@`),
            // avoiding false positives on local passwordless sqlite paths.
            let has_creds = val_slice.contains("://") && val_slice.contains('@');
            if has_creds && !is_placeholder_value(val_slice) {
                spans.push(SecretSpan {
                    start: val_start,
                    end: val_end,
                    category: "database_url",
                    priority: 88,
                });
            }
        } else if !is_placeholder_value(val_slice) {
            spans.push(SecretSpan {
                start: val_start,
                end: val_end,
                category,
                priority: 75,
            });
        }

        i = next_i;
    }
}

/// Scans `input` for common credentials, private keys, API tokens, JWTs, and sensitive
/// environment variable assignments, replacing each finding with `[REDACTED:<category>]`.
pub fn redact_secrets(input: &str) -> RedactionResult {
    if input.is_empty() {
        return RedactionResult {
            redacted_text: String::new(),
            findings_count: 0,
            categories: Vec::new(),
        };
    }

    let mut spans = Vec::new();
    scan_pem_private_keys(input, &mut spans);
    scan_aws_keys(input, &mut spans);
    scan_github_tokens(input, &mut spans);
    scan_anthropic_and_openai_keys(input, &mut spans);
    scan_google_api_keys(input, &mut spans);
    scan_slack_tokens(input, &mut spans);
    scan_stripe_keys(input, &mut spans);
    scan_bearer_jwts(input, &mut spans);
    scan_database_urls(input, &mut spans);
    scan_sensitive_env_assignments(input, &mut spans);

    if spans.is_empty() {
        return RedactionResult {
            redacted_text: input.to_string(),
            findings_count: 0,
            categories: Vec::new(),
        };
    }

    // Sort by start ASC, then higher priority first, then longer span first.
    spans.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| (b.end - b.start).cmp(&(a.end - a.start)))
    });

    // Resolve overlaps: prefer higher-priority spans; for equal priority prefer leftmost-longest.
    let mut chosen: Vec<SecretSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if span.start >= span.end
            || !input.is_char_boundary(span.start)
            || !input.is_char_boundary(span.end)
        {
            continue;
        }
        if let Some(last) = chosen.last().copied() {
            if span.start < last.end {
                // If an inner span has strictly higher priority (e.g. PEM inside an env value
                // or specific provider token over generic env_secret), keep the better match.
                if span.priority > last.priority {
                    if span.start == last.start && span.end >= last.end {
                        chosen.pop();
                        chosen.push(span);
                    } else if last.category == "env_secret" && span.start >= last.start {
                        // Replace generic env_secret with the exact token category while
                        // preserving the full value span so no prefix/suffix leaks.
                        if let Some(slot) = chosen.last_mut() {
                            slot.category = span.category;
                            slot.priority = span.priority;
                            slot.end = slot.end.max(span.end);
                        }
                    }
                }
                continue;
            }
        }
        chosen.push(span);
    }

    let mut out = String::with_capacity(input.len());
    let mut categories = BTreeSet::new();
    let mut cursor = 0usize;

    for span in &chosen {
        if span.start > cursor {
            out.push_str(&input[cursor..span.start]);
        }
        out.push_str("[REDACTED:");
        out.push_str(span.category);
        out.push(']');
        categories.insert(span.category.to_string());
        cursor = span.end;
    }
    if cursor < input.len() {
        out.push_str(&input[cursor..]);
    }

    RedactionResult {
        redacted_text: out,
        findings_count: chosen.len(),
        categories: categories.into_iter().collect(),
    }
}

/// Fast convenience predicate checking whether `input` contains any detectable secret.
pub fn contains_secrets(input: &str) -> bool {
    redact_secrets(input).findings_count > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redacts_pem_private_key() {
        let sample = [
            "prefix\n",
            "-----",
            "BEGIN ",
            "RSA PRIVATE ",
            "KEY-----\n",
            "MIIEpAIBAAKCAQEAtest1234567890==\n",
            "-----",
            "END ",
            "RSA PRIVATE ",
            "KEY-----\nsuffix",
        ]
        .concat();
        let res = redact_secrets(&sample);
        assert_eq!(res.findings_count, 1);
        assert_eq!(res.categories, vec!["pem_private_key"]);
        assert_eq!(res.redacted_text, "prefix\n[REDACTED:pem_private_key]\nsuffix");
    }

    #[test]
    fn test_redacts_aws_github_openai_anthropic_google_slack_stripe() {
        let aws = format!("{}IOSFODNN7EXAMPLE", "AKIA");
        let aws_tmp = format!("{}1234567890ABCDEF", "ASIA");
        let gh = format!("{}abcdefghijklmnopqrstuvwxyz0123456789", "ghp_");
        let gh_pat = ["github_", "pat_", "11ABCDEFGH0123456789_xyz9876543210"].concat();
        let anthropic = format!("{}api03-abcdefghijklmnopqrstuvwxyz012345", "sk-ant-");
        let openai_proj = ["sk-", "proj-", "abcdefghijklmnopqrstuvwxyz012345"].concat();
        let openai_classic = format!("{}AbCdEfGhIjKlMnOpQrStUvWxYz012345", "sk-");
        let google = format!("{}SyD4-1234567890abcdefghijklmnopqrst", "AIza");
        let slack = format!("{}1234567890-1234567890-abcdefghij", "xoxb-");
        let stripe_sk = format!("{}51AbCdEfGhIjKlMnOpQrStUv", "sk_live_");
        let stripe_rk = format!("{}51ZyXwVuTsRqPoNmLkJiHgFe", "rk_live_");

        let text = format!(
            "aws={aws} tmp={aws_tmp} gh={gh} pat={gh_pat} ant={anthropic} oai={openai_proj} oai2={openai_classic} g={google} sl={slack} st1={stripe_sk} st2={stripe_rk}"
        );
        let res = redact_secrets(&text);
        assert_eq!(res.findings_count, 11);
        for raw in [
            &aws,
            &aws_tmp,
            &gh,
            &gh_pat,
            &anthropic,
            &openai_proj,
            &openai_classic,
            &google,
            &slack,
            &stripe_sk,
            &stripe_rk,
        ] {
            assert!(
                !res.redacted_text.contains(raw),
                "raw secret leaked: {raw} in {}",
                res.redacted_text
            );
        }
        assert!(res.categories.contains(&"aws_access_key".to_string()));
        assert!(res.categories.contains(&"github_token".to_string()));
        assert!(res.categories.contains(&"anthropic_key".to_string()));
        assert!(res.categories.contains(&"openai_key".to_string()));
        assert!(res.categories.contains(&"google_api_key".to_string()));
        assert!(res.categories.contains(&"slack_token".to_string()));
        assert!(res.categories.contains(&"stripe_key".to_string()));
    }

    #[test]
    fn test_redacts_bearer_jwt() {
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let input = format!("Authorization: Bearer {jwt}");
        let res = redact_secrets(&input);
        assert_eq!(res.findings_count, 1);
        assert_eq!(res.categories, vec!["bearer_jwt"]);
        assert_eq!(res.redacted_text, "Authorization: Bearer [REDACTED:bearer_jwt]");
    }

    #[test]
    fn test_redacts_sensitive_env_assignments_preserving_keys() {
        let input = r#"API_KEY=super_secret_12345 SECRET_KEY="quoted-secret-99" ACCESS_TOKEN=tok_abc987 PRIVATE_KEY=rawkeyval DATABASE_URL=postgres://user:pass@localhost:5432/keel"#;
        let res = redact_secrets(input);
        assert_eq!(res.findings_count, 5);
        assert!(res.redacted_text.contains("API_KEY=[REDACTED:env_secret]"));
        assert!(res.redacted_text.contains("SECRET_KEY=\"[REDACTED:env_secret]\""));
        assert!(res.redacted_text.contains("ACCESS_TOKEN=[REDACTED:env_secret]"));
        assert!(res.redacted_text.contains("PRIVATE_KEY=[REDACTED:env_secret]"));
        assert!(res.redacted_text.contains("DATABASE_URL=[REDACTED:database_url]"));
        assert!(!res.redacted_text.contains("super_secret_12345"));
        assert!(!res.redacted_text.contains("quoted-secret-99"));
        assert!(!res.redacted_text.contains("pass@"));
    }

    #[test]
    fn test_env_assignment_with_specific_provider_token_keeps_specific_category() {
        let token = ["sk-", "proj-", "abcdefghijklmnopqrstuvwxyz012345"].concat();
        let input = format!("OPENAI_API_KEY={token}");
        let res = redact_secrets(&input);
        assert_eq!(res.findings_count, 1);
        assert_eq!(res.redacted_text, "OPENAI_API_KEY=[REDACTED:openai_key]");
        assert_eq!(res.categories, vec!["openai_key"]);
    }

    #[test]
    fn test_clean_text_and_harmless_env_not_falsely_redacted() {
        let input = "git status && MAX_TOKENS=4096 TOKEN_COUNT=12 DATABASE_URL=sqlite:///tmp/dev.db API_KEY=$EXISTING_KEY";
        let res = redact_secrets(input);
        assert_eq!(res.findings_count, 0);
        assert!(res.categories.is_empty());
        assert_eq!(res.redacted_text, input);
    }

    #[test]
    fn test_all_github_and_slack_variants_and_standalone_db_url_and_truncated_pem() {
        let tokens = [
            format!("{}1234567890abcdefghijklmnop", "gho_"),
            format!("{}1234567890abcdefghijklmnop", "ghu_"),
            format!("{}1234567890abcdefghijklmnop", "ghs_"),
            format!("{}1234567890abcdefghijklmnop", "ghr_"),
            format!("{}1234567890-abcdefghij", "xoxa-"),
            format!("{}1234567890-abcdefghij", "xoxp-"),
            format!("{}1234567890-abcdefghij", "xoxr-"),
            format!("{}1234567890-abcdefghij", "xoxs-"),
        ];
        let combined = tokens.join(" ");
        let res = redact_secrets(&combined);
        assert_eq!(res.findings_count, 8);
        for tok in &tokens {
            assert!(!res.redacted_text.contains(tok));
        }

        let standalone_db = "psql postgres://alice:mySecretPwd99@db.internal:5432/app";
        let db_res = redact_secrets(standalone_db);
        assert_eq!(db_res.findings_count, 1);
        assert!(!db_res.redacted_text.contains("mySecretPwd99"));
        assert!(db_res.redacted_text.contains("@db.internal:5432/app"));

        let truncated_pem = [
            "key:\n",
            "-----",
            "BEGIN ",
            "OPENSSH PRIVATE ",
            "KEY-----\n",
            "b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\nnext line: ok",
        ]
        .concat();
        let pem_res = redact_secrets(&truncated_pem);
        assert_eq!(pem_res.findings_count, 1);
        assert!(!pem_res.redacted_text.contains("b3BlbnNzaC1rZXktdjE"));
        assert!(pem_res.redacted_text.contains("next line: ok"));
    }
}
