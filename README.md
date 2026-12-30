# rbox

Run a coding team in Rex. Pick one cloud for the coordinator, writer and tester. Choose `mixed` only if you want workers somewhere else.

## Start a project

From this checkout with Rust 1.89+ and Rex installed, run

```sh
cargo install --locked --path . --bin rbox
rbox init
```

The wizard shows what each cloud can run before you sign in. Preview any choice with `rbox init --provider CLOUD --plan`.

- **Remote fleet** — On macOS, Azure setup can create and link three VMs. A fresh fleet opens a shell. [Connect Bedrock](docs/coordinator.md) for chat.
- **Compute test** — AWS, Google Cloud, Blaxel, Freestyle, Render, Sprites and Vercel can try a [temporary three-machine handoff](docs/managed.md). Keep your computer awake. The test runs without AI and removes the machines afterward.
- **Local chat** — Choose `local` to try Claude Code with one tester on your computer.

For a [persistent fleet across clouds](docs/fleet-cli.md#registered-hosts), bring connected Rex hosts. Once chat is ready, open **your project → build → Coordinator chat** and try this.

> Have the writer split a dinner bill evenly in Python. Have the tester cover an extra penny. Show me the diff.

## Manage it in Rex

Run `rbox rex install` once. Press **⇧⌘P**, type **Rbox**, and choose **Open Manager**. The sidebar has a tab for each connected provider. You can also run `rbox status` to check accounts and credits.

Cloud compute and model usage can incur separate charges. AWS and Google Cloud trials require [proof of credit coverage](docs/private-vm.md) for each VM.

[Setup guide](docs/fleet-cli.md) · [Account status](docs/status.md) · [Managed sandbox trials](docs/managed.md) · [Security](SECURITY.md)
