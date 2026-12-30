# Network detection

`subraumctl` checks whether this computer is in the subraum network, on WiFi
or LAN alike. Scripts can ask with `network status`; the TUI uses the answer
to skip an MQTT connect that could only time out.

## CLI

```sh
subraumctl network status
subraumctl --json network status
subraumctl network status --network-probe heizung.example:5672
subraumctl network status --network-ssid subraum
subraumctl network status -q && subraumctl tui
subraumctl --dry-run network status
```

```console
$ subraumctl network status
network: inside
answered: mqtt.subraum.c3pb.de:1883
probed: mqtt.subraum.c3pb.de:1883
elapsed: 12 ms
```

A `wifi: <name> (matches --network-ssid)` line is added when the SSID hint
could be read. `get` is an alias of `status`.

| Result | Exit status | Meaning |
|---|---|---|
| `inside` | 0 | a probe target accepted a connection (or a trusted WiFi name matched) |
| `outside` | 3 | targets were probed and none answered in time |
| `unknown` | 4 | detection is off, or there was nothing to probe |

`outside` and `unknown` print the result on stdout and nothing on stderr: the
command worked, the status is its answer. `--quiet` leaves only the status.

`--json` prints one object:

```json
{"network":"inside","answered":"mqtt.subraum.c3pb.de:1883","targets":["mqtt.subraum.c3pb.de:1883"],"ssid":null,"ssid_matches":null,"elapsed_ms":12}
```

| Field | Value |
|---|---|
| `network` | `inside`, `outside` or `unknown` |
| `answered` | the target that accepted the connection, or `null` |
| `targets` | every `host:port` that was probed |
| `ssid` | the current WiFi name, or `null` without a hint |
| `ssid_matches` | whether it is one of `--network-ssid`; `null` without a hint |
| `elapsed_ms` | how long the check took |

`--dry-run` lists what would be probed and connects to nothing:

```console
$ subraumctl --dry-run network status --network-ssid subraum
dry-run: tcp connect mqtt.subraum.c3pb.de:1883
dry-run: process run nmcli -t -f active,ssid dev wifi
```

## Options

All of them are global: they may stand before or after the command name and
apply to `network status` and `tui`.

| Option | Environment variable | Default | Meaning |
|---|---|---|---|
| `--network-probe <HOST:PORT>` | `SUBRAUMCTL_NETWORK_PROBE` (comma separated) | host and port of `--broker` | target that only answers inside the subraum; repeatable |
| `--network-timeout <SECONDS>` | `SUBRAUMCTL_NETWORK_TIMEOUT` | 1 | time for the whole check (1–120) |
| `--network-ssid <NAME>` | `SUBRAUMCTL_NETWORK_SSID` (one name) | none | WiFi name of the subraum, reported as a hint; repeatable |
| `--network-trust-ssid` | | off | a matching WiFi name counts as inside even when no probe answers |
| `--no-network-detect` | | off | check nothing; the result is `unknown` |

Probes given with `--network-probe` replace the broker as target, they are
not added to it. IPv6 addresses are written in brackets: `[fd00::1]:1883`.
A broker URI without a port is probed on 1883, or 8883 for `ssl://`.

## TUI

The TUI checks once at start, in the background, and shows the result in the
header (`net: inside`) and in the **Network** panel of the **System** tab,
together with the target that answered, the WiFi hint and the duration.

- **Inside** or **unknown**: the TUI connects to MQTT as before. The connect
  starts when the check answers, at most `--network-timeout` after start.
- **Outside**: the automatic connect is skipped and the status bar says
  `Not in the subraum network — not connecting (C to connect anyway)`.
  **C** opens the connection menu, which connects regardless of the result.
- `--no-connect` never connects by itself, whatever the result.
- `--no-network-detect` restores the old behaviour: connect immediately.

Nothing polls. The check runs again when you press **r** on the System tab,
and when you choose Connect or Reconnect in the connection menu. A later
result never connects or disconnects by itself.

On a narrow terminal the header shortens the state to `outside` or leaves it
out when the connection label needs the room; the System tab always has it.

## How detection works

1. Every target is resolved and connected to over TCP at the same time. The
   first one that accepts the connection wins; the connection is closed
   again without sending anything.
2. If none accepted within the timeout, the result is `outside`. A refused
   connection, a failed DNS lookup and no answer are all "did not accept".
3. With `--network-ssid`, `nmcli -t -f active,ssid dev wifi` is run next to
   the probes and the active WiFi name is compared with the given names. The
   hint is left out when `nmcli` is not installed, fails, takes longer than
   the timeout, or the computer is not on WiFi. A missing hint is never an
   error.
4. The hint does not change the result, unless `--network-trust-ssid` is
   given: then a matching name makes it `inside` even when no probe answered.

## Limits

- The probe tests reachability, not location. A target that also answers
  from the internet, or through a VPN into the subraum, counts as inside.
  Choose targets with `--network-probe` that are only reachable in the space.
- A network that accepts every TCP connection itself (some transparent
  proxies, captive portals and sandboxes do) makes every target look
  reachable, so the result is `inside` everywhere on it.
- The default target is the configured MQTT broker. With a public `--broker`
  the result is always `inside`; give a `--network-probe` or use
  `--no-network-detect`.
- A target that is down makes the subraum look like `outside`. Several
  targets help: one answer is enough.
- A WiFi name proves little: anyone can name a network `subraum`. That is
  why it is only a hint unless you trust it explicitly. The hint needs
  NetworkManager and does not see wired connections.
- One second is short on a slow link. Raise `--network-timeout` if the check
  says `outside` while inside. Outside the subraum the TUI then takes that
  long at start to say so.

## Build feature

Network detection is the Cargo feature `netdetect`, enabled by default.
Without it the `network` command and the options above do not exist and the
TUI connects as before.
