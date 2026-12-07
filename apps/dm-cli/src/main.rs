//! deploy-manager のコマンドライン。
//!
//! ```text
//! dm [-w <workspace.toml>] [-p <project>] [--json] <noun> <verb> [--<name> <value> ...]
//! ```
//!
//! 操作の一覧と入力は dm-ops の定義から作る（docs/design.md 4.3）。引数の解析は依存を増やさないよう手で書く。

mod render;

use dm_core::audit::{Actor, ActorKind};
use dm_core::workspace::Workspace;
use dm_ops::{Channel, Context, Op};
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Global {
    workspace: Option<PathBuf>,
    project: Option<String>,
    json: bool,
    actor: ActorKind,
}

fn usage() -> String {
    let mut s = String::from(
        dm_core::text!("Usage: dm [options] <noun> <verb> [--<name> <value> ...]\n\n\
         Options:\n  \
           -w, --workspace <file>   workspace.toml（既定: DM_WORKSPACE または OS の設定ディレクトリ）\n  \
           -p, --project <id>       対象のプロジェクト\n  \
           --json                   結果を JSON で出す\n  \
           --actor <human|ci|agent> 監査ログに記録する操作主体の種別（既定: DM_ACTOR または human。ID は DM_ACTOR_ID またはログオン名）\n  \
           -h, --help               ヘルプ（操作の後ろに付けると、その操作の入力）\n  \
           -V, --version            版を表示\n\nCommands:\n", "Usage: dm [options] <noun> <verb> [--<name> <value> ...]\n\nOptions:\n  -w, --workspace <file>   workspace.toml (default: DM_WORKSPACE or the OS config directory)\n  -p, --project <id>       target project\n  --json                   output results as JSON\n  --actor <human|ci|agent> kind of actor recorded in the audit log (default: DM_ACTOR or human; the ID is DM_ACTOR_ID or the logon name)\n  -h, --help               help (after an operation, shows its input)\n  -V, --version            show the version\n\nCommands:\n").get(),
    );
    let ops = dm_ops::registry();
    let width = ops.iter().map(|o| o.name.len()).max().unwrap_or(0) + 2;
    for op in &ops {
        let cmd = op.name.replace('.', " ");
        let flag = if op.ai { "" } else { dm_core::text!("（人のみ）", " (humans only)").get() };
        s.push_str(&format!("  {cmd:<width$} {}{flag}\n", op.summary));
    }
    s.push_str(
        dm_core::text!(
            "\nExit codes: 0 成功、1 失敗、2 使い方の誤り\n",
            "\nExit codes: 0 success, 1 failure, 2 usage error\n"
        )
        .get(),
    );
    s
}

