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
