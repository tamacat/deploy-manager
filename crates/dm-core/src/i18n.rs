//! 表示言語の切り替え（日本語 / 英語）。
//!
//! 利用者に見える文（エラー・警告・指摘・操作の説明・コミットのメッセージなど）は [`tr!`](crate::tr) で
//! 日本語と英語を並べて書き、実行時の表示言語で選ぶ。
//!
//! - 表示言語はプロセスに 1 つ。CLI・MCP は環境変数 `DM_LANG`（`ja` / `en`）、GUI は画面の設定から
//!   [`set_language`] で受け取る。既定は日本語
//! - 静的な文（操作の説明など）は [`Text`] に両方を持たせ、使うときに [`Text::get`] で選ぶ
//! - 言語を足すときは [`Language`] に値を足し、`tr!` と `Text` の引数を増やす

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    Japanese = 0,
    English = 1,
}

impl Language {
    /// `ja` / `en`（`en-US` なども可）。それ以外は日本語
    pub fn parse(code: &str) -> Language {
        if code.trim().to_ascii_lowercase().starts_with("en") { Language::English } else { Language::Japanese }
    }
    pub fn code(self) -> &'static str {
        match self {
            Language::Japanese => "ja",
            Language::English => "en",
        }
    }
}

static LANGUAGE: AtomicU8 = AtomicU8::new(Language::Japanese as u8);

thread_local! {
    /// テストなど、スレッドだけで言語を切り替えるとき（[`with_language`]）
    static THREAD_LANGUAGE: Cell<Option<Language>> = const { Cell::new(None) };
}

/// プロセスの表示言語を決める
pub fn set_language(lang: Language) {
    LANGUAGE.store(lang as u8, Ordering::Relaxed);
}

/// 環境変数 `DM_LANG` から表示言語を決める（無ければ日本語のまま）。CLI・MCP の起動時に呼ぶ
pub fn init_from_env() {
    if let Ok(v) = std::env::var("DM_LANG")
        && !v.trim().is_empty()
    {
        set_language(Language::parse(&v));
    }
}

pub fn current() -> Language {
    if let Some(l) = THREAD_LANGUAGE.with(Cell::get) {
        return l;
    }
    if LANGUAGE.load(Ordering::Relaxed) == Language::English as u8 { Language::English } else { Language::Japanese }
}

pub fn is_english() -> bool {
    current() == Language::English
}

/// このスレッドだけ言語を切り替えて `f` を実行する（テスト・並行する要求ごとの言語）
pub fn with_language<T>(lang: Language, f: impl FnOnce() -> T) -> T {
    let before = THREAD_LANGUAGE.with(|l| l.replace(Some(lang)));
    let out = f();
    THREAD_LANGUAGE.with(|l| l.set(before));
    out
}

/// 静的な文の日本語と英語（操作の説明など）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub ja: &'static str,
    pub en: &'static str,
}

impl Text {
    pub const fn new(ja: &'static str, en: &'static str) -> Self {
        Text { ja, en }
    }
    /// 表示言語の文
    pub fn get(&self) -> &'static str {
        if is_english() { self.en } else { self.ja }
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.get())
    }
}

/// 表示言語に応じて日本語か英語の書式で文字列を作る。
/// `tr!("{name} を読めません", "Cannot read {name}")` のように、書式と引数は `format!` と同じ。
#[macro_export]
macro_rules! tr {
    ($ja:literal, $en:literal $(,)?) => {
        if $crate::i18n::is_english() { format!($en) } else { format!($ja) }
    };
    ($ja:literal, $en:literal, $($arg:tt)+) => {
        if $crate::i18n::is_english() { format!($en, $($arg)+) } else { format!($ja, $($arg)+) }
    };
}

/// 静的な文の [`Text`] を作る
#[macro_export]
macro_rules! text {
    ($ja:literal, $en:literal $(,)?) => {
        $crate::i18n::Text::new($ja, $en)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_language() {
        let name = "pom.xml";
        let ja = with_language(Language::Japanese, || tr!("{name} を読めません（{}）", "Cannot read {name} ({})", 1));
        let en = with_language(Language::English, || tr!("{name} を読めません（{}）", "Cannot read {name} ({})", 1));
        assert_eq!(ja, "pom.xml を読めません（1）");
        assert_eq!(en, "Cannot read pom.xml (1)");
        let t = text!("収集", "Collect");
        assert_eq!(with_language(Language::English, || t.get()), "Collect");
        assert_eq!(Language::parse("en-US"), Language::English);
        assert_eq!(Language::parse("ja-JP").code(), "ja");
    }
}
