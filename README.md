<p align="center">
  <img src="assets/banner.svg" alt="tiler: a tiling window manager" width="100%">
</p>

<p align="center">
  <a href="https://github.com/remiteeple/tiler/releases/latest"><b>Download</b></a> ·
  <a href="#first-steps">First steps</a> ·
  <a href="#settings">Settings</a> ·
  <a href="#key-presets">Key presets</a> ·
  <a href="#grids">Grids</a> ·
  <a href="#rules">Rules</a> ·
  <a href="#building">Building</a>
  <br><br>
  <a href="https://github.com/remiteeple/tiler/actions/workflows/ci.yml"><img src="https://github.com/remiteeple/tiler/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

tiler lays your windows out as tiles, side by side, so you don't have to resize and arrange them
by hand. It sits in the system tray, and you control it with the keyboard or the mouse. It's one
small program with no installer. Today it runs on Windows; everything that talks to the system is in
one module, so that others can follow.

<p align="center">
  <img src="assets/tiling.gif" alt="Windows open one after another on a display, and the tiles make room for each; then they close one by one, and the windows left fill the display again." width="800">
  <br>
  <sub>Drawn off screen by tiler's own tiling and drawing code, on stand-in windows (<a href="src/render/media.rs">how</a>).</sub>
</p>

The words it uses:

- **Tile**: the part of the display a window has. Tiles always fill the display.
- **Row** and **column**: tiles side by side, or one above the other.
- **Grid**: a display split up into cells before windows come. **Cell**: one part of a grid.
- **Layout**: what decides where a new window goes.
- **Floating**: a window tiler leaves alone, for you to move and size.
- **Rule**: what tiler does with the windows of an app: never tile them, open them floating, or always tile them.

## Install

