# Contributing

Install stable Rust and the macOS command line tools. The app runs on macOS 14 or later. Build the Rust app from the repository root:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
./build-native.sh
./bundle-app.sh
```

For SSH trust or session changes, run `./run-ssh-fixture.sh` against its disposable local server. Do not test against production servers without explicit authorization.

Open a pull request describing the change, tests and limitations. Include negative and security tests when relevant and screenshots for UI changes. Product code belongs in `crates/**`; use typed service boundaries, preserve strict host-key verification, keep secrets out of logs and persistent metadata, and never construct shell commands from remote paths or user text. See [AGENTS.md](AGENTS.md) for the full project rules.
