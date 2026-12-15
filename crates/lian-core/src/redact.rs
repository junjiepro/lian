use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactOptions {
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub anonymize_paths: bool,
}

impl Default for RedactOptions {
    fn default() -> Self {
        Self {
            anonymize_paths: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactionReport {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
}

fn default_true() -> bool {
    true
}
fn is_true(value: &bool) -> bool {
    *value
}
fn is_zero(value: &usize) -> bool {
    *value == 0
}

pub fn redact_text_default(input: &str) -> (String, RedactionReport) {
    redact_text(input, RedactOptions::default())
}

/// One forward scan. Whole secrets take precedence over token/path matches inside them.
/// Categories are unique in encounter order; already-redacted values are left intact.
pub fn redact_text(input: &str, opts: RedactOptions) -> (String, RedactionReport) {
    redact_text_bounded(input, opts, usize::MAX)
}

/// Never split a replacement or count a redaction omitted by the output budget.
pub fn redact_text_bounded(
    input: &str,
    opts: RedactOptions,
    max_bytes: usize,
) -> (String, RedactionReport) {
    let mut output = String::with_capacity(input.len().min(max_bytes));
    let mut report = RedactionReport::default();
    let (mut at, mut copied) = (0, 0);
    while at < input.len() {
        let rest = &input[at..];
        let found = private_key(rest)
            .or_else(|| boundary(input, at).then(|| authorization(rest)).flatten())
            .or_else(|| boundary(input, at).then(|| url_credentials(rest)).flatten())
            .or_else(|| {
                boundary(input, at)
                    .then(|| secret_assignment(rest))
                    .flatten()
            })
            .or_else(|| boundary(input, at).then(|| token(rest)).flatten())
            .or_else(|| {
                (opts.anonymize_paths && boundary(input, at))
                    .then(|| home_path(rest))
                    .flatten()
            });
        if let Some((length, replacement, category)) = found {
            if !append_bounded(&mut output, &input[copied..at], max_bytes)
                || replacement.len() > max_bytes.saturating_sub(output.len())
            {
                return (output, report);
            }
            output.push_str(&replacement);
            at += length;
            copied = at;
            report.count += 1;
            if !report.categories.iter().any(|c| c == category) {
                report.categories.push(category.into());
            }
        } else {
            at += rest.chars().next().unwrap().len_utf8();
        }
    }
    append_bounded(&mut output, &input[copied..], max_bytes);
    (output, report)
}

fn append_bounded(output: &mut String, text: &str, max_bytes: usize) -> bool {
    let mut end = text.len().min(max_bytes.saturating_sub(output.len()));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&text[..end]);
    end == text.len()
}

type Match = (usize, String, &'static str);
fn replacement(length: usize, category: &'static str) -> Match {
    (length, format!("[REDACTED:{category}]"), category)
}
fn boundary(input: &str, at: usize) -> bool {
    // A unified-diff deletion marker is not part of the following token or key.
    if input.as_bytes().get(at.wrapping_sub(1)) == Some(&b'-')
        && (at == 1 || input.as_bytes().get(at.wrapping_sub(2)) == Some(&b'\n'))
    {
        return true;
    }
    input[..at]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | '-'))
}
fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}
fn horizontal(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}
fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(|b| horizontal(*b)) {
        at += 1;
    }
    at
}

fn private_key(input: &str) -> Option<Match> {
    let rest = input.strip_prefix("-----BEGIN ")?;
    let header = rest.find("-----")?;
    let label = &rest[..header];
    if label.len() > 64
        || !label.ends_with("PRIVATE KEY")
        || !label.bytes().all(|b| b.is_ascii_uppercase() || b == b' ')
    {
        return None;
    }
    let start = 11 + header + 5;
    let end_marker = format!("-----END {label}-----");
    // An unfinished/truncated key is still secret, not an excuse to export its body.
    let length = input[start..]
        .find(&end_marker)
        .map_or(input.len(), |end| start + end + end_marker.len());
    Some(replacement(length, "private_key"))
}

