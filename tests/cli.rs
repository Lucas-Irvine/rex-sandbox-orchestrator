#![cfg(feature = "operator")]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};
use tempfile::TempDir;
const ID: &str =
    "/subscriptions/demo/resourceGroups/lab/providers/Microsoft.Compute/virtualMachines/dev";
struct Fixture(TempDir);
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        for (program, body) in [
            (
                "az",
                r#"echo '{"id":"/subscriptions/demo/resourceGroups/lab/providers/Microsoft.Compute/virtualMachines/dev","vm_id":"vm-1","power":"PowerState/running"}'"#,
            ),
            ("ssh", r#"echo "${GUEST:-vm-1}""#),
            (
                "rex",
                r#"
case "$*" in
 hosts*) echo '{"hosts":[{"held":false,"host":{"label":"dev","endpoints":["ssh://dev-vm"],"host_id":"hx"}}]}' ;;
 *server.status) echo '{"host_id":"hx","api_revision":31}' ;;
 *"client ls --json") echo '{"clients":[{"info":{"kind":"cli"},"connection_state":"connected","session_ids":["session:1"]},{"info":{"kind":"app"},"connection_state":"connected","session_ids":["session:2"]},{"info":{"kind":"app"},"connection_state":"disconnected","session_ids":["session:1"]}]}' ;;
 *"ls --json") if test -e "$HOME/session"; then echo '{"sessions":[{"label":"rbox-lab","session_id":"session:1"}]}'; else echo '{"sessions":[]}'; fi ;;
 *"new rbox-lab"*) test ! -e "$HOME/session" || exit 1; echo yes > "$HOME/session"; echo '{"session_id":"session:1"}' ;;
 *"run -s session:1"*) printf '%s\n' "$@" > "$HOME/args"; echo '{"block_ids":["block:2"]}' ;;
 *) exit 2;;
esac"#,
            ),
        ] {
            let path = temp.path().join(program);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(temp)
    }
    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rbox"));
        cmd.env_clear()
            .env("HOME", self.0.path())
            .env("PATH", self.0.path());
        cmd
    }
    fn run(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> serde_json::Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}
const ADOPT: &[&str] = &["adopt", "lab", "--host", "dev", "--resource-id", ID];
#[test]
fn adoption_and_open_are_idempotent() {
    let f = Fixture::new();
    assert_eq!(f.ok(ADOPT)["created_binding"], true);
    assert_eq!(f.ok(ADOPT)["created_binding"], false);
    assert_eq!(f.ok(&["open", "lab"])["created"], true);
    assert_eq!(f.ok(&["open", "lab"])["created"], false);
    assert_eq!(f.ok(&["list"])[0]["session_id"], "session:1");
    let arg = "literal $HOME and spaces";
    f.ok(&["run", "lab", "--", "printf", arg]);
    let args = fs::read_to_string(f.0.path().join("args")).unwrap();
    assert!(args.ends_with(&format!("--\nprintf\n{arg}\n")));
}
#[test]
fn reject_replacement_before_launch() {
    let f = Fixture::new();
    f.ok(ADOPT);
    let output = f
        .cmd()
        .args(["open", "lab"])
        .env("GUEST", "vm-2")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!f.0.path().join("session").exists());
}
#[test]
fn reject_foreign_session() {
    let f = Fixture::new();
    f.ok(ADOPT);
    fs::write(f.0.path().join("session"), "foreign").unwrap();
    assert!(!f.run(&["open", "lab"]).status.success());
    assert!(!f.run(&["run", "lab", "--", "true"]).status.success());
    assert!(!f.0.path().join("args").exists());
}
#[test]
fn reject_bad_names() {
    let f = Fixture::new();
    for name in ["..", "a/b", "-ssh", "a b"] {
        assert!(
            !f.run(&["adopt", name, "--host", "dev", "--resource-id", ID])
                .status
                .success()
        );
    }
}

