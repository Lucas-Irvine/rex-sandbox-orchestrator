# Managed sandbox compatibility

Start on the operator. `rbox providers` shows the transport and the highest test completed for each adapter in this repository. `rbox providers --check` also queries the saved account selectors. Neither command checks a wallet or grants permissions.

| Provider | Command installed separately | Scope | Limits requested |
| --- | --- | --- | --- |
| Freestyle | freestyle 0.2.29 | Team ID | No Internet, 300 s idle timeout, ephemeral on stop, no hard TTL |
| Render | render | Active workspace and sandbox group | 1 CPU, 2 GB, deny egress, 600 s |
| Vercel | vercel and sandbox | User, team, project and region | 1 CPU, no failover, deny egress, 600 s |
| Blaxel | bl | Workspace | 1024 MiB, default network, 10 min deletion policy |
| Fly Sprites | fly | Organization | Provider defaults, no hard TTL |

## Three-machine compute test

Use `--compute-test` for disposable diagnostics. Only these tests can override individual worker providers. Preview the placement offline.

```sh
rbox init --compute-test --provider freestyle --plan
rbox init --compute-test --provider blaxel --tester-provider freestyle --plan
```

Remove `--plan` to sign in and review the selected accounts. Use dedicated accounts without inherited secrets. Confirm charges only after reviewing coverage. AWS and Google Cloud additionally require a [private credit receipt](private-vm.md) per generated VM target. For explicit automation on managed providers, `--compute-test --accept-compute-charges` accepts charges even when credits cannot be verified. It does not waive VM receipts.

Three temporary Rex servers run a synthetic job. The coordinator chooses the task, the writer returns a shell function, the tester runs it and the coordinator reviews the result. The operator relays the artifacts, checks that each host and session survived a reconnect, then requests cleanup even on task failure. Keep the operator online and verify resource deletion if interrupted. No AI model is called.

The live mixed test used Blaxel for coordination and writing and Freestyle for testing. Other combinations are experimental. This test does not create a persistent chat.

## Offline plans

```sh
rbox trial --provider freestyle --account "$FREESTYLE_TEAM_ID" --plan
rbox trial --provider render --account "$WORKSPACE" --group "$GROUP" --plan
rbox trial --provider sprites --account "$ORG" --plan
rbox trial --provider blaxel --account "$WORKSPACE" --plan
rbox trial --provider vercel --account "$USER_NAME" --team "$TEAM" --project "$PROJECT" --region iad1 --plan
```

These plans work without cloud CLIs. A live run requires `rbox login PROVIDER --account ACCOUNT` on the operator, the CLI tools above and curl. Use a dedicated sandbox account or group with no inherited secrets or data. Verify the active workspace, image, region, egress, storage and spending controls with the provider. Use a dedicated Fly organization with an independent cleanup watchdog. Stop if funding or the cleanup window is uncertain.

## Freestyle

Use `rbox login freestyle` to verify the active [Freestyle CLI](https://www.freestyle.sh/docs/vms) team and save its ID. Set `FREESTYLE_TEAM_ID` to the returned account value. To select a different team, pass `--account TEAM_ID`. The adapter uses the CLI login, ignores project dotenv files and API key overrides, and checks VM list access. No anonymous signup is needed.

The probe requests an ephemeral VM without Internet or automatic restart. It copies the verified archive through the filesystem API and uses the returned VM ID for both executions and deletion. A 300-second idle timeout does not limit total runtime. Use an independent cleanup watchdog. After interruption, locate the exact generated slug and verify ownership before cleanup.

## Run once

Review the exact plan using the [private receipt format](private-vm.md). Replace `--plan` with `--credit-receipt "$RECEIPT"` on the same command. Keep the receipt outside the checkout. It is an operator assertion and cannot enforce a spending cap. A successful identity check says nothing about grant eligibility. No paid fallback is supported.

The probe creates a randomly named sandbox. It verifies the stable Linux amd64 Rex download on the operator. Rust verifies and extracts the binary locally. Freestyle and Render receive a copy, Sprites and Vercel receive the executable on stdin and Blaxel downloads the matching archive using curl, wget or Python and extracts it with unzip or Python. Every guest checks the executable digest. The guest requires a POSIX shell, sha256sum, nohup and a writable executable /tmp. Root images also require useradd or adduser and runuser or su so the server can run as an unprivileged user. Rex listens on a private Unix socket. The probe creates a session and runs a block that writes a unique result. A second provider exec checks the host ID, session ID and result. The probe then requests teardown and checks inventory or waits for destruction.

These adapters are experimental. A successful reconnect proves continuity across two commands. It does not establish a durable desktop transport, recovery after suspension, agent credential renewal or enrollment as a worker. The host and session disappear at teardown. Never give these probes a project checkout, personal credentials or a model key.

If creation times out or the process is interrupted, inspect the exact name printed on stderr and the consumed receipt suffix. A resource may exist even without a create response. Confirm ownership in the selected account before stopping it, check for retained storage and reconcile provider usage. Never retry blindly.
