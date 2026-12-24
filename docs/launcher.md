# Blockheads PC launcher

`app/` is the desktop launcher (Tauri 2, SvelteKit with Svelte 5, TypeScript, bun), laid out like the sibling apps
(`src/lib/{ui,screens,layout,parts}`, `messages.ts`, `i18n.svelte.ts`, `theme.svelte.ts`, `api.ts`, `mock-api.ts`,
fontsource fonts bundled locally, no network at run time). The visual design is the "Sunlit Blocks" system with the
PC extension (dark play stage, setup rail, key caps).

All logic is in `crates/bhpc-launcher` (100 % line and function coverage in `scripts/coverage.sh`);
`app/src-tauri/src/lib.rs` only converts types. The interface is covered by vitest at 100 % statements, branches,
functions and lines, and by Playwright against a mock backend.

## Layout

| Path | What |
|---|---|
| `crates/bhpc-launcher` | APK check (4 error kinds), `LaunchConfig` TOML, key bindings with conflicts, window options, save import, `ops` (what each command does), `progress` (start-up progress protocol, weights, estimate), `session` (spawn/stop/poll `bhpc-run`, bounded log, stall guard) |
| `app/src/lib` | `store.svelte.ts` (state), `api.ts` (Tauri commands), `mock-api.ts` (test fake), `screens/`, `parts/`, `ui/`, `layout/` |
| `app/src-tauri` | Tauri shell, capabilities, bundle config, icons, sidecar (`binaries/`, built, not committed) |
| `app/e2e` | Playwright specs and the in-page mock backend |

Files the launcher writes (per user): `launcher.toml` (game config) and `prefs.toml` (language, theme, ...) in the
config dir (`~/.config/blockheads-pc`, `%APPDATA%\blockheads-pc`, `~/Library/Application Support/blockheads-pc`),
overridable with `BHPC_CONFIG_DIR`; the data dir (`BHPC_DATA_DIR` for the default) holds worlds and a private copy of
the APK (`game/TheBlockheads.apk`) when "Keep a private copy" is on.

`bhpc-run --config launcher.toml` expands to `--apk --data-dir --window WxH [--force] [--fullscreen] [--no-vsync]
[--serial-guest] ...` (`bhpc_launcher::config::expand_args`); flags given next to `--config` come first and win. `BHPC_RUN=/path` makes the
launcher start another `bhpc-run` build (development).

## One launcher, one game per data folder

Two games on one data folder each take themselves for the only writer of the world databases (the game's own LMDB
lock does not reach across processes here) and scramble them: the world then no longer opens. Two things prevent it.

- **One launcher.** A second start of the launcher hands its link (`--open-uri`, a `blockheads://` or join link) to
  the running one, brings that one's window back (from the tray too) and ends before it opens a window
  (`tauri-plugin-single-instance`; `single_instance` and `second_start` in `app/src-tauri/src/lib.rs`).
  Development builds (`tauri dev`) are left out, so they run next to an installed launcher. On Linux the launchers
  find each other over the session bus; without one a second launcher starts normally.
- **One game per data folder.** `bhpc-run` takes the operating system's lock on `<data dir>/game.lock`
  (`bhpc_launcher::instance::DataLock`: `flock` on Unix, an exclusive open on Windows) before the game sees the
  folder, in `--init-only` runs too, and keeps it until the process ends, however it ends. A second runner on the
  same folder prints `another copy of the game is already using the data folder ...` and exits with code 4
  (`DATA_IN_USE_EXIT`). The launcher sets `Snapshot.data_in_use` for that exit code, and the loading screen and
  Home then say "The game is already running" instead of reporting a crash. The file stays behind and means
  nothing by itself; another `--data-dir` is another game.

## Develop

```sh
cd app
bun install
bun run dev            # the UI in a browser, needs the Tauri IPC: use the e2e mock or `bun run tauri dev`
bun run check          # svelte-check
bun run test           # vitest with the 100 % coverage gate
bun run test:e2e       # Playwright against the built UI and the mock backend
SHOT_DIR=/tmp/shots bunx playwright test e2e/shots.spec.ts   # screenshots of every screen, light and dark
bun run tauri dev                                            # real backend; refreshes the sidecar first (see below)
```

## The sidecar is always rebuilt from the current sources

