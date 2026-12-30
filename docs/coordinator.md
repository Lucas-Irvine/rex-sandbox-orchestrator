# Talk to a Rex fleet

Run Claude Code in the existing coordinator pane. The coordinator uses a Rust stdio MCP server with a fixed fleet and seven actions. It cannot use that interface to create cloud accounts, change permissions, pass a shell command or select a different repository.

## Hosted power control

Run `rbox init` from the operator after enrollment. The Azure coordinator uses its system-assigned managed identity to read each worker and its power state, start it and deallocate it. The optional grant creates a custom role per worker group and assigns it only on that VM. These assignments persist until you remove them in Azure IAM. Keep the coordinator dedicated and trusted. Other processes on that VM can also use its identity.

The coordinator checks the VM ID and size before power changes. The default one-hour start window is an application check. It does not revoke Azure permissions, turn machines off or authorize Bedrock. Scale to zero still works after expiry. Monitor Azure shutdown schedules independently. A coordinator VM shutdown stops chat. The Azure fleet does not need your laptop online for dispatch, power operations or workload credential refresh while grants are valid.

## Keep active agents running

On a dedicated Azure fleet, add `--grant-power --idle-shutdown --account "$SUBSCRIPTION"` to hosted init. This grants the coordinator identity read and deallocate permissions on its own VM, plus read, start and deallocate on the two workers. Those permissions persist. Use `--prepare-only` to skip launching Claude.

The installer verifies VM identities and read access, checks Linux user lingering and starts a user systemd timer before disabling the three Azure shutdown schedules. Review all three schedules after any interrupted setup. If role propagation is slow, retry the same command. The timer runs on the coordinator and needs no connection to your laptop.

Every five minutes the timer checks for open rbox chats, agent processes under the coordinator user and unfinished fleet tasks. After the coordinator's previous daily UTC shutdown time it waits for 30 idle minutes, deallocates the dedicated workers, then deallocates the coordinator. A chat waiting for input counts as active. Exit chats to allow shutdown. Use only dedicated workers, since processes started manually on worker shells are outside the task ledger.

Run `rbox-fleet idle` on the coordinator to preview the decision. Use `rbox-fleet idle --verify` to check Azure read access and `systemctl --user status rbox-idle.timer` to check the timer. A stopped coordinator, a stale task, a failed check or a disabled timer can leave VMs running and incurring charges. After a shutdown, start the coordinator in Azure and reconnect Rex. To restore fixed daily shutdown, re-enable all three Azure schedules and run `systemctl --user disable --now rbox-idle.timer` on the coordinator. Remove the scoped role assignments in Azure IAM if no longer needed.

## Legacy operator lease

Use this only for fleets without a hosted power configuration.

Use dedicated Azure workers, enrolled with private Rex links as described in [the fleet guide](fleet-cli.md). Confirm that the coordinator and both worker identities can invoke the approved model during your chosen window. Review compute and model costs separately.

```sh
rbox billing azure aws --check --open
rbox azure-pool control demo/build node-a node-b --minutes 30
```

Supply workspace names for the entire dedicated pool. The foreground operator polls the coordinator over pinned SSH, accepts only its listed workspaces, checks registered VM IDs and sizes, and rechecks the Azure startup grant before each start. It accepts up to three start requests per listed machine on average across the lease. No operator login material goes to a worker. Keep the operator online for changes to power state. Running tasks use the coordinator's own Rex connections.

Lease expiry stops new requests. Running VMs can still incur charges. Keep independent Azure shutdown schedules and check actual VM state after failures. Deallocation retains storage and associated resources. Never enroll a shared machine. Scale checks the fleet ledger for pending tasks and cannot detect unrelated work on the same machine.

## Coordinator

Create a clean dedicated Git checkout at `~/.local/share/rbox/fleets/projects/PROJECT/repo` with at least one commit. A project shares this checkout and `memory.md` across its fleet windows. Use a trusted checkout, no secrets and a dedicated branch. For a synthetic exercise run these from the coordinator block after creating demo/build and enrolling writer and tester.

```sh
base="$HOME/.local/share/rbox/fleets/projects/demo"
mkdir -p "$base"
git init -b main "$base/repo"
git -C "$base/repo" -c user.name=Rbox -c user.email=lab@localhost commit --allow-empty -m "Start lab"
rbox-fleet chat demo/build
```

Use a fresh directory for the lab. The CLI requires an explicitly configured Claude Bedrock fleet policy and a working claude-azure or claude-bedrock launcher. A chat can trigger paid model calls and VM starts inside authorized windows. The user may need to approve workspace trust once.

Try this prompt:

> Wake both workers. Have writer implement a small Python function in durations.py to parse integer minute or hour strings. Have tester write unittest cases in test_durations.py from that specification. Review each change and apply it locally, run the tests, save the outcome to project memory, then scale to zero.

Check the test code and exact commit before approving execution. Python tests run as the tester OS user. They are real code with that machine's permissions. The tool offers a fresh directory, not a security sandbox for untrusted programs.

## What each action does

- `status` lists enrolled workers and task IDs. Enrollment persists across VM shutdown.
- `scale` requests a count from zero to the enrolled limit in alphabetical worker order. It waits for unchanged Rex identities and sessions on startup. Scale to zero deallocates dedicated VMs. This does not create fresh Azure resources.
- `delegate` sends a brief and one small top-level text file to one worker. The coordinator stages its response in a separate Git worktree and returns the diff. Use a fresh ID. Workers have no Git credentials. The runner also copies fleet context into the task directory, so keep snapshots non-sensitive.
- `review` displays a diff or applies the reviewed SHA by fast-forward only. Apply dependent changes sequentially. Divergent edits require reconciliation. No Git push is performed.
- `check_python` runs one reviewed module and unittest file at the applied SHA on the Azure tester. A nonzero exit or missing result needs attention.
- `result` retrieves a recorded task by ID. Inspect this before retrying an interrupted call.
- `memory` reads or appends short project notes. The coordinator should read these after reconnecting.

All seven operations have matching fleet CLI commands. Use `rbox-fleet check-python --help` for the test command. Reopen chat with `rbox-fleet chat PROJECT/FLEET` after restarting the machine. The ledger and Git worktrees survive a restart. The live conversation process does not.
