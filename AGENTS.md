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

- `cargo test --workspace`, which also builds every target (`test-*` checks)
- `cargo clippy --workspace --all-targets -- -D warnings` (`clippy-*` checks)

Both cover every package of the workspace; `subraumctl-mcp` is left out of the
combinations without the `mcp` feature.

It also builds the `subraumctl` and `subraumctl-mcp` packages and runs the
`treefmt` formatting check. The combinations are generated from the
`[features]` table of the root `Cargo.toml`, so a new feature is covered automatically.

## Layout

The root package `subraumctl` runs the commands. The parts live in `crates/`:
a base package per transport (`edi` for AMQP, `mqtt`, `http`), one package per
part on top of them, and the front ends `cli`, `tui` and `mcp`. Put a new part
into its own package; shared helpers go into `core` or the transport's base
package. See "Source layout" in `README.md`.
