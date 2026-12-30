# rbox

Set up a coding team in Rex. Choose where the coordinator runs and where it sends work. Each project gets a Rex session, each fleet gets a window, and you talk to the coordinator in a terminal pane.

## Start a fleet

From this checkout with Rust 1.89+ and Rex installed, run

```sh
cargo install --locked --path . --bin rbox
rbox init
```

The wizard asks where to run your team.

| Coordinator | Workers | What to expect |
| --- | --- | --- |
| This computer | One tester here, on Azure, AWS, or Google Cloud | Start locally with Claude Code and Python 3. Keep your computer awake. |
| Azure VM | Two Azure VMs, a writer and a tester | Work continues when your laptop sleeps. Requires [three enrolled hosts](docs/fleet-cli.md#azure) and [Bedrock access](docs/coordinator.md). |

Open **your project → build** in Rex and ask the coordinator to try a task.

> Write a Python function that splits a dinner bill evenly. Test what happens with an extra penny and show me the diff.

Use `rbox status` to check accounts and credits. Cloud compute and model usage can incur separate charges.

[Setup guide](docs/fleet-cli.md) · [Account status](docs/status.md) · [Managed sandbox trials](docs/managed.md) · [Security](SECURITY.md)
