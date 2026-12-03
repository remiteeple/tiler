# tiler

A tiling window manager for Windows.

tiler lays your windows out as tiles, side by side, so you don't have to resize and arrange them
by hand. It sits in the system tray and you control it with the keyboard or the mouse.

## What it does

- Five layouts: Automatic, Classic, Columns, Spiral, and Main window and stack.
- Tabs: stack several windows in one tile and switch between them on a tab bar.
- Each virtual desktop gets its own layout, and every display is tiled.
- Alt + drag moves a window from anywhere inside it.
- Games and 3D apps are left floating unless you tile them yourself.
- A settings window for the common options, and `settings.json` for the rest.
- Themes: restyle the tab bars and outlines with CSS.

## Building

You need a [Rust toolchain](https://rustup.rs).

```
cargo build --release
```

This gives you `target\release\tiler.exe`. It's one file and needs no installer. Run the tests
with `cargo test`.

## Using it

Run `tiler.exe`. Press the hotkey (Shift + Win unless you change it), then a command key. A popup
shows the commands you can use. You can change the hotkey and every command key on the keys page
of the settings window.

Click the tray icon to open the settings. Right-click it for the menu.

```
tiler [-v] [--action NAME]

    -v               log debug messages to tiler.log, next to settings.json
    --action NAME    run an action in the running instance
```

`tiler --help` lists the actions.

## Dragging windows

Drag a tiled window by its title bar, or a panel by its tab bar. An outline shows what will happen
when you let go.

| Drop it on | What happens |
| --- | --- |
| The edge of a window | It goes beside that window, on that side |
| The middle of a window | The two swap places |
| A tab stack or a tab bar | It joins the tabs |
| A window, holding Shift | The two become tabs |
| Empty space | It stops being tiled and floats |
| A screen edge | It takes that half or quarter of the screen. The top edge maximises it |

A floating window moves freely. To tile it, hold Shift and drop it on a tile.

## Files

Everything is kept in `%APPDATA%\tiler`:

| File | What it's for |
| --- | --- |
| `settings.json` | Settings and key bindings. You can add comments, but they're removed when tiler saves the file. |
| `themes\custom.css` | Optional theme for the tab bars and outlines. |
| `tiler.log` | The log. It's cleared each time tiler starts. |
| `administrator-mode` | Create an empty file with this name to make tiler restart as administrator. It needs that to tile windows of programs that run as administrator. |

## License

tiler is commercial software. See [LICENSE](LICENSE).
