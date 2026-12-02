//! 設定ファイルの読み込み。キー → 値（文字列）の平らな表にする。
//!
//! | 形式 | 判定 | キー |
//! |---|---|---|
//! | Java properties | `*.properties` | そのまま |
//! | dotenv | `.env`、`.env.*`、`*.env` | そのまま |
//! | JSON | `*.json` | `a.b[0].c` |
//! | TOML | `*.toml` | `a.b[0].c` |
//! | その他 | 上記以外 | 内容全体を 1 つの値として扱う（キーは空文字列） |
//!
//! YAML は依存を増やさないため P0 では「その他」として扱う。

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Properties,
    Dotenv,
    Json,
    Toml,
    Text,
}

impl Format {
    pub fn detect(file_name: &str) -> Format {
        let lower = file_name.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or(&lower);
        if base.ends_with(".properties") {
            Format::Properties
        } else if base == ".env" || base.starts_with(".env.") || base.ends_with(".env") {
            Format::Dotenv
        } else if base.ends_with(".json") {
            Format::Json
        } else if base.ends_with(".toml") {
            Format::Toml
        } else {
            Format::Text
        }
    }

    pub fn is_structured(&self) -> bool {
        !matches!(self, Format::Text)
    }
}

/// 内容を読み、キー → 値にする。構造化形式で読めなかった場合はエラー。
pub fn parse(format: Format, text: &str) -> Result<BTreeMap<String, String>, String> {
    match format {
        Format::Properties => Ok(parse_properties(text)),
        Format::Dotenv => Ok(parse_dotenv(text)),
        Format::Json => {
            let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let mut out = BTreeMap::new();
            flatten_json("", &v, &mut out);
            Ok(out)
        }
        Format::Toml => {
            let t: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
            let mut out = BTreeMap::new();
            for (k, v) in &t {
                flatten_toml(k, v, &mut out);
            }
            Ok(out)
        }
        Format::Text => Ok(BTreeMap::from([(String::new(), text.to_string())])),
    }
}

/// Java の properties 形式（継続行、`#`/`!` コメント、`=`/`:`/空白の区切り、主なエスケープ）。
pub fn parse_properties(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut logical = String::new();
    for raw in text.lines() {
        let line = raw.trim_start();
        if logical.is_empty() && (line.is_empty() || line.starts_with('#') || line.starts_with('!')) {
            continue;
        }
        let trailing = line.chars().rev().take_while(|c| *c == '\\').count();
        if trailing % 2 == 1 {
            logical.push_str(&line[..line.len() - 1]);
            continue;
        }
        logical.push_str(line);
        let (k, v) = split_property(&logical);
        out.insert(unescape_properties(&k), unescape_properties(&v));
        logical.clear();
    }
    if !logical.is_empty() {
        let (k, v) = split_property(&logical);
        out.insert(unescape_properties(&k), unescape_properties(&v));
    }
    out
}

fn split_property(line: &str) -> (String, String) {
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '=' | ':' => return (line[..i].trim_end().to_string(), line[i + 1..].trim_start().to_string()),
            c if c.is_whitespace() => {
                let rest = line[i..].trim_start();
                let rest = rest.strip_prefix(['=', ':']).map(str::trim_start).unwrap_or(rest);
                return (line[..i].to_string(), rest.to_string());
            }
            _ => {}
        }
    }
    (line.to_string(), String::new())
}

fn unescape_properties(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => {
                        out.push_str("\\u");
                        out.push_str(&hex);
                    }
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// dotenv 形式（`export` 接頭辞、`"…"`（エスケープあり）、`'…'`（そのまま）、行末コメント）。
pub fn parse_dotenv(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        let value = if let Some(inner) = v.strip_prefix('"') {
            let end = find_closing_quote(inner).unwrap_or(inner.len());
            inner[..end].replace("\\n", "\n").replace("\\\"", "\"").replace("\\\\", "\\")
        } else if let Some(inner) = v.strip_prefix('\'') {
            inner[..inner.find('\'').unwrap_or(inner.len())].to_string()
        } else {
            match v.find(" #") {
                Some(i) => v[..i].trim_end().to_string(),
                None => v.to_string(),
            }
        };
        out.insert(k.trim().to_string(), value);
    }
    out
}

