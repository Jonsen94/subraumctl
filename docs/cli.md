# Command line conventions

These rules hold for every `subraumctl` command. `subraumctl <command> --help`
lists the options of that command.

## Errors and exit codes

A failed command prints one line to stderr and exits with status 1:

```text
subraumctl: failed to connect: [-1] TCP/TLS connect failure
```

The line is the error message followed by its causes, joined with `: `. It is
coloured only when stderr is a terminal and `NO_COLOR` is unset. Add `-v` for
the full report with source locations.

| Exit status | Meaning |
|---|---|
| 0 | success |
| 1 | the command failed |
| 2 | usage error (unknown flag, invalid value); the message is clap's |
| 141 | stdout was closed early, as in `subraumctl … \| head` |

## Dry runs

`--dry-run` validates the command and prints what would be sent, without
opening any connection. Every command uses the same format, one line per wire
action:

```text
dry-run: <transport> <action> <target> [<payload>]
```

```console
$ subraumctl --dry-run dmx subraum.all rainbow
dry-run: mqtt publish edi/cmd/dmx {"args":"subraum.all rainbow"}
$ subraumctl --dry-run white-light status
dry-run: mqtt subscribe light/esp/status/#
$ subraumctl --dry-run heizung set hack 21
dry-run: amqp publish cmd/heizung {"args":"set hack 21.0 -d 180","cmd":"heizung","user":"subraumctl"}
$ subraumctl --dry-run music pause
dry-run: mpd command audiomaster:6600 pause 1
```

With `--json` each action is one object with the same fields:

```json
{"dry_run":true,"transport":"mqtt","action":"publish","target":"edi/cmd/dmx","payload":"{\"args\":\"subraum.all rainbow\"}","retain":false}
```

| Field | Value |
|---|---|
| `dry_run` | always `true` |
| `transport` | `mqtt`, `http`, `amqp` or `mpd` |
| `action` | `publish` or `subscribe` (MQTT), the HTTP method, `publish` (AMQP), `command` (MPD) |
| `target` | MQTT topic, URL without credentials, AMQP `<exchange>/<routing key>`, or MPD address |
| `payload` | what would be sent: a string, an object, or `null` for reads |
| `retain` | MQTT publishes only |

AMQP payloads omit the reply address (`src`), which only exists once a reply
queue has been created. Retained MQTT publishes read
`dry-run: mqtt publish (retain) <topic> <payload>` as text.