#[test]
fn login_create_boundaries() {
    let f = Fixture::new();
    assert!(!f.run(&["create", "fresh"]).status.success());
    assert!(!f.run(&["login", "unsupported"]).status.success());
    assert!(
        !f.run(&["create", "fresh", "--size", "enormous"])
            .status
            .success()
    );
    f.ok(ADOPT);
    let out = f.run(&["create", "lab"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already bound"));
    assert_eq!(f.ok(&["list"]).as_array().unwrap().len(), 1);
}

#[test]
fn desktop_status_distinguishes_app_from_cli_and_other_sessions() {
    let f = Fixture::new();
    f.ok(ADOPT);
    f.ok(&["open", "lab"]);
    assert_eq!(
        f.ok(&["doctor", "lab"])["desktop"],
        serde_json::json!({"connected_apps":1,"session_attached":false})
    );
}

#[test]
fn login_checks_and_saved_selectors() {
    let f = Fixture::new();
    for (bin, output) in [
        ("aws", "123456789012"),
        ("gcloud", "sandbox"),
        ("bl", "sandbox"),
        ("render", r#"[{"id":"sandbox"}]"#),
        ("fly", "ok"),
        ("vercel", "sandbox"),
    ] {
        let path = f.0.path().join(bin);
        fs::write(&path, format!("#!/bin/sh\necho '{output}'\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(
        !f.run(&["login", "aws", "--account", "wrong", "--check"])
            .status
            .success()
    );
    f.ok(&["login", "aws", "--check"]);
    assert_eq!(f.ok(&["providers"])["accounts"], serde_json::json!([]));
    for p in ["aws", "gcp", "blaxel", "render", "sprites", "vercel"] {
        let a = if p == "aws" {
            "123456789012"
        } else {
            "sandbox"
        };
        assert_eq!(f.ok(&["login", p, "--account", a])["account"], a);
    }
    assert_eq!(
        f.ok(&["providers"])["accounts"].as_array().unwrap().len(),
        6
    );
}

#[test]
fn multi_cloud_registered_capacity() {
    let f = Fixture::new();
    register_test_workers(&f);
    let request = [
        "fleet",
        "create",
        "demo/build",
        "--workers",
        "aws:1",
        "--workers",
        "gcp:1",
    ];
    let mut plan = request.to_vec();
    plan.push("--plan");
    assert_eq!(f.ok(&plan)["ready"], true);
    assert_eq!(f.ok(&["fleet", "list"]), serde_json::json!([]));
    assert_eq!(f.ok(&request)["workers"]["gcp-01"]["host"], "b");
    assert_eq!(f.ok(&request)["created"], false);
    assert_eq!(
        f.ok(&[
            "fleet",
            "create",
            "demo/test",
            "--workers",
            "aws:1",
            "--plan"
        ])["ready"],
        false
    );
    f.ok(&["fleet", "detach", "demo/build", "aws-01"]);
    assert!(!f.run(&request).status.success());
    let alloc = [
        "worker",
        "create",
        "--fleet",
        "demo/build",
        "--provider",
        "aws",
        "--name",
        "writer",
    ];
    assert!(!f.run(&alloc).status.success());
    f.ok(&[
        "fleet",
        "register",
        "--provider",
        "aws",
        "--region",
        "west",
        "--account",
        "org",
        "--host",
        "a",
    ]);
    assert_eq!(f.ok(&alloc)["created"], true);
    assert_eq!(f.ok(&alloc)["created"], false);
}

#[test]
fn managed_plans_are_offline_and_explicit() {
    let f = Fixture::new();
    for (provider, options) in [
        ("render", vec!["--group", "grp-demo"]),
        (
            "vercel",
            vec![
                "--project",
                "demo",
                "--team",
                "team-demo",
                "--region",
                "iad1",
            ],
        ),
        ("blaxel", vec![]),
        ("sprites", vec![]),
    ] {
        let mut args = vec!["trial", "--provider", provider, "--account", "demo"];
        args.extend(options);
        assert!(!f.run(&args).status.success());
        args.push("--plan");
        let plan = f.ok(&args);
        assert_eq!(plan["created"], false);
        assert_eq!(plan["target"]["provider"], provider);
        assert_eq!(plan["native_host"], false);
    }
    for p in ["render", "vercel", "aws"] {
        assert!(
            !f.run(&["trial", "--provider", p, "--account", "demo", "--plan"])
                .status
                .success()
        );
    }
}
#[test]
fn expired_aws_checks_never_open_login() {
    let f = Fixture::new();
    let aws = f.0.path().join("aws");
    fs::write(&aws, "#!/bin/sh\necho 123456789012\n").unwrap();
    fs::set_permissions(&aws, fs::Permissions::from_mode(0o700)).unwrap();
    f.ok(&["login", "aws", "--profile", "corp"]);
    fs::write(&aws,r#"#!/bin/sh
case "$*" in
  "configure get sso_session --profile corp") echo corp ;;
  "sso login --profile corp") echo yes > "$HOME/opened" ;;
  "sts get-caller-identity"*"--profile corp")
    if test -f "$HOME/opened"; then echo 123456789012; else echo 'Session expired sensitive-marker' >&2; exit 1; fi ;;
  *) exit 2 ;;
esac
"#).unwrap();
    let body = fs::read_to_string(&aws).unwrap();
    for msg in [
        "Session expired sensitive-marker",
        "Error loading SSO Token: Token for corp does not exist",
    ] {
        fs::write(&aws, body.replace("Session expired sensitive-marker", msg)).unwrap();
        assert_eq!(
            f.ok(&["providers", "--check"])["accounts"][0]["auth"],
            "reauthenticate"
        );
    }
    let result = f.ok(&["providers", "--check"]);
    assert_eq!(result["accounts"][0]["auth"], "reauthenticate");
    assert!(!result.to_string().contains("sensitive-marker"));
    assert!(!f.0.path().join("opened").exists());
    assert_eq!(
        f.ok(&["login", "aws", "--account", "123456789012"])["profile"],
        "corp"
    );
    assert_eq!(
        f.ok(&["providers", "--check"])["accounts"][0]["auth"],
        "verified"
    );
}

#[test]
fn freestyle_checks_team_without_project_credentials() {
    let f = Fixture::new();
    let file = f.0.path().join("freestyle");
    fs::write(
        &file,
        r#"#!/bin/sh
test "$PWD" = "/" && test -z "$FREESTYLE_API_KEY$FREESTYLE_PROXY" || exit 2
case "$*" in
 whoami*) echo '{"credentialSource":"login","team":{"teamId":"demo"}}' ;;
 "vm list --team demo --limit 1 --output json") echo '{"vms":[]}' ;;
 *) exit 3 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
    let check = f
        .cmd()
        .env("FREESTYLE_API_KEY", "fixture")
        .env("FREESTYLE_PROXY", "fixture")
        .args(["login", "freestyle", "--check"])
        .output()
        .unwrap();
    assert!(check.status.success());
    assert!(
        !f.run(&["login", "freestyle", "--account", "other", "--check"])
            .status
            .success()
    );
    assert_eq!(f.ok(&["login", "freestyle"])["account"], "demo");
    assert_eq!(
        f.ok(&["providers", "--check"])["accounts"][0]["auth"],
        "verified"
    );
    let plan = f.ok(&[
        "trial",
        "--provider",
        "freestyle",
        "--account",
        "demo",
        "--plan",
    ]);
    assert_eq!(plan["target"]["network"], "deny-all");
    assert_eq!(plan["target"]["delete_on_stop"], true);
    assert!(plan["target"]["max_age_seconds"].is_null());
}