fn op_help(op: &Op) -> String {
    let schema = (op.input)();
    let required: Vec<&str> =
        schema["required"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut s = format!("dm {} — {}\n\n", op.name.replace('.', " "), op.summary);
    let props = schema["properties"].as_object().cloned().unwrap_or_default();
    if props.is_empty() {
        s.push_str(dm_core::text!("入力はありません\n", "No input\n").get());
    }
    for (name, p) in props {
        let flag =
            if name == "project" { "-p, --project".to_string() } else { format!("--{}", name.replace('_', "-")) };
        let ty = p["type"].as_str().unwrap_or("string");
        let arg = match ty {
            "boolean" => String::new(),
            "integer" => " <n>".into(),
            _ => match p["enum"].as_array() {
                Some(e) => format!(" <{}>", e.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("|")),
                None => " <value>".into(),
            },
        };
        let req =
            if required.contains(&name.as_str()) { dm_core::text!("（必須）", " (required)").get() } else { "" };
        s.push_str(&format!("  {flag}{arg}\n      {}{req}\n", p["description"].as_str().unwrap_or("")));
    }
    if !op.ai {
        s.push_str(
            dm_core::text!(
                "\nこの操作は AI（MCP）には公開していません。\n",
                "\nThis operation is not exposed to AI (MCP).\n"
            )
            .get(),
        );
    }
    s
}

enum Parsed {
    Help(String),
    Version,
    Run {
        global: Global,
        op: Op,
        input: Value,
    },
    /// git の資格情報ヘルパー（`dm -w <ws> -p <project> git-credential get`）
    GitCredential {
        global: Global,
        action: String,
    },
}

fn parse(args: Vec<String>) -> Result<Parsed, String> {
    let mut global = Global {
        workspace: None,
        project: None,
        json: false,
        actor: std::env::var("DM_ACTOR").ok().and_then(|a| ActorKind::parse(&a)).unwrap_or(ActorKind::Human),
    };
    let mut words = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let mut help = false;
    let mut it = args.into_iter().peekable();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = |n: &str| {
            inline
                .clone()
                .or_else(|| it.next())
                .ok_or_else(|| dm_core::tr!("{n} には値が必要です", "{n} requires a value"))
        };
        match name.as_str() {
            "-h" | "--help" => help = true,
            // 操作の後ろの --version は操作の入力（release.create の版など）
            "-V" | "--version" if words.len() < 2 => return Ok(Parsed::Version),
            "-w" | "--workspace" => global.workspace = Some(PathBuf::from(value(&name)?)),
            "-p" | "--project" => global.project = Some(value(&name)?),
            "--json" => global.json = true,
            "--actor" => {
                let v = value(&name)?;
                global.actor = ActorKind::parse(&v).ok_or(dm_core::tr!(
                    "--actor は human / ci / agent のいずれかです: {v}",
                    "--actor must be one of human / ci / agent: {v}"
                ))?;
            }
            _ if words.len() < 2 && !arg.starts_with('-') => words.push(arg),
            _ => {
                rest.push(arg);
                // 操作の引数は後で型を見て解釈する
                while let Some(next) = it.peek() {
                    if next.starts_with("--") || next == "-h" {
                        break;
                    }
                    rest.push(it.next().unwrap());
                }
            }
        }
    }
    if words.first().map(String::as_str) == Some("git-credential") {
        let action = words.get(1).cloned().unwrap_or_else(|| "get".into());
        return Ok(Parsed::GitCredential { global, action });
    }
    if words.is_empty() || words[0] == "help" {
        if words.len() == 2 {
            let name = words[1].clone();
            return Ok(Parsed::Help(dm_ops::find(&name).map(|o| op_help(&o)).unwrap_or_else(usage)));
        }
        return Ok(Parsed::Help(usage()));
    }
    if words.len() < 2 {
        return Err(dm_core::tr!(
            "{} の後に操作を指定してください（dm --help で一覧）",
            "Specify an operation after {} (see dm --help)",
            words[0]
        ));
    }
    let name = format!("{}.{}", words[0], words[1]);
    let op = dm_ops::find(&name).ok_or_else(|| {
        dm_core::tr!("操作 {name} はありません（dm --help で一覧）", "There is no operation {name} (see dm --help)")
    })?;
    if help {
        return Ok(Parsed::Help(op_help(&op)));
    }
    let input = op_input(&op, &rest, global.project.as_deref())?;
    Ok(Parsed::Run { global, op, input })
}

/// `--name value` を操作の入力（JSON）にする。型はスキーマに従う。
fn op_input(op: &Op, rest: &[String], project: Option<&str>) -> Result<Value, String> {
    let schema = (op.input)();
    let props = schema["properties"].as_object().cloned().unwrap_or_default();
    let mut input = Map::new();
    if let Some(p) = project
        && props.contains_key("project")
    {
        input.insert("project".into(), Value::String(p.into()));
    }
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        let Some(flag) = arg.strip_prefix("--") else {
            return Err(dm_core::tr!(
                "{arg} は使えません（--<name> <value> の形で指定してください）",
                "{arg} cannot be used (use the form --<name> <value>)"
            ));
        };
        let (flag, inline) = match flag.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (flag, None),
        };
        let key = flag.replace('-', "_");
        let Some(p) = props.get(&key) else {
            let known: Vec<String> = props.keys().map(|k| format!("--{}", k.replace('_', "-"))).collect();
            return Err(dm_core::tr!(
                "--{flag} は {} では使えません（使える引数: {}）",
                "--{flag} cannot be used with {} (available arguments: {})",
                op.name,
                known.join(" ")
            ));
        };
        let ty = p["type"].as_str().unwrap_or("string");
        let value = if ty == "boolean" && inline.is_none() {
            Value::Bool(true)
        } else {
            let raw = match inline {
                Some(v) => v,
                None => {
                    i += 1;
                    rest.get(i)
                        .cloned()
                        .ok_or_else(|| dm_core::tr!("--{flag} には値が必要です", "--{flag} requires a value"))?
                }
            };
            match ty {
                "integer" => Value::from(raw.parse::<i64>().map_err(|_| {
                    dm_core::tr!("--{flag} は整数で指定してください: {raw}", "--{flag} must be an integer: {raw}")
                })?),
                "boolean" => Value::Bool(matches!(raw.as_str(), "true" | "1" | "yes")),
                _ => Value::String(raw),
            }
        };
        input.insert(key, value);
        i += 1;
    }
    Ok(Value::Object(input))
}