Download `tiler.exe` from the [latest release](https://github.com/remiteeple/tiler/releases/latest)
and run it. The releases aren't code-signed, so the first time Windows may say it doesn't recognise
the app: choose **More info**, then **Run anyway**. To build it yourself, see [Building](#building).

## First steps

Press the hotkey, **Shift + Win**, then a command key: the arrows move the focus, **Ctrl + arrows**
move the window, **Shift + arrows** swap it with the one beside it, **F** floats it or tiles it again,
**H** or **V** says the next window opens beside the focused one or below it. A pop-up asks for the
key and lists the commands you can use; **Esc** calls it off.

<p align="center">
  <img src="assets/keyboard.gif" alt="Shift + Win brings up the pop-up with the commands; then, each after the hotkey, the focus moves, a window moves, two windows swap, and one floats and is tiled again." width="800">
</p>

Drag a window by its title bar and cards show where it will go when you let go. Where the cursor is
decides it; **Esc** puts the window back.

<p align="center">
  <img src="assets/dragging.gif" alt="A window dropped on another swaps with it; one dropped on the bottom edge of another goes below it; one dragged with Shift held takes its whole column along; then the line between two tiles is dragged, and both windows follow it." width="800">
</p>

| Drop it on | What happens |
| --- | --- |
| A window, or its title bar | The two swap places |
| The edge of a window | It goes beside that window, on that side |
| A screen edge, the cursor pushed against it | It takes that side and the others share the rest; alone, it fills the screen. At a corner it goes above or below the window on that side. The top edge maximises it |

Hold **Shift** while you drag and the window's whole row or column goes with it. Say Firefox is beside
a column of three terminals: hold **Shift**, drop Firefox on a terminal, and it swaps with all three.

To drag a window from anywhere in it, not only by its title bar, set keys for that on the keys page of
the settings (**drag a window from anywhere**), **Alt** for example, then hold them as you drag. It's
off until you do.

Drag the line between two tiles, or a corner where lines meet, to resize them: the windows on both
sides follow it as you go, and **Esc** puts them back.

A floating window moves freely. To tile it, press the hotkey and **F**, or hold **Shift** and drop it
on a tile: at an edge it goes beside it, elsewhere it takes the nearer half.

## Settings

Click the tray icon to open the settings; right-click it for the menu. If you can't find the icon,
run `tiler.exe` again and the settings open. Changes save as you make them.

The first time tiler starts, the settings open on a short **tour**: how tiler works, and the settings
that matter most, to pick as you go (the keys, the layout for new windows, the look, starting with
your session). **take the tour** on the home page opens it again.

<p align="center">
  <img src="assets/settings-home.png" alt="The settings window on its home page: the search box above the list of pages, home first; the logo and what tiler does; the first steps, Shift + Win then a command key, drag, and Shift + drag; and ways into the keys, a grid, the rules, the theme and the tour." width="780">
</p>

The first time after tiler starts, the settings open on **home**; after that, on the page you left.
**Tab** goes through every page, the arrows and **Enter** through the rows of one, and the lower left
says what the keys do on the page you're on.

The **search** box at the top left (**Ctrl + F**) finds settings, keys and pages on every page, by
their names or by what they do. Most of what it finds is changed right there; the rest opens its page
with the cursor on it. **Esc** empties the box and goes back.

| Page | What's on it |
| --- | --- |
| home | First in the list: what tiler does, the hotkey and what dragging does, and a way into the keys, a grid, the rules, the theme and the tour |
| general | Starting with your session, the pop-ups after the hotkey, the beep when a command fails, focusing a window you drag from anywhere |
| layout | The layout for new windows, floating new windows or games, the gap between windows, what dragging shows |
| grid | The grid of each display (see [Grids](#grids)), and whether every display is tiled or only the main one |
| appearance | The theme, its colours, the focus outline, the pop-up's border, animations |
| keys | The hotkey, every command key, and the keys to drag a window from anywhere. Keys marked **direct** work without the hotkey; the arrows switch that. Keys another command has move to the one you give them to. **keys as in** sets every key at once, as another window manager has them (see [Key presets](#key-presets)) |
| rules | What tiler does with the windows of an app (see [Rules](#rules)) |
| experimental | **Tile like snapped windows**: square corners, no gaps, and **Win + Left** / **Win + Right** put a window on that half |
| sharing | Your settings, theme and layout as one code: copy it here, import it on another PC |
| about | At the foot of the list, and **About** in the tray menu: the version, the license, what tiler is built with, the project page, its releases and where to report a problem; it opens the settings folder, `settings.json` and the log |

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

## Key presets

**keys as in**, on the keys page and in the tour, sets every command's keys at once. **tiler** is how
they come: every command after the hotkey, much as in FancyWM. The others are the keys of another
window manager, on **Alt**, and direct: they work without the hotkey, and apps no longer get them.
Commands a preset doesn't name keep their keys after the hotkey.

| Preset | Its direct keys |
| --- | --- |
| i3 (and Sway) | **Alt + arrows** move the focus, **Alt + Shift + arrows** the window. **Alt + H** / **Alt + V**: the next window opens beside / below. **Alt + Shift + Space** floats. **Alt + 1–9** switch desktop, **Alt + Shift + 1–9** move the window there. **Alt + Shift + R** tiles the desktop again, **Alt + Shift + E** pauses tiling |
| komorebi | **Alt + H J K L** move the focus, **Alt + Shift + H J K L** the window. **Alt + =** / **Alt + -** wider / narrower, with **Shift** taller / shorter. **Alt + T** floats. **Alt + ;** takes the window out of its row or column. **Alt + 1–9**, **Alt + Shift + 1–9** as in i3. **Alt + Shift + R** tiles again, **Alt + P** pauses |
| GlazeWM | **Alt + H J K L** move the focus, **Alt + Shift + H J K L** the window. **Alt + U** / **Alt + P** narrower / wider, **Alt + I** / **Alt + O** shorter / taller. **Alt + V**: the next window opens below. **Alt + Shift + Space** floats. **Alt + A** / **Alt + S** the desktop on the left / right, **Alt + D** the previous one. **Alt + 1–9**, **Alt + Shift + 1–9** as in i3. **Alt + Shift + W** tiles again, **Alt + Shift + P** pauses |

Keys you set yourself are **your own**: while the settings stay open they come round again after the
last preset.

## Grids

A layout makes tiles as windows come. A grid is the other way round: the display is split up into
cells first, and windows are put into them, the largest cell first. An empty cell takes no room, so
one window alone still fills the display. Once every cell is taken the layout places the next window.

Set one up on the **grid** page of the settings. Each display has a grid of its own, or none. With
more than one display, the page shows them all at the top as they are arranged: click one, or press
its number, to choose it; **tile on every display** is right under them. Below are the grids, each
drawn in the chosen display's shape: **none** first, then every grid, then **+** for a new one. Click
one to use it on this display; the one in use is marked, and its **×** deletes it. Under a grid are
the numbers of the other displays that use it.

<p align="center">
  <img src="assets/settings-grid.png" alt="The grid page with one display: the grids, the one in use marked; the display split into six cells, numbered in the order windows fill them, the chosen cell with a + on each edge and a × in its corner; under it, the chosen cell's width and height." width="780">
</p>

The large picture is the chosen display split into its cells, and that is where you shape it. Each
cell shows its number, the order windows fill the cells in, and its width and height:

- **Click a cell** to choose it. The **+** on each edge of the chosen cell, or the one under the
  mouse, adds a cell on that side (left and right add a column beside the cell's column), and its
  **×** deletes it. Under the picture, the arrows change its width and height a hundredth at a time.
- **Drag the line** between two cells to resize them; it keeps to whole hundredths, and takes the
  halves, thirds and quarters of the display and the lines of the columns beside it. **Drag a cell
  onto another** to swap them. **Esc** calls a drag off.
- **Right-click** a cell, or press **Enter**, for the same in a menu, with **even out**, **new grid**
  and **delete grid**. **even out** is also under the picture.
- With the keys: the arrows choose a display, a grid and a cell, **Ctrl + arrow** adds a cell on that
  side, **Del** deletes the chosen cell, **Ctrl + Z** takes back a change and **Ctrl + Y** does it again.

On an upright display the columns lie one above the other, so the page names them rows. Two displays
can use the same grid, and a change to it shows on both; **+** gives a display a grid of its own.
The hotkey, then **G**, switches the current desktop to the next grid (after the last, to none), and
the hotkey, then **R**, puts every window back in its cell.

## Rules

A rule says what tiler does with the windows of an app: **never tile** them, **open floating**, or
**always tile** them, also where tiler would float them (dialogs, games, windows that look like they
can't be resized, and new windows while new windows open floating). The first rule that is on and
matches a window decides; a window no rule matches is tiled as usual.

On the rules page, **pick a window** and click one: a rule that never tiles its app goes at the top
of the list, open, for you to say what it matches (its app, its window class or both) and what it
does. **add a rule** starts an empty one to type in. A rule matches an app, a window class, or both;
an empty box matches any (but a rule with both empty matches nothing). Each is a name or a regular
expression, and letter case doesn't matter. A window you float or tile yourself stays that way until
what the rules say about it changes.

<p align="center">
  <img src="assets/settings-rules.png" alt="The rules page: pick a window and add a rule at the top; under them four rules, each on or off and what it does: firefox opens floating, steam with the window class SDL_app is always tiled, the window class ^Chrome_.* is off, Taskmgr is never tiled." width="780">
</p>

The rules are kept in `settings.json`, in order. `App` and `Class` may be left out, `Do` is
`NeverTile`, `OpenFloating` or `AlwaysTile`, and `"On": false` turns a rule off:

```json
"WindowRules": [
  { "App": "Taskmgr", "Do": "NeverTile" },
  { "Class": "^Chrome_.*", "Do": "OpenFloating", "On": false }
]
```

## Layouts

A layout decides where a new window goes. It is a short list of places, written as XML, and the
first that applies decides. On the layout page of the settings, **edit** beside **layout as text**
opens the layout in use, to read or to change, and **copy** copies it to a layout of your own.
**apply** puts what you typed into effect; if it can't be read, the reason is shown with its line and
nothing changes.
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
| `<use layout="Columns" when="..."/>` | Follow another layout |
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

Two things hold whatever the layout says: the next window opens where you said it should (the
hotkey, then **H** or **V**: beside the focused window or below it), and the empty cells of a grid are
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