A launcher build once bundled a stale `bhpc-run`. `tauri.conf.json` therefore runs `scripts/ensure-sidecar.mjs` as
`beforeDevCommand` and `beforeBuildCommand`; it calls `scripts/build-sidecar.sh`, an incremental `cargo build` (a few
seconds when nothing changed) that copies the result to `app/src-tauri/binaries/`. So `bun run tauri dev` and
`bun run tauri build [--no-bundle]` can not ship a runner older than `crates/`. `BHPC_SKIP_SIDECAR=1` skips the
step; CI sets it because it builds the sidecar for the target triple in the step before (`launcher-bundles.yml`).
The first build after a clean checkout compiles static SDL2 and dynarmic and takes minutes.

## Installers

`scripts/build-sidecar.sh [triple]` builds `bhpc-run` (play build, static SDL2) into
`app/src-tauri/binaries/bhpc-run-<triple>`; Tauri's `externalBin` ships it next to the launcher executable. Then
`cd app && bun run tauri build` makes the bundles of the host OS: Linux AppImage, deb and rpm; Windows NSIS and MSI;
macOS `.app` and dmg. `.github/workflows/launcher-bundles.yml` does this for all six targets (Linux, Windows and
macOS, each x86_64 and arm64) and `scripts/check-bundle.sh` checks every bundle for the sidecar and for game files;
run by hand with `release_tag`, it replaces that release's assets. Bundles contain the launcher,
the sidecar and icons only: no APK, game libraries or assets. Product name "Blockheads PC", identifier
`club.blockheads.pc`, licence GPL-3.0-or-later. `scripts/gen-notices.mjs` regenerates
`app/static/third-party-notices.txt` (shown under Settings > Updates & about).

macOS: the sidecar needs the JIT entitlements (`app/src-tauri/entitlements.plist`); signing and notarisation are not
configured, and the game still runs in a window of its own there (no in-window view on macOS yet); the Playing
screen says so ("The game runs in its own window").

## Playing in the launcher window

The requirement: the game must not open in a separate window; the launcher's frameless window (title bar, control
strip) shows it below the strip, and fullscreen hides the bars.

Architectures considered:

* **(a) In-process** (launcher links `bhpc-run`, renders into a GtkGLArea / child HWND / NSView): rejected for now. The
  guest main thread, the UI thread and the GL contexts are bound to the SDL window, a JIT crash would take the
  launcher with it, and each OS needs its own context glue.
* **(b) Out-of-process with frame sharing**: chosen. Cross-process window reparenting does not exist on Wayland, but
  sharing pixels works everywhere and keeps crash isolation (a crash is a "crashed" state with logs, as before).

How it works on Linux (X11 and Wayland, same code through GTK):

1. `game_start` creates a **frame file** (`$XDG_RUNTIME_DIR/bhpc-frame-<pid>-<n>`, fixed size, three BGRA slots, header
   with a sequence number; `bhpc_launcher::embed`) and starts `bhpc-run --embed FILE` with stdin piped.
