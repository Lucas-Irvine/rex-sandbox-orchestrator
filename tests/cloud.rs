#![cfg(feature = "operator")]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::SystemTime};

fn lifecycle(provider: &str, account: &str, region: &str, zone: Option<&str>, fail: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    for p in ["aws", "gcloud", "rex", "ssh", "curl", "claude"] {
        let file = home.join(p);
        fs::write(&file, include_str!("cloud_stub.py")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let run = |args: &[&str], ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_rbox"))
            .env_clear()
            .env("HOME", home)
            .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if ok {
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    run(&["login", provider, "--account", account], true);
    let mut create = vec![
        "create",
        "lab",
        "--provider",
        provider,
        "--account",
        account,
        "--region",
        region,
        "--headless",
    ];
    if let Some(z) = zone {
        create.extend(["--zone", z]);
    }
    let mut plan = create.clone();
    plan.push("--plan");
    let preview = run(&plan, true);
    assert_eq!(preview["created"], false);
    run(&create, false);
    let proof = home.join("receipt");
    create.extend(["--credit-receipt", proof.to_str().unwrap()]);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut receipt = json!({"target":preview["target"],"covered":true,"grant":"synthetic","remaining_usd":2,"estimated_upper_usd":1,"verified_at":now-3600,"expires_at":now+86400});
    fs::write(&proof, receipt.to_string()).unwrap();
    fs::set_permissions(&proof, fs::Permissions::from_mode(0o600)).unwrap();
    run(&create, false);
    receipt["verified_at"] = json!(now);
    receipt["target"]["account"] = json!("wrong");
    fs::write(&proof, receipt.to_string()).unwrap();
    run(&create, false);
    assert!(!home.join(".local/share/rbox/rbox-lab").exists());
    receipt["target"] = preview["target"].clone();
    fs::write(&proof, receipt.to_string()).unwrap();
    let corrupt = home.join("corrupt");
    fs::write(&corrupt, "").unwrap();
    run(&create, false);
    assert!(proof.exists());
    assert!(!home.join(".local/share/rbox/rbox-lab").exists());
    fs::remove_file(corrupt).unwrap();
    if fail {
        fs::write(home.join("fail-new"), "").unwrap();
        run(&create, false);
        assert_eq!(run(&["list"], true), json!([]));
        assert!(!home.join("host").exists());
        let state: Value = serde_json::from_slice(
            &fs::read(home.join(".local/share/rbox/rbox-lab/cloud")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["deleted"], true);
        return;
    }
    let mut init = vec![
        "init",
        "--local-coordinator",
        "--project",
        "demo",
        "--workspace",
        "lab",
        "--agent",
        "claude",
        "--yes",
    ];
    init.extend(create[2..].iter().copied().filter(|s| *s != "--headless"));
    fs::write(
        home.join(".local/share/rbox")
            .join(format!("runner-{}-linux-amd64", env!("CARGO_PKG_VERSION"))),
        "stub",
    )
    .unwrap();
    assert_eq!(run(&init, true)["created"], true);
    let result = run(&["open", "lab"], true);
    assert!(!proof.exists());
    assert_eq!(result["provider"], provider);
    assert_eq!(run(&["doctor", "lab"], true)["identity"], "verified");
    assert_eq!(run(&["open", "lab"], true)["created"], false);
    assert_eq!(run(&["list"], true)[0]["provider"], provider);
    assert_eq!(
        run(&["run", "lab", "--", "hostname"], true)["block_ids"][0],
        "block:1"
    );
    run(&["destroy", "lab", "--resource", "other"], false);
    run(
        &[
            "destroy",
            "lab",
            "--resource",
            result["resource"].as_str().unwrap(),
        ],
        true,
    );
    assert_eq!(run(&["list"], true), json!([]));
    assert!(!home.join("host").exists());
    assert_eq!(fs::read_to_string(home.join(".ssh/config")).unwrap(), "");
    let log = fs::read_to_string(home.join("calls")).unwrap();
    if provider == "aws" {
        assert!(log.contains("stack-delete-complete"));
    } else {
        assert!(log.contains("--no-address --no-service-account"));
        assert!(log.contains("networks delete"));
    }
}
#[test]
fn ec2() {
    lifecycle("aws", "123456789012", "us-east-1", None, false)
}
#[test]
fn gce() {
    lifecycle("gcp", "box-test", "us-east1", Some("us-east1-b"), false)
}

#[test]
fn session_failure_rolls_back() {
    lifecycle("aws", "123456789012", "us-east-1", None, true)
}
