fn main() {
    // アプリのコマンドも capabilities で許可したものだけ呼べるようにする
    let manifest = tauri_build::AppManifest::new().commands(&["ops", "session", "run"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest)).expect("tauri-build");
}
