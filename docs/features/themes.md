# HTML themes: the engine spike (I1)

Status 2026-12-01. **This page documents a spike, not a feature.** It answers one question for
the planned "HTML overlay renderer" (people supply HTML/JS themes that draw the HUD): *can
Chromium render a transparent page offscreen on Linux and hand the pixels to the overlay
surface the app already has, fast enough, from a separate helper process?* Nothing here is
user-visible; the only entry point is a developer switch.

**Verdict: the proof holds, with caveats** (runtime size and delivery; the numbers below).

## What was built

| Piece | Where | What it does |
|---|---|---|
| `forza-web` | `crates/forza-web/` | Helper program. CEF (Chromium Embedded Framework, the `cef` crate 158 = Chromium 158) in windowless (offscreen) mode renders a page with a transparent background and publishes every finished frame into shared memory. |
| Wire format | `crates/forza-web/src/proto.rs` | The shared-memory layout and the seqlock. Dependency-free; the app includes the same file by `#[path]`, so the two sides cannot drift and the app needs no `cef` dependency. |
| Test page | `crates/forza-web/src/testpage.html` | Built into the helper. Transparent body, a solid `#00ff88` block, a half-transparent green block, an rAF frame counter and a moving bar. |
| Overlay side | `src/overlay/web.rs` + hooks in `src/overlay/wayland.rs`, `mod.rs` | Starts the helper, polls its wake-up pipe in the overlay's calloop, uploads the newest frame into a GL texture and draws one full-surface quad on the existing layer-shell surface instead of the HUD. |

The main crate does **not** depend on `cef`. `cargo build` / `cargo test` at the repo root build
only the app (`default-members = ["."]` in the root `Cargo.toml`) and need no Chromium on the
machine. The workspace has two members: the app and `crates/forza-web`.

Why a workspace with `default-members`: `forza-web` needs the whole CEF distribution at build
time (see "Runtime delivery"), which nobody who only wants the app should have to download.
`install.sh` (`cargo build --release --locked`) therefore still builds just the app.

Dependencies added: **main crate** (Linux only): `libc` (monotonic clock, one `read`) and
`memmap2` (the shared mapping); both were already in the dependency tree (sctk, wayland-backend),
so nothing new is compiled. `memmap2` over raw `mmap`: less unsafe code. **forza-web**: `cef`
(pinned `=158.0.0`, `default-features = false`), `memmap2`, `libc`.

## Build and run

```sh
# once: the helper (needs the CEF distribution; see "Runtime delivery"). Release: the numbers
# below were measured with it.
export CEF_PATH=$HOME/tmp/forza-cef          # optional; without it the build downloads into target/
cargo build --release -p forza-web           # needs cmake, ninja, a C++ compiler, network (first time)

# the app, as usual (no Chromium involved)
cargo build

# the dev switch (Wayland / layer-shell backend only)
FORZA_OVERLAY_WEBTEST=1 [FORZA_OVERLAY_OUTPUT=DP-1] cargo run
```

With the switch set, the app does not start the real HUD (same rule as `FORZA_OVERLAY_TEST`,
`overlay::dev_test_requested`). The helper is started at the overlay's first `configure`, because
only then is the surface size known.

Environment variables read by the overlay thread (all developer switches):

| Variable | Meaning |
|---|---|
| `FORZA_OVERLAY_WEBTEST=1` | Draw the helper's frames instead of the HUD. |
| `FORZA_WEB_BIN` | Path of the helper. Default: `forza-web` next to the app executable, then `../release/forza-web` (a dev checkout). |
| `FORZA_WEB_RUNTIME` | Folder with the CEF runtime files. Default: the helper's own folder. The app puts it on the helper's `LD_LIBRARY_PATH` and passes it as `--forza-runtime`. |
| `FORZA_WEB_FLAGS` | Comma-separated extra Chromium switches (`disable-gpu,foo=bar`). |
| `FORZA_WEB_URL` | Load this URL instead of the built-in test page. |
| `FORZA_OVERLAY_WEBTEST_FINISH=1` | `glFinish` after the upload and after the draw, to see their true GPU cost (changes pipelining; off for the latency numbers). |

