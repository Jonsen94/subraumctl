# Audio read-back and playing from this computer

The Audio tab and `subraumctl audio mute|unmute|attach|detach|volume` send
commands over MQTT to EDI ([command table](cli.md#audio)). Nothing reports the
result over MQTT, so on its own the tab shows `?` until a value was set in the
running session.

The optional build feature `audio-pulse` reads the real state from the sound
servers and lets this computer play into a room. It is not part of the default
build:

```sh
cargo build --release --features audio-pulse
```

It runs the `pactl` program (PulseAudio or PipeWire, from `pulseaudio-utils` or
`pipewire-pulse`); there is no library dependency. Without `pactl` the commands
below fail with one message saying so, the Audio tab says that there is no
read-back, and everything else works as before.

Commands are still sent over MQTT only. `subraumctl` never sets a volume, a
mute or a module on a room host through `pactl`.

## How the rooms are wired

| Place | Host | Sound server | Sinks |
|---|---|---|---|
| master | `audiomaster` | PulseAudio 17 | `audio.subraum` (music), `notify.subraum` (soundboard) |
| hack | `gretel` | PulseAudio 12.2 | `audio.hack`, `notify.hack` |
| make | `hensel` | PulseAudio 12.2 | `audio.make`, `notify.make` |
| cook | `hexe` | PulseAudio 12.2 | `audio.cook`, `notify.cook` |
| elab | not known | | |

The master sends its two sinks as RTP to multicast addresses. Every room host
has one `module-rtp-recv` per stream that plays what it receives into
`audio.<room>` or `notify.<room>`, which are `module-remap-sink` sinks on the
room's sound card. The servers accept anonymous TCP connections from the
space's network, which is what `pactl -s tcp:<host>` uses.

elab has no default host, so it is shown as `no host` until one is given with
`--audio-host elab=<host>`.

## Reading the state

```console
$ subraumctl audio status
ROOM    HOST        MUSIC      SOUNDBOARD ATTACHED
hack    gretel      65%        73%        yes
make    hensel      host unreachable: Connection failure: Connection refused
cook    hexe        40% muted  73%        no
elab    —           no host
master  audiomaster 100%       100%       —
$ subraumctl audio status hack --json
{"rooms":[{"attached":true,"host":"gretel","music":{"muted":false,"receiver":true,"sink":"audio.hack","volume":65},"room":"hack","soundboard":{"muted":false,"receiver":true,"sink":"notify.hack","volume":73},"status":"ok"}]}
```

`status` (alias `get`) is read-only. Per room and stream it reports the sink
volume in percent (the loudest channel), mute, and whether the stream's RTP
receiver is loaded. Without a room it also reads the two master sinks.

A host that does not answer is `host unreachable` for its room (`"status":
"unreachable"` with the reason in `"error"`); the other rooms are still read
and the command succeeds. A room without a host has `"status":"no_host"`. A
sink the host does not have is `no sink` (`null` volume and mute). Hosts are
read at the same time, and every `pactl` call is ended after `--audio-timeout`
seconds, so a host that is switched off costs at most that long.

`--dry-run` prints the `pactl` calls instead of making them, in the
[shared dry-run format](cli.md#dry-runs):

```console
$ subraumctl --dry-run audio status hack
dry-run: local exec pactl -s tcp:gretel --format=json list sinks
dry-run: local exec pactl -s tcp:gretel list short modules
```

### What "attached" means

> [!NOTE]
> This is an assumption that could not be tested. A room counts as attached
> while a `module-rtp-recv` with `sink=audio.<room>` is loaded on its host. The
> EDI commands `amd` (detach) and `ama` (attach) are believed to unload and
> load that module. If they work differently, for example by moving or muting
> the stream, the attached column is wrong while volume and mute stay correct.

## In the TUI

With `audio-pulse` the Audio tab shows what the rooms report:

- The volume slider, mute and attach/detach show the state of `audio.<room>`
  whenever it is known. Otherwise they fall back to the last value set in the
  running session, or `?`.
- Below the controls each room shows its soundboard sink read-only as
  `sfx <percent>` (with `muted`), or `host unreachable`, `no host`, or `not
  read yet`.
- The line above the rooms shows the two master sinks.

Nothing is polled. When the tab is opened every host is read once and one
`pactl -s tcp:<host> subscribe` per reachable host is started; a host is read
again when it reports a sink, module or sink-input event (a burst of events is
one read). The subscriptions end when the tab is left and when the TUI exits.
A host that was unreachable is not asked again until the tab is opened again
or `r` is pressed.

After a volume, mute or attach command the tab shows the value that was sent
only until the room's sound server reports the change, which is then read
back. A slider that was moved but not yet sent is also replaced by the next
read.

`--no-connect` keeps its meaning: nothing is read automatically, and `r` on
the Audio tab reads once. `--dry-run` reads nothing.

## Playing from this computer

```sh
subraumctl audio connect hack          # music sink of one room
subraumctl audio connect hack:notify   # its soundboard sink
subraumctl audio connect master        # every attached room (alias: all)
subraumctl audio connections
subraumctl audio disconnect hack
subraumctl audio disconnect --all
```

| Target | Remote sink | Host |
|---|---|---|
| `hack`, `make`, `cook`, `elab` (same as `<room>:music`) | `audio.<room>` | the room's host |
| `<room>:notify` (same as `<room>:soundboard`) | `notify.<room>` | the room's host |
| `master`, `all` | `audio.subraum` | the master |
| `master:notify` | `notify.subraum` | the master |

`connect` loads a tunnel into the sound server of this computer:

```text
pactl load-module module-tunnel-sink server=tcp:<host> sink=<remote sink> sink_name=subraumctl.<remote sink> sink_properties=device.description=subraum-<room>
```

A new output with the sink name `subraumctl.<remote sink>` appears in the
volume control. PulseAudio labels it with the remote sink's own description
followed by `on <user>@<host>` and ignores the requested description; the sink
name is what identifies it.

> [!WARNING]
> Everything played to that output is audible in the room, at the room's
> volume. `subraumctl` never changes the default output: choose the new output
> for each application that should play there, for example in `pavucontrol`,
> and disconnect when done.

The target `all` is the master sink that all attached rooms play; the option
`--all` of `disconnect` is something else, it removes every tunnel.

### Cleanup

The tunnel belongs to the sound server of this computer and stays loaded after
`subraumctl` has ended.

- There is no state file. Tunnels are found by their sink name: every module
  in `pactl list short modules` with `sink_name=subraumctl.…` is one.
- `connect` is idempotent: a tunnel that is already loaded is reported as
  `already connected` and not loaded again.
- `disconnect <target>` unloads that tunnel, `disconnect --all` every tunnel,
  whichever run created it.
- In the TUI, the first line of the Audio tab has one toggle per room and one
  for all rooms (`Play to: [x] hack [ ] make …`, `[-]` without a host). In
  safe mode connecting is confirmed; disconnecting is not.
- Tunnels created from the TUI are removed when it ends: on a normal exit,
  when a panic unwinds, and on `SIGINT`, `SIGTERM` and `SIGHUP`, which end the
  TUI the normal way in `audio-pulse` builds.
- After a hard kill (`SIGKILL`, power loss of the terminal host aside) the
  tunnels stay. The next TUI start finds them by their name and offers to
  remove them; `subraumctl audio disconnect --all` does the same. A tunnel
  created with `subraumctl audio connect` is offered in the same way, because
  it cannot be told apart.

## Options

`subraumctl audio` and `subraumctl tui` accept these in `audio-pulse` builds:

| Option | Environment | Default | Meaning |
|---|---|---|---|
| `--audio-host <ROOM>=<HOST>` | `SUBRAUMCTL_AUDIO_HOST` (comma separated) | `hack=gretel`, `make=hensel`, `cook=hexe`, `master=audiomaster`, none for `elab` | sound server of a room or the master; repeatable; `<HOST>` may be `host:port`; an empty host (`make=`) removes it |
| `--pactl <PATH>` | `SUBRAUMCTL_PACTL` | `pactl` | the program to run |
| `--audio-timeout <SECONDS>` | `SUBRAUMCTL_AUDIO_TIMEOUT` | `3` | longest a single `pactl` call may take (1–60) |

Give all `--audio-host` options on the same side of the subcommand name: those
after it replace those before it.

## What is verified

Checked against a local PulseAudio 17.0 server and `pactl` 17.0 on loopback,
with sinks and modules named like those of a room host:

- the JSON printed by `pactl --format=json list sinks` (`name`, `mute`,
  `volume.<channel>.value`) and the tab-separated `pactl list short modules`,
- the event lines of `pactl subscribe`,
- `connect`, `connections` and `disconnect` with a real `module-tunnel-sink`.

The text form of `pactl list sinks`, used when `pactl` is too old for JSON,
matches the output captured from `gretel`.

Not verified, because the real hosts were not used for testing:

- reading the PulseAudio 12.2 room hosts with a newer `pactl` (the JSON is
  produced by the client, so it is expected to be the same),
- a tunnel from PulseAudio 17 or PipeWire into a PulseAudio 12.2 server, and
  `module-tunnel-sink` on PipeWire in general,
- the meaning of "attached" (see above),
- that the EDI volume and mute commands act on `audio.<room>`.

The automated tests use a shell script in place of `pactl`.
