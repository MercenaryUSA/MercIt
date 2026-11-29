# MercIt architecture and decisions

This document records the significant technical decisions, the measurements
behind them, and the trade-offs that remain open.

## Measurement rig

All numbers below come from the development machine, release builds, measured
with the built-in instrumentation (`mercit.exe --bench N`) and the probes in
`examples/`.

- Windows 11 (10.0.26200), RTX 5090 + Intel iGPU (all monitors on the RTX)
- **4 monitors, 25.5 MP virtual desktop (6720 x 3793)**, origin at **(-1440, -1440)**
  - 3840x2160 primary at **150 %** (144 dpi)
  - two **portrait** 1440x2560 monitors (rotated), one above the primary
- This is a deliberately hostile layout: negative coordinates, rotation,
  mixed DPI, a bounding box with large empty areas.

A typical single 1080p/1440p setup has 8-15 % of these pixels, so capture
and readback costs scale down accordingly.

## Results vs targets

| Metric | Target | Measured (median of 15, 25.5 MP desktop) |
|---|---|---|
| Hotkey to visible overlay | < 50 ms | **21 ms** |
| Hotkey to interactive overlay | < 100 ms | **22 ms** |
| Clipboard export (Enter to clipboard set, 800x600, PNG+DIBV5+DIB) | < 100 ms | **20 ms** |
| Idle CPU | ~0 % | **15.6 ms CPU in 60 s** (one scheduler tick, about 0.001 %) |
| Startup to tray | < 500 ms | **11 ms** (graphics device warms up ~160 ms later, off the critical path) |
| Idle memory | < 30 MB | **57 MB private / 42 MB working set** before first capture; ~75 MB private after captures. **Target not met.** See below. |
| Overlay frame rate | >= 60 FPS | Redraw is event driven and vsync-paced (`Present(1)`); a full frame is drawn in ~4-6 ms (first frame 20.7 - 16.1 ms gpu ready). Not measured as sustained FPS. |

The very first capture after launch would cost ~190 ms because creating the
D3D device takes ~150 ms; the device is therefore created right after startup.

## Decision 1: capture backend, DXGI Desktop Duplication with GPU composition

The spec warned not to assume the most modern API is fastest. It isn't, by
default, but how it is used matters more than which API:

| Approach (25.5 MP desktop) | Time |
|---|---|
| GDI `BitBlt` of the whole virtual-desktop bounding box | 135-165 ms |
| GDI `BitBlt` per monitor (skips empty bounding-box areas) | 115-145 ms |
| DXGI duplication, CPU readback of every output | 24 ms |
| **DXGI duplication, outputs composited on the GPU (chosen)** | **13-19 ms** |

How it works (`src/win/capture.rs`):

