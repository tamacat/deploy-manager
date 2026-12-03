//! 版・タグの形との照合（docs/adr/0012）。
//!
//! - glob（`versions`）: `*` だけを使える（例: `1.7.*`、`2.0*`）
//! - 形（`release_tag`、イメージの `tags`）: `{version}` `{date}` `{upstream.<name>}` を含む文字列。
//!   `{date}` は 8 桁の数字、それ以外は英数字と `._+-` の 1 文字以上に一致する

use std::cmp::Ordering;
use std::collections::BTreeMap;

/// `*` だけの glob との照合。
pub fn glob_match(glob: &str, s: &str) -> bool {
    fn go(g: &[u8], s: &[u8]) -> bool {
        match g.split_first() {
            None => s.is_empty(),
            Some((b'*', rest)) => (0..=s.len()).any(|i| go(rest, &s[i..])),
            Some((c, rest)) => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    go(glob.as_bytes(), s.as_bytes())
}

enum Seg<'a> {
    Lit(&'a str),
    Var(&'a str),
}

fn segments(pattern: &str) -> Option<Vec<Seg<'_>>> {
    let mut out = Vec::new();
    let mut rest = pattern;
    while let Some(i) = rest.find('{') {
        if i > 0 {
            out.push(Seg::Lit(&rest[..i]));
        }
        let after = &rest[i + 1..];
        let j = after.find('}')?;
        out.push(Seg::Var(&after[..j]));
        rest = &after[j + 1..];
    }
    if !rest.is_empty() {
        out.push(Seg::Lit(rest));
    }
    Some(out)
}

fn var_char(name: &str, c: u8) -> bool {
    if name == "date" {
        c.is_ascii_digit()
    } else {
        c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'+' | b'-')
    }
}

/// 形に一致すれば、置き換えの名前 → 値を返す。置き換えの無い形は文字列が同じときだけ一致する。
pub fn match_pattern(pattern: &str, s: &str) -> Option<BTreeMap<String, String>> {
    fn go<'a>(segs: &[Seg<'_>], s: &'a str, vars: &mut Vec<(String, &'a str)>) -> bool {
        match segs.split_first() {
            None => s.is_empty(),
            Some((Seg::Lit(l), rest)) => s.strip_prefix(l).is_some_and(|t| go(rest, t, vars)),
            Some((Seg::Var(name), rest)) => {
                let max = s.bytes().take_while(|c| var_char(name, *c)).count();
                let range: Vec<usize> = if *name == "date" { vec![8] } else { (1..=max).rev().collect() };
                for n in range.into_iter().filter(|n| *n <= max) {
                    vars.push((name.to_string(), &s[..n]));
                    if go(rest, &s[n..], vars) {
                        return true;
                    }
                    vars.pop();
                }
                false
            }
        }
    }
    let segs = segments(pattern)?;
    let mut vars = Vec::new();
    if !go(&segs, s, &mut vars) {
        return None;
    }
    let mut out = BTreeMap::new();
    for (k, v) in vars {
        // 同じ名前が 2 回出る形では、値がそろっているときだけ一致とする
        if out.get(&k).is_some_and(|prev: &String| prev != v) {
            return None;
        }
        out.insert(k, v.to_string());
    }
    Some(out)
}

/// 置き換えを含まない形（`latest`、`1.7` など。動くタグ）か。
pub fn is_literal(pattern: &str) -> bool {
    !pattern.contains('{')
}

/// 形の置き換えを値で埋める。値の無い置き換えがあれば None。
pub fn render(pattern: &str, vars: &BTreeMap<String, String>) -> Option<String> {
    let mut out = String::new();
    for seg in segments(pattern)? {
        match seg {
            Seg::Lit(l) => out.push_str(l),
            Seg::Var(v) => out.push_str(vars.get(v)?),
        }
    }
    Some(out)
}

/// 版の比較（数字の並びは数として、それ以外は文字列として比べる）。`1.10` > `1.9`、`1.7.0-b20261121` > `1.7.0-b20261120`。
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let digit = bytes[i].is_ascii_digit();
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() == digit {
                i += 1;
            }
            out.push((digit, &s[start..i]));
        }
        out
    }
    let (pa, pb) = (parts(a), parts(b));
    for (x, y) in pa.iter().zip(pb.iter()) {
        let ord = match (x, y) {
            ((true, x), (true, y)) => {
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            ((_, x), (_, y)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    pa.len().cmp(&pb.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("1.7.*", "1.7.0-b20261121"));
        assert!(!glob_match("1.7.*", "1.6.1"));
        assert!(glob_match("1.5*", "1.5") && glob_match("1.5*", "1.5.2-tc9.0.124"));
        assert!(glob_match("*", "") && !glob_match("a", "ab"));
    }

    #[test]
    fn patterns() {
        let m = match_pattern("v{version}", "v1.7.0-b20261121").unwrap();
        assert_eq!(m["version"], "1.7.0-b20261121");
        assert!(match_pattern("v{version}", "1.7.0").is_none());
        let m = match_pattern("{upstream.zabbix}-alpine-b{date}", "7.0.32-alpine-b20261202").unwrap();
        assert_eq!((m["upstream.zabbix"].as_str(), m["date"].as_str()), ("7.0.32", "20261202"));
        assert!(match_pattern("{upstream.zabbix}-alpine-b{date}", "7.0-latest").is_none());
        assert!(match_pattern("{upstream.zabbix}-alpine-b{date}", "7.0.32-alpine-b2026120").is_none());
        assert_eq!(match_pattern("latest", "latest"), Some(BTreeMap::new()));
        assert!(match_pattern("1.7", "1.7.0").is_none());
        // 版にハイフンを含む場合も後ろの固定部分に合わせて切る
        let m = match_pattern("{version}-alpine", "1.0-rc1-alpine").unwrap();
        assert_eq!(m["version"], "1.0-rc1");
        assert!(match_pattern("{version}", "a/b").is_none());
        let vars = BTreeMap::from([("version".to_string(), "1.7.0".to_string())]);
        assert_eq!(render("v{version}", &vars).as_deref(), Some("v1.7.0"));
        assert_eq!(render("{date}", &vars), None);
        assert!(is_literal("1.7") && !is_literal("{version}"));
    }

    #[test]
    fn versions() {
        assert_eq!(compare_versions("1.10", "1.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.7.0-b20261121", "1.7.0-b20261120"), Ordering::Greater);
        assert_eq!(compare_versions("7.0.32", "7.0.32"), Ordering::Equal);
        assert_eq!(compare_versions("1.5", "1.5.2-tc9.0.124"), Ordering::Less);
        assert_eq!(compare_versions("2.0-b20261202", "2.0-b20261130"), Ordering::Greater);
    }
}