2. The runner forces SDL's *offscreen* video driver (no window; audio is unaffected), waits for the launcher's first
   `size`, renders as usual and, once per presented frame (at most 60 per second), composes the letterboxed game plus
   the Java-view overlay into a texture of exactly the view size and reads it back into the frame file.
   (The offscreen driver does not resize its surface with the window, so the window's own framebuffer is not used.)
   The read-back is **asynchronous** (`bhpc_app::readback`): `glReadPixels` into one of three persistently mapped
   pixel buffer objects, an `EGL_ANDROID_native_fence_sync` fence, and a `gl-readback` thread that waits for the fence
   and writes the mapped pixels into the frame file. The game's render thread never waits for the GPU; when all three
   buffers are in flight the frame is skipped. Without GLES 3 / `GL_EXT_buffer_storage` / native fences it falls back
   to the old synchronous `glReadPixels`; `BHPC_EMBED_ASYNC=0` forces that.
3. The launcher adds a GTK `DrawingArea` as an **overlay over the webview** (`app/src-tauri/src/embed.rs`), below the
   title bar and strip (the page reports where the stage starts, `embed_layout`; `-1` hides the view while a dialog is
   open; `0` is fullscreen). It takes the input. The picture is a `GtkGLArea` right under it (`embed_gl.rs`): once it
   has a GL context it sends `layout 1` (`Cmd::Layout`), the runner then publishes frames as read back (RGBA, bottom
   row first, no CPU conversion), and the area uploads each new frame with `glTexSubImage2D` straight from a shared
   mapping of the frame file (`FrameReader::read_with`) and draws it as a textured quad. Every frame names its
   layout, so frames in the old BGRA layout still show correctly (the shader swizzles and flips). If GL is not
   available (or `BHPC_EMBED_GL=0`) the `DrawingArea` paints the BGRA frames with cairo as before.
4. Mouse, wheel, keys (GDK keycode to HID usage), text (GTK input method), focus and size go to the runner as text
   lines on its stdin (`embed::Cmd`). The runner exits when stdin closes, so it never outlives the launcher.
   Frame files of dead launchers are deleted at the next start.
5. If the runner cannot get a GL context without a window it exits with code 3 and the launcher restarts it with a
   window of its own; so does a platform without the view. `BHPC_EMBED=0` forces the separate window.

The runner logs `[embed] frame path: <path>, layout L, WxH, N fps, X ms per frame on the render thread, Y ms converting
and writing` every ten seconds; with `BHPC_EMBED_STATS=1` the launcher logs `[embed] view: GL texture|cairo, N frames/s
shown, X ms per frame`.

Measured on a hybrid laptop (game on the NVIDIA RTX 3050 Ti through EGL, desktop on KDE Wayland on the AMD iGPU,
1280x720, medians of three runs). Runner, headless with a reader that takes frames like the launcher (menu, then a
new world, uncapped): render-thread time per frame sent 5.1 ms to 0.16 ms, frames reaching the launcher 46 to 58 per
second (the cap is about 66), game frame rate in the world 279 to 387 fps (p99 frame time 12.3 to 9.6 ms). Launcher
(real window, `BHPC_EMBED_STATS=1`): time per shown frame 5.0 ms (pread, copy into a cairo surface, cairo paint) to
1.3 ms (texture upload and draw); at a 24 fps cap the launcher main thread went from 33 % to 30 % of a core. Most of
what remains is GTK's own window painting: once a `GtkGLArea` is realized GTK 3 paints the whole window with GL, and
the webview under the game area is still drawn and uploaded for every frame (the launcher page alone costs about 15 %).

**Why not dmabuf zero-copy.** Tried on that laptop with a small C prototype: the NVIDIA driver exports the
composed texture as a dmabuf (`EGL_MESA_image_dma_buf_export`, block-linear modifier `0x300000000e08014`), but the
AMD driver the compositor and GDK use refuses that modifier, and NVIDIA GL cannot render into a linear dmabuf (an
AMD-allocated or NVIDIA-GBM-allocated `LINEAR` buffer imports as an `EGLImage`, but the framebuffer is incomplete,
`GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT`, as a texture and as a renderbuffer). So with the game on one GPU and the
desktop on another, a GPU-to-GPU copy into system memory is needed anyway, which is what the pixel buffer read-back
is. A dmabuf hand-over would only pay off when both run on the same GPU; it is not implemented.

How it works on Windows (`app/src-tauri/src/embed_win.rs`):

* SDL's offscreen driver needs EGL, which Windows and macOS lack: there the runner renders into a **hidden** SDL window
  (WGL / CGL context, `WindowConfig::hidden`) and publishes frames into the same frame file.
* The asynchronous read-back works there too: where EGL has no native fence the fence is a GL sync object
  (`glFenceSync`), which the render thread checks without waiting (`glClientWaitSync`, timeout 0) each time it starts a
  frame, passing finished copies to the `gl-readback` thread. The launcher asks for the read-back layout (`layout 1`),
  so the runner converts nothing.
* The frame file is created with `FILE_ATTRIBUTE_TEMPORARY` and both ends map it (`MapViewOfFile`): the runner copies
  each frame into the mapping (a `WriteFile` of a 1080p frame took 5 to 11 ms, the copy about 1), the launcher uploads
  straight from its mapping.
* Which frames go out is `bhpc_run::embed::FramePacer`: about one per refresh of the display (SDL's refresh rate,
  60 Hz when unknown). The old fixed 15 ms gap sent every other frame of an 80 fps game (40 a second, uneven).
* The launcher lays a child window over the webview's stage. A render thread of its own waits for each new frame
  (a 1 ms high-resolution waitable timer), uploads it into a texture and draws it through a **D3D11 flip-model swap
  chain** of the window's size (a shader flips the rows; the texture format does the channel order). Not GDI: WebView2
  draws through DirectComposition, which covers whatever GDI paints into a sibling child window whatever the z-order
  (the game showed black); layered child windows fail to create without a Windows 8 manifest entry. Not a `WM_TIMER`
  on the UI thread either: it only comes when no input is queued, so the picture stalled while the mouse moved.
* While the game shows the window is opaque (blur-behind off, the chrome's colour behind the webview; back to
  see-through for the rounded corners when it ends). WebView2 leaves a frame or two empty on maximize / restore (and
  once, about a second after the first maximize, one more), and the see-through window showed the desktop there.
  Recorded with Windows.Graphics.Capture (every composed frame): the empty frames remain, dark instead of the
  desktop; they are WebView2's own (not the game view's, not the runner's resize, not occlusion tracking).
* While the game shows, the window's maximize / restore animations are off (`DWMWA_TRANSITIONS_FORCEDISABLED`): DWM
  animated the webview's DirectComposition content and the swap chain apart, so the title bar and the strip vanished
  and came back over the game's picture.
* While the user drags the window's edge (`WM_ENTERSIZEMOVE` .. `WM_EXITSIZEMOVE`) the swap chain keeps its size
  (DXGI stretches it), pictures come at most 33 ms apart and the runner hears the size when the drag ends: resizing
  the swap chain and presenting 120 times a second meanwhile made the title bar lag the edge (buttons cut, flashing).
* The child follows the launcher window at once (a subclass of its window procedure sees `WM_SIZE`); a layout timer
  (50 ms) shows it once the page revealed it (no fade) and gives it the keyboard back after the window was activated
  again (Tauri focuses the webview then). The page's stage hands its focus over too (`embed_focus`).
* Input comes from the child's window procedure: scan codes go through `bhpc_launcher::embed::hid_from_scancode`, text
  through `WM_CHAR`, pointer positions are scaled to the size the runner was last told (right after a resize the old
  frame is stretched over the new size), a press on the side or bottom edge resizes the frameless window
  (`WM_NCLBUTTONDOWN`), Ctrl+V / Shift+Insert paste, Alt+F4 closes the launcher. Fullscreen from a maximized window
  restores it first (tao would leave it in the work area, the taskbar showing) and maximizes it again on the way out.

How it works on macOS (`app/src-tauri/src/embed_mac.rs`), **opt-in with `BHPC_EMBED=1`**: written and
type-checked (`cargo clippy --target aarch64-apple-darwin`), never run on a Mac yet, so without the flag the game
still opens in a window of its own.

* The runner is the same as on Windows (hidden SDL window, CGL context). macOS GL 4.1 has no `glBufferStorage`, so the
  read-back is probably the synchronous one; the launcher asks for BGRA, top row first (`layout 0`).
* The view is an `NSView` subclass (`BlockheadsPcGameView`, flipped, layer-backed) added to the window's content view
  above the webview, with an autoresizing mask so it follows the window at once.
* A thread of the launcher reads the newest frame from the mapping, copies it once into a `CGImage` (BGRX,
  `kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst`) and posts it to the main thread, which sets it as the
  layer's contents (one post in flight at a time). The same thread posts the 50 ms layout tick (placement, reveal, the
  size sent 60 ms after it settles, in backing pixels).