While running, the overlay logs one line per 600 frames:
`overlay: webtest: 600 frames (skipped N, torn N) us min/med/p95/max: total .. | copy .. | pipe .. | cbwait .. | upload .. | draw .. | swap .. , overlay thread cpu X%`
(`skipped` and `torn` are cumulative since start).

## Architecture as built

```
 app process                                          forza-web (browser process) + CEF children
 ------------                                         ------------------------------------------
 overlay thread (calloop)                              CEF UI thread: on_paint(BGRA, premultiplied)
   |  spawn at first configure ------------------->      |  copy into the slot that is not "latest"
   |  stdin  "size W H" / EOF = quit ------------->      |  publish (seqlock), then write 1 byte to stdout
   |<- stdout pipe: 1 byte per frame (calloop Generic, level-triggered)
   |  read newest slot from /dev/shm file  <======== shared memory (mmap, 2 slots, sparse, 8K capacity)
   |  glTexSubImage2D(full frame) -> quad -> swap
```

**Shared memory** (`proto.rs`): a file `/dev/shm/forza-web-<app pid>` of 4096 (header) + 2 slots of
(64 + 7680x4320x4) bytes, sparse, so only touched pages cost memory (about 2 x 33 MB at 4K). The
helper always fills the slot that is not `latest`, bumps the slot's `seq` to odd before and even
after, then publishes `latest` and a frame counter. The reader checks `seq` after its upload and
drops a torn frame (seen once in 8,000 frames at 4K, the very first one).
*Why two slots + seqlock, not a lock:* the copy takes 0.6 ms (1080p) to 2.3 ms (4K); a mutex would
make the overlay thread wait on Chromium's UI thread. *Why a name in /dev/shm:* the helper opens it
by path (no fd inheritance through Chromium's process launcher) and **unlinks the name once both
sides have mapped it**, so a crash of either side leaves nothing behind. The app also unlinks on
drop and when the helper's pipe closes (a helper that died before mapping, e.g. missing runtime).
*Windows later:* the transport sits behind `proto::Shm` (`init` / `publish` / `latest` / `pixels` /
`still_valid`); only the creation and mapping in `web.rs` and the helper's `main` are POSIX.

**Wake-up:** the helper's stdout (a pipe). One byte per published frame; the helper writes it
non-blocking, so a slow app never stalls Chromium. The app polls the read end as a calloop
`Generic` source, so the overlay thread sleeps in the event loop it already has and each helper
frame wakes it directly, exactly like the listener's ping does for the HUD (no extra thread). The
helper keeps a private copy of its original stdout and points fd 1 at stderr, so Chromium's own
logging cannot corrupt the byte stream.
*Why stdout/stdin and not an eventfd or socket:* std-only on the app side (`Command` pipes), no fd
inheritance, and EOF on stdin is the "app is gone" signal for the helper.

**Frame pacing:** CEF's `windowless_frame_rate` is 60, so frames arrive at ~60 per second (1201 per
20 s measured) and only when the page repaints. The overlay renders per helper frame, under the
existing rule "a new frame waits for the previous frame callback", swap interval 0; frames are never
scheduled at the monitor's rate. A page that does not repaint costs nothing: the static page
produces 1 to 2 frames in total and 0.0 % CPU in the whole helper tree.

**Drawing:** one RGBA8 texture the size of the surface. The helper's BGRA bytes are uploaded as
`RGBA` and swizzled in the shader (`.bgra`), so no `GL_BGRA` extension is needed (works on desktop
GL 3.3+ and GLES 3). One full-surface triangle strip from `gl_VertexID` (no buffers), blend
`ONE, ONE_MINUS_SRC_ALPHA` over a cleared transparent buffer (premultiplied, as Wayland expects).
The texture is freed with the context current, in `Overlay::drop`, before the painter goes
(the drop order the overlay already requires). Everything touched by `GlParts::draw` is set
explicitly, so the egui painter's leftover state does not matter. `Gl::make_current` (NVIDIA draw
buffer fix) is unchanged and used.

