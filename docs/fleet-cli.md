# Remote fleets

The operator manages cloud accounts and machine lifecycle. The coordinator owns the fleet's Rex session, worker inventory and task ledger. A worker runs tasks in its own OS account. Never copy operator credentials to workers.

## Registered hosts

Run `rbox fleets` for an offline list of saved providers. Choose one in `rbox init`. The coordinator and both workers use that provider. Each operator profile remembers one fleet per provider, even with several accounts. Repeating setup verifies the saved host and worker placement before connecting. A conflicting project, account or coordinator stops setup. Use `--configure` to change settings on the same fleet. Existing independent Rex sessions stay untouched.

To use machines you already manage, pass `--coordinator-provider` and your coordinator label. An enrolled host is a machine where Rex already runs, its identity has been verified, and its cloud placement is recorded.

A provider login alone gives you no worker capacity. The registered workflow uses three dedicated, already running machines. Each needs Rex, private SSH access with pinned host keys, and its own approved Bedrock launcher. The coordinator needs Git and the current `rbox-fleet` binary from `./scripts/install-coordinator.sh`. Workers need Linux x86-64 for the bundled runner. A [disposable provider trial](managed.md) does not enroll a persistent machine. Only use this workflow where the provider supports persistent machines and the required connections.

Register the coordinator in Rex on your computer. On the coordinator, register both workers in Rex with one dedicated session each. Then bind their placement on the coordinator, replacing the sample labels, accounts and regions.

```sh
rbox-fleet register --coordinator --provider aws --account example --region us-east-1
rbox-fleet register --host writer-vm --provider aws --account example --region us-east-1
rbox-fleet register --host tester-vm --provider aws --account example --region us-east-1
```

On your computer, preview without contacting any host.

```sh
rbox init --project demo --coordinator control --coordinator-provider aws --plan
```

Remove `--plan` to check the pinned server and confirm setup. Add `--prepare-only` to skip model launch. Placement uses free enrolled capacity and stops on ambiguous accounts, missing hosts or changed identities. There is no automatic provisioning or power management on this path. Keep the hosts online independently. Use explicit `--coordinator-provider azure` to use registered hosts even for an all-Azure fleet.

## Rex command palette

Run `rbox rex install` on the operator computer. It checks and reloads a managed section of your Rex config. `rbox rex remove` removes that section and leaves your sessions open. After moving the executable or upgrading rbox, rerun the installer.

Open the command palette and search for **Rbox**. **Open Manager** reuses the Manager session and adds tabs for known accounts. Use **Open Provider** for other providers. Panels start with cached data. Press **r** then Enter to refresh. **Open or Deploy Fleet** lists saved providers. Press **f** in a provider panel to open that cloud’s fleet or start setup. **Sleep Workers** and **Wake Workers** require a dedicated Azure power configuration. **Accounts and Credits** refreshes permissions and balances without opening billing pages.

## Azure with power controls

Press Enter for Azure. Preview a fresh project before signing in.

```sh
rbox init --project demo --plan
rbox init --project demo
```

On macOS, the wizard checks Azure startup credits and requests approval for three small VMs in westus2, their disks, outbound addresses, Relay connections and scoped sender grants. It installs the Linux coordinator, links the workers and registers all three. First use needs Cargo and the Linux musl target through rustup. Run the same project again to retry interrupted setup. Resources are retained on failure. Scheduled VM shutdown leaves chargeable disks and network resources. Check the deployment groups in Azure before leaving them idle.

Fresh machines open a coordinator shell. Configure [Bedrock identities, power permissions and billing windows](coordinator.md) before dispatch. Rerun setup with `--configure` to launch chat. Opening a stopped coordinator prompts before starting the existing VM and checks Azure funding. Workers remain unchanged. The wizard remembers the last project and coordinator. Use `--coordinator` and `--workers` for existing machines.

For automation, specify `--project demo --coordinator control --workers node-a,node-b --account "$SUBSCRIPTION" --yes`. Use `--prepare-only` to skip chat. Use `--grant-power` only after reviewing the two VM scopes. Otherwise noninteractive setup expects permissions to exist. Use `--minutes 120` to allow two hours of starts. This does not extend model authorization.

## Local coordinator

Run `rbox init --provider local` from any directory after installing the CLI. Use Rex and a signed-in Claude Code on the same machine. The wizard creates a fresh Git repo under `~/.local/share/rbox/fleets/projects/PROJECT/repo` and starts chat in **PROJECT → build → Coordinator**. Your current checkout stays untouched.

- **This computer** runs Python 3 checks as your user. Review the files before approving execution.
- **Azure** with `--local-coordinator` uses the Azure CLI on macOS and checks startup credits before offering to create a VM in westus2.
- **AWS and Google Cloud** with `--local-coordinator` use the AWS CLI or gcloud and require a [verified credit receipt](private-vm.md). These trial workers expire after about an hour. Save the printed destroy command and run it to remove remaining infrastructure.

