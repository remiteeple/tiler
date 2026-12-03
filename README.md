# tiler

A tiling window manager for Windows.

tiler arranges your windows into tiles so that nothing overlaps and no space is wasted. It runs in
the tray, is driven from the keyboard, and stays out of the way.

## Features

- Five layouts: Automatic, Classic, Columns, Spiral, and Main window and stack.
- Stack panels with a tab bar; drag tabs to reorder or move windows.
- A separate layout for every virtual desktop, and tiling on every display.
- Alt + drag moves windows.
- Games and 3D programs are left untiled unless you tile them yourself.

## Dragging

Drag a tiled window by its title bar (or a panel by its tab bar) and an outline shows what a drop
would do:

| Drop it on | and it |
| --- | --- |
| the edge of a window | goes beside that window, on that side |
| the middle of a window | trades places with it |
| a stack of tabs, or a tab bar | joins the tabs |
| a window, holding Shift | becomes a tab with it |
| free space | leaves the tiling and floats |
| a screen edge | takes that half or quarter of the screen (the top edge maximises) |

A window that is not tiled moves freely. Hold Shift while dropping it on a tile to tile it there.
- A settings window, plus `settings.json` for everything it does not show.
- Themes: restyle the tab bars and outlines with CSS.

## Build

Requires a [Rust toolchain](https://rustup.rs).

```
cargo build --release
```

The result is `target\release\tiler.exe`, a single file with nothing to install. `cargo test`
runs the tests.

## Use

Start `tiler.exe`. Press the activation hotkey (Shift + Win by default), then a command key; a
popup lists the commands. Both the hotkey and the command keys can be changed on the settings
window's keys page. Click the tray icon for the settings, right-click it for the menu.

```
tiler [-v] [--action NAME]

    -v               log debug messages to tiler.log, next to settings.json
    --action NAME    run an action in the running instance
```

`tiler --help` lists the actions.

## Files

Everything lives in `%APPDATA%\tiler`:

| File | Purpose |
| --- | --- |
| `settings.json` | Settings and key bindings. Comments are accepted but lost when tiler saves the file. |
| `themes\custom.css` | Optional theme for the overlay. |
| `tiler.log` | The log, started afresh on every run. |
| `administrator-mode` | An empty file with this name makes tiler restart elevated, which it needs in order to tile the windows of elevated programs. |

## License

tiler is commercial software. See [LICENSE](LICENSE).