## Proof

Headless sway (`WLR_BACKENDS=headless`), 1920x1080 and 3840x2160, scale 1, backdrop `#ff00ff`
(a fullscreen `imv` window showing a solid image, because `swaybg` is not installed), the
app's own window moved to the scratchpad, `grim` twice one second apart. Pixels read with PIL.
Both sizes, both flag sets (default and `disable-gpu`):

| Check | Position | Expected | Read |
|---|---|---|---|
| Solid block `#00ff88` | (300, 200) | (0, 255, 136) | (0, 255, 136) |
| Transparent area = backdrop | (1500, 800) and (5, 5) | (255, 0, 255) | (255, 0, 255) exactly |
| Half-transparent `rgba(0,255,0,.5)` over magenta | (800, 200) | (128, 128, 128) +-3 | (127, 128, 127) |
| Counter box `#101820` | (110, 360) | (16, 24, 32) | (16, 24, 32) |
| Track `rgba(0,0,0,.6)` over magenta | (500, 490) | (102, 0, 102) | purple as expected (screenshot) |
| Two screenshots 1 s apart | | differ | differ, bounding box (251,376)-(716,510) = counter and bar only |

The half-transparent block is the premultiplied-alpha check: treated as straight alpha it would
read (128, 64, 128); the right path gives grey. `swaymsg -t get_tree` shows only the backdrop window
and the app's own window: Chromium opens no window (windowless rendering), and nothing was ever
started against the real desktop (`DISPLAY` unset, a separate `XDG_RUNTIME_DIR` for the headless
compositor, app data redirected through `XDG_*_HOME`).

## Measurements

Machine: Intel Core i9-10900K (20 threads; the processes ran inside a systemd slice that showed
6 CPUs), AMD Radeon RX 7900 XTX, Mesa 26.3.1, kernel 7.3.5, headless sway (sway 1.12) as the
compositor. App built **dev profile** (the time is in the driver and in CEF, the app's own code is a
slice hand-over); helper built `--release`. Chromium's GPU process used the real GPU through Mesa
EGL (`/dev/dri/renderD128`) in the default configuration. A page that repaints **every frame** at
60 fps (the worst case; real HUD themes repaint less).

### Latency: CEF paint callback to swap done (microseconds)

`total` = from the helper's `on_paint` entry (CLOCK_MONOTONIC, same clock in both processes) to
`eglSwapBuffers` returning in the overlay. 4 windows of 600 frames each (2,400 frames) per row;
min = smallest of all, med and p95 = mean over the windows, max = largest of all (the largest values
sit in the first window, while Chromium is still warming up). It ends at the swap: the compositor's
own presentation after the swap is not included, and neither is Chromium's time before it calls
`on_paint`.

| Size, flags | | min | med | p95 | max |
|---|---|---:|---:|---:|---:|
| **1080p**, default | total | 1031 | **1307** | 2506 | 15956 |
| | copy into shm | 560 | 664 | 920 | 2756 |
| | pipe wake-up | 9 | 68 | 160 | 428 |
| | wait for frame callback | 3 | 4 | 478 | 14049 |
| | texture upload (call) | 332 | 464 | 785 | 9590 |
| | draw | 3 | 4 | 5 | 28 |
| | swap | 58 | 70 | 147 | 4197 |
| **1080p**, `disable-gpu` | total | 946 | **1133** | 1803 | 13562 |
| **4K**, default | total | 4073 | **4642** | 5426 | 32525 |
| | copy into shm | 2102 | 2322 | 2711 | 16507 |
| | pipe wake-up | 9 | 242 | 424 | 937 |
| | wait for frame callback | 3 | 3 | 4 | 7881 |
| | texture upload (call) | 1825 | 2027 | 2414 | 12896 |
| | draw | 3 | 4 | 5 | 24 |
| | swap | 52 | 65 | 135 | 3929 |
| **4K**, `disable-gpu` | total | 3712 | **4294** | 5644 | 20060 |
| | copy into shm | 1735 | 2042 | 2715 | 10910 |
| | texture upload (call) | 1828 | 2120 | 2794 | 10690 |

