#![cfg(feature = "fleet")]
//! Live smoke test. Only use a dedicated disposable Rex environment.
use serde_json::Value;
use std::process::Command;

#[test]
#[ignore = "requires a dedicated live Rex server on PATH"]
fn native_layout() {
    let temp = tempfile::tempdir().unwrap();
    let fleet = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_rbox-fleet"))
            .env("HOME", temp.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let name = format!("smoke-{}/build", std::process::id());
    let qa = name.replace("/build", "/qa");
    let first = fleet(&["create", &name]);
    assert_eq!(first["created"], true);
    let sid = first["layout"]["session"].as_str().unwrap();
    assert!(sid.starts_with("session:"));
    let second = fleet(&["create", &qa]);
    assert_eq!(second["layout"]["session"], sid);
    assert_ne!(second["layout"]["window"], first["layout"]["window"]);
    assert_ne!(second["coordinator"], first["coordinator"]);
    assert_eq!(fleet(&["create", &name])["created"], false);
    let pane = fleet(&["pane", &name]);
    assert_eq!(fleet(&["pane", &name])["block_id"], pane["block_ids"][0]);
    let worker = fleet(&[
        "worker",
        &qa,
        "test",
        "--host",
        "local",
        "--provider",
        "test",
    ]);
    assert_eq!(worker["session"], sid);
    fleet(&["pane", &qa, "--worker", "test"]);
    let result = fleet(&["run", &qa, "--id", "one", "--", "printf", "hello"]);
    assert_eq!(result["log"], "hello");
    let windows = Command::new("rex")
        .env("HOME", temp.path())
        .args(["window", "ls", "-s", sid, "--json"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&windows.stdout).unwrap()["windows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        Command::new("rex")
            .env("HOME", temp.path())
            .args(["session", "kill", sid])
            .status()
            .unwrap()
            .success()
    );
}