#[test]
fn hosted_by_default_and_never_falls_back() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rbox"))
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", home.path())
            .arg("init")
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["--plan"]);
    assert!(out.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["coordinator"], "azure");
    assert_eq!(plan["worker_count"], 2);
    assert_eq!(plan["grant_power"], false);
    assert_eq!(plan["vm_count"], 3);
    assert_eq!(plan["chat"], false);
    assert_ne!(plan["workers"][0], plan["workers"][1]);
    for p in [
        "aws",
        "gcp",
        "blaxel",
        "freestyle",
        "vercel",
        "sprites",
        "render",
    ] {
        let out = run(&["--compute-test", "--plan", "--provider", p]);
        assert!(out.status.success());
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        for role in ["coordinator", "writer", "tester"] {
            assert_eq!(v["roles"][role], p);
        }
        assert_eq!(
            v["vm_receipts"],
            if matches!(p, "aws" | "gcp") { 3 } else { 0 }
        );
        assert_eq!(v["disposable"], true);
        assert_eq!(v["created"], false);
    }
    let out = run(&[
        "--plan",
        "--compute-test",
        "--provider",
        "blaxel",
        "--tester-provider",
        "freestyle",
    ]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["roles"],
        serde_json::json!({"coordinator":"blaxel","writer":"blaxel","tester":"freestyle"})
    );
    assert!(
        !run(&["--provider", "blaxel", "--project", "demo"])
            .status
            .success()
    );
    for p in rbox_fleet::CLOUDS {
        let out = run(&["--plan", "--coordinator-provider", p]);
        assert!(out.status.success());
        let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        for role in ["coordinator", "writer", "tester"] {
            assert_eq!(plan[role], *p);
        }
        assert_eq!(plan["fleet"], format!("fleet-{p}/build"));
    }
    assert!(
        !run(&["--plan", "--provider", "aws", "--tester-provider", "gcp"])
            .status
            .success()
    );
    assert!(!run(&["--plan", "--provider", "invalid"]).status.success());
    assert!(!run(&["--plan", "--agent", "claude"]).status.success());
    assert!(!run(&["--plan", "--grant-power"]).status.success());
    assert!(!run(&["--plan", "--minutes", "0"]).status.success());
    assert!(run(&["--provider", "local", "--plan"]).status.success());
}