The splits: *copy* is the helper's memcpy of the whole frame into shared memory (dirty rects are
ignored); *pipe* is helper-copy-done to the overlay's wake-up; *cbwait* is wake-up to the start of
the draw (this is where waiting for the previous frame callback would show; it almost never
does); *upload* is the `glTexSubImage2D` call of the full frame (this is the number asked for:
**0.46 ms at 1080p, 2.0 ms at 4K**, 33 MB per frame, a driver-side copy); *draw* is the quad;
*swap* is `eglSwapBuffers`.

With `FORZA_OVERLAY_WEBTEST_FINISH=1` (a `glFinish` after the upload and after the draw) at 4K:
upload 4.7 ms (min 4.4, p95 5.5) and draw 0.19 ms: the real GPU-side cost of moving 33 MB into the
texture is about 4.7 ms, hidden behind the swap in normal operation. Total with the finishes:
7.9 ms median. So even a frame that changes fully every time fits 4K at 60 fps with a wide margin
(budget 16.7 ms; 4.3 to 4.6 ms used).

Using CEF's dirty rectangles would cut the copy and the upload for partial updates; **not built**
(only worth it if a real theme at 4K shows it in a profile).

### CPU of the helper (all its processes summed), 40 s, 60 fps, page repaints every frame

Percent of one core. The processes of the helper tree are the browser (forza-web itself), the GPU
process, the renderer (Chromium's spare renderer is idle) and idle zygote/utility processes.

| Size, flags | browser | GPU process | renderer | **total** | PSS memory (sum) |
|---|---:|---:|---:|---:|---:|
| 1080p, default (GPU compositing) | 5.9 | 8.6 | 4.7 | **19.2 %** | 378 MB |
| 1080p, `disable-gpu` | 4.4 | none | 5.1 | **11.4 %** | 349 MB |
| 4K, default | 17.8 | 16.9 | 4.8 | **39.4 %** | 478 MB |
| 4K, `disable-gpu` | 13.3 | none | 5.9 | **21.4 %** | 400 MB |
| static page, either size | | | | 0.0 % | 330 MB |

The app's overlay thread (own CPU clock): about **3.5 % at 1080p and 13 % at 4K** of one core (the
upload call is a memcpy in the driver).

Other flag sets, helper alone, 20 s (percent of one core, total of the tree):

| Flags | 1080p | 4K | Note |
|---|---:|---:|---|
| none | 20.2 | 41.8 | GPU compositing; on_paint then needs a GPU-to-CPU readback of every frame |
| `disable-gpu` | 10.6 | 17.7 | software compositing, no GPU process at all |
| `disable-gpu,disable-software-rasterizer` | 10.8 | 17.4 | same as above |
| `disable-gpu-compositing` | 10.1 | 22.4 | GPU process stays (1.6 to 2 %), compositing in software |
| `ozone-platform=headless` | 22.2 | 41.1 | no effect (offscreen mode never uses the ozone window) |
| `ozone-platform=wayland` | 18.9 | 41.1 | no effect |
| `use-angle=swiftshader,enable-unsafe-swiftshader` | **206.7** | **396.5** | CPU emulation of the GPU: unusable |

**Flags and settings the helper ends up with, and why**

- `Settings.windowless_rendering_enabled = 1`, `WindowInfo.windowless_rendering_enabled = 1`:
  offscreen mode, no window. *Why:* the whole point.
- `Settings.no_sandbox = 1` (`--no-sandbox` reaches the children): the Linux sandbox needs a
  setuid `chrome-sandbox` or user namespaces. *Why acceptable here:* the page is a theme file
  from the user's own disk, not the open web. Dropping it is a hardening step for the real
  feature (and `chrome-sandbox` would have to be in the runtime download).
