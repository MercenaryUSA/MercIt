# MercIt

Fast, keyboard-first screen capture and annotation for Windows 10/11, written
in Rust on native Win32, DXGI and Direct2D.

Press a shortcut, drag a region, blur or redact what's sensitive, press
Enter. The image is on the clipboard and you're back in your app. Everything
happens in one overlay; there's no separate editor window.

- ~21 ms from hotkey to a visible frozen overlay (measured on a 4-monitor,
  25 MP desktop; see [ARCHITECTURE.md](ARCHITECTURE.md))
- 0 % idle CPU, no polling, no keyboard hooks
- ~720 KB portable executable, no installer, no admin rights, no runtime to
  install (the C runtime is linked in, see `.cargo/config.toml`)
- No network access, no telemetry, no screenshot history, no temp files

## Build and run

```powershell
cargo build --release
```

```powershell
.\target\release\mercit.exe
```

MercIt starts in the system tray. A second launch of the exe starts a region
capture in the running instance, so pinning it to the taskbar works as a
capture button.

## Using it

| Shortcut | Action |
|---|---|
| **Ctrl+Shift+S** | Region capture |
| **Ctrl+Shift+F** | Capture the monitor under the cursor |
| **Ctrl+Shift+W** | Capture the active window |
| Tray icon left-click | Region capture |

In the overlay:

- **Drag** to select a region. A single **click** selects the whole monitor.
  **Enter** before selecting copies the monitor under the cursor.
- The selection can be moved (Select tool, drag inside), resized from any
  edge or corner handle (works with every tool), nudged with **arrow keys**
  (Shift = 10 px), and grown/shrunk with **Ctrl+arrows**.
- **Right-click** starts the selection over (annotations stay). Right-click
  again, or **Esc**, closes the overlay.

| Key | Tool / action |
|---|---|
| V | Select / move (drag annotations, resize with handles, double-click text to edit) |
| P | Pen |
| L | Line |
| A | Arrow |
| R | Rectangle (F toggles filled) |
| E | Ellipse (F toggles filled) |
| T | Text: click, type; Enter = new line; Esc, Ctrl+Enter or click elsewhere = done |
| H | Highlighter |
| B | Blur |
| X | Pixelate |
| K | Solid redaction |
| + / - | Stroke width, font size, blur radius or block size (of the selected annotation if one is selected) |
| Shift while drawing | 45 degree lines/arrows, square rectangles/ellipses/effects |
| Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z | Undo / redo |
| Delete | Delete selected annotation |
| Enter, Ctrl+C, double-click inside the selection (Select tool) | Copy to clipboard and close |
| Ctrl+S | Save As (native dialog), then close |
| Esc | Cancel drag / finish text / close |

The toolbar under the selection has the same tools plus colour swatches and
size controls. Hover a button to see its shortcut.

> **Blur and pixelation are not secure redaction.** With enough effort they can
> sometimes be reversed, especially for text. Use **Redact (K)**: it replaces
> the pixels with a solid colour in the exported image.

## Clipboard and files

Copy places PNG, `CF_DIBV5` (32-bit) and `CF_DIB` (24-bit) on the clipboard.
That data is fully rendered when you copy, so the image stays available after
MercIt closes. Saved files are PNG (default) or JPEG, with the exact selected
pixel size and no metadata.

## Settings

Tray menu > **Settings...** (or `mercit.exe --settings`) opens a native,
resizable settings window (it opens at its compact default size and can be
enlarged or maximised; wide fields grow with it). Nothing is saved until you click **OK** or **Apply**, and
the whole form is checked first; problems are explained and the offending
field is focused.

| Page | Contents |
|---|---|
| General | Launch at Windows startup, notifications, capture sound, toolbar visibility, remember last tool, default tool, what a tray-icon click captures, theme (Follow Windows / Light / Dark: applies to this window and the capture toolbar, previews instantly, and follows Windows' own light/dark switch when set to Follow Windows) |
| Shortcuts | Global shortcuts (typed as text, e.g. `Ctrl+Shift+S`, `Win+Shift+X`, `PrintScreen`; empty disables) with a live status next to each: *Active*, *Disabled* or *Already in use* by another app. Per-tool annotation keys. Restore defaults. |
| Annotation | Drawing, highlighter and redaction colours (Windows colour picker), stroke width, highlighter width, blur intensity, pixel size, text size, remember tool changes |
| Output | Format, JPEG quality, save folder (Browse), file name pattern with a live example, auto-save, copy after save, PNG on clipboard |
| Advanced | Capture method (automatic DXGI or GDI only), keep the graphics device ready, diagnostics log, live performance numbers, edit/reload the settings file, restore all defaults |

Settings are stored in `%LOCALAPPDATA%\MercIt\settings.toml` (written
atomically). The file can still be edited by hand: **Advanced > Reload from
file** applies it. Invalid values are reported and replaced by defaults; a
corrupted file never prevents startup. Remembered tool choices go to a
separate `state.toml`. Changing an annotation default resets the remembered
tool settings so the new default takes effect.

## Development

```powershell
cargo test
```

```powershell
cargo clippy --all-targets -- -D warnings
```

- `cargo test --release --test capture_desktop -- --ignored --nocapture`
  captures the real desktop with both backends and fails if DXGI produces a
  black, misplaced or mis-rotated monitor. Ignored by default because it needs
  an interactive session and GPU; run it after touching capture code.
- `cargo run --release --example capture_probe` compares capture backends and
  checks DXGI output against GDI per monitor (nothing is written to disk).
- `cargo run --release --example dxgi_frames` prints what DXGI duplication
  returns frame by frame (timing, `LastPresentTime`, brightness).
- `cargo run --release --example ui_preview -- out.png 1.5` renders the overlay
  UI over a synthetic background, for visual checks without capturing the screen.
- `cargo run --release --example settings_preview -- <dir>` opens the settings
  window, saves each page as a PNG, and checks that the form round-trips and
  validates.
- `mercit.exe --bench 15 --out bench.txt` drives 15 real capture sessions
  end to end and reports timing statistics. It shows the overlay and
  overwrites the clipboard.

Layout: platform-independent logic (`geometry`, `image`, `annotation`,
`session`, `toolbar`, `settings`, `hotkey`, `filename`) is unit tested;
Win32 code lives in `src/win/`. See [ARCHITECTURE.md](ARCHITECTURE.md) for
decisions and measurements, and [docs/MANUAL_TESTING.md](docs/MANUAL_TESTING.md)
for the manual test checklist.

## Status

Done: phases 1-4 of the roadmap and most of phase 5 (release profile, no
console window, embedded icon, manifest and version information, portable
single-file exe). **Not done yet:**

- **Installer.** MercIt is a portable exe; an installer hasn't been evaluated.
- **Text editing is append-only** (no caret movement or selection inside text).
- Not verified on this machine: HDR displays, Remote Desktop, Windows 10,
  hybrid-GPU laptops (see the manual checklist).