fn find_closing_quote(s: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(i),
            _ => {}
        }
    }
    None
}

fn join_key(prefix: &str, key: &str) -> String {
    if prefix.is_empty() { key.to_string() } else { format!("{prefix}.{key}") }
}

fn flatten_json(prefix: &str, v: &serde_json::Value, out: &mut BTreeMap<String, String>) {
    use serde_json::Value;
    match v {
        Value::Object(m) if !m.is_empty() => {
            for (k, child) in m {
                flatten_json(&join_key(prefix, k), child, out);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            for (i, child) in a.iter().enumerate() {
                flatten_json(&format!("{prefix}[{i}]"), child, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        other => {
            out.insert(prefix.to_string(), other.to_string());
        }
    }
}

fn flatten_toml(prefix: &str, v: &toml::Value, out: &mut BTreeMap<String, String>) {
    use toml::Value;
    match v {
        Value::Table(t) if !t.is_empty() => {
            for (k, child) in t {
                flatten_toml(&join_key(prefix, k), child, out);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            for (i, child) in a.iter().enumerate() {
                flatten_toml(&format!("{prefix}[{i}]"), child, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        other => {
            out.insert(prefix.to_string(), other.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_formats() {
        assert_eq!(Format::detect("app.properties"), Format::Properties);
        assert_eq!(Format::detect("sub/.env"), Format::Dotenv);
        assert_eq!(Format::detect(".env.local"), Format::Dotenv);
        assert_eq!(Format::detect("prod.env"), Format::Dotenv);
        assert_eq!(Format::detect("a.JSON"), Format::Json);
        assert_eq!(Format::detect("a.toml"), Format::Toml);
        assert_eq!(Format::detect("application.yml"), Format::Text);
    }

    #[test]
    fn parses_properties() {
        let p = parse_properties(
            "# comment\n! also\n a = 1\nb:2\nc 3\nmulti = one \\\n    two\nesc\\ key = x\\ty\nuni = \\u3042\nempty=\n",
        );
        assert_eq!(p["a"], "1");
        assert_eq!(p["b"], "2");
        assert_eq!(p["c"], "3");
        assert_eq!(p["multi"], "one two");
        assert_eq!(p["esc key"], "x\ty");
        assert_eq!(p["uni"], "あ");
        assert_eq!(p["empty"], "");
        assert_eq!(p.len(), 7);
    }

    #[test]
    fn parses_dotenv() {
        let p = parse_dotenv("# c\nexport A=1\nB=\"x # not comment\\n\"\nC='raw\\n'\nD=plain # comment\nE=\n");
        assert_eq!(p["A"], "1");
        assert_eq!(p["B"], "x # not comment\n");
        assert_eq!(p["C"], "raw\\n");
        assert_eq!(p["D"], "plain");
        assert_eq!(p["E"], "");
    }

    #[test]
    fn flattens_json_and_toml() {
        let j = parse(Format::Json, r#"{"db":{"url":"x","pool":5},"hosts":["a","b"],"e":{},"n":null}"#).unwrap();
        assert_eq!(j["db.url"], "x");
        assert_eq!(j["db.pool"], "5");
        assert_eq!(j["hosts[1]"], "b");
        assert_eq!(j["e"], "{}");
        assert_eq!(j["n"], "null");
        let t = parse(Format::Toml, "[db]\nurl = \"x\"\npool = 5\n[[svc]]\nname = \"a\"\n").unwrap();
        assert_eq!(t["db.url"], "x");
        assert_eq!(t["db.pool"], "5");
        assert_eq!(t["svc[0].name"], "a");
        assert!(parse(Format::Json, "{").is_err());
    }
}
