pub fn prefixed(prefix: &str, key: &str) -> String {
    let normalized_prefix = prefix.trim_matches(':');
    let normalized_key = key.trim_start_matches(':');

    if normalized_prefix.is_empty() {
        return normalized_key.to_string();
    }

    if normalized_key.is_empty() {
        return normalized_prefix.to_string();
    }

    format!("{normalized_prefix}:{normalized_key}")
}

#[cfg(test)]
mod tests {
    use super::prefixed;

    #[test]
    fn builds_prefixed_key() {
        assert_eq!(prefixed("dtp:dev", "auth:token"), "dtp:dev:auth:token");
    }

    #[test]
    fn avoids_duplicate_colons() {
        assert_eq!(prefixed("dtp:dev:", ":k"), "dtp:dev:k");
    }

    #[test]
    fn supports_empty_prefix() {
        assert_eq!(prefixed("", "k"), "k");
    }
}
