<p align="center">
  <img src="assets/banner.svg" alt="tiler: a tiling window manager" width="100%">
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

It's one small program with no installer and nothing running in the background but itself. Today
it runs on Windows; everything that talks to the system is in one module, so that others can follow.

<p align="center">
  <img src="assets/tiling.gif" alt="Five windows open one after another and tiler arranges them: the first in the middle of a wide display, the others beside it" width="100%">
</p>

<p align="center"><sub>Recorded on a 3440 × 1440 display. The windows are stand-ins; everything else is tiler as it runs.</sub></p>

## What it does

- Five layouts: Automatic, Classic, Columns, Spiral, and Main window and stack. Each is a short
  list of rules you can read and change, and you can write your own.
- Segments: split a display up into fixed places (three columns, a wide middle one, a grid) that
  windows are put into, with empty ones left as desktop.
- Tabs: stack several windows in one tile and switch between them on a tab bar.
- Each virtual desktop gets its own layout, and every display is tiled.
- Alt + drag moves a window from anywhere inside it.
- Games and 3D apps are left floating unless you tile them yourself.
- A settings window for the common options, and `settings.json` for the rest.
- Themes: make your own on the appearance page of the settings, or write them as CSS.
- Your whole setup as one code: export it on one PC, import it on another.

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
when you let go, and where the cursor is decides it: nothing waits on a timer. Esc puts the window
back.

<p align="center">
  <img src="assets/dragging.gif" alt="A window dragged to the edge of another lands beside it. A second one, dropped with Shift held, becomes a tab of the window it is dropped on" width="100%">
</p>

| Drop it on | What happens |
| --- | --- |
| A window, or its title bar | The two swap places |
| The edge of a window | It goes beside that window, on that side |
| A stack of tabs | It joins the tabs |
| A window, holding Shift | The two become tabs |
| The bar of a panel | It swaps places with the whole panel |
| Empty space | It moves into that space |
| A screen edge, with the cursor pushed against it | It takes that half or quarter of the screen. The top edge maximises it |

Windows that are grouped (side by side, one above the other, or as a stack of tabs) are a panel,
and a panel has a bar. The bar is the whole panel and each tab is one of its windows, whether you
drag them or drop on them:

- Drag the bar by its free end, where the small picture of the panel is, to move the whole panel.
- Drag a tab along the bar to reorder it, or off the bar to take its window out.
- Click a tab to focus its window, middle-click to close it, right-click for more.
- In a stack, the marked tab is the window that shows.

To float a window, press the hotkey and then F. A floating window moves freely; to tile it again,
hold Shift and drop it on a tile.

## Layouts

A layout decides where a new window goes. It is a short list of rules, written as XML, and the first
rule that applies decides. On the layout page of the settings, **edit** opens the rules of the layout
in use, to read or to change, and **new** starts a layout of your own from them. **apply** puts what
you typed into effect; if it can't be read, the reason is shown with its line and nothing changes.
The path of the file is shown under the editor: click it to see the file in the file browser.

```xml
<layout>
  <!-- A main window with 70% of the width, the others stacked beside it. -->
  <place when="tiles below 2" new="tile" main="70%"/>
  <place into="last"/>
</layout>
```

| Written | Meaning |
| --- | --- |
| `<layout main="row">` | Tiles side by side at the top level; `column` stacks them. Without it the shape of the display decides |
| `<place when="..." ... />` | Where the window goes if `when` holds, or always without one |
| `<use layout="Columns" when="..."/>` | Follow the rules of another layout |
| `new="tile"` | A tile of its own at the top level |
| `into="TILE"` | Into that tile, across the top level: `focused`, `first`, `last`, `emptiest` or `emptiest-side` |
| `beside="focused"` | Into the panel the focused window is in |
| `split="focused"` | Half of that window (also `last`, `newest`). `along` says which way: `longer`, `main`, `cross`, `other`, `row` or `column` |
| `main="auto"`, `main="60%"` | The first tile is given this share of the display |

`when` compares two values with `is`, `below`, `above`, `at-least` or `at-most`, and joins several
tests with `and`. A value is a number or one of these:

| Value | Meaning |
| --- | --- |
| `tiles`, `windows` | Tiles at the top level; windows tiled on this desktop |
| `siblings` | Tiles in the panel of the focused window |
| `rows of TILE` | Windows in that tile |
| `columns`, `rows` | How many tiles fit comfortably along and across the display |
| `split-count` | The "windows per panel" setting |
| `width`, `height` | The display, in pixels at 100% scaling |
| `aspect`, `portrait` | Width to height in percent (16:9 is 177); 1 on an upright display, else 0 |

Two things hold whatever the rules say: free space is filled first, and a window that opens while a
tab is focused becomes a tab beside it.

## Segments

A layout makes tiles as windows come, and they always fill the display. A segmentation is the other
way round: the display is split up into fixed places first, and windows are put into them. A place
with no window in it shows the desktop, and stays where it is when its window closes.

Set one up on the **segmentation** page of the settings. The page draws your display as it is split
up, and that picture is where you shape it:

- **Click a place** to choose it. The rows below then set how much of the display its column takes
  and how much of the column it takes, add a column or a place after it, or remove it.
- **Drag the line** between two columns, or between two places of a column, to resize them.
- **Drag a place onto another** and the two trade places. Across columns, the whole columns trade.

A display has up to six columns and a column up to four places. On an upright display the columns
are stacked instead of side by side. The number in each place is the order windows go in: the
largest place first (of equals, the one nearest the middle), then the place after the focused
window in its column, then the next largest.

You are not held to it. Once every place is taken the layout decides where the next window goes,
and what it adds goes away again when that window closes. Drag a window onto a free place to move
it there, resize and rearrange as always, and **Refresh workspace** puts everything back in its
places. You can keep several segmentations: **Shift + Win**, then **G**, switches the current
desktop to the next one (and, after the last, to none), so one desktop can be three columns while
another is a main window and a side column. The one chosen in the settings is what every desktop
starts with.

## Sharing your setup

The **sharing** page of the settings has both ends of it. **copy** puts a code on the clipboard that
holds your settings, the theme you made and the layout you wrote. Copy a code someone gave you and
the page finds it: import all of it, or only one page of it (only the layout, only the keys, and so
on). Importing replaces what you have, so it takes a second click.

## Files

Everything is kept in `%APPDATA%\tiler`:

| File | What it's for |
| --- | --- |
| `settings.json` | Settings and key bindings. You can add comments, but they're removed when tiler saves the file. |
| `themes\<name>.css` | One file per theme: a theme you made, or what you changed about a built-in one. Edit them on the appearance page of the settings, or by hand; rename a theme by renaming its file. |
| `layouts\<name>.xml` | One file per layout: one you wrote, or what you changed about a built-in one. Edit them on the layout page of the settings, or by hand. |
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

The [Release](.github/workflows/release.yml) workflow does all of it: on the **Actions** page choose
**Release**, then **Run workflow**, and type the new version (like `0.2.0`). Or from a terminal:

```
gh workflow run release.yml -f version=0.2.0
```

It sets the version in `Cargo.toml` and `Cargo.lock`, commits and tags that on the branch it was
run from, and starts CI on the tag.

The same by hand:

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

tiler is open source under the [MIT License](LICENSE). You can use it, change it and share it,
provided the copyright notice and the license text stay with every copy.