Cloud setup also needs OpenSSH, curl and the [provider prerequisites](private-vm.md). On the first cloud run, Cargo builds and caches the Linux worker using the rustup musl target. Use the installer below to embed it ahead of time. Check billing separately for compute and Claude. Closing Rex leaves cloud resources in place.

```sh
rbox init --local-coordinator --provider azure --project demo --plan
rbox init --provider local --project demo --agent claude
```

The preview skips sign-in and creation. Use `--workspace NAME` to reuse a dedicated rbox machine. Repeat the same setup to check the existing window. For a stopped chat, run `rbox fleet chat demo/build` on the coordinator.

The wizard prefers a local `~/.local/bin/claude-bedrock` or `claude-rex-bedrock` launcher, then Claude Code on PATH. Use `--agent bedrock` to require a launcher. Only the coordinator needs model access. It writes the code and sends reviewed Python files to one tester. Keep this computer awake during work.

## Install

Install Rex and OpenSSH on the operator and coordinator. For cloud operations install curl and the provider CLI. Run these commands in the source checkout on the machine that needs each binary.

```sh
rustup target add x86_64-unknown-linux-musl
./install.sh                     # operator
./scripts/install-coordinator.sh # coordinator
```

Both installers embed the Linux x86-64 task runner. To build a standalone worker instead, run the following on the worker with Rust installed:

```sh
cargo install --locked --path . --root "$HOME/.local" --no-default-features --features runner --bin rbox-runner
```

## Azure

Run `rbox billing --open` to review provider billing dashboards before starting resources. See [security](../SECURITY.md) for access and isolation requirements.

The operator needs macOS, Azure CLI with Bicep, and an eligible Azure startup grant. The adapter checks one active grant with at least USD 100 of headroom and one day remaining. The check cannot guarantee coverage. The signed-in user must be able to read billing, deploy resource groups, run VM commands and grant scoped Relay permissions.

```sh
rbox login azure --account "$SUBSCRIPTION"
rbox billing azure --check
```

The following commands **create billable resources**. Choose fresh names. Each machine gets its own resource group, authenticated Relay connection and daily shutdown schedule. Check the configured shutdown times in Azure.

```sh
rbox create control --provider azure
rbox create node-a --provider azure
rbox create node-b --provider azure
rbox doctor control
```

Install the coordinator binary on the control machine. From the operator, link each worker over a distinct local port and register its placement. The coordinator gets permission to send to each worker’s Relay connection. Confirm the region matches the deployed machines.

```sh
rbox azure-link control node-a --port 25201
rbox azure-link control node-b --port 25202
rbox worker register --on rbox-control --provider azure --account "$SUBSCRIPTION" --region westus2
rbox worker register --on rbox-control --host rbox-node-a --provider azure --account "$SUBSCRIPTION" --region westus2
rbox worker register --on rbox-control --host rbox-node-b --provider azure --account "$SUBSCRIPTION" --region westus2
```

On the coordinator:

```sh
rbox-fleet inventory
rbox-fleet create demo/build --max-workers 2
rbox-fleet worker demo/build writer --host rbox-node-a --provider azure
rbox-fleet worker demo/build tester --host rbox-node-b --provider azure
rbox-fleet run demo/build --worker writer --provider azure --id first -- hostname
rbox-fleet pane demo/build
```

For Bedrock chat, supply `--config examples/azure.toml` at creation instead of `--max-workers 2`, or use `rbox-fleet configure demo/build --config examples/azure.toml` on an idle fleet. The config must exist on the coordinator. Model identity and billing require separate setup. See [coordinator chat](coordinator.md).

## Tasks and recovery

Use `rbox fleet` on a combined installation or `rbox-fleet` on a standalone coordinator. The state belongs to the coordinator’s OS account. Use a new ID for every distinct task. After a disconnect, check the result before retrying.

```sh
rbox-fleet put demo/build brief.md ./brief.md
rbox-fleet run demo/build --worker tester --id check -- sh -ec 'wc -c < "$RBOX_CONTEXT/brief.md" > "$RBOX_OUT/size.txt"'
rbox-fleet result demo/build check
rbox-fleet files demo/build ./review --task check
```

Each task receives a snapshot of the fleet’s small text files. Treat returned logs and files as untrusted. Task arguments and results persist on disk. Keep secrets out of both.

To retire an Azure fleet, finish pending tasks, deallocate its workers and review dedicated resource groups, permissions, disks, IPs, Relay resources and local SSH configuration. Deallocation alone can leave charges. The destroy command applies only to [AWS and Google Cloud trials](private-vm.md).
