//! Secret redaction for errors, diagnostics, and metrics.
//!
//! Redaction is best-effort defense in depth, not a guarantee. Callers must
//! still avoid putting secrets into prompts, logs, or error messages.

/// Replaces every known secret value and common bearer-token shapes.
///
/// Secrets are replaced longest-first so a shorter secret that is a substring
/// of a longer one cannot leave part of the longer secret behind.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut output = text.to_string();
    let mut secrets: Vec<&str> = secrets
        .iter()
        .copied()
        .filter(|secret| !secret.is_empty())
        .collect();
    secrets.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    secrets.dedup();
    for secret in secrets {
        output = output.replace(secret, "[REDACTED]");
    }
    redact_bearer_tokens(&output)
}

/// Truncates untrusted provider text and redacts known secrets. The result is
/// safe to include in a diagnostic, but it is still untrusted content.
pub fn sanitize(text: &str, secrets: &[&str], max_chars: usize) -> String {
    let redacted = redact(text, secrets);
    let mut truncated: String = redacted.chars().take(max_chars).collect();
    if redacted.chars().count() > max_chars {
        truncated.push_str("… [truncated]");
    }
    truncated.replace(['\r', '\n'], " ")
}

fn redact_bearer_tokens(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        // HTTP authentication schemes are case-insensitive, so `bearer` must
        // be redacted as well as `Bearer`. Lowercasing only for the search
        // preserves byte offsets into the original text.
        let lower = rest.to_ascii_lowercase();
        let Some(index) = lower.find("bearer") else {
            output.push_str(rest);
            break;
        };
        let after_scheme = &rest[index + "bearer".len()..];
        let boundary = rest[..index].chars().next_back().is_none_or(|character| {
            !character.is_alphanumeric() && character != '_' && character != '-'
        });
        let whitespace = after_scheme
            .chars()
            .take_while(|character| character.is_whitespace())
            .map(char::len_utf8)
            .sum::<usize>();
        if !boundary || whitespace == 0 {
            output.push_str(&rest[..index + "bearer".len()]);
            rest = after_scheme;
            continue;
        }
        output.push_str(&rest[..index]);
        output.push_str("Bearer [REDACTED]");
        let after = &after_scheme[whitespace..];
        let end = after
            .find(|character: char| {
                character.is_whitespace() || character == '"' || character == '\''
            })
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_exact_secrets() {
        let text = "request failed with key sk-test-123 and sk-test-123";
        assert_eq!(
            redact(text, &["sk-test-123"]),
            "request failed with key [REDACTED] and [REDACTED]"
        );
    }

    #[test]
    fn removes_bearer_tokens() {
        assert_eq!(
            redact("Authorization: Bearer abc.def-123", &[]),
            "Authorization: Bearer [REDACTED]"
        );
    }

    #[test]
    fn removes_bearer_tokens_case_insensitively() {
        assert_eq!(
            redact("authorization: bearer abc.def-123", &[]),
            "authorization: Bearer [REDACTED]"
        );
        assert_eq!(redact("bearer\ttabbed", &[]), "Bearer [REDACTED]");
        // A word that merely starts with the scheme name is not a token.
        assert_eq!(
            redact("bearers are not tokens", &[]),
            "bearers are not tokens"
        );
    }

    #[test]
    fn truncates_and_flattens_untrusted_text() {
        let sanitized = sanitize("line one\nline two", &[], 8);
        assert!(sanitized.starts_with("line one"));
        assert!(sanitized.ends_with("[truncated]"));
        assert!(!sanitized.contains('\n'));
    }

    #[test]
    fn empty_secrets_are_ignored() {
        assert_eq!(redact("safe", &[""]), "safe");
    }

    #[test]
    fn replaces_overlapping_secrets_longest_first() {
        let text = "token sk-test-1234567890 end";
        for secrets in [
            ["sk-test-1234567890", "sk-test-123"],
            ["sk-test-123", "sk-test-1234567890"],
        ] {
            assert_eq!(redact(text, &secrets), "token [REDACTED] end");
        }
    }
}