fn actor_id() -> String {
    std::env::var("DM_ACTOR_ID")
        .or_else(|_| std::env::var("USERNAME"))
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".into())
}

fn main() -> ExitCode {
    dm_core::i18n::init_from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (global, op, input) = match parse(args) {
        Ok(Parsed::Help(text)) => {
            print!("{text}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Version) => {
            println!("dm {VERSION}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Run { global, op, input }) => (global, op, input),
        Ok(Parsed::GitCredential { global, action }) => return git_credential(global, &action),
        Err(e) => {
            eprintln!("dm: {e}");
            return ExitCode::from(2);
        }
    };
    let ws_file = global.workspace.clone().unwrap_or_else(Workspace::default_path);
    let ws = match Workspace::load(&ws_file) {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("dm: {e}");
            return ExitCode::from(1);
        }
    };
    let mut ctx = Context::new(ws, Actor { kind: global.actor, id: actor_id() }, Channel::Cli);
    ctx.notify = |m| eprintln!("{m}");
    match dm_ops::execute(&ctx, op.name, &input) {
        Ok(v) => {
            if global.json {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                print!("{}", render::render(op.name, &v));
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if global.json {
                let err = serde_json::json!({ "error": { "kind": e.kind.as_str(), "message": e.message } });
                println!("{}", serde_json::to_string_pretty(&err).unwrap_or_default());
            } else {
                eprintln!("dm: {e}");
            }
            ExitCode::from(1)
        }
    }
}

/// git の資格情報ヘルパーのプロトコル（標準入力の `key=value` を読み、`username=` / `password=` を返す）。
/// `store` / `erase` は何もしない（dm は短期の資格情報をその都度発行する）。
fn git_credential(global: Global, action: &str) -> ExitCode {
    if action != "get" {
        return ExitCode::SUCCESS;
    }
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    let mut input = Map::new();
    if let Some(p) = &global.project {
        input.insert("project".into(), Value::String(p.clone()));
    }
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=')
            && matches!(k, "protocol" | "host" | "path")
        {
            input.insert(k.into(), Value::String(v.into()));
        }
    }
    let ws_file = global.workspace.clone().unwrap_or_else(Workspace::default_path);
    let ws = match Workspace::load(&ws_file) {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("dm git-credential: {e}");
            return ExitCode::from(1);
        }
    };
    let ctx = Context::new(ws, Actor { kind: global.actor, id: actor_id() }, Channel::Cli);
    match dm_ops::execute(&ctx, "git.credential", &Value::Object(input)) {
        Ok(v) => {
            println!("username={}", v["username"].as_str().unwrap_or_default());
            println!("password={}", v["password"].as_str().unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("dm git-credential: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn parses_commands_and_typed_arguments() {
        let Parsed::Run { global, op, input } =
            parse(args("-p billing --json finding list --kind vulnerability --limit 5")).unwrap()
        else {
            panic!()
        };
        assert!(global.json);
        assert_eq!(op.name, "finding.list");
        assert_eq!(input, serde_json::json!({ "project": "billing", "kind": "vulnerability", "limit": 5 }));

        let Parsed::Run { input, .. } =
            parse(args("diff env -p billing --system web-api --from stage --to=prod")).unwrap()
        else {
            panic!()
        };
        assert_eq!(input["to"], "prod");
        assert_eq!(input["system"], "web-api");
        assert_eq!(input["project"], "billing");

        let Parsed::Run { input, .. } = parse(args("project init --id x --path y --no-register")).unwrap() else {
            panic!()
        };
        assert_eq!(input["no_register"], true);

        // 操作の後ろの --version は操作の入力。前なら版の表示
        let Parsed::Run { input, .. } =
            parse(args("release create -p oss --system app --line 1.0 --version 1.0.1 --dry-run")).unwrap()
        else {
            panic!()
        };
        assert_eq!((input["version"].as_str(), input["dry_run"].as_bool()), (Some("1.0.1"), Some(true)));
        assert!(matches!(parse(args("--version")), Ok(Parsed::Version)));

        assert!(parse(args("finding list --nope 1")).is_err());
        assert!(parse(args("finding list --limit x")).is_err());
        assert!(parse(args("finding")).is_err());
        assert!(parse(args("nope list")).is_err());
        assert!(matches!(parse(args("finding list --help")).unwrap(), Parsed::Help(h) if h.contains("--min-severity")));
        assert!(matches!(parse(args("")).unwrap(), Parsed::Help(h) if h.contains("scan run")));
    }
}