1. One persistent D3D11 device (see decision 3).
2. Per capture, create a duplication object for every output first (~1 ms
   each), then acquire. **The first frame after creation is empty**
   (`LastPresentTime == 0`, an all-black texture); the full desktop image
   arrives as the next frame 1-4 ms later, even on a static screen (measured
   with `examples/dxgi_frames.rs`). Empty frames are skipped, with a 300 ms
   deadline after which capture falls back to GDI, so a black frame is never
   shown. Using the first frame was a real bug ("Automatic turns all monitors
   black"); `tests/capture_desktop.rs` guards against it. Re-acquiring on a
   long-lived duplication times out when nothing on screen changed, which is
   why duplication objects are *not* kept alive.
3. Each output texture is drawn with Direct2D into one desktop-sized GPU
   bitmap, applying the output's rotation. Portrait monitors return unrotated
   textures (e.g. 2560x1440 for a 1440x2560 monitor). The rotation transform
   was verified per monitor against GDI (mean absolute difference 0.00).
4. The overlay draws that bitmap directly: **no CPU copy on activation**.
5. CPU pixels are read back lazily (~27 ms for 25 MP) only when blur,
   pixelation or export first needs them.

`IDXGIOutput5::DuplicateOutput1` is used with an 8-bit BGRA format request,
which makes DXGI convert HDR (FP16) desktops to SDR.

GDI remains the fallback (`capture_backend = "gdi"`, or automatically when
duplication fails: Remote Desktop, outputs on several adapters, secure desktop,
access lost). Windows Graphics Capture was not used: it is per-monitor or
per-window, asynchronous, draws a yellow border on Windows 10, and offers
nothing over duplication for a single frozen frame.

## Decision 2: rendering, Direct2D on the same device, flip-model swap chain

The first implementation used `ID2D1HwndRenderTarget`. Measured problems:

- it creates its own hidden D3D device, costing ~150 ms each time a factory is
  recreated, and
- the driver kept **~330 MB private** after the render target was released
  for a full-desktop target (it plateaus; it isn't a per-session leak).

Now the overlay renders through an `ID2D1DeviceContext` on the shared device into a
`DXGI_SWAP_EFFECT_FLIP_DISCARD` swap chain created per session. The swap chain,
effect bitmaps and desktop bitmap are released when the session ends and the
device is trimmed (`IDXGIDevice3::Trim`). The hidden overlay window is shrunk to
1x1 so DWM drops its surface too.

The overlay is a single topmost window covering the virtual desktop in physical
pixels (per-monitor-v2 DPI awareness; `WM_DPICHANGED` is ignored). UI elements
(toolbar, handles, labels) scale with the DPI of the monitor they appear on.

## Decision 3: keep one D3D device alive while idle (idle memory trade-off)

The spec says not to sacrifice idle efficiency *solely* for latency. Measured
options:

| Policy | Activation | Idle private bytes |
|---|---|---|
| Keep device (default, `keep_gpu_device = true`) | ~21 ms | ~57-78 MB |
| Release device after each session | ~170 ms (device creation dominates) | ~240 MB: the NVIDIA driver **does not return** memory when the device is destroyed |

On this driver, keeping the device is better on **both** axes. The idle memory
belongs to the graphics driver (the process itself uses ~2 MB before the device
exists). It's likely lower on Intel/AMD-only systems; that hasn't been measured.
`keep_gpu_device = false` remains available for experimentation.

Idle CPU is 0: no timers, no polling, no hooks. The app waits in `GetMessageW`
for `RegisterHotKey` messages.

## Decision 4: annotation model and pixel effects

- Annotations are editable objects in **image space** (physical pixels relative
  to the virtual-desktop origin). Moving or resizing the selection never moves
  annotations: they stay anchored to the content they annotate.
- Undo/redo snapshots the annotation *list* (small vector data), never pixels.
- Blur (3-pass box blur, approximately Gaussian, O(n) in radius) and pixelation
  run on the CPU from the frozen screenshot, **only for the affected rectangle**
  (blur samples a 3r margin so edges have no hard frame). Results are cached
  as small GPU bitmaps keyed by geometry and parameters, so redraws never
  recompute them. GPU blur was not adopted: CPU cost is a few ms per region
  and identical code produces the preview and the export.
- Redaction is an opaque, aliased, pixel-snapped fill. Integration tests verify
  every covered pixel equals the redaction colour in the exported image, even
  over other annotations and when partly outside the selection.
- Layering is z-order of creation; effects show the *screenshot* (blurring a
  region does not blur annotations drawn earlier, it covers them).

## Decision 5: one renderer for preview and export

`Surface::draw_annotation` draws to the overlay's device context and to a
software WIC bitmap during export. Export uploads only the selected pixels,
draws annotations with a translation, and reads back exactly the selection's
pixel size. PNG/JPEG are encoded with WIC as 24-bit BGR (no alpha, no metadata
chunks; tested).

## Decision 6: state, threading, re-entrancy

Everything runs on one UI thread. `App` lives in a thread-local `RefCell`;
window procedures use `try_borrow_mut`, and messages that Win32 sends
re-entrantly fall through to `DefWindowProc`. Modal loops (tray menu, Save As,
message boxes) always run with the borrow released.

Session states: **Idle -> Capturing -> Selecting <-> Annotating -> Exporting ->
Idle**. `Session` (`src/session.rs`) is platform independent and unit tested.
Cancellation paths: Esc, right-click, tray, `WM_ACTIVATEAPP` (Alt+Tab, Win+D,
lock screen), display change, device loss. Each ends the session, hides the
overlay and frees the screenshot, so a topmost overlay can't be left behind.

## Decision 7: Windows resources without a resource compiler

`build.rs` writes the `.res` file byte by byte and passes it to the MSVC
linker: a multi-size icon (16-128 px DIBs plus a 256 px PNG), a manifest
(common controls v6 for native-looking settings controls, per-monitor-v2 DPI
awareness, `asInvoker`), and version information shown in Explorer. The icon
is drawn by code (`src/icon_art.rs`) shared with the runtime tray fallback;
the 256 px PNG uses a ~150-line DEFLATE encoder (fixed Huffman, run matches),
verified pixel-exact against the Windows WIC decoder in the integration tests.
This avoids depending on the Windows SDK's `rc.exe` or an extra crate.

## Decision 8: settings window

The settings window uses standard Win32 controls (list box navigation, check
boxes, combo boxes, edit boxes with up-down buttons, the system colour and
folder pickers) instead of a GUI framework: no extra dependencies, native
look, ~1000 lines. It scales per monitor (`WM_DPICHANGED` re-lays out from a
96-dpi base layout and recreates fonts; the window is created directly on its
target monitor so creation never triggers a DPI change), is resizable (each
control has an anchor: fixed, stretch, or pinned right / bottom-right; the
base layout is the minimum size), supports Tab/Enter/Esc via
`IsDialogMessage`, and only ever edits a copy: OK/Apply validate the entire
form, then save atomically and apply (re-register shortcuts, startup registry,
graphics-device policy). Shortcut conflicts are detected by actually
registering each shortcut and are shown inline next to the field.

### Dark mode

The settings window follows the Theme setting (or Windows' app mode when set
to "Follow Windows", including live `WM_SETTINGCHANGE` switches) using only
documented APIs: `DWMWA_USE_IMMERSIVE_DARK_MODE` for the title bar,
`SetWindowTheme` with Windows' built-in `DarkMode_Explorer` / `DarkMode_CFD`
theme classes for buttons, lists, edits and combo boxes, and the
`WM_CTLCOLOR*` messages for backgrounds and text. Themed check boxes keep
black labels in dark mode unless undocumented uxtheme functions are called,
so in dark mode they are custom-drawn (`NM_CUSTOMDRAW`): the box comes from
the dark theme, the label is drawn in the light text colour, with focus and
keyboard-cue handling. The background brush lives outside the app state so
`WM_ERASEBKGND` can be answered even while a page switch holds that state
(otherwise hidden controls leave unpainted patches). The system colour and
folder pickers are Windows dialogs and follow Windows' own theme.

## Dependencies

`windows` (and `windows-numerics`, already in its tree). No serde/toml crates:
`src/settings/toml.rs` implements the flat TOML subset MercIt needs (~200
lines, tested, never fails hard). No async runtime, no GUI framework.

Release binary: ~720 KB (LTO, `panic = "abort"`, stripped). The C runtime
is linked statically (`.cargo/config.toml`, `+crt-static`), so the exe only
depends on DLLs that ship with Windows and runs on PCs without the Visual C++
Redistributable.

## Known performance concerns

- Lazy CPU readback (~27 ms on 25 MP) happens on the first blur/pixelate
  stroke. On huge desktops this is a one-off hitch at the start of the first
  effect. Region-only readback would remove it.
- A single overlay window spans all monitors. If monitors are driven by
  different GPUs, DWM must copy across adapters on every present (DXGI capture
  is disabled in that case and GDI is used). Per-monitor overlay windows would
  avoid that; not measured, because this rig has all outputs on one GPU.
- Idle memory is above target on NVIDIA (decision 3).
