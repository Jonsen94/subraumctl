# TUI theme

The TUI draws everything with ten color roles: `background`, `foreground`,
`accent`, `selection`, `success`, `warning`, `error`, `muted`, `border` and
`alert`.

## Command-line flags

```sh
subraumctl tui --theme high-contrast
subraumctl tui --accent-color teal --error-color 'rgb(255,80,80)'
```

- `--theme dark|light|high-contrast` selects the preset.
- `--<role>-color <COLOR>` (for example `--accent-color`) sets one role.
  Colors are CSS names, `#hex`, `rgb(...)`, `hsl(...)`, bare `r,g,b` triplets
  or bare hex strings.

## Theme tab

The Theme tab lists every role with a swatch, its current color as hex and the
flag that sets it. A `*` marks the roles that differ from the preset.

| Key | Action |
| --- | --- |
| **Enter** | Open the color picker for the selected role |
| **x** | Reset the selected role to the preset |
| **X** | Reset the whole theme (asks first) |
| **s** | Save the theme |

## Saved theme

**s** writes the current theme to `$XDG_CONFIG_HOME/subraumctl/theme.toml`
(`~/.config/subraumctl/theme.toml` when `XDG_CONFIG_HOME` is unset), creating
the directory. The status bar shows the path, or the error. The file holds the
preset and only the roles that differ from it, and can be edited by hand:

```toml
preset = "dark"

[colors]
accent = "#ff8800"
background = "default"
```

Colors are written as `#rrggbb`; `default` means the terminal's own color. Any
color the flags accept is read back.

On start the theme is built in this order, later steps winning:

1. The preset: `--theme` if given, otherwise the preset in the file, otherwise
   `dark`.
2. The colors in the file — only when the file was saved for that preset. With
   `--theme light` and a file saved for `dark`, the saved colors are skipped
   and the status bar and log say so.
3. The `--<role>-color` flags.

A missing file is fine. A file that cannot be read or parsed (invalid TOML, an
unknown preset, role or color) is ignored as a whole and reported once in the
status bar and log; the TUI still starts. Delete the file to go back to the
plain presets.
