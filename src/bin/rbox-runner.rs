fn main() -> anyhow::Result<()> {
    let task = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("missing task"))?;
    // Only remove the disposable task-local copy. Keep installed runners intact.
    if task.starts_with("rbox-")
        && task
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        && let (Ok(exe), Some(home)) = (std::env::current_exe(), std::env::home_dir())
        && exe == home.join(&task).join("runner")
    {
        std::fs::remove_file(exe)?;
    }
    rbox_fleet::runner::run(&task)
}