- `Settings.background_color = 0` and `BrowserSettings.background_color = 0` (alpha 0): transparent
  until and unless the page paints a background. The page must also have a transparent
  `html`/`body`. Transparency worked first time with these two.
- `BrowserSettings.windowless_frame_rate = 60`: caps `on_paint` at 60 per second.
- `resources_dir_path`, `locales_dir_path`: set from `--forza-runtime`, so the runtime can sit
  anywhere.
- Command line: `--noerrdialogs`, `--enable-logging=stderr`. Nothing GPU related by default.
- `RenderHandler.view_rect` returns the surface size, device scale 1; `screen_info` is left to
  CEF. `on_accelerated_paint` is not used (see below).
- **Recommended for the real feature: `--disable-gpu`.** On this machine it halves the helper's
  CPU (19 to 11 %, 39 to 21 %) *and* removes the helper's GPU process, which is what the user
  wants while a game runs on the same GPU. The price: pages that need WebGL or heavy canvas
  would fall back to software GL, which `use-angle=swiftshader` shows to be very expensive. It is
  an option (`FORZA_WEB_FLAGS=disable-gpu`), not the default of the spike, because the numbers
  above were first taken without it.
- The accelerated path (`on_accelerated_paint`, dmabuf shared textures) was **not tried**: the
  software path costs 4.3 to 4.6 ms at 4K, well inside the budget.

### Start-up and memory

- Helper start to first frame presented: **0.17 to 0.23 s** (page cache warm), **3.07 s** the very
  first time after the runtime was written (cold 1.4 GB `libcef.so`). With a stripped
  `libcef.so` (285 MB) the cold start will be far shorter.
- Memory (PSS sum over the 8 processes, shared pages counted once): 350 to 380 MB at 1080p,
  400 to 480 MB at 4K, 330 MB for a static page.
- Without `DBUS_SESSION_BUS_ADDRESS` Chromium logs a stream of `dbus/bus.cc` errors; harmless
  (our headless environment has no session bus), a real session has one.

### Runtime size (CEF 158.0.6, Chromium 158.0.8127.89, `linux64_minimal`)

| What | Size |
|---|---:|
| Download (`cef_binary_..._linux64_minimal.tar.bz2`) | **339,902,305 bytes (324 MiB)** |
| Unpacked (`du -sh`) | **1.6 GB**, of which `libcef.so` 1,493,531,824 bytes (it ships **with debug info, not stripped**) |
| `libcef.so` after `strip --strip-unneeded` | 284,933,280 bytes (the helper works with it) |
| **Files actually needed at run time** (tested one by one) | **323,970,822 bytes (309 MiB)**: stripped `libcef.so` 285 MB, `resources.pak` 26 MB, `icudtl.dat` 11 MB, `v8_context_snapshot.bin` 0.7 MB, `chrome_100_percent.pak` 0.6 MB, `locales/en-US.pak` 0.6 MB |
| That set as `tar` + `zstd -19` | **116,074,661 bytes (111 MiB)** |

Tested subsets (helper alone, runtime in a folder away from the helper binary):

- **Needed:** `libcef.so`, `icudtl.dat`, `resources.pak`, `v8_context_snapshot.bin` (without it:
  `FATAL ... Error loading V8 startup snapshot file`), a `locales/<locale>.pak` (without any: the
  helper dies), `chrome_100_percent.pak` (without it it still runs, with error lines).
- **Not needed:** `chrome_200_percent.pak`, `chrome-sandbox` (we run `--no-sandbox`),
  `libvk_swiftshader.so` + `vk_swiftshader_icd.json` + `libvulkan.so.1` (16.5 MB; they are the
  software-GPU fallback, only used when there is no usable GPU or with `use-angle=swiftshader`;
  a machine without a GPU driver would need them), the other 219 locales (51 MB), `CREDITS.html`,
  `include/`, `libcef_dll/`, `cmake/` (build-time only).

## Runtime delivery (D9) and the helper process (D22)

### What the `cef` crate's build does (tested)