* Input from the view's responder methods: virtual key codes through `bhpc_launcher::embed::hid_from_mac_keycode`,
  modifiers through `flagsChanged:`, text from `-[NSEvent characters]` (no input method yet), Command shortcuts left to
  the menu except Command+V (paste). Pointer positions are scaled to the size the runner was last told.
* Not done: input methods (`NSTextInputClient`), an IOSurface hand-over instead of the copy.

**Resizing the game (all hosts).** A new window size gives the game a new screen mode (`ScreenModeCalls::apply` in
`play.rs`); the game re-lays its views out, but its key `UIWindow` kept the first screen's frame, and its hit test
dropped every touch in the part a bigger window added. `apply` now also sets the key window's frame to the new
screen (in landscape; `-[UIScreen bounds]` is portrait). Checked headlessly: after 1100x676 -> 1920x948, a tap on an
inventory slot that moved into the new part selects it; without the frame change it did nothing.

## Start-up progress and the loading screen

While the game boots (about 5 to 30 s) the game area shows a loading screen with a real percentage. Design:
`PC-Loading` (screen) and `PC-Loading-Spec` (behaviour).

**Protocol.** `bhpc-run` prints these lines on stdout when started with `--embed` or `--progress` (the launcher passes
`--progress` always, so the separate-window fallback has the same loading state). A plain `bhpc-run --apk X` prints
nothing extra. Parsed by `bhpc_launcher::progress::parse_line`; they are kept out of the log.

