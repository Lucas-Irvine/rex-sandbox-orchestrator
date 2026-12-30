# rbox

One coding fleet per cloud provider in Rex. The coordinator, writer and tester stay on the same cloud. Run the same command again to open your fleet.

## Get started

From this checkout with Rust 1.89+ and Rex installed, run

```sh
cargo install --locked --path . --bin rbox
rbox fleets
rbox init
```

Pick a saved provider, or go straight to it with `rbox init --provider azure`. Add `--plan` to preview without waking or creating anything.

- **Azure** can provision three VMs from macOS. Fresh fleets start with a shell. [Configure Bedrock](docs/coordinator.md) for chat.
- **Other clouds** require [three linked Rex hosts](docs/fleet-cli.md#registered-hosts) for a persistent fleet. A provider login alone is insufficient.
- **Local** runs Claude Code and a tester on this computer.

Open **your project → build → Coordinator chat** in Rex and try this.

> Have the writer split a dinner bill evenly in Python. Have the tester cover an extra penny. Show me the diff.

## Manage it in Rex

Run `rbox rex install` once. Press **⇧⌘P**, type **Rbox**, and choose **Open or Deploy Fleet**. The sidebar has a tab for each connected provider. You can also run `rbox status` to check accounts and credits.

Cloud compute and model usage can incur separate charges. Temporary [compute tests](docs/managed.md) require an explicit `--compute-test` and never replace a saved fleet.

[Setup guide](docs/fleet-cli.md) · [Account status](docs/status.md) · [Managed sandbox trials](docs/managed.md) · [Security](SECURITY.md)
