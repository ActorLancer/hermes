//! 敏感信息脱敏模块，用于在日志、错误信息或其他输出中隐藏密码、令牌等敏感数据，
//! 防止铭感信息被泄露

// 完全脱敏
pub fn redact_secret(value: &str) -> &'static str {
    if value.is_empty() { "" } else { "[REDACTED]" }
}

// 部分脱敏
// 保留令牌首尾，隐藏中间部分，便于调试和日志记录
pub fn mask_token(value: &str) -> String {
    if value.chars().count() <= 8 {
        return "[REDACTED]".to_string();
    }

    let prefix: String = value.chars().take(4).collect();
    let suffix: String = value
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect();

    format!("{prefix}...[REDACTED]...{suffix}")
}

pub fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "password",
        "token",
        "authorization",
        "cookie",
        "database_url",
        "private_key",
        "secret",
        "mnemonic",
        "jwt",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

pub fn redact_field(key: &str, value: &str) -> String {
    if is_sensitive_key(key) {
        return redact_secret(value).to_string();
    }

    if key.to_ascii_lowercase().contains("token") {
        return mask_token(value);
    }

    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::{is_sensitive_key, mask_token, redact_field, redact_secret};

    #[test]
    fn redact_secret_masks_non_empty_values() {
        assert_eq!(redact_secret("password123"), "[REDACTED]");
        assert_eq!(redact_secret("token_abc"), "[REDACTED]");
        assert_eq!(redact_secret(""), "");
    }

    #[test]
    fn mask_token_masks_short_tokens() {
        assert_eq!(mask_token("abcd"), "[REDACTED]");
        assert_eq!(mask_token("12345678"), "[REDACTED]");
    }

    #[test]
    fn mask_token_keeps_token_edges() {
        let masked = mask_token("abcd1234efgh5678");
        assert_eq!(masked, "abcd...[REDACTED]...5678");
        assert!(!masked.contains("1234efgh"));
    }

    #[test]
    fn detects_sensitive_keys() {
        assert!(is_sensitive_key("database_url"));
        assert!(is_sensitive_key("Authorization"));
        assert!(is_sensitive_key("user_private_key"));
        assert!(!is_sensitive_key("request_id"));
    }

    #[test]
    fn redact_field_uses_key_policy() {
        assert_eq!(redact_field("password", "abc"), "[REDACTED]");
        assert_eq!(redact_field("request_id", "req-1"), "req-1");
    }
}