#[test]
fn status_is_scoped_cached_and_distinguishes_zero_from_unknown() {
    let f = Fixture::new();
    let aws = f.0.path().join("aws");
    fs::write(&aws,r#"#!/bin/sh
case "$*" in
"sts get-caller-identity"*"--profile demo") echo 123456789012 ;;
"freetier get-account-plan-state"*"--profile demo"*) echo '{"accountId":"123456789012","accountPlanRemainingCredits":{"amount":0,"unit":"USD"},"accountPlanExpirationDate":"2099-01-02T00:00:00Z"}' ;;
*) exit 3 ;;
esac
"#).unwrap();
    fs::set_permissions(&aws, fs::Permissions::from_mode(0o700)).unwrap();
    f.ok(&["login", "aws", "--profile", "demo"]);
    let result = f.ok(&["status", "--json"]);
    let one = &result["accounts"][0];
    assert_eq!(one["auth"], "verified");
    assert_eq!(one["credit"]["usd"], 0.0);
    assert_eq!(one["credit"]["expires"], "2099-01-02");
    assert_eq!(one["credit"]["label"], "Free Tier only");
    fs::write(
        &aws,
        "#!/bin/sh\necho 'Session expired sensitive-marker' >&2; exit 1\n",
    )
    .unwrap();
    assert_eq!(
        f.ok(&["status", "--offline", "--json"])["accounts"][0]["cached"],
        true
    );
    assert_eq!(
        f.ok(&["status", "aws", "--json"])["accounts"][0]["cached"],
        true
    );
    let denied = f.ok(&["status", "--refresh", "--json"]);
    assert_eq!(denied["accounts"][0]["auth"], "reauthenticate");
    assert!(denied["accounts"][0]["credit"].is_null());
    assert!(!denied.to_string().contains("sensitive-marker"));
    fs::write(&aws, "#!/bin/sh\necho 987654321098\n").unwrap();
    assert_eq!(
        f.ok(&["status", "aws", "--refresh", "--json"])["accounts"][0]["auth"],
        "account_mismatch"
    );
}
#[test]
fn dashboard_notes_follow_gcp_billing_account() {
    let f = Fixture::new();
    let cli = f.0.path().join("gcloud");
    let stub = r#"#!/bin/sh
case "$*" in
"projects describe"*) echo demo-project ;;
"billing projects describe"*) echo billingAccounts/ABCDEF-123456-ABCDEF ;;
*) exit 1 ;;
esac
"#;
    fs::write(&cli, stub).unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
    f.ok(&["login", "gcp", "--account", "demo-project"]);
    assert!(
        !f.run(&["status", "gcp", "--record-usd", "NaN"])
            .status
            .success()
    );
    let report = f.ok(&[
        "status",
        "gcp",
        "--record-usd",
        "12345.67",
        "--expires",
        "2099-12-31",
        "--json",
    ]);
    assert_eq!(report["accounts"][0]["credit"]["source"], "dashboard");
    let pretty = String::from_utf8(f.run(&["status", "--offline"]).stdout).unwrap();
    assert!(pretty.contains("$12,345.67") && pretty.contains("snapshot"));
    fs::write(cli, stub.replace("ABCDEF", "999999")).unwrap();
    assert!(f.ok(&["status", "gcp", "--refresh", "--json"])["accounts"][0]["credit"].is_null());
}

