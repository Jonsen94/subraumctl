# AGENTS.md

## Required checks

Before finishing any change, run:

```sh
nix fmt
nix flake check
```

`nix flake check` must pass. Do not report a change as complete while this
check fails.

The flake check runs, for each of the eight combinations of the Cargo features
`strichliste`, `mcp` and `tui-mouse` (from none to all three):

- `cargo test`, which also builds every target (`test-*` checks)
- `cargo clippy --all-targets -- -D warnings` (`clippy-*` checks)

It also builds the `subraumctl` and `subraumctl-mcp` packages and runs the
`treefmt` formatting check. The combinations are generated from the
`[features]` table in `Cargo.toml`, so a new feature is covered automatically.
