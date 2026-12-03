<p align="center">
  <img src="assets/banner.svg" alt="tiler: a tiling window manager for Windows" width="100%">
</p>

<p align="center">
  <a href="https://github.com/remiteeple/tiler/releases/latest"><b>Download</b></a> ·
  <a href="#using-it">Using it</a> ·
  <a href="#dragging-windows">Dragging windows</a> ·
  <a href="#building">Building</a> ·
  <a href="#releasing">Releasing</a>
  <br><br>
  <a href="https://github.com/remiteeple/tiler/actions/workflows/ci.yml"><img src="https://github.com/remiteeple/tiler/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

tiler lays your windows out as tiles, side by side, so you don't have to resize and arrange them
by hand. It sits in the system tray and you control it with the keyboard or the mouse.

It's one small `.exe` with no installer and nothing running in the background but itself.

<p align="center">
  <img src="assets/tiling.gif" alt="Five windows open one after another and tiler arranges them: the first in the middle of a wide display, the others beside it" width="100%">
</p>

<p align="center"><sub>Recorded on a 3440 × 1440 display. The windows are stand-ins; everything else is tiler as it runs.</sub></p>

## What it does

- Five layouts: Automatic, Classic, Columns, Spiral, and Main window and stack.
- Tabs: stack several windows in one tile and switch between them on a tab bar.
- Each virtual desktop gets its own layout, and every display is tiled.
- Alt + drag moves a window from anywhere inside it.
- Games and 3D apps are left floating unless you tile them yourself.
- A settings window for the common options, and `settings.json` for the rest.
- Themes: restyle the tab bars and outlines with CSS.

## Using it

Download `tiler.exe` from the [latest release](https://github.com/remiteeple/tiler/releases/latest)
and run it. The releases aren't code-signed, so the first time Windows may say it doesn't recognise
the app: choose **More info**, then **Run anyway**.

Press the hotkey (Shift + Win unless you change it), then a command key. A popup
shows the commands you can use. You can change the hotkey and every command key on the keys page
of the settings window.

<p align="center">
  <img src="assets/keyboard.gif" alt="The hotkey brings up the list of commands. Keys then move the focus, swap two windows, make tabs of two windows and widen a tile" width="100%">
</p>

Click the tray icon to open the settings. Right-click it for the menu. If you can't find the icon,
run `tiler.exe` again and the settings open.

To tile the windows of programs that run as administrator, tick **Run as administrator** in the
menu. Windows asks for permission each time tiler starts.

```
tiler [-v] [--action NAME]

    -v               log debug messages to tiler.log, next to settings.json
    --action NAME    run an action in the running instance
```

`tiler --help` lists the actions.

## Dragging windows

Drag a tiled window by its title bar, or a panel by its tab bar. An outline shows what will happen
when you let go.

<p align="center">
  <img src="assets/dragging.gif" alt="A window dragged to the edge of another lands beside it. A second one, dropped with Shift held, becomes a tab of the window it is dropped on" width="100%">
</p>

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
| `administrator-mode` | An empty file that's there while **Run as administrator** is ticked in the tray menu. |

## Building

You need a [Rust toolchain](https://rustup.rs) on Windows.

```
cargo build --release
```

This gives you `target\release\tiler.exe`. It's one file and needs no installer.

Run the tests with `cargo test`. Some of them try thousands of generated cases; one that fails
prints the case as a `SEED`, and `SEED=7 cargo test its_name` runs just that case again.

## Releasing

A release is a tag. Pushing one makes [CI](.github/workflows/ci.yml) test the code, build
`tiler.exe` and publish it, with its SHA-256, as a GitHub release.

1. Set the new `version` in `Cargo.toml`, then run `cargo test` (this also updates `Cargo.lock`).
2. Commit both files.
3. Tag the commit with the same version and push:

   ```
   git tag v0.2.0
   git push origin master v0.2.0
   ```

The release appears under [Releases](https://github.com/remiteeple/tiler/releases) a few minutes
later, with notes made from the commits since the last one. If the tag and the version in
`Cargo.toml` differ, CI stops before anything is published.

## License

tiler is commercial software. See [LICENSE](LICENSE).
