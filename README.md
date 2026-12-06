<p align="center">
  <img src="assets/banner.svg" alt="tiler: a tiling window manager" width="100%">
</p>

<p align="center">
  <a href="https://github.com/remiteeple/tiler/releases/latest"><b>Download</b></a> ·
  <a href="#first-steps">First steps</a> ·
  <a href="#settings">Settings</a> ·
  <a href="#grids">Grids</a> ·
  <a href="#building">Building</a>
  <br><br>
  <a href="https://github.com/remiteeple/tiler/actions/workflows/ci.yml"><img src="https://github.com/remiteeple/tiler/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

tiler lays your windows out as tiles, side by side, so you don't have to resize and arrange them
by hand. It sits in the system tray, and you control it with the keyboard or the mouse. It's one
small program with no installer. Today it runs on Windows; everything that talks to the system is in
one module, so that others can follow.

The words it uses:

- **Tile**: the part of the display a window has. Tiles always fill the display.
- **Row** and **column**: tiles side by side, or one above the other.
- **Grid**: a display split up into cells before windows come. **Cell**: one part of a grid.
- **Layout**: the rules that decide where a new window goes.
- **Floating**: a window tiler leaves alone, for you to move and size.

## Install

Download `tiler.exe` from the [latest release](https://github.com/remiteeple/tiler/releases/latest)
and run it. The releases aren't code-signed, so the first time Windows may say it doesn't recognise
the app: choose **More info**, then **Run anyway**. To build it yourself, see [Building](#building).

## First steps

Press the hotkey, **Shift + Win**, then a command key: the arrows move the focus, Ctrl + arrows
move the window, Shift + arrows swap it with the one beside it, **F** floats it or tiles it again,
**H** or **V** says the next window opens beside the focused one or below it. A pop-up asks for the
key and lists the commands you can use; Esc calls it off.

Drag a window by its title bar and cards show where it will go when you let go. Where the cursor is
decides it; Esc puts the window back.

| Drop it on | What happens |
| --- | --- |
| A window, or its title bar | The two swap places |
| The edge of a window | It goes beside that window, on that side |
| A screen edge, the cursor pushed against it | It takes that side and the others share the rest; alone, it fills the screen. At a corner it goes above or below the window on that side. The top edge maximises it |

Hold **Shift** while you drag and the window's whole row or column goes with it. Say Firefox is beside
a column of three terminals: Shift-drag Firefox onto a terminal and it swaps with all three.

Drag the line between two tiles, or a corner where lines meet, to resize them: the windows on both
sides follow it as you go, and Esc puts them back.

A floating window moves freely. To tile it, press the hotkey and F, or hold Shift and drop it on a
tile: at an edge it goes beside it, elsewhere it takes the nearer half.

## Settings

Click the tray icon to open the settings; right-click it for the menu. If you can't find the icon,
run `tiler.exe` again and the settings open. Changes save as you make them.

| Page | What's on it |
| --- | --- |
| general | Starting with your session, the pop-ups after the hotkey, the beep when a command fails, Alt + drag |
| layout | The layout for new windows, floating new windows or games, the gap between windows, what dragging shows |
| grid | The grid of each display (see [Grids](#grids)), and whether every display is tiled or only the main one |
| appearance | The theme, its colours, the focus outline, the pop-up's border, animations |
| keys | The hotkey and every command key. Keys marked **direct** work without the hotkey |
| exclusions | Programs and windows that are never tiled |
| experimental | **Tile like snapped windows**: square corners, no gaps, and Win + Left / Win + Right put a window on that half |
| sharing | Your settings, theme and layout as one code: copy it here, import it on another PC |

To tile the windows of programs that run as administrator, tick **Run as administrator** in the tray
menu; Windows then asks for permission each time tiler starts.

Everything is kept in `%APPDATA%\tiler`:

| File | What it's for |
| --- | --- |
| `settings.json` | Settings and keys. Comments are allowed, but tiler removes them when it saves the file |
| `themes\<name>.css` | A theme you made, or what you changed about a built-in one |
| `layouts\<name>.xml` | A layout you wrote, or what you changed about a built-in one |
| `tiler.log` | The log, cleared each time tiler starts |
| `administrator-mode` | An empty file, there while **Run as administrator** is ticked |

## Grids

A layout makes tiles as windows come. A grid is the other way round: the display is split up into
cells first, and windows are put into them, the largest cell first. An empty cell takes no room, so
one window alone still fills the display. Once every cell is taken the layout places the next window.

Set one up on the **grid** page of the settings. Each display has a grid of its own, or none. With
more than one display, the page shows them all at the top as they are arranged: click one, or press
its number, to choose it. The picture below is the chosen display, and that is where you shape it:

- **Click a cell** to choose it; **column width** and **cell height** set its share.
- **Drag the line** between two cells to resize them, or **drag a cell onto another** to swap them.
- **The buttons** under the picture split the chosen cell, delete it, make a new grid for this
  display, even out the cells or delete the grid. **Right-click** a cell for the same as a menu.
- **Del** deletes the chosen cell, **Ctrl + Z** takes back a change and **Ctrl + Y** does it again.

On an upright display the columns lie one above the other, so the page names them rows. Two displays
can use the same grid, and a change to it shows on both; **new grid** gives a display one of its own.
The hotkey, then **G**, switches the current desktop to the next grid (after the last, to none), and
the hotkey, then **R**, puts every window back in its cell.

## Layouts

A layout decides where a new window goes. It is a short list of rules, written as XML, and the first
rule that applies decides. On the layout page of the settings, **edit** opens the rules of the layout
in use, to read or to change, and **copy** copies it to a layout of your own. **apply** puts what
you typed into effect; if it can't be read, the reason is shown with its line and nothing changes.
The path of the file is shown under the editor: click it to see the file in the file browser.

```xml
<layout>
  <!-- A main window with 70% of the width, the others in a column beside it. -->
  <place when="tiles below 2" new="tile" main="70%"/>
  <place into="last"/>
</layout>
```

| Written | Meaning |
| --- | --- |
| `<layout main="row">` | The top level is a row of tiles; `column` makes it a column. Without it the shape of the display decides |
| `<place when="..." ... />` | Where the window goes if `when` holds, or always without one |
| `<use layout="Columns" when="..."/>` | Follow the rules of another layout |
| `new="tile"` | A tile of its own at the top level |
| `into="TILE"` | Into that tile, across the top level: `focused`, `first`, `last`, `emptiest` or `emptiest-side` |
| `beside="focused"` | Into the row or column the focused window is in |
| `split="focused"` | Half of that window (also `last`, `newest`). `along` says which way: `longer`, `main`, `cross`, `other`, `row` or `column` |
| `main="auto"`, `main="60%"` | The first tile is given this share of the display |

`when` compares two values with `is`, `below`, `above`, `at-least` or `at-most`, and joins several
tests with `and`. A value is a number or one of these:

| Value | Meaning |
| --- | --- |
| `tiles`, `windows` | Tiles at the top level; windows tiled on this desktop |
| `siblings` | Tiles in the row or column of the focused window |
| `rows of TILE` | Windows in that tile |
| `columns`, `rows` | How many tiles fit comfortably along and across the display |
| `split-count` | The "windows per row or column" setting |
| `width`, `height` | The display, in pixels at 100% scaling |
| `aspect`, `portrait` | Width to height in percent (16:9 is 177); 1 on an upright display, else 0 |

Two things hold whatever the rules say: the next window opens where you said it should (the
hotkey, then H or V: beside the focused window or below it), and the empty cells of a grid are
filled first.

## Themes

One theme styles everything tiler draws: the command pop-up, the settings window, the focus outline
and the drop preview. **Terminal** is dark and monospaced; **System** follows your
light or dark mode. Change the colours on the **appearance** page, or click **edit** beside **theme as
text** to edit it as CSS. Its `:root` block is the palette the rest is drawn in:

```css
:root {
    --background: #1e2430;
    --surface: #283040;   /* buttons, text fields */
    --hover: #2e3748;
    --border: #3b4252;
    --text: #eceff4;
    --text-muted: #a3adc2;
    --text-dim: #6b7487;
    --accent: #88c0d0;
    font-family: "Segoe UI";
}
```

Use them anywhere as `var(--accent)`. A rule of its own beats the palette, so
`hint { color: var(--text-dim) }` dims only the pop-up. The parts are `window:focus` (the focus
outline), `window.preview` (the drop preview) and `hint` (the pop-up, which takes `background`,
`color`, `border-color`, `border-width` and `border-radius`; `border-width: 0` takes its border away).

## Command line

```
tiler [-v] [--action NAME]

    -v               log debug messages to tiler.log, next to settings.json
    --action NAME    run a command in the running tiler
```

`tiler --help` lists the commands; `tiler --action Settings` opens the settings.

## Building

You need a [Rust toolchain](https://rustup.rs) on Windows. `cargo build --release` gives you
`target\release\tiler.exe`.

Run the tests with `cargo test`. Some of them try thousands of generated cases; one that fails
prints the case as a `SEED`, and `SEED=7 cargo test its_name` runs just that case again.

Everything tiler draws is painted in `src/render` with [tiny-skia](https://github.com/linebender/tiny-skia)
and [cosmic-text](https://github.com/pop-os/cosmic-text), in pure Rust that works the same everywhere.
The platform module only shows the finished pixels. A port supplies windows and input, the text
boxes, menus and the colour picker, a window's icon as pixels, the tray icon, and the names of the
system's text and monospaced fonts.

## Releasing

A release is a tag. The [Release](.github/workflows/release.yml) workflow makes one: on the
**Actions** page choose **Release**, then **Run workflow**, and type the new version (like `0.2.0`),
or run `gh workflow run release.yml -f version=0.2.0`. It sets the version in `Cargo.toml` and
`Cargo.lock`, commits and tags that, and [CI](.github/workflows/ci.yml) then tests the code, builds
`tiler.exe` and publishes it with its SHA-256 under
[Releases](https://github.com/remiteeple/tiler/releases). If the tag and the version in `Cargo.toml`
differ, CI stops before anything is published.

## License

tiler is open source under the [MIT License](LICENSE). You can use it, change it and share it,
provided the copyright notice and the license text stay with every copy.
