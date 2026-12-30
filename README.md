# rbox

Run a coding team in Rex. Choose a cloud for your coordinator, writer, and tester. The coordinator runs remotely by default, so work can continue while your laptop sleeps.

## Start a project

From this checkout with Rust 1.89+ and Rex installed, run

```sh
cargo install --locked --path . --bin rbox
rbox init
```

Pick a provider for each role. Press Enter to use the same cloud for all three, or mix providers across [enrolled Rex hosts](docs/fleet-cli.md#registered-hosts). Choose `local` for a quick test on your computer.

Open **your project → build → Coordinator chat** in Rex and try this request.

> Have the writer split a dinner bill evenly in Python. Have the tester cover an extra penny. Show me the diff.

## Manage it in Rex

Run `rbox rex install` once. Press **⇧⌘P**, type **Rbox**, and choose **Open Manager**. The sidebar has a tab for each connected provider. You can also run `rbox status` to check accounts and credits.

Cloud compute and model usage can incur separate charges. Hosted chat uses Bedrock. Azure supports managed power controls. Other clouds need running hosts with persistent Rex access.

[Setup guide](docs/fleet-cli.md) · [Account status](docs/status.md) · [Managed sandbox trials](docs/managed.md) · [Security](SECURITY.md)
