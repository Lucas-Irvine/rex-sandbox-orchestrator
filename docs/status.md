# Accounts and credits

Run `rbox status` on the computer where you connected your accounts. It checks saved logins in parallel without opening a browser or starting VMs. It reuses recent results for five minutes. In a terminal, older cached results appear while the checks run.

```sh
rbox status
rbox status azure --refresh
rbox status --offline
rbox status --json
rbox billing aws --open
```

- **Azure** shows the estimated balance for the subscription's billing profile, the expiry when there is one grant, and the running count across registered VMs. Other projects can share that balance.
- **AWS** checks the saved profile. A Free Tier plan balance only covers that plan. Check AWS Billing for promotional grants and eligible services.
- **Google Cloud and managed providers** can show a dated dashboard snapshot. Google snapshots are tied to the selected project's linked billing account.

To record a balance, check the provider dashboard and replace the example values below. Use `--account ID` if you have multiple saved accounts. Keep support-only credits separate from compute.

```sh
rbox status gcp --record-usd 1200.50 --expires 2028-01-31 --label 'Cloud grant'
```

Snapshots stay on this computer under `~/.local/share/rbox/status`. They change only when you record another value. `--refresh` checks provider data and login status. `--offline` skips all network calls. JSON includes full account IDs, billing links and timestamps in Unix seconds. Treat the output as private.

Unavailable means no balance could be confirmed. No status result authorizes spending or verifies coverage.

## Managed accounts

Status lists all supported providers. If you haven't saved a Blaxel or Vercel account, it checks the current Blaxel workspace and Vercel username through their CLIs. These appear as `CLI login` and stay separate from provisioning. Vercel verifies the user only. For Sprites and Render, choose the Fly organization or Render workspace with the login command shown in the table.

Record Blaxel credits in their own units with `rbox status blaxel --account my-workspace --record-credits 1250`. The table uses `cr` for credits and `$` for USD. JSON lists providers without a selected account in `unconfigured` and marks discovered accounts with `discovered: true`.
