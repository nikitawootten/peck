# peck

Vimium-style mouseless navigation for [Niri](https://github.com/YaLTeR/niri)
and [Umbriel](https://docs.noctalia.dev/umbriel/).

> [!IMPORTANT]
> This is experimental software. Expect things to break.

![panel mode screenshot](docs/assets/panel-mode.png)

## Prerequisites

### Niri version

Peck requires Niri with [PR #4711](https://github.com/niri-wm/niri/pull/4711)
(merged November 6, 2026), which exposes `tile_pos_in_workspace_view` for tiled windows.
As of writing, Niri has not released a stable version containing this change.

If you are on NixOS, you can switch to the required version using the following override:
```nix
pkgs.niri.overrideAttrs (old: {
  src = pkgs.fetchFromGitHub {
    owner = "niri-wm";
    repo = "niri";
    rev = "e7a92816d832811f454f507b0afd31cd17938e48";
    hash = "sha256-UFfR2mD8YiLZM3Kr4RiUPh4OJa8FVIGxxnvChYQygUA=";
  };
  cargoHash = "sha256-rLVTigIUf8rxn25bVdjVyOqPPjBq8KpKINoXQ/gFYxI=";
  env = old.env // {
    NIRI_BUILD_COMMIT = "e7a92816d832811f454f507b0afd31cd17938e48";
  };
})
```

### Accessibility

In order for this application to work, `at-spi2-core` needs to be running.
On NixOS, you can enable it using the following configuration:
```nix
services.gnome.at-spi2-core.enable = true;
```

With the bus running, some apps still need to be told to export their accessibility trees:
```nix
dconf.settings."org/gnome/desktop/interface".toolkit-accessibility = true;
```

## Usage

`peck daemon` runs a persistent background process.
`peck activate` triggers a single activation against the currently focused window.
Run the daemon at startup and bind `activate` to your preferred keybind.

### Niri

```kdl
spawn-at-startup "peck" "daemon"

binds {
    Mod+Shift+Space { spawn "peck" "activate"; }
}
```

### Umbriel

```toml
[general]
autostart = ["peck daemon"]

[keybinds]
"Mod+Shift+Space" = { action = "spawn peck activate", repeat = false }
```

### Activation modes

The `--mode` flag can be used to specify the action that should be taken on selection.
This includes:
- `panel` (default)
- `left_click`
- `right_click`
- `double_click`
- `middle_click`
- `warp`

`panel` mode is the default and provides a fuzzy-searchable view of accessible elements.
Other modes provide the hints interface without the fuzzy search.

## Inspiration / Related Work

- [ShortCat](https://shortcat.app/) (proprietary, MacOS only)
- [Hints](https://github.com/AlfredoSequeida/hints)
