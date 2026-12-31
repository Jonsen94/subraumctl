# AGENTS.md

## Required checks

Before finishing any change, run:

```sh
nix fmt
nix flake check
```

`nix flake check` must pass. Do not report a change as complete while this
check fails.

The flake check runs, for a fixed list of feature sets of the root package:

- `cargo test --workspace`, which also builds every target (`test-*` checks)
- `cargo clippy --workspace --all-targets -- -D warnings` (`clippy-*` checks)

The sets are: no features (`none`), each bundle defined in the root
`Cargo.toml` (`default`, `desktop`, `full`), and every feature together
(`all`). They are read from the `[features]` table, so a new feature is covered
by `all` and by the bundles it is added to. `self-update` is in no bundle on
purpose and only checked by `all`. Single features and other
hand-picked combinations are not checked. Both commands cover every package of
the workspace; `subraumctl-mcp` is left out of the sets without `mcp`.

It also builds the `subraumctl` and `subraumctl-mcp` packages and runs the
`treefmt` formatting check.

## Layout

The root package `subraumctl` runs the commands. The parts live in `crates/`:
a base package per transport (`edi` for AMQP, `mqtt`, `http`), one package per
part on top of them, and the front ends `cli`, `tui` and `mcp`. Put a new part
into its own package; shared helpers go into `core` or the transport's base
package. See "Source layout" in `README.md`.
