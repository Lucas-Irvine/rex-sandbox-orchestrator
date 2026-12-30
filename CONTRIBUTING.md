# Contributing

Use Rust 1.89 or later on macOS or Linux. The offline tests use Python 3 for a mock provider CLI.

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo publish --dry-run --locked
```

Run `./validate.sh` with Bicep installed for offline template checks. With Rex on PATH, run `./scripts/local-layout.sh` and `./scripts/local-reconnect.sh` as an unprivileged user. Docker is needed for the Linux runner tests.

Keep provider credentials, real account details and live deployments out of tests. Cover failed creation, reconnect and cleanup paths. Report which checks ran against a simulator and which ran on live infrastructure.