`cef` 158 depends on `cef-dll-sys`, whose `build.rs`:

1. Resolves a CEF directory: `FLATPAK` / `NIX_CEF_BINARY` special cases, else `CEF_PATH` (a
   folder; the distribution is looked for in `$CEF_PATH/158.0.6/cef_linux_x86_64`, **and downloaded
   there if missing**), else its own `OUT_DIR`.
2. **Downloads** the *minimal* distribution from `https://cef-builds.spotifycdn.com` (340 MB) and
   extracts it (1.6 GB). With no `CEF_PATH` it lands in
   `target/<profile>/build/cef-dll-sys-<hash>/out/`, **per profile** (debug and release each get
   their own copy). Tested in a fresh target dir: build 3 min 58 s including the download.
3. **Compiles `libcef_dll_wrapper`** from the distribution's sources with cmake + ninja + a C++
   compiler (all three must be installed).
4. **Links `libcef.so` as a normal shared library** (`-lcef`; `NEEDED libcef.so` in the binary), so
   the file must exist at *link* time.
5. **Copies the runtime files next to the output binary** (`target/<profile>/libcef.so`, `*.pak`,
   `icudtl.dat`, `locales/`, `chrome-sandbox`, swiftshader files; 1.6 GB again).

At run time the binary has `NEEDED libcef.so` and **no rpath**: started from `target/release` it
fails with `error while loading shared libraries: libcef.so: cannot open shared object file`
unless `LD_LIBRARY_PATH` includes that folder (the cef-rs README says to export it). `crates/forza-web/build.rs`
adds `-Wl,-rpath,$ORIGIN`, so a helper with the runtime beside it starts on its own.

### Can `forza-web` be built once and find the runtime in an arbitrary folder? Yes (tested)

