//! 識別子の規則とハッシュ。

use sha2::{Digest, Sha256};

/// プロジェクト・App・環境・リポジトリ・Forge 接続の ID として使える文字列か。
/// 英小文字・数字で始まり、英小文字・数字・`-`・`_` のみ、64 文字以内。
pub fn is_valid_id(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// SHA-256 の 16 進文字列。
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 内容から作る短い安定 ID（`prefix-` + SHA-256 の先頭 12 桁）。
pub fn stable_id(prefix: &str, parts: &[&str]) -> String {
    let joined = parts.join("\u{1f}");
    format!("{prefix}-{}", &sha256_hex(joined.as_bytes())[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids() {
        assert!(is_valid_id("web-api"));
        assert!(is_valid_id("prod"));
        assert!(is_valid_id("app_1"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("-x"));
        assert!(!is_valid_id("Web"));
        assert!(!is_valid_id("a/b"));
        assert!(!is_valid_id("a.b"));
    }

    #[test]
    fn stable_id_is_deterministic() {
        assert_eq!(stable_id("F", &["a", "b"]), stable_id("F", &["a", "b"]));
        assert_ne!(stable_id("F", &["a", "b"]), stable_id("F", &["ab"]));
        assert_eq!(stable_id("F", &["x"]).len(), 2 + 12);
    }
}
