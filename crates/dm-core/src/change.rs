//! ChangeRequest（変更の作業単位）と状態遷移（docs/design.md 3.2）。
//!
//! ```text
//! proposed ──validate──▶ validated ──approve──▶ approved ──publish(env)──▶ published ──verify──▶ verified
//!     │                      │                                                    (環境ごとに publish を重ねる)
//!     └──────────────────────┴──▶ rejected / closed
//! ```
//!
//! 遷移の可否はこのモジュールだけが判断する。ChangeRequest は管理リポジトリの
//! `systems/<system>/changes/<id>.json` に保存する。

use crate::audit::Actor;
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Proposed,
    Validated,
    Approved,
    Published,
    Verified,
    Rejected,
    Closed,
}

impl State {
    pub fn as_str(&self) -> &'static str {
        match self {
            State::Proposed => "proposed",
            State::Validated => "validated",
            State::Approved => "approved",
            State::Published => "published",
            State::Verified => "verified",
            State::Rejected => "rejected",
            State::Closed => "closed",
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(self, State::Verified | State::Rejected | State::Closed)
    }
}

/// 許される遷移。
pub fn can_transition(from: State, to: State) -> bool {
    use State::*;
    matches!(
        (from, to),
        (Proposed, Validated)
            | (Proposed, Rejected)
            // 再検証（承認後に検証し直した場合は承認をやり直す）
            | (Validated, Validated)
            | (Validated, Rejected)
            | (Validated, Approved)
            | (Approved, Validated)
            | (Approved, Approved)
            // 承認が不要な環境（approvals = 0）へは validated から publish できる
            | (Validated, Published)
            | (Approved, Published)
            | (Published, Published)
            | (Published, Verified)
    ) || (to == Closed && !from.is_terminal())
}

/// 更新アダプタが加えた更新 1 件。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct UpdateEntry {
    /// 依存（`groupId:artifactId` または `${property}[...]`）
    pub target: String,
    pub current: String,
    pub candidate: String,
    /// PATCH / MINOR / MAJOR
    pub classification: String,
    /// 修正される脆弱性 ID
    #[serde(default)]
    pub fixes: Vec<String>,
    /// GREEN / INCOMPATIBLE / INFRA_FAILURE
    pub validation: String,
    pub diagnostic: Option<String>,
    /// コミットされた場合のコミット
    pub commit: Option<String>,
}

/// 検証の結果。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Validation {
    pub at: String,
    /// `passed` / `failed`
    pub outcome: String,
    /// 対象の Finding のうち、検証後のスキャンで解消したもの
    #[serde(default)]
    pub resolved: Vec<String>,
    /// 対象の Finding のうち、まだ残っているもの
    #[serde(default)]
    pub remaining: Vec<String>,
    /// 検証後のスキャンで新たに見つかった Finding のタイトル
    #[serde(default)]
    pub introduced: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    /// ビルドしたイメージ（`[[image]]` があるとき）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageBuild>,
}

/// 検証でビルド・スキャンしたイメージ。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ImageBuild {
    /// `[[image]]` の id
    pub image: String,
    /// マニフェストの digest（反映ではこの digest をそのまま送り、環境の間で変えない）
    pub digest: String,
    /// 圧縮後の大きさ（バイト）
    pub size: u64,
    /// OCI のアーカイブ（ワークスペースの state 配下。手元の情報）
    pub archive: String,
    /// ビルドに使ったツール（`podman` / `docker`）
    pub engine: String,
    /// 深刻度 → 件数（trivy）
    #[serde(default)]
    pub vulnerabilities: std::collections::BTreeMap<String, u32>,
    /// 検証を失敗にした脆弱性（修正版があり、`fail_on` 以上のもの）
    #[serde(default)]
    pub blocking: Vec<String>,
}

/// 反映したイメージ。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ImageRecord {
    pub image: String,
    pub registry: String,
    /// `<host>/<repository>`
    pub repository: String,
    pub digest: String,
    pub tags: Vec<String>,
    /// この反映で blob を送ったか（false = 既にあった digest にタグを付けただけ）
    #[serde(default)]
    pub pushed: bool,
}

/// 環境への publish 1 件。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PublishRecord {
    pub env: String,
    pub at: String,
    pub actor: Actor,
    /// git の反映先（イメージだけの反映では空）
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub remote: String,
    #[serde(default)]
    pub url: String,
    /// push した ref（`refs/heads/env/stage`、`refs/tags/...`）
    #[serde(default)]
    pub git_ref: String,
    pub commit: String,
    pub release: String,
    /// 反映したイメージ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageRecord>,
    #[serde(default)]
    pub verified: bool,
    /// `mode = "pull-request"` で作った PR
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PullRequestRef>,
}

/// git ホスティング上の PR。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PullRequestRef {
    pub forge: String,
    pub id: String,
    pub url: String,
    pub source_branch: String,
    pub target_branch: String,
    /// マージされたときのコミット
    #[serde(default)]
    pub merge_commit: Option<String>,
}

