use crate::{cloud, init};
use anyhow::{Context, Result, ensure};
use std::{env, fs, path::PathBuf, process::Command};
#[derive(clap::Subcommand)]
pub enum Action {
    /// Add the rbox actions to init.lua and reload Rex.
    Install,
    /// Remove only rbox's action definitions. Existing sessions stay open.
    Remove,
    /// Open or reuse the Manager sidebar.
    Open,
    #[command(hide = true)]
    Panel { page: String },
    /// Manage an existing fleet on a registered coordinator.
    Manage {
        host: String,
        fleet: String,
        #[arg(value_parser=["create","allocate","scale"])]
        action: String,
        value: Option<String>,
    },
}
const BEGIN: &str = "-- >>> rbox managed palette >>>";
const END: &str = "-- <<< rbox managed palette <<<";
fn update(original: &str, install: bool, exe: &str) -> Result<String> {
    ensure!(
        original.matches(BEGIN).count() == original.matches(END).count()
            && original.matches(BEGIN).count() <= 1,
        "ambiguous rbox markers"
    );
    let mut text = original.to_owned();
    if let Some((before, body)) = original.split_once(BEGIN) {
        let (_, after) = body.split_once(END).context("incomplete rbox config")?;
        text = format!(
            "{}{}",
            before.strip_suffix('\n').unwrap_or(before),
            after.strip_prefix('\n').unwrap_or(after)
        );
    }
    if install {
        ensure!(
            !exe.chars().any(char::is_control),
            "invalid executable path"
        );
        let plugin = include_str!("palette.lua").replace("__RBOX__", &serde_json::to_string(exe)?);
        text.push_str(&format!("\n{BEGIN}\ndo\n{plugin}\nend\n{END}\n"));
    }
    Ok(text)
}
fn configure(install: bool) -> Result<()> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or(env::home_dir().context("home")?.join(".config"));
    let path = env::var_os("REX_CONFIG")
        .map(PathBuf::from)
        .unwrap_or(base.join("rex/init.lua"));
    ensure!(
        !path.is_symlink(),
        "point REX_CONFIG to the real config file"
    );
    let old = if path.try_exists()? {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let new = update(&old, install, env::current_exe()?.to_str().context("path")?)?;
    let parent = path.parent().context("config directory")?;
    fs::create_dir_all(parent)?;
    let check = tempfile::Builder::new()
        .suffix(".lua")
        .tempfile_in(parent)?;
    fs::write(check.path(), &new)?;
    ensure!(
        Command::new("rex")
            .env("REX_CONFIG", check.path())
            .args(["config", "check"])
            .output()?
            .status
            .success(),
        "Rex rejected the proposed config"
    );
    if old != new {
        cloud::write(&path, &new)?;
    }
    if !Command::new("rex")
        .args(["config", "reload"])
        .status()
        .is_ok_and(|s| s.success())
    {
        if old != new {
            cloud::write(&path, old)?;
        }
        anyhow::bail!("Rex reload failed. Previous configuration restored");
    }
    Ok(())
}
fn invoke(args: &[&str]) -> Result<()> {
    let result = Command::new(env::current_exe()?).args(args).status()?;
    if !result.success() {
        eprintln!("Action stopped. Check the message above.");
    }
    Ok(())
}
fn panel(page: &str) -> Result<()> {
    let manager = page == "manager";
    if !manager {
        rbox_fleet::cloud(page)?;
    }
    let mut status = vec!["status"];
    if !manager {
        status.push(page);
    }
    let mut refresh = false;
    loop {
        println!(
            "\x1b[2J\x1b[H\x1b[1;36m  RBOX   /   {}\x1b[0m",
            if manager {
                "FLEET MANAGER".into()
            } else {
                page.to_uppercase()
            }
        );
        let mut args = status.clone();
        args.push(if refresh { "--refresh" } else { "--offline" });
        invoke(&args)?;
        println!("  [r] Refresh    [b] Billing    [n] New project    [q] Close");
        if manager {
            println!("  [f] Local fleets    [i] Worker inventory");
        } else {
            println!("  [c] Connect account");
        }
        refresh = false;
        match init::ask("  Action", "r")?.as_str() {
            "q" => return Ok(()),
            "r" => {
                refresh = true;
                continue;
            }
            "b" => {
                let mut cmd = vec!["billing"];
                if !manager {
                    cmd.push(page);
                }
                cmd.push("--open");
                invoke(&cmd)?;
            }
            "n" => invoke(&["init"])?,
            "f" if manager => invoke(&["fleet", "list"])?,
            "i" if manager => invoke(&["fleet", "inventory"])?,
            "c" if !manager => {
                let account = init::ask("Account, workspace or organization", "")?;
                let mut cmd = vec!["login", page];
                if !account.is_empty() {
                    cmd.extend(["--account", &account]);
                }
                invoke(&cmd)?;
                refresh = true;
            }
            _ => continue,
        }
        init::ask("  Press Enter to return", "")?;
    }
}
pub fn run(a: &Action) -> Result<()> {
    match a {
        Action::Install => configure(true),
        Action::Remove => configure(false),
        Action::Open => {
            ensure!(
                Command::new("rex")
                    .args(["do", "rbox_manager"])
                    .status()?
                    .success(),
                "run rbox rex install first"
            );
            Ok(())
        }
        Action::Panel { page } => panel(page),
        Action::Manage {
            host,
            fleet,
            action,
            value,
        } => {
            let (project, window) = fleet.split_once('/').context("enter project/fleet")?;
            ensure!(
                crate::accounts::selector(project) && crate::accounts::selector(window),
                "invalid project/fleet"
            );
            let args = match (action.as_str(), value.as_deref()) {
                ("create", None) => vec!["create", fleet.as_str()],
                ("allocate", Some(p)) => {
                    rbox_fleet::cloud(p)?;
                    vec!["allocate", "--fleet", fleet, "--provider", p]
                }
                ("scale", Some(n)) if n.parse::<u16>().is_ok() => {
                    vec!["scale", fleet, "--workers", n]
                }
                _ => anyhow::bail!("expected create, allocate PROVIDER or scale COUNT"),
            };
            if host == "local" {
                let mut cmd = vec!["fleet"];
                cmd.extend(args);
                return invoke(&cmd);
            }
            let (alias, id) = rbox_fleet::remote_coordinator(host)?;
            let inv = init::coordinator_cmd(&alias, &["inventory"])?;
            ensure!(
                inv["coordinator"][0] == id,
                "register the coordinator first"
            );
            let result = init::coordinator_cmd(&alias, &args)
                .context("check the selected fleet, inventory and power policy")?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn palette_preserves_user_config() {
        let orig = "-- user config\n";
        let a = super::update(orig, true, "/bin/rbox").unwrap();
        assert_eq!(a, super::update(&a, true, "/bin/rbox").unwrap());
        assert_eq!(orig, super::update(&a, false, "").unwrap());
        assert!(super::update(super::BEGIN, true, "").is_err());
    }
}
