# Network detection

`subraumctl` checks whether this computer is in the subraum network, on WiFi
or LAN alike. Scripts can ask with `network status`; the TUI uses the answer
to skip an MQTT connect that could only time out.

Two things are told apart:

- **reachable**: a subraum service answers. That is also true through a VPN.
- **present**: this computer is attached to the subraum's own network. It
  uses the subraum's router (known by its MAC address) or is connected to
  the WiFi `subraum` or `subraum-legacy`. This is what automatic logins
  depend on.

Either one makes the result `inside`.

## CLI

```sh
subraumctl network status
subraumctl --json network status
subraumctl network status --network-probe heizung.example:5672
subraumctl network status --network-ssid subraum --network-ssid guests
subraumctl network status --network-gateway-mac 00:0d:b9:3c:b8:91
subraumctl network status -q && subraumctl tui
subraumctl --dry-run network status
```

```console
$ subraumctl network status
network: inside
answered: mqtt.subraum.c3pb.de:1883
probed: mqtt.subraum.c3pb.de:1883
router: 172.31.64.1 00:0d:b9:3c:b8:91 (the subraum's router)
wifi: subraum (matches --network-ssid)
present: yes
elapsed: 12 ms
```

The `router:` line is missing without an IPv4 default route, the `wifi:`
line when the WiFi name could not be read. `get` is an alias of `status`.

| Result | Exit status | Meaning |
|---|---|---|
| `inside` | 0 | a probe target accepted a connection, or this computer is present (router or WiFi name) |
| `outside` | 3 | every check ran and none found the subraum |
| `unknown` | 4 | detection is off, or every check is switched off |

`outside` and `unknown` print the result on stdout and nothing on stderr: the
command worked, the status is its answer. `--quiet` leaves only the status.

`--json` prints one object:

```json
{"network":"inside","answered":"mqtt.subraum.c3pb.de:1883","targets":["mqtt.subraum.c3pb.de:1883"],"ssid":null,"ssid_matches":null,"gateway":"172.31.64.1","gateway_mac":"00:0d:b9:3c:b8:91","gateway_matches":true,"present":true,"elapsed_ms":12}
```

| Field | Value |
|---|---|
| `network` | `inside`, `outside` or `unknown` |
| `answered` | the target that accepted the connection, or `null` |
| `targets` | every `host:port` that was probed |
| `ssid` | the current WiFi name, or `null` when it could not be read |
| `ssid_matches` | whether it is one of `--network-ssid`; `null` with `ssid` |
| `gateway` | the IPv4 default router, or `null` without one |
| `gateway_mac` | its MAC address, or `null` while the kernel does not know it |
| `gateway_matches` | whether it is one of `--network-gateway-mac`; `null` with `gateway` |
| `present` | the router or the WiFi name matched |
| `elapsed_ms` | how long the check took |

`--dry-run` lists what would be probed and connects to nothing:

```console
$ subraumctl --dry-run network status
dry-run: tcp connect mqtt.subraum.c3pb.de:1883
dry-run: local exec nmcli -t -f active,ssid dev wifi
```

## Options

All of them are global: they may stand before or after the command name and
apply to `network status` and `tui`.

| Option | Environment variable | Default | Meaning |
|---|---|---|---|
| `--network-probe <HOST:PORT>` | `SUBRAUMCTL_NETWORK_PROBE` (comma separated) | host and port of `--broker` | target that only answers inside the subraum; repeatable |
| `--network-timeout <SECONDS>` | `SUBRAUMCTL_NETWORK_TIMEOUT` | 1 | time for the whole check (1–120) |
| `--network-gateway-mac <MAC>` | `SUBRAUMCTL_NETWORK_GATEWAY_MAC` (comma separated) | `00:0d:b9:3c:b8:91` | MAC address of the subraum's router; repeatable, an empty value switches the check off |
| `--network-ssid <NAME>` | `SUBRAUMCTL_NETWORK_SSID` (one name) | `subraum`, `subraum-legacy` | WiFi name of the subraum; repeatable, given names replace the defaults, an empty name switches the check off |
| `--no-network-detect` | | off | check nothing; the result is `unknown` |

Probes given with `--network-probe` replace the broker as target, they are
not added to it. IPv6 addresses are written in brackets: `[fd00::1]:1883`.
A broker URI without a port is probed on 1883, or 8883 for `ssl://`.

## TUI

The TUI checks once at start, in the background, and shows the result in the
header (`net: inside`) and in the **Network** panel of the **System** tab,
together with the target that answered, the duration and what makes this
computer present (`here: subraum router`, `here: subraum WiFi`) or that
nothing does.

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
3. The router: the IPv4 default route is read from `/proc/net/route` and
   the router's MAC address from the kernel's neighbour table,
   `/proc/net/arp`, then compared with `--network-gateway-mac`. Nothing is
   sent for this, with one exception: when the kernel has not learnt the
   address yet, one empty UDP datagram to the router's discard port makes
   it ask. This needs no IPv6 and no privileges. A MAC address only exists
   on the local network, so a VPN into the subraum cannot make it match.
   The subraum's WiFi and LAN share the router, so one address covers both.
4. The WiFi name: `nmcli -t -f active,ssid dev wifi` is run next to the
   probes and the active name is compared with `--network-ssid`. It is left
   out when `nmcli` is not installed, fails, takes longer than the timeout,
   or the computer is not on WiFi. That is never an error.
5. A match in 3 or 4 means `present`, and `inside` even when no probe
   answered.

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
- A WiFi name proves little: anyone can name a network `subraum`, and then
  the result is `present` there. Switch the check off with
  `--network-ssid ''` if that matters to you; the router check remains. The
  WiFi check needs NetworkManager.
- The router check is Linux only and IPv4 only. When the router is replaced,
  its MAC address changes: until the default is updated, set
  `--network-gateway-mac` (`ip neigh` shows the address of the default
  router). With several default routes the preferred one is used unless
  another one matches.
- `present` is no proof either: a MAC address can be copied. It keeps
  honest setups honest, such as a VPN or a service with a public address.
- One second is short on a slow link. Raise `--network-timeout` if the check
  says `outside` while inside. Outside the subraum the TUI then takes that
  long at start to say so.

## Build feature

Network detection is the Cargo feature `netdetect`, enabled by default.
Without it the `network` command and the options above do not exist and the
TUI connects as before.
