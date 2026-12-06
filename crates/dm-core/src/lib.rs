//! deploy-manager のドメインモデル。
//!
//! - [`project`] — 管理リポジトリ（1 プロジェクト = 1 リポジトリ）の読み込みと検証
//! - [`workspace`] — ツールを使う場所ごとの設定（登録したプロジェクト一覧、状態の保存先）
//! - [`finding`] — 検出事項（脆弱性・更新候補・EOL など）の共通モデル
//! - [`audit`] — 監査ログ（追記のみ、ハッシュチェーン）
//! - [`pattern`] — 版・タグの形との照合
//! - [`i18n`] — 表示言語（日本語 / 英語）と `tr!`

pub mod audit;
pub mod change;
pub mod error;
pub mod finding;
extern crate self as dm_core;

pub mod i18n;
pub mod id;
pub mod ledger;
pub mod lock;
pub mod model;
pub mod pattern;
pub mod project;
pub mod roles;
pub mod time;
pub mod workspace;

pub use error::{Error, Result};