```text
@progress <phase> <done> <total>    total 0 = no measurable steps (the bar eases within the step)
@ready                              the first frame was presented
```

| # | phase | what is counted | where |
|---|---|---|---|
| 1 | `apk` | reading and checking the APK (0/1, 1/1) | `apkrun::Session::open_setup` |
| 2 | `libraries` | mapping and relocating the libraries (0/0, 1/1) | same |
| 3 | `constructors` | every constructor, N/237 for the 1.7.6 build | `Session::run_constructors` (`Counting` trace) |
| 4 | `runtime` | Java start-up stages (`LibraryInit` ... `SurfaceInit`), N/6 | `play.rs` UI thread |
| 5 | `launch` | `nativeRun` (`UIApplicationMain`) and the four lifecycle stages, N/5 | `play.rs` |
| 6 | `frame` | waiting for the first presented frame (0/0), then `@ready` | `Hooks::before_swap` |

**Percentage.** `progress::Tracker` turns the last line into `base(step) + weight(step) * fraction`; steps without
counts (`total` 0) fill along `1 - e^(-t/usual)` up to 95 % of their share, so the bar keeps moving. The value never
decreases. The default weights are the design's (10, 18, 22, 22, 20, 8 %); after each start the step durations are
appended to `boot-times.toml` in the config dir and the weights become the average share of the last 5 starts (floor
2 % per step), so the bar becomes roughly linear in time on this computer. Measured on the dev machine (Xvfb, software GL, 12 s to the first frame): apk 0.2 s, libraries 0.4 s, constructors
2.5 s, runtime 2.4 s, launch 0.0 s, first frame 6.7 s, so the learned weights differ a lot from the defaults.

**Rules** (all in `progress.rs`, constants documented there): time left only after 3 s and 15 % (the screen rounds it:
1 s steps below 10 s, 5 s steps above, "about 1 min" cap); a step is *slow* after twice its usual time but not sooner
than 4 s and at the latest after 15 s (striped bar, note, "Still working..."); no progress line for 60 s is a *stall*:
the session kills the runner and reports it as crashed at that step.

**Launcher states.** `GameState::Starting` (JSON `starting`, badge "Starting...") lasts until `@ready`; then `running`.
A runner that prints no progress (older build, `BHPC_RUN` override) counts as starting for 2.5 s. The snapshot carries
`progress` (percent, step, eta, slow, stalled, step times, ready), also after a crash (where it got to). The page polls
every 250 ms while starting. `Playing.svelte` shows `parts/LoadingView.svelte` after 400 ms of starting (a faster
start shows nothing), fades it out over 240 ms on ready (the badge changes at the same moment, focus moves to the
game), Esc or Cancel stop at once (no dialog, Home says stopped), and a crash before the first frame keeps the screen
with the error, the step, the last log lines, Try again, Copy log and Back to Home.
`LoadingView` is a single component fed by props (progress, version, failed, handover, fullscreen, log tail), so a
restyle does not touch the plumbing.

**In-window view.** Until the first frame the GTK view draws nothing and lets the mouse through (`GtkOverlay`
pass-through), so the page's loading screen is visible and Cancel works; the first frame fades in over 240 ms (no
fade when GTK animations are off), takes the mouse and the keyboard focus.

## Deviations from the design

- **Playing, "game inside the launcher".** One window on Linux and Windows (see "Playing in the launcher window").
  On macOS (unless `BHPC_EMBED=1`, see there) the game still opens in a window of its own (title "Blockheads PC · Playing The Blockheads 1.7.x" and the
  PC icon) while the launcher shows the Playing screen. The design's tip pill over the stage is not drawn (the stage
  is a native view). The window is square (no rounded corners) while the game view is up.
