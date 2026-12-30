# Soundboard

The **Soundboard** tab searches the available samples with
`sobfind <search text>` and triggers a selected match with `sob <sample>`. Both
commands go directly to EDI over AMQP, like the Pizzamat integration. No local
shell commands are executed. The existing four SOB actions under **Alerts**
remain unchanged on MQTT.

## Usage

```sh
subraumctl tui --view soundboard
# Offline preview without network access:
subraumctl --dry-run tui --view soundboard --no-connect
```

- Type text into the search field and press **Enter**. Only Enter sends the
  search; there is no automatic search while typing and no polling.
- **Esc** leaves text input, **/** opens it again. In the search field `q`,
  `Q`, `C`, `r` etc. count as text; **Ctrl+C** still quits the app.
- **r** outside the search field repeats the last search.
- **↑/↓**, **PgUp/PgDn**, **Home/End** select a match or the search field.
- **Enter** on a match triggers exactly that sample name. Spaces are
  preserved. In safe mode, which is active by default, a confirmation appears
  first, with **Cancel** preselected.
- **Ctrl+T** focuses the traffic pane when text input is not active.

The search text, results, empty result lists, running requests and errors are
displayed. At most one request is active at a time. Failed commands are not
retried automatically. `--no-connect` disables the automatic MQTT connection,
but does not prevent explicit Soundboard requests. `--dry-run` also prevents
AMQP access.

## Command line

```sh
subraumctl soundboard search noot
subraumctl soundboard play 'noot noot'
subraumctl --json soundboard search airhorn
subraumctl --dry-run soundboard play 'noot noot'
```

`search` prints one match per line, or with `--json` one object
`{"matches":["…"],"truncated":false}`. `play` expects exactly one sample name
from a search; names with spaces must be quoted and are sent unchanged. `play`
does not ask for confirmation and only reports that the broker accepted the
command (`{"published":true,"sample":"…"}` with `--json`), not that anything
was audible. `--dry-run` shows the command in the
[shared dry-run format](cli.md#dry-runs) without connecting. The options
`--soundboard-amqp-url` and `--soundboard-timeout` follow the command:
`subraumctl soundboard --soundboard-timeout 5 search noot`.

## Connection

| Option | Environment | Default |
|---|---|---|
| `--soundboard-amqp-url` | `SUBRAUMCTL_SOUNDBOARD_AMQP_URL` | `amqp://amqp.subraum.c3pb.de:5672/%2f` |
| `--soundboard-timeout` | `SUBRAUMCTL_SOUNDBOARD_TIMEOUT` | 15 seconds (1–120) |

These settings are independent of the MQTT broker and of the heating and
Pizzamat endpoints. The timeout covers connecting, publishing and the search
reply together; closing the connection can take up to two additional seconds.

## EDI protocol

Exchange `cmd`, routing key `sobfind` or `sob`:

```json
{"cmd":"sobfind","args":"search text","user":"subraumctl","src":"subraumctl.recv.<private-queue>","dst":null}
```

`user` is `subraumctl` unless `--user` or `SUBRAUMCTL_USER` names the sender.

Before publishing, a private exclusive auto-delete queue is bound to exchange
`msg`. The reply address replaces `recv` with `send`. Replies are matched by
exchange and routing key, not by the JSON field `user`. The string `msg`
contains the header line `Matched <number> files:` followed by one match per
line (`\n`); the header line and empty lines are skipped. At most 64 KiB per
reply and 500 matches are accepted; further matches are visibly marked as
truncated.

`sob` waits only for mandatory routing and the broker's publisher confirmation,
not for a service reply that may never arrive. The confirmation does **not**
mean that a sample was audibly played. After a timeout that follows the
publish, the command may already have been executed — hence no automatic
replay.

## Tests

Tests cover input validation, EDI payloads, reply matching and limits, dry run
without network, search input, match selection, safe mode and rendering. The
protocol tests use synthetic replies; a live test against the Soundboard
service is not part of `nix flake check`.