Built once; the binary alone in `~/tmp/forza-d9/bin-only/`, the runtime (the 309 MiB set above, with
the stripped `libcef.so`) in `~/tmp/forza-d9/min3/`, nothing else on the machine. The app starts the
helper with `LD_LIBRARY_PATH=<runtime folder>` and `--forza-runtime=<runtime folder>` (which sets
CEF's `resources_dir_path` and `locales_dir_path`); frames flow and the pixel check passes. The
same helper with no `LD_LIBRARY_PATH` and no rpath hit fails to start (127, as above). CEF's
sub-processes (renderer, GPU, zygote) are the helper executable started again, so they inherit the
environment and find the runtime the same way.

What does **not** go away: the helper must be *linked* against a CEF of exactly the version it
runs with (the crate checks the API hash and pins `158.0.6`), so building the helper needs the full
distribution once, and a runtime download must be the matching version.

### Verdict on D9

> **D9** The Chromium runtime is downloaded the first time a theme is switched on, into the app data
> folder, with a progress display.

- **Holds for the runtime**, for a prebuilt helper: the helper is a normal binary that can live
  anywhere; the app points it at `<app data>/cef/<version>/` through `LD_LIBRARY_PATH` and the two
  path settings. The app itself stays small for everyone who never uses themes, as intended.
- **Does not hold as written for a source build.** Whoever runs `cargo build -p forza-web` has to
  have the distribution at build time (download 340 MB, 1.6 GB on disk per profile, cmake + ninja +
  g++), and the build also puts a second copy beside the binary. `cargo build` / `cargo run` of the
  app alone stays free of all that. A source user who wants themes therefore needs one extra
  documented step (`cargo build --release -p forza-web`, ideally with a shared `CEF_PATH` so the
  download happens once), and the first-use download in the app can then reuse that folder.
- **The download is bigger than it needs to be.** The official archive is 340 MB (324 MiB) and
  contains a 1.4 GB `libcef.so` with debug info. The run-time set stripped and repacked is **111 MiB**
  (tar.zstd) / 309 MiB unpacked. Options: (a) accept 324 MiB / 1.6 GB (then delete everything the
  helper does not need after unpacking: 309 MiB stay); (b) host a repack of the stripped minimal
  set for the pinned CEF version (needs a place to host it and a checksum in the app); (c) strip
  after download (needs `strip`, not guaranteed on a user's machine; or a Rust ELF stripper).
  Needs the user's decision; the plan's "app stays small" holds either way.
- Hence also: the runtime download must be **version-locked** to the helper (a mismatch fails at
  start), and updating the `cef` crate means a new runtime download for everybody.

### Verdict on D22 (helper process + shared memory): workable, with margin

- The cost of the process boundary is small: copy into shm 0.66 ms (1080p) / 2.3 ms (4K), wake-up
  0.07 to 0.24 ms (median), whole paint-to-swap 1.1 to 1.3 ms at 1080p and 4.3 to 4.6 ms at 4K.
  An in-process Chromium would save the copy, not more.
- The app builds, starts and runs without Chromium; a crashed helper does not take the overlay
  down (below).
- **Process-level behaviour, tested** (`FORZA_OVERLAY_WEBTEST=1`, each in headless sway):

| Case | Result |
|---|---|
| Helper binary missing | one line `overlay: webtest: not started: FORZA_WEB_BIN=... does not exist`; the app keeps running; the HUD test pattern shows instead |
| Helper present, runtime missing | the loader's own line plus `overlay: webtest: helper pipe closed (exit status: 127); the last frame stays on screen`; app keeps running, shm file removed |
| Helper killed with SIGKILL | `helper pipe closed`; app keeps running; all Chromium child processes exit by themselves within seconds (their IPC pipe closes) |
| App killed with SIGKILL | the helper sees EOF on stdin and exits, with its children; nothing left in `/dev/shm` |
| App SIGTERM | same (the overlay thread's drop does not run, the helper cleans itself up) |

## Known gaps (spike scope)

- **Hide / show.** `OverlayCmd::Hide` destroys the surface; the helper keeps painting and waking
  the overlay meanwhile (it draws nothing: `maybe_render` finds no surface). The real feature must
  tell the helper (`was_hidden(true)` or pause) and stop its frames while the HUD is hidden. A
  show re-creates the surface and re-uploads the existing texture, which lives in the context.
- **A dead helper leaves the last frame on screen** (as built). The real feature should drop the
  layer (and fall back to the built-in HUD) and decide about restarting.
- **No input**: the surface is click-through, the helper gets no mouse or keys. Data in
  (telemetry to the page) is not built: that is the next phase's protocol.
- **Resize**: `size W H` on stdin makes the helper resize (`was_resized`); frames of the old size
  are dropped until the new size arrives. Only the plumbing was tested (the headless outputs
  were configured before the app started), not live mode changes.
- **X11 backend and Windows**: not wired. The switch only acts on the layer-shell backend; with
  `FORZA_OVERLAY_BACKEND=x11` it does nothing. `web.rs` and the helper's start-up are POSIX
  (`/dev/shm`, `libc::dup2`); the Windows port needs a named file mapping behind `proto::Shm` and
  a pipe or event for the wake-up. The `proto.rs` layout is portable as is.
- **Multi-output**: one helper per overlay surface would be needed; the spike has one.
- **Scale factor / 10-bit outputs**: scale 1 only, like the HUD (`ponytail` in `wayland.rs`).
- **VRR (280 Hz) pacing**: the web path inherits the HUD's rule (a frame per helper frame, 60 per
  second, never per monitor refresh); not tested on a VRR output here (headless sway has none).
- **Real GPU while a game runs** was not measured (no game here): the numbers above are an idle
  desktop. The GPU process of the default configuration used 8.6 to 16.9 % of a core and some GPU
  time; `disable-gpu` removes both.
- Frames are copied in full; CEF's dirty rects and its accelerated (dmabuf) paint are unused.
- `proto::Shm::pixels` hands out a slice of memory the helper may rewrite; torn frames are detected
  after the fact by `still_valid`, which is the usual seqlock trade (the bytes are never
  interpreted, only uploaded).
- The first start after a cold disk cache took 3 s; the real feature should show progress and not
  block the overlay on it.
