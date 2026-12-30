//! Local, per-provider bindings. Reading the list never wakes machines.
use crate::{accounts, azure, cloud, init};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Serialize, Deserialize)]
pub struct Fleet {
    pub project: String,
    pub host: String,
    pub host_id: String,
    pub account: String,
    pub hosted: bool,
    #[serde(default)]
    pub workers: Vec<String>,
}
impl Fleet {
    pub fn save(&self, root: &Path, p: &str) -> Result<()> {
        rbox_fleet::cloud(p)?;
        cloud::write(
            &root.join("provider-fleets").join(p),
            serde_json::to_vec(self)?,
        )
    }
    pub fn open(&self, p: &str, plan: bool) -> Result<()> {
        let name = format!("{}/build", self.project);
        let mut row =
            json!({"action":"open","provider":p,"fleet":name,"host":self.host,"new_vm":false});
        if !plan {
            let (alias, id) = rbox_fleet::remote_coordinator(&self.host)
                .context("saved coordinator unavailable. No replacement created")?;
            ensure!(id == self.host_id, "coordinator identity changed");
            let state = init::coordinator_cmd(&alias, &["status", &name])?;
            let workers = state["workers"].as_object().context("missing workers")?;
            ensure!(
                state["name"] == name
                    && workers.len() == 2
                    && ["writer", "tester"]
                        .iter()
                        .all(|role| state["workers"][role]["provider"] == p),
                "unexpected fleet or worker placement"
            );
            row["desktop_connected"] = json!(crate::live::connect_desktop(&self.host).is_ok());
            eprintln!("Rex → {} → {} → build", self.host, self.project);
        }
        println!("{row}");
        Ok(())
    }
}

pub fn load(root: &Path, p: &str) -> Result<Option<Fleet>> {
    rbox_fleet::cloud(p)?;
    let path = root.join("provider-fleets").join(p);
    let fleet: Fleet = if path.try_exists()? {
        serde_json::from_reader(fs::File::open(path)?)?
    } else if p == "azure" && root.join("hosted-defaults").try_exists()? {
        let v = azure::hosted::defaults(root);
        let n = cloud::text(&v, "coordinator")?;
        ensure!(azure::valid(n), "invalid saved Azure workspace");
        let b = serde_json::from_reader::<_, crate::Workspace>(fs::File::open(
            root.join(format!("{n}.json")),
        )?)?
        .binding;
        ensure!(
            b.label == format!("rbox-{n}") && b.resource_id.starts_with("/subscriptions/"),
            "wrong Azure binding"
        );
        Fleet {
            host: b.label,
            host_id: b.host_id,
            account: b
                .resource_id
                .split('/')
                .nth(2)
                .context("missing subscription")?
                .into(),
            project: cloud::text(&v, "project")?.into(),
            hosted: true,
            workers: vec![],
        }
    } else {
        return Ok(None);
    };
    ensure!(
        azure::valid(&fleet.project)
            && !fleet.host_id.is_empty()
            && (!fleet.hosted || (p == "azure" && fleet.host.starts_with("rbox-"))),
        "invalid saved fleet"
    );
    Ok(Some(fleet))
}

pub fn rows(root: &Path) -> Result<Vec<Value>> {
    let saved = accounts::saved(root)?;
    let mut rows = vec![];
    for &p in rbox_fleet::CLOUDS {
        let accounts = saved
            .iter()
            .filter(|a| a["provider"] == p)
            .filter_map(|a| a["account"].as_str())
            .collect::<BTreeSet<_>>();
        let fleet = load(root, p)?;
        if !accounts.is_empty() || fleet.is_some() {
            rows.push(json!({"provider":p,"accounts":accounts.len(),"fleet":fleet.as_ref().map(|f|format!("{}/build",f.project)),"host":fleet.as_ref().map(|f|&f.host),"action":if fleet.is_some(){"open"}else if p=="azure"{"deploy"}else{"link hosts"}}));
        }
    }
    Ok(rows)
}

pub fn list(root: &Path, json: bool) -> Result<()> {
    let rows = rows(root)?;
    if json {
        println!("{}", Value::Array(rows));
        return Ok(());
    }
    println!("{:<14} {:<32} ACTION", "PROVIDER", "SAVED FLEET");
    if rows.is_empty() {
        println!("No saved providers. Run rbox login PROVIDER.")
    }
    for row in rows {
        println!(
            "{:<14} {:<32} {}",
            cloud::text(&row, "provider")?,
            row["fleet"].as_str().unwrap_or("—"),
            cloud::text(&row, "action")?
        );
    }
    Ok(())
}
