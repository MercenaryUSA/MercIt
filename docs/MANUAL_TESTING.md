# Manual test checklist

Run with a release build. Status column: **auto** = covered by automated
tests/bench on the dev machine, **verified** = checked on the dev machine,
**todo** = still needs a human or hardware that wasn't available.

Dev machine: Windows 11, 4 monitors (3840x2160 @150 % primary, two portrait
1440x2560, one 2560x1440 above), virtual origin (-1440, -1440), all on one GPU.

## Capture

| # | Test | Expected | Status |
|---|---|---|---|
| 1 | Ctrl+Shift+S on a single monitor, drag, Enter, paste into Paint | Exact region, no overlay/handles/toolbar in image | todo (bench covers code path) |
| 2 | Region spanning two monitors | One continuous image | auto (DXGI vs GDI equality per monitor) |
| 3 | Monitors left of / above primary (negative coords) | Correct content, correct position | auto (dev rig) |
| 4 | Portrait monitor | Upright content | auto (rotation check, diff 0.00) |
| 5 | Mixed DPI (100 % + 150 %) | Selection pixel-exact; toolbar scaled to the monitor it is on | verified (ui_preview at 1.0/1.5, rig has mixed DPI) |
| 6 | 125 % and 200 % scaling | As above | todo |
| 7 | Click without dragging | Whole monitor selected | auto (unit test) |
| 8 | Ctrl+Shift+F | Monitor under cursor preselected, Enter copies | todo |
| 9 | Ctrl+Shift+W with a normal window, a maximised window, the desktop focused | Visible window bounds without invisible borders; falls back to monitor for desktop/taskbar | todo |
| 10 | HDR monitor | Colours not washed out | todo (no HDR display tested) |
| 11 | Remote Desktop session | Falls back to GDI, still works | todo |
| 12 | Protected content (DRM video) | Black where Windows blocks capture, no crash | todo |
| 13 | `capture_backend = "gdi"` | Works, slower | verified via probe |

## Annotation

| # | Test | Expected | Status |
|---|---|---|---|
| 14 | Each tool via key and toolbar | Tool switches, active button highlighted | auto (unit) / todo visual |
| 15 | Blur, then +/- with it selected | Live preview, strength changes, undoable | auto (unit) |
| 16 | Several overlapping blur/pixelate regions, move/resize them | Effects follow, show the screenshot under them | todo |
| 17 | Redact over text, export, zoom in on result | Solid colour, no edge leakage | auto (integration test) |
| 18 | Shift-constrained line/rect | 45 degree / square | auto (unit) |
| 19 | Text: type with letters that are tool shortcuts (b, k, v...) | Text receives them, tool doesn't change | auto (unit) |
| 20 | Double-click text with Select tool, edit, undo | Edit in place, undo restores | auto (unit) |
| 21 | Undo/redo across 20+ operations | Consistent state | auto (unit) |
| 22 | Move selection after annotating | Annotations stay on the content | auto (unit) |
| 23 | Highlighter over dark text | Text stays dark (marker look) | verified (ui_preview) |

## Export

| # | Test | Expected | Status |
|---|---|---|---|
| 24 | Paste into Teams, Discord, Slack, Outlook, Word, Paint, Chrome/Edge (e.g. a web chat) | Image appears at the exact size | todo |
| 25 | Close MercIt (Exit), then paste | Image still on clipboard | todo |
| 26 | Hold the clipboard open in another app, then copy | Retries ~250 ms, then error notification; no hang | todo |
| 27 | Ctrl+S, choose PNG / JPEG, cancel once | Files correct; cancel returns to annotating | todo |
| 28 | Save to read-only folder | Error notification, session not lost | todo |
| 29 | `auto_save = true` | Copy also saves with pattern name, no collisions | todo |
| 30 | Exported PNG metadata | No text/EXIF chunks | auto (integration test) |

## Robustness and lifecycle

| # | Test | Expected | Status |
|---|---|---|---|
| 31 | Esc / right-click / Alt+Tab / Win+D / Win+L during capture | Overlay always closes, focus returns | todo (Esc/right-click unit tested) |
| 32 | Mash the hotkey 20 times quickly | One session, no stacking | todo (repeat activation ignored by design) |
| 33 | 15 rapid sessions | No memory growth across sessions | auto (bench: flat ~75-78 MB) |
| 34 | Plug/unplug a monitor, change scaling while idle and during capture | Session cancelled; next capture uses new layout | todo |
| 35 | Restart explorer.exe | Tray icon comes back | todo |
| 36 | Launch exe twice | Second launch triggers capture in first instance, exits | todo |
| 37 | Hotkey taken by another app | Notification names the shortcut and how to change it | todo |
| 38 | Corrupt settings.toml (garbage bytes) | Starts with defaults, warning notification | auto (unit) / todo end-to-end |
| 39 | Idle for an hour | ~0 % CPU, stable memory | partial (60 s measured: one scheduler tick) |
| 41 | Settings: open from tray, from `--settings`, and again while open | One window, brought to front | verified (`--settings` forwarded to running instance) |
| 42 | Settings: change each control, Apply, reopen | Values persist; `settings.toml` updated | auto (form round-trip in settings_preview) / todo end-to-end |
| 43 | Settings: duplicate or invalid shortcut, duplicate tool key, out-of-range number | Message, page switches, field focused, nothing saved | auto (validation in settings_preview) / todo visual |
| 44 | Settings: set a shortcut owned by another app | "Already in use" in red, message after Apply | verified (render) / todo end-to-end |
| 45 | Settings: move window between 100 % and 150 % monitors | Re-lays out crisply | todo |
| 46 | Settings: Tab / Shift+Tab / Enter / Esc | Focus moves; Enter = OK; Esc = Cancel | todo |
| 48 | Settings in dark mode: every page, check boxes, combo drop-downs, edits, focus rectangles (Tab) | Readable light-on-dark everywhere, no white patches | verified (render of all pages) / todo combo drop-down lists and focus visuals |
| 49 | Change Theme in the combo, then Cancel / Apply | Previews instantly; Cancel keeps the saved theme next time | verified (live switch render) / todo end-to-end |
| 50 | Theme "Follow Windows", switch Windows between light and dark while Settings is open | Window follows without reopening | todo |
| 51 | Open Settings with the cursor on a monitor with a different scale from the primary | Opens at the compact default size, no white area in the category list | verified (DPI change by moving the window; creation path no longer changes DPI) / todo with your monitor layout |
| 52 | Resize / maximise Settings, try to shrink below the default | List grows, buttons stay bottom-right, folder and pattern fields widen; cannot shrink below the default | verified (real window at 1500x1150 and 400x300) |
| 47 | Explorer shows the MercIt icon (all view sizes) and version on the Details tab | Icon and "MercIt screen capture and annotation 0.1.0" | verified (icon extracted, version read) |
| 40 | GPU driver reset during capture (`dxcap -forcetdr` or driver update) | Session ends with a notification, next capture works | todo |