/// 状態遷移の履歴 1 件。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub at: String,
    pub actor: Actor,
    pub from: Option<State>,
    pub to: State,
    pub note: Option<String>,
}

/// 対象の Finding の要約（ChangeRequest 作成時点のもの）。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct FindingRef {
    pub id: String,
    pub title: String,
    pub vulnerability: Option<String>,
    pub component: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ChangeRequest {
    pub id: String,
    pub project: String,
    #[serde(rename = "system", alias = "app")]
    pub app: String,
    pub repo: String,
    /// 系列（`[[line]]` の id。系列を指定して提案・取り込みしたとき）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    pub title: String,
    pub state: State,
    pub proposer: Actor,
    /// 提案時の管理リポジトリの git user.email（承認者が提案者と別人かの判定に使う）
    #[serde(default)]
    pub proposer_email: Option<String>,
    pub created_at: String,
    /// 提案元のブランチとコミット
    pub base_branch: Option<String>,
    pub base_commit: String,
    /// 提案のブランチ（作業コピー内）とその先頭コミット
    pub branch: String,
    pub head_commit: Option<String>,
    /// 作業コピーの場所（ワークスペースの state 配下。手元の情報）
    pub workdir: String,
    pub updater: String,
    #[serde(default)]
    pub findings: Vec<FindingRef>,
    #[serde(default)]
    pub updates: Vec<UpdateEntry>,
    pub validation: Option<Validation>,
    /// 取り込んだ既存の PR（`change.adopt`。ボット・自動更新が作ったものなど）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adopted: Option<PullRequestRef>,
    /// レビュー用に ソースのリポジトリへ作った PR（`change.review`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<PullRequestRef>,
    #[serde(default)]
    pub publishes: Vec<PublishRecord>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
}

impl ChangeRequest {
    /// 状態を変える。許されない遷移はエラー。
    pub fn transition(&mut self, to: State, actor: &Actor, note: Option<String>) -> Result<()> {
        if !can_transition(self.state, to) {
            return Err(Error::denied(dm_core::tr!(
                "{}: {} から {} には進めません",
                "{}: cannot go from {} to {}",
                self.id,
                self.state.as_str(),
                to.as_str()
            )));
        }
        self.history.push(HistoryEntry {
            at: crate::time::now_utc(),
            actor: actor.clone(),
            from: Some(self.state),
            to,
            note,
        });
        self.state = to;
        Ok(())
    }

    pub fn published_envs(&self) -> Vec<&str> {
        self.publishes.iter().map(|p| p.env.as_str()).collect()
    }
}

/// ChangeRequest の ID（`CR-YYYYMMDD-xxxxxx`）。
pub fn new_id(project: &str, app: &str) -> String {
    let now = crate::time::now_utc();
    let date: String = now.chars().filter(|c| c.is_ascii_digit()).take(8).collect();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let hash = crate::id::sha256_hex(format!("{project}/{app}/{nanos}/{}", std::process::id()).as_bytes());
    format!("CR-{date}-{}", &hash[..6])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::ActorKind;

    fn cr() -> ChangeRequest {
        ChangeRequest {
            id: "CR-1".into(),
            project: "p".into(),
            app: "a".into(),
            repo: "r".into(),
            line: None,
            title: "t".into(),
            state: State::Proposed,
            proposer: Actor { kind: ActorKind::Agent, id: "ai".into() },
            proposer_email: None,
            created_at: "x".into(),
            base_branch: None,
            base_commit: "0".into(),
            branch: "dm/CR-1".into(),
            head_commit: None,
            workdir: "w".into(),
            updater: "maven".into(),
            findings: vec![],
            updates: vec![],
            validation: None,
            adopted: None,
            review: None,
            publishes: vec![],
            history: vec![],
        }
    }

    #[test]
    fn follows_the_state_machine() {
        let me = Actor { kind: ActorKind::Human, id: "h".into() };
        let mut c = cr();
        assert!(c.transition(State::Approved, &me, None).is_err(), "検証前に承認はできない");
        assert!(c.transition(State::Published, &me, None).is_err());
        c.transition(State::Validated, &me, None).unwrap();
        c.transition(State::Approved, &me, None).unwrap();
        c.transition(State::Published, &me, None).unwrap();
        c.transition(State::Published, &me, None).unwrap();
        assert!(c.transition(State::Validated, &me, None).is_err(), "publish 後に提案は戻せない");
        c.transition(State::Verified, &me, None).unwrap();
        assert!(c.transition(State::Closed, &me, None).is_err(), "終わった変更は閉じられない");
        assert_eq!(c.history.len(), 5);
        assert_eq!(c.history[0].from, Some(State::Proposed));
    }

    #[test]
    fn ids_look_right() {
        let id = new_id("p", "a");
        assert!(id.starts_with("CR-") && id.len() == "CR-YYYYMMDD-xxxxxx".len(), "{id}");
    }
}