#[test]
fn status_discovers_cli_accounts_without_enrolling_or_mixing_balances() {
    let f = Fixture::new();
    let bl = f.0.path().join("bl");
    fs::write(
        &bl,
        r#"#!/bin/sh
echo called >> "$HOME/calls"
case "$*" in
workspaces*) read name < "$HOME/current"; echo "$name" ;;
*"get sandbox"*) echo '[]' ;;
*) exit 3 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&bl, fs::Permissions::from_mode(0o700)).unwrap();
    let current = f.0.path().join("current");
    fs::write(&current, "demo\n").unwrap();
    let all = f.ok(&["status", "--offline", "--json"]);
    assert_eq!(all["unconfigured"].as_array().unwrap().len(), 8);
    assert_eq!(
        f.ok(&["status", "render", "--json"])["unconfigured"],
        serde_json::json!(["render"])
    );
    assert!(!f.0.path().join("calls").exists());
    let snapshot = f.ok(&["status", "blaxel", "--record-credits", "123.45", "--json"]);
    let row = &snapshot["accounts"][0];
    assert_eq!(row["discovered"], true);
    assert_eq!(row["credit"]["credits"], 123.45);
    assert!(row["credit"]["usd"].is_null());
    fs::write(&current, "other\n").unwrap();
    let offline = f.ok(&["status", "blaxel", "--offline", "--json"]);
    assert_eq!(offline["accounts"][0]["account"], "demo");
    let fresh = f.ok(&["status", "blaxel", "--refresh", "--json"]);
    assert_eq!(fresh["accounts"][0]["account"], "other");
    assert!(fresh["accounts"][0]["credit"].is_null());
    assert!(
        f.ok(&["providers"])["accounts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

fn register_test_workers(f: &Fixture) {
    let path = f.0.path().join("rex");
    fs::write(&path,r#"#!/bin/sh
case "$*" in
*"hosts --json") echo '{"hosts":[{"held":false,"host":{"host_id":"a","label":"a","endpoints":["ssh://a"]}},{"held":false,"host":{"host_id":"b","label":"b","endpoints":["ssh://b"]}}]}' ;;
*"ssh://a api"*) echo '{"host_id":"a"}' ;;
*"ssh://b api"*) echo '{"host_id":"b"}' ;;
*"api call server.status") echo '{"host_id":"c"}' ;;
*"window ls"*) echo '{"session_id":"session:c","windows":[{"window_id":"window:c"}]}' ;;
*"block ls"*) echo '{"blocks":[{"block_id":"block:c","window_id":"window:c"}]}' ;;
*"ls --json") echo '{"sessions":[{"session_id":"session:a"}]}' ;;
*"new demo"*) echo '{"session_id":"session:c","initial_windows":[{"window_id":"window:c","block_ids":["block:c"]}]}' ;;
*"block rename"*) exit 0 ;;
*) exit 2 ;;
esac
"#).unwrap();
    for (host, p) in [("a", "aws"), ("b", "gcp")] {
        f.ok(&[
            "fleet",
            "register",
            "--provider",
            p,
            "--region",
            "west",
            "--account",
            "org",
            "--host",
            host,
        ]);
    }
}