- **Fullscreen, vsync, key bindings, window size, sound.** Applied by `bhpc-run` (`--fullscreen`, `--no-vsync`,
  `--bind ACTION=BINDING` for every non-default binding, `--window`, `--title`; sound off sets
  `SDL_AUDIODRIVER=dummy`). The bindings reach the `bhpc-input` mapper (`Bindings`): touch, pan, zoom, pinch, back,
  fullscreen, hide game buttons. "Use a game controller" off adds `--no-controller`; under "On-screen controls", "Show the game's on-screen D-pad" (off by default on PC) off adds `--hide-dpad` (the D-pad neither draws nor takes clicks; the controller's walking finger still reaches it); "Move the controller cursor tile by tile" (gamepad section, off by default) on adds `--pad-tile-cursor` (`pad_tile_cursor` in launcher.toml); "Run game threads in parallel" (Window & graphics, on by default) off adds `--serial-guest`; the controller layout is fixed and
  shown read-only (`bhpc-input`'s `pad`). In the in-window view the launcher itself handles the fullscreen binding (it owns the window).
- **Window size** is also the launcher window's size: the window opens at it and picking a size resizes it at once
  (`window_resize`: the game stage gets the size, the window adds the 84 px of bars, its 1100x760 minimum and the
  screen may keep it bigger or smaller). A size the user drags the window to (300 ms after the last resize, not
  maximized or fullscreen) becomes the configured size when the configured one does not explain it, and the selector
  shows it as "Custom (W × H)". "Game zoom" (`zoom`: phone, close, tablet) becomes `--zoom` (see `docs/playing.md`).
  "Game UI scale" (`ui_scale`, 80–130 % in 5 % steps, default 100 %) fine-tunes the zoom and becomes `--ui-scale F`
  when not 100 % (the game's points are the zoom's divided by it; limits at the edges in `docs/playing.md`); a value
  outside the range in an older launcher.toml (the slider once went to 200 % and did nothing) loads as the nearest end.
  The setup's "Ready" summary lists both ("Zoom: Phone · UI 100 %").
- **Mute in background** is shown disabled ("not available yet"); **Game sound** off starts the game with
  `SDL_AUDIODRIVER=dummy`.
- **Controls**: seven actions (the backend has one "touch" action for tap and drag, not two).
- **Import**: "Keep both" is not offered (skip or replace per file); progress is a busy bar, not a percentage; results
  list what was written grouped by folder, not by world name.
- **Window chrome**: frameless (custom bar, drag region, native resize) on Windows and Linux; on macOS the native
  traffic lights are kept (overlay title bar). The Linux button order setting (`gtk-decoration-layout`) is not read;
  Windows 11 Snap layouts on the maximize button are not wired.
- **Languages**: English, Turkish, Russian and Kazakh (Cyrillic; the Russian and Kazakh texts await a native
  speaker's review). The first start follows the system language (`navigator.languages`) until the preferences are
  saved. The game runner gets `--lang` for its on-screen messages (its 5x7 font has the Turkish, Russian and Kazakh
  letters) and a translated window title; the game itself stays English.
- **Update check** is UI only: the backend answers "not available" and the interface hides it
  (`updates_enabled: false`); the full flow (available, downloading, installing, ready, playing, error) is built and
  exercised against the mock. "Restart now" just closes the window.
- **Splash**: a separate small window, never part of the main window (both variants: yellow setup splash on the very
  first launch, dark launcher splash on later starts, plus the slow and error states with retry, open folder and
  quit). See "Splash window" below.
- **Display detection** shows the monitor size and scale; the refresh rate is not available through Tauri.

## Splash window

On start only a frameless, transparent, non-resizable 600x380 window (the design's splash card, centred, not in the
taskbar) is shown; the `main` window is created hidden (`tauri.conf.json`, so the Wayland/GTK title-bar warning fix
holds) and runs the boot work (app info, boot, display info, APK recheck). The splash route is `/splash`
(`src/routes/splash`, content `screens/Splash.svelte`) and has its own capability file
(`capabilities/splash.json`, event listening only; its buttons are app commands).

- The main window pushes its boot state (`loading`/`slow`/`error`, first run, version, language) with `splash_set`;
  the splash renders it (`splash-state` event, `splash_get` for what was set before it opened).
- When the boot is done the main window calls `main_ready`: Rust waits for the minimum splash time, shows and focuses
  `main`, and closes the splash. On a boot error the main window stays hidden; the splash shows the error and
  Retry emits `splash-retry` to the main window, Quit exits. Closing the splash before that also quits.
- **`BHPC_SPLASH_HOLD_MS`**: minimum splash time in milliseconds (default 0), read in Rust. For testing the splash:
  `BHPC_SPLASH_HOLD_MS=5000 blockheads-pc`.
- macOS: the transparent window needs the private API, so there the splash is a plain undecorated window with square
  corners (`square` in the splash page). Not tested (no Mac runner).
- If the splash window cannot be created the main window is shown directly.