fn authorization(input: &str) -> Option<Match> {
    let bytes = input.as_bytes();
    let key_quote = bytes.first().copied().filter(|b| matches!(b, b'\'' | b'"'));
    let key_start = usize::from(key_quote.is_some());
    let mut key_end = key_start + 13;
    if !input
        .get(key_start..key_end)?
        .eq_ignore_ascii_case("authorization")
    {
        return None;
    }
    if let Some(quote) = key_quote {
        if bytes.get(key_end) != Some(&quote) {
            return None;
        }
        key_end += 1;
    }
    let colon = skip_space(bytes, key_end);
    if bytes.get(colon) != Some(&b':') {
        return None;
    }
    let mut start = skip_space(bytes, colon + 1);
    let value_quoted = bytes.get(start).is_some_and(|b| matches!(b, b'\'' | b'"'));
    start += usize::from(value_quoted);
    let scheme = ["Bearer", "Basic"].into_iter().find(|scheme| {
        input
            .get(start..start + scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
            && bytes
                .get(start + scheme.len())
                .is_some_and(|b| horizontal(*b))
    })?;
    let value = skip_space(bytes, start + scheme.len());
    if input[value..].starts_with("[REDACTED:") {
        return None;
    }
    let end = bytes[value..]
        .iter()
        .position(|b| b.is_ascii_whitespace() || b"\"',;)]}<>`".contains(b))
        .map_or(input.len(), |end| value + end);
    (end > value).then(|| {
        let prefix = if key_quote.is_some() || value_quoted {
            &input[..start]
        } else {
            "Authorization: "
        };
        (end, format!("{prefix}{scheme} [REDACTED:auth]"), "auth")
    })
}

fn url_credentials(input: &str) -> Option<Match> {
    let bytes = input.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() {
        return None;
    }
    let scheme = bytes
        .iter()
        .position(|b| !b.is_ascii_alphanumeric() && !b"+.-".contains(b))?;
    if input.get(scheme..scheme + 3) != Some("://") {
        return None;
    }
    let start = scheme + 3;
    let authority_end = bytes[start..]
        .iter()
        .position(|b| b.is_ascii_whitespace() || b"/?#\\\"'<>`)".contains(b))
        .map_or(input.len(), |end| start + end);
    let authority = &input[start..authority_end];
    let at = authority.rfind('@')?;
    let colon = authority[..at].find(':')?;
    if colon == 0
        || colon + 1 == at
        || at + 1 == authority.len()
        || authority.starts_with("[REDACTED:")
    {
        return None;
    }
    Some((
        start + at,
        format!("{}[REDACTED:credentials]", &input[..start]),
        "url_credentials",
    ))
}

fn secret_assignment(input: &str) -> Option<Match> {
    let bytes = input.as_bytes();
    if !bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return None;
    }
    let key_end = bytes
        .iter()
        .position(|b| !b.is_ascii_alphanumeric() && *b != b'_')
        .unwrap_or(bytes.len());
    let key = &input[..key_end];
    let secret = ["PRIVATE_KEY", "API_KEY", "SECRET", "TOKEN", "PASSWORD"]
        .iter()
        .any(|suffix| {
            key.len() >= suffix.len()
                && key[key.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        });
    if !secret {
        return None;
    }
    let equals = skip_space(bytes, key_end);
    if bytes.get(equals) != Some(&b'=') {
        return None;
    }
    let mut start = skip_space(bytes, equals + 1);
    let quote = bytes
        .get(start)
        .copied()
        .filter(|b| matches!(b, b'\'' | b'"'));
    if quote.is_some() {
        start += 1;
    }
    if input[start..].starts_with("[REDACTED:") {
        return None;
    }
    if let Some((length, marker, category)) = private_key(&input[start..]) {
        return Some((
            start + length,
            format!("{}{marker}", &input[..start]),
            category,
        ));
    }
    let mut end = start;
    let mut escaped = false;
    while let Some(&byte) = bytes.get(end) {
        if quote.is_none() && matches!(byte, b'\r' | b'\n') {
            break;
        }
        if let Some(quote) = quote {
            if byte == quote && !escaped {
                break;
            }
        } else if byte.is_ascii_whitespace() || matches!(byte, b'\"' | b'\'') {
            break;
        }
        escaped = byte == b'\\' && !escaped;
        end += 1;
    }
    if input[start..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
        < 8
    {
        return None;
    }
    Some((
        end,
        format!("{}[REDACTED:secret]", &input[..start]),
        "secret",
    ))
}

fn token(input: &str) -> Option<Match> {
    let bytes = input.as_bytes();
    let end = bytes.iter().position(|b| !word(*b)).unwrap_or(bytes.len());
    if input.starts_with("eyJ") {
        let second = end + 1;
        if end < 8 || bytes.get(end) != Some(&b'.') {
            return None;
        }
        let middle = bytes[second..]
            .iter()
            .position(|b| !word(*b))
            .unwrap_or(bytes.len() - second);
        let third = second + middle + 1;
        if middle < 8 || bytes.get(third - 1) != Some(&b'.') {
            return None;
        }
        let signature = bytes[third..]
            .iter()
            .position(|b| !word(*b))
            .unwrap_or(bytes.len() - third);
        if signature >= 16
            && !(bytes.get(third + signature) == Some(&b'.')
                && bytes.get(third + signature + 1).is_some_and(|b| word(*b)))
        {
            return Some(replacement(third + signature, "token"));
        }
        return None;
    }
    let prefix = [
        "sk-ant-",
        "sk-proj-",
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "AKIA",
        "ASIA",
        "AIza",
        "sbp_",
        "sb_secret_",
        "npm_",
        "pypi-",
    ]
    .into_iter()
    .find(|p| input.starts_with(p))?;
    if end < prefix.len() + 16 {
        return None;
    }
    if matches!(prefix, "AKIA" | "ASIA")
        && (end != 20
            || !bytes[4..end]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
    {
        return None;
    }
    Some(replacement(end, "token"))
}

fn home_path(input: &str) -> Option<Match> {
    if input.starts_with("/data/home/") {
        return Some((11, "~/".into(), "home_path"));
    }
    let (start, separator, replacement) = if input.starts_with("/Users/") {
        (7, b'/', "~/")
    } else if input.starts_with("/home/") {
        (6, b'/', "~/")
    } else if input
        .get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("C:\\Users\\"))
    {
        (9, b'\\', "~\\")
    } else {
        return None;
    };
    let username = input.as_bytes()[start..].iter().position(|b| {
        *b == separator || (separator == b'/' && b.is_ascii_whitespace()) || b"\"'<>".contains(b)
    })?;
    if username == 0 || input.as_bytes()[start + username] != separator {
        return None;
    }
    Some((start + username + 1, replacement.into(), "home_path"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_whole_bounded_and_idempotent_without_corrupting_prose() {
        let input = "中文\n-----BEGIN RSA PRIVATE KEY-----\nsecret\n-----END RSA PRIVATE KEY-----\naUtHoRiZaTiOn: bAsIc dXNlcjpwYXNz\nAuthorization: BEARER opaque-value\npostgres://user:long-password@host/db\nOPENAI_API_KEY=\"abcdefgh12345678\" DB_PASSWORD='long value here'\n/home/alice/repo /Users/bob/repo /data/home/repo C:\\Users\\Jane\\repo";
        let (text, report) = redact_text_default(input);
        assert!(text.contains("[REDACTED:private_key]"));
        assert!(text.contains("Authorization: Basic [REDACTED:auth]"));
        assert!(text.contains("Authorization: Bearer [REDACTED:auth]"));
        assert!(text.contains("postgres://[REDACTED:credentials]@host/db"));
        assert!(
            text.contains("OPENAI_API_KEY=\"[REDACTED:secret]\" DB_PASSWORD='[REDACTED:secret]'")
        );
        assert!(text.ends_with("~/repo ~/repo ~/repo ~\\repo"));
        assert_eq!(report.count, 10);
        assert_eq!(
            report.categories,
            [
                "private_key",
                "auth",
                "url_credentials",
                "secret",
                "home_path"
            ]
        );
        assert_eq!(
            redact_text_default(&text),
            (text.clone(), RedactionReport::default())
        );
        for scheme in ["Bearer", "Basic"] {
            let input = format!(r#"{{"Authorization": "{scheme} synthetic-opaque-credential"}}"#);
            let expected = format!(r#"{{"Authorization": "{scheme} [REDACTED:auth]"}}"#);
            let (redacted, report) = redact_text_default(&input);
            assert_eq!(redacted, expected);
            assert_eq!(report.count, 1);
            assert_eq!(report.categories, ["auth"]);
            assert!(serde_json::from_str::<serde_json::Value>(&redacted).is_ok());
            assert_eq!(redact_text_default(&redacted).1.count, 0);
            let (bounded, report) =
                redact_text_bounded(&input, RedactOptions::default(), expected.len() - 2);
            assert_eq!(bounded, expected[..expected.len() - 2]);
            assert_eq!(report.count, 1);
            let (bounded, report) =
                redact_text_bounded(&input, RedactOptions::default(), expected.len() - 3);
            assert!(!bounded.contains("[REDACTED:"));
            assert_eq!(report.count, 0);
        }
        for (input, expected) in [
            (
                "'Authorization': 'Basic synthetic-opaque-credential'",
                "'Authorization': 'Basic [REDACTED:auth]'",
            ),
            (
                "Authorization: \"Bearer synthetic-opaque-credential\"",
                "Authorization: \"Bearer [REDACTED:auth]\"",
            ),
            (
                "\"Authorization\": Bearer synthetic-opaque-credential",
                "\"Authorization\": Bearer [REDACTED:auth]",
            ),
        ] {
            let (redacted, report) = redact_text_default(input);
            assert_eq!(redacted, expected);
            assert_eq!(report.count, 1);
            assert_eq!(redact_text_default(&redacted).1.count, 0);
        }
        for prefix in [
            "sk-",
            "sk-ant-",
            "sk-proj-",
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "github_pat_",
            "glpat-",
            "xoxb-",
            "xoxp-",
            "AIza",
            "sbp_",
            "sb_secret_",
            "npm_",
            "pypi-",
        ] {
            let secret = format!("{prefix}0123456789abcdefghijklmnop");
            assert_eq!(
                redact_text_default(&format!("({secret})")).0,
                "([REDACTED:token])"
            );
            assert_eq!(redact_text_default(&format!("prefix{secret}")).1.count, 0);
        }
        for secret in [
            "AKIA0123456789ABCDEF",
            "ASIA0123456789ABCDEF",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijklmnop0123456789",
        ] {
            assert_eq!(redact_text_default(secret).0, "[REDACTED:token]");
        }
        let diff = "-TOKEN=0123456789abcdef\n+TOKEN=abcdef0123456789\n-ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
        let (redacted, report) = redact_text_default(diff);
        assert_eq!(
            redacted,
            "-TOKEN=[REDACTED:secret]\n+TOKEN=[REDACTED:secret]\n-[REDACTED:token]\n"
        );
        assert_eq!(report.count, 3);
        assert_eq!(report.categories, ["secret", "token"]);
        assert_eq!(redact_text_default(&redacted).1.count, 0);
        let first_line = "-TOKEN=[REDACTED:secret]\n";
        let (bounded, report) =
            redact_text_bounded(diff, RedactOptions::default(), first_line.len());
        assert_eq!(bounded, first_line);
        assert_eq!(report.count, 1);
        assert_eq!(report.categories, ["secret"]);
        assert_eq!(
            redact_text_bounded("中文", RedactOptions::default(), 4).0,
            "中"
        );
        let prose = "sk-project sk-ant-example ghp_short eyJfoo.bar.baz me@example.com https://example.com/path MY_TOKEN=short TOKENIZER=abcdefgh12345678";
        assert_eq!(redact_text_default(prose).0, prose);
        assert_eq!(
            redact_text(
                "/home/alice/repo",
                RedactOptions {
                    anonymize_paths: false
                }
            )
            .0,
            "/home/alice/repo"
        );
        assert_eq!(
            redact_text_default("-----BEGIN PRIVATE KEY-----\nunfinished").0,
            "[REDACTED:private_key]"
        );
        assert_eq!(
            redact_text_default("clientSecret=abcdefgh12345678").0,
            "clientSecret=[REDACTED:secret]"
        );
        let pem = [
            "-----BEGIN PRIVATE KEY-----",
            "fixture-only",
            "-----END PRIVATE KEY-----",
        ]
        .join("\n");
        assert_eq!(
            redact_text_default(&format!("PRIVATE_KEY=\"{pem}\"")).0,
            "PRIVATE_KEY=\"[REDACTED:private_key]\""
        );
    }
}
