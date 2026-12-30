---
name: rbox-fleet
description: Manage Rex projects and worker fleets with rbox. Use for placement, task dispatch, coordinator chat, and result recovery.
---

Run fleet commands on the coordinator that owns the state. Use `rbox fleet` or the standalone `rbox-fleet`. A session represents a project, a window represents a fleet, and the first block runs the coordinator.

On the operator, check `rbox fleets --json`, then preview `rbox init --provider PROVIDER --plan`. Use one fleet per provider. Open it with `rbox init --provider PROVIDER`. Keep both workers on the same provider. Azure can provision new machines from macOS. Other providers require linked Rex hosts. Temporary compute tests do not create persistent fleets. Check power permissions, grant expiry and shutdown schedules. The coordinator uses its managed identity. Use `--prepare-only` to skip model launch. Never grant new permissions without approval. Use `--provider local` for an explicit local chat.

1. Check `rbox fleet list`, `rbox fleet inventory` and `rbox fleet status PROJECT/FLEET`. Reuse the existing window. A shell alone is not a running agent.
2. Honor the user's provider, account and region. Use the saved fleet for that provider. Stop if its account or placement differs. Keep cloud administration and credentials on the operator.
3. Confirm compute and model billing separately before paid actions. `rbox billing --check` can show balances. It cannot establish workload coverage. Never substitute providers or invent a funding receipt.
4. Use a fresh ID for each task. After interruption inspect `rbox fleet result PROJECT/FLEET ID` before retrying. Review the exit code, log and artifacts. Never put credentials into persisted arguments or shared context.
5. Use `rbox fleet chat PROJECT/FLEET` for a configured Bedrock coordinator. Read project memory. Scale only dedicated Azure workers with an approved hosted start window or legacy operator lease. Review each proposed diff before applying its exact SHA. Inspect code before approving execution.
6. Report the evidence for work completed. Distinguish generated tests from passing tests. After an assignment, scale dedicated idle workers to zero unless asked to keep them running. Verify actual deallocation with the operator.

For local tests use `--host local --provider test`. These tasks share the coordinator account.
