#![cfg(feature = "operator")]
//! All cloud CLIs are fake. PATH contains no Python interpreter or real provider tools.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, process::Command, time::SystemTime};
use zip::{ZipWriter, write::SimpleFileOptions};
fn probe(p: &str, fail: &str) {
    let d = tempfile::tempdir().unwrap();
    let home = d.path();
    let mut w = ZipWriter::new(std::io::Cursor::new(vec![]));
    w.start_file("rex", SimpleFileOptions::default()).unwrap();
    w.write_all(b"stub").unwrap();
    let bytes = w.finish().unwrap().into_inner();
    fs::write(home.join("zip"), &bytes).unwrap();
    let commit = "a".repeat(40);
    let manifest = json!({"product":"rex","channel":"stable","commit":commit,"artifacts":[{"filename":"rex-linux-amd64.zip","os":"linux","arch":"amd64","size":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes)),"downloadUrl":format!("https://blob.superlogical.com/download/rex/stable/{commit}/rex-linux-amd64.zip")}]});
    fs::write(home.join("manifest"), manifest.to_string()).unwrap();
    for bin in [
        "curl",
        "bl",
        "vercel",
        "sandbox",
        "render",
        "fly",
        "freestyle",
    ] {
        let file = home.join(bin);
        fs::write(&file, include_str!("managed_stub.sh")).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(home.join("failure"), fail).unwrap();
    let run = |args: &[&str], success: bool| {
        let o = Command::new(env!("CARGO_BIN_EXE_rbox"))
            .env_clear()
            .env("HOME", home)
            .env("PATH", home)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            o.status.success(),
            success,
            "{p} {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        if success {
            serde_json::from_slice::<Value>(&o.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    if p == "handoff" {
        let result = run(
            &[
                "init",
                "--project",
                "demo",
                "--provider",
                "freestyle",
                "--compute-test",
                "--accept-compute-charges",
            ],
            fail == "fleet",
        );
        assert_eq!(
            fs::read_to_string(home.join("deleted"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        if fail == "fleet" {
            assert_eq!(result["cleanup_confirmed"], true);
            assert_eq!(result["rex_hosts"], 3);
            assert_eq!(result["review"], "passed");
        }
        return;
    }
    run(&["login", p, "--account", "demo"], true);
    let mut args = vec!["trial", "--provider", p, "--account", "demo"];
    match p {
        "render" => args.extend(["--group", "grp"]),
        "vercel" => args.extend(["--team", "team", "--project", "proj", "--region", "iad1"]),
        _ => {}
    }
    args.push("--plan");
    let target = run(&args, true)["target"].clone();
    args.pop();
    let receipt = home.join("proof");
    args.extend(["--credit-receipt", receipt.to_str().unwrap()]);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let v = json!({"target":target,"covered":true,"grant":"fixture","remaining_usd":5,"estimated_upper_usd":2,"verified_at":now,"expires_at":now+86400});
    fs::write(&receipt, v.to_string()).unwrap();
    fs::set_permissions(&receipt, fs::Permissions::from_mode(0o600)).unwrap();
    let result = run(&args, fail.is_empty());
    if fail == "workspace" {
        assert!(receipt.exists());
        assert!(!home.join("name").exists());
        return;
    }
    assert!(!receipt.exists());
    if fail == "unrelated" {
        assert!(!home.join("deleted").exists());
        return;
    }
    assert!(home.join("deleted").exists());
    if fail.is_empty() {
        assert_eq!(result["reconnected"], true);
        assert_eq!(result["cleanup_confirmed"], true);
    }
}
#[test]
fn all_managed() {
    for p in ["freestyle", "render", "blaxel", "sprites", "vercel"] {
        probe(p, "")
    }
}
#[test]
fn mismatches() {
    probe("freestyle", "unrelated");
    probe("render", "workspace");
    probe("freestyle", "change");
    probe("render", "cleanup");
}

#[test]
fn fleet_cleanup_after_success_and_failed_review() {
    probe("handoff", "fleet");
    probe("handoff", "fleet-wrong");
}