#[test]
fn registered_cloud_fleet_checks_identity_roles_and_reuse() {
    let f = Fixture::new();
    register_test_workers(&f);
    f.ok(&[
        "fleet",
        "register",
        "--coordinator",
        "--provider",
        "blaxel",
        "--region",
        "west",
        "--account",
        "org",
    ]);
    let git = f.0.path().join("git");
    fs::write(
        &git,
        "#!/bin/sh\ncase \"$*\" in *init*) /bin/mkdir .git;; esac\n",
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
    let mut args = [
        "fleet",
        "launch",
        "--project",
        "demo",
        "--provider",
        "blaxel",
        "--expect-coordinator",
        "wrong",
        "--writer",
        "aws",
        "--tester",
        "gcp",
        "--prepare-only",
    ];
    assert!(!f.run(&args).status.success());
    args[7] = "c";
    args[11] = "render";
    assert!(!f.run(&args).status.success());
    assert_eq!(f.ok(&["fleet", "list"]), serde_json::json!([]));
    args[11] = "gcp";
    let result = f.ok(&args);
    assert_eq!(result["coordinator"], "blaxel");
    assert_eq!(result["layout"], f.ok(&args)["layout"]);
    let state = f.ok(&["fleet", "status", "demo/build"]);
    assert_eq!(state["workers"]["writer"]["provider"], "aws");
    assert_eq!(state["workers"]["tester"]["provider"], "gcp");
    args.swap(9, 11);
    assert!(!f.run(&args).status.success());
}

#[test]
fn one_saved_fleet_per_provider_reopens_and_refuses_replacement() {
    let f = Fixture::new();
    let h = f.0.path();
    let root = h.join(".local/share/rbox");
    fs::create_dir_all(root.join("provider-fleets")).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir_all(root.join("accounts")).unwrap();
    for account in ["one", "two"] {
        fs::write(
            root.join(format!("accounts/aws-{account}.json")),
            serde_json::json!({"provider":"aws","account":account}).to_string(),
        )
        .unwrap();
    }
    fs::write(
        root.join("provider-fleets/aws"),
        r#"{"host":"control","host_id":"remote","project":"demo","account":"one","hosted":false}"#,
    )
    .unwrap();
    let rows = f.ok(&["fleets", "--json"]);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["accounts"], 2);
    assert_eq!(rows[0]["action"], "open");
    let plan = f.ok(&["init", "--provider", "aws", "--plan"]);
    assert_eq!(plan["new_vm"], false);
    assert_eq!(plan["fleet"], "demo/build");
    for flag in ["--project", "--account", "--coordinator"] {
        assert!(
            !f.run(&["init", "--provider", "aws", "--plan", flag, "two"])
                .status
                .success()
        );
    }
    fs::write(h.join("rex"),r#"#!/bin/sh
case "$*" in
 *"hosts --json") echo '{"hosts":[{"held":false,"host":{"label":"control","endpoints":["ssh://control"],"host_id":"remote"}}]}' ;;
 *ssh://control*server.status*) echo '{"host_id":"remote"}' ;;
 *server.status*) echo '{"host_id":"operator"}' ;;
 *) exit 1 ;;
esac
"#).unwrap();
    for provider in ["aws", "gcp"] {
        let state = serde_json::json!({"name":"demo/build","workers":{"writer":{"provider":"aws"},"tester":{"provider":provider}}});
        fs::write(h.join("ssh"),format!("#!/bin/sh\ncase \"$*\" in *'status demo/build') echo '{state}' ;; *) exit 1;; esac\n")).unwrap();
        let out = f.run(&["init", "--provider", "aws"]);
        assert_eq!(
            out.status.success(),
            provider == "aws",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
