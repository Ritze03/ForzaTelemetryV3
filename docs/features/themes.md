# HTML themes: the engine spike (I1)

Status 2026-12-01. **This page documents a spike, not a feature.** It answers one question for
the planned "HTML overlay renderer" (people supply HTML/JS themes that draw the HUD): *can
Chromium render a transparent page offscreen on Linux and hand the pixels to the overlay
surface the app already has, fast enough, from a separate helper process?* Nothing here is
user-visible; the only entry point is a developer switch.

**Verdict: the proof holds, with caveats** (runtime size and delivery; the numbers below).

An independent check repeated the proof and the measurements (columns "QC" below) and found
problems in the first version of the spike; they are fixed and described where they belong:
the profile directory and single-instance behaviour ("Profile directory"), torn frames and helper
death ("Process-level behaviour"), the shared-memory file creation ("Architecture as built"),
and several wrong statements in this page (corrected in place).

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
| `FORZA_WEB_FLAGS` | Comma-separated extra Chromium switches (`disable-gpu,foo=bar`), added after the helper's fixed ones. |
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
drops a torn frame (seen once in 8,000 frames at 4K by the spike, once in 2,400 by QC, once in
about 4,500 frames after the fixes). A torn frame is **never drawn**: `WebLayer::draw` retries
the upload once at once (a torn read means the helper has published a newer frame meanwhile),
and if that is torn too it returns without drawing, so the caller neither swaps nor requests a
frame callback (the frame-pacing rule of `overlay.md`, "Frame pacing (D17)": a callback is
requested only for a frame that is committed). The layer stays dirty and the helper's next
wake-up presents a good frame. The texture holding the torn upload is also not drawn until a good
frame replaced it (`tex_torn`). `torn` in the stats line counts these reads.
*Seqlock orderings* (the standard rules, each named in a comment in `proto.rs`): the writer
stores `seq` odd, then `fence(Release)` (no data store may become visible before the odd value;
a Release store alone would not guarantee that), then the data, then stores `seq` even with
`Release` (all data is visible before the even value); the reader loads `seq` with `Acquire`
before the data and re-reads it after a `fence(Acquire)`. The first version used a `fetch_add`
for the odd store, which has no such barrier on weakly ordered CPUs (x86 hides it). The pixel
copy itself is a plain memcpy racing with the writer, the usual seqlock caveat: the bytes are
only uploaded after the check, never interpreted.
*Why two slots + seqlock, not a lock:* the copy takes 0.6 ms (1080p) to 2.3 ms (4K); a mutex would
make the overlay thread wait on Chromium's UI thread. *Why a name in /dev/shm:* the helper opens it
by path (no fd inheritance through Chromium's process launcher) and **unlinks the name once both
sides have mapped it**, so a crash of either side leaves nothing behind. The app also unlinks on
drop and when the helper's pipe closes (a helper that died before mapping, e.g. missing runtime).
The app creates the file with `create_new` (`O_EXCL`) + `O_NOFOLLOW` and mode `0600`, because
the name is predictable and `/dev/shm` is a world-writable sticky directory: it never opens a
file or symlink somebody else put there. If the name exists (a leftover of an app with the same
pid that was SIGKILLed before the helper unlinked it) the app removes it once and retries.
*Why not `memfd`:* it would be nicer (no name at all) but the helper would have to inherit the
fd through Chromium's process launcher; the path is less code. *Untested:* a small `/dev/shm`
(containers, Flatpak): the mapping is 2 x 132 MB sparse, so a `/dev/shm` smaller than that may
fail on the first large frame (SIGBUS on a full tmpfs), not at creation.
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
buffer fix) is unchanged and used. The sampler uniform is set once when the program is built, not
per frame. `GlParts::draw` leaves BLEND enabled (`ONE, ONE_MINUS_SRC_ALPHA`), the viewport,
transparent clear colour and the disabled scissor / depth / cull state changed; it does **not**
restore them (the egui painter sets its own before it draws, and a restore needs a state query
per frame). A later phase that draws egui's minimap over or under this quad in the same frame
must set what it needs first; this is stated at the function.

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
| Track `rgba(0,0,0,.6)` over magenta | (500, 490) | (102, 0, 102) | (102, 0, 102) |
| Two screenshots 1 s apart | | differ | differ, bounding box (251,376)-(716,510) = counter and bar only |

The half-transparent block is the premultiplied-alpha check: treated as straight alpha it would
read (128, 64, 128); the right path gives grey. `swaymsg -t get_tree` shows only the backdrop window
and the app's own window: Chromium opens no window (windowless rendering), and nothing was ever
started against the real desktop (`DISPLAY` unset, a separate `XDG_RUNTIME_DIR` for the headless
compositor, app data redirected through `XDG_*_HOME`).

**Independent check (QC), same machine, backdrop `#2060c0`:** the whole screenshot was compared
with an image computed from the test page's CSS (animated counter and track boxes masked): **0
pixels off by more than 3 levels at 1920x1080 and at 3840x2160**, and the one-pixel ring around
the masked boxes is exactly the backdrop. A page with a 1 px border at the viewport edge showed
the page is exactly the output size (nothing cropped or scaled). **Live output mode changes**
1920x1080, 2560x1440, 1280x720, 3840x2160, 1920x1080 (in that order, `swaymsg output ... mode`
while the app ran) recovered every time, with a correct first frame about 0.1 s after the change;
this replaces the earlier "only the plumbing was tested" for resize.
**After the fixes of this page** the proof was run again: 1920x1080 and 3840x2160, default flags
and `disable-gpu`, all four PASS with the QC comparison (0 pixels off, two screenshots differ).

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

**QC's independent numbers** (paint to presented, microseconds, same page, same helper). QC ran
**while a game was running on the machine**, inside a 6-CPU slice, so these are the harder
conditions and sit above the spike's idle-desktop numbers:

| Size, flags | Spike median | QC median | QC p95 | QC max |
|---|---:|---:|---:|---:|
| 1080p, default | 1307 | **1648** | | |
| 1080p, `disable-gpu` | 1133 | **1422** | | |
| 4K, default | 4642 | **5659** | 7760 | 40375 |
| 4K, `disable-gpu` | 4294 | **4735** | | |

| QC, game running | 1080p default | 1080p `disable-gpu` | 4K default | 4K `disable-gpu` |
|---|---:|---:|---:|---:|
| Helper-tree CPU (% of one core) | 22.0 | 12.6 | 46.4 | 22.2 |
| Overlay thread CPU (% of one core) | 4.3 | | 15.1 | |

Static page: 0.1 % CPU. First frame presented with the files warm: 0.19 s at 1080p, 0.25 s at
4K. After the fixes of this page the spike's own setup gave (idle desktop): 1080p default 1433 µs
median, `disable-gpu` 1125 µs; 4K default 4985 µs, `disable-gpu` 4147 to 4154 µs; overlay thread
11.5 to 12.5 % at 4K `disable-gpu`; first frame 0.24 to 0.54 s from helper start (the window of
the first 600 frames only; one run each, not a re-measurement).

**Timing caveats.** `total` excludes Chromium's own time before it calls the paint callback
(layout, raster, compositing) and the compositor's presentation after the swap: it is the cost
of our transport, not photon latency. The p95 in these tables is the mean of per-window p95s
(each window = 600 frames), not a p95 over all frames. Headless sway almost never delays a frame
callback, so `cbwait` stays near zero here; on a real 60 Hz monitor the frame callback can hold
a frame for up to one refresh (16.7 ms) on top of these numbers.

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
With `disable-gpu` a GPU process **still runs** (thread `VizCompositorTh`, forked from the zygote,
so its command line reads `--type=zygote`); it does the software compositing and uses about 1.5
to 2 % of a core. The flag removes the use of the real GPU, not the process. (The first version
of this table wrote "none" for it; the totals were measured over the whole tree and are right.)

| Size, flags | browser | GPU process | renderer | **total** | PSS memory (sum) |
|---|---:|---:|---:|---:|---:|
| 1080p, default (GPU compositing) | 5.9 | 8.6 | 4.7 | **19.2 %** | 378 MB |
| 1080p, `disable-gpu` | 4.4 | about 1.5 to 2 (software compositing, `--type=zygote`) | 5.1 | **11.4 %** | 349 MB |
| 4K, default | 17.8 | 16.9 | 4.8 | **39.4 %** | 478 MB |
| 4K, `disable-gpu` | 13.3 | about 1.5 to 2 (as above) | 5.9 | **21.4 %** | 400 MB |
| static page, either size | | | | 0.0 % | 330 MB |

The browser and renderer columns of the `disable-gpu` rows are the spike's measured values; the
GPU-process share is inside the totals and was not split out in the table.

The app's overlay thread (own CPU clock): about **3.5 % at 1080p and 13 % at 4K** of one core (the
upload call is a memcpy in the driver).

Other flag sets, helper alone, 20 s (percent of one core, total of the tree):

| Flags | 1080p | 4K | Note |
|---|---:|---:|---|
| none | 20.2 | 41.8 | GPU compositing; on_paint then needs a GPU-to-CPU readback of every frame |
| `disable-gpu` | 10.6 | 17.7 | software compositing; the GPU process still runs (1.5 to 2 %) but does not use the real GPU |
| `disable-gpu,disable-software-rasterizer` | 10.8 | 17.4 | same as above |
| `disable-gpu-compositing` | 10.1 | 22.4 | GPU process stays (1.6 to 2 %), compositing in software |
| `ozone-platform=headless` | 22.2 | 41.1 | no effect (offscreen mode never uses the ozone window) |
| `ozone-platform=wayland` | 18.9 | 41.1 | no effect |
| `use-angle=swiftshader,enable-unsafe-swiftshader` | **206.7** | **396.5** | CPU emulation of the GPU: unusable |

**Flags and settings the helper ends up with, and why**

- `Settings.windowless_rendering_enabled = 1`, `WindowInfo.windowless_rendering_enabled = 1`:
  offscreen mode, no window. *Why:* the whole point.
- `Settings.no_sandbox = 1` (`--no-sandbox` reaches the children): **an open decision, see
  "Sandbox" below.** The spike runs without the sandbox because it was the least work, not
  because it is safe.
- `Settings.background_color = 0` and `BrowserSettings.background_color = 0` (alpha 0): transparent
  until and unless the page paints a background. The page must also have a transparent
  `html`/`body`. Transparency worked first time with these two.
- `BrowserSettings.windowless_frame_rate = 60`: caps `on_paint` at 60 per second.
- `resources_dir_path`, `locales_dir_path`: set from `--forza-runtime`, so the runtime can sit
  anywhere.
- `Settings.root_cache_path` and `Settings.cache_path`: both the helper's own profile folder
  (`--forza-profile`), see "Profile directory and single-instance behaviour".
- Command line (`FIXED_SWITCHES` in `main.rs`, every helper process, then the user's
  `FORZA_WEB_FLAGS`): `--noerrdialogs`, `--enable-logging=stderr`, `--no-first-run`,
  `--no-default-browser-check`, `--disable-extensions`, `--disable-background-networking`,
  `--disable-component-update`, `--disable-sync`. Nothing GPU related by default. What each does
  is listed in the profile section.
- `RenderHandler.view_rect` returns the surface size, device scale 1; `screen_info` is left to
  CEF. `on_accelerated_paint` is not used (see below).
- **Recommended for the real feature: `--disable-gpu`.** On this machine it halves the helper's
  CPU (19 to 11 %, 39 to 21 %) *and* stops the helper using the real GPU, which is what the
  user wants while a game runs on the same GPU. It does **not** remove the GPU process: that
  process still runs (thread `VizCompositorTh`, forked from the zygote, command line
  `--type=zygote`) and does the software compositing for about 1.5 to 2 % of a core. The price: pages that need WebGL or heavy canvas
  would fall back to software GL, which `use-angle=swiftshader` shows to be very expensive. It is
  an option (`FORZA_WEB_FLAGS=disable-gpu`), not the default of the spike, because the numbers
  above were first taken without it.
- The accelerated path (`on_accelerated_paint`, dmabuf shared textures) was **not tried**: the
  software path costs 4.3 to 4.6 ms at 4K, well inside the budget.

### Start-up and memory

- Helper start to first frame presented: **0.17 to 0.23 s** (page cache warm; QC: 0.19 s at
  1080p, 0.25 s at 4K). The spike measured **3.07 s** once, the very first time after the runtime
  was written (cold 1.4 GB `libcef.so`). **QC could not reproduce that**: after dropping the
  files from the page cache with `posix_fadvise` it measured 0.47 to 0.52 s, but `posix_fadvise`
  is not a true cold start (the disk's own cache, dentries and the kernel's readahead state
  stay), so the real first-run cost is somewhere between the two and not known. With a stripped
  `libcef.so` (285 MB) it should be far shorter than the unstripped case.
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

## Profile directory and single-instance behaviour

**What went wrong in the first version** (found by QC). `Settings` set neither `root_cache_path`
nor `cache_path`, and CEF warned: "Please customize CefSettings.root_cache_path ... unintended
process singleton behavior". Observed consequences:

- Every helper used CEF's default profile, `$XDG_CONFIG_HOME/cef_user_data` and
  `$XDG_CACHE_HOME/cef_user_data`, shared by all instances and left behind (about 13 MB: Safe
  Browsing, component caches, `First Run`, `Local State`, `chrome_debug.log`).
- A **second helper started while one was running** printed `Opening in existing browser
  session.` and then failed with `forza-web: CEF initialize failed`; the **first** helper then
  opened a real Chromium window, `chromium-browser 'New Tab - Chromium'` (seen in
  `swaymsg -t get_tree`): the second instance had handed its command line to the first. On a
  real desktop that is a browser window over the user's game.
- After both apps were SIGTERMed, 10 helper processes were still alive 60 s later.
- The helper created an empty `extensions` folder **next to its own binary**, which also needs a
  writable install folder.

**What the helper does now.**

- **Every helper has its own profile folder**, passed in by the app as `--forza-profile=DIR` and
  used for both `root_cache_path` and `cache_path` (a `cache_path` equal to `root_cache_path`
  puts the default profile in that folder). The app picks
  `<app data folder>/web-profile/<app pid>-<n>` (`n` counts helpers started by this process;
  the app data folder is `config::app_data_dir()`, `~/.local/share/ForzaTelemetryV3`, which
  respects `XDG_DATA_HOME` and `FORZA_DATA_DIR`). *Why not `/tmp` or `/dev/shm`:* both are RAM
  (tmpfs); the profile is a few MB but there is no reason to spend RAM on it. *Why per helper,
  not one shared folder:* Chromium's profile lock (`SingletonLock`) lives in the folder, so two
  helpers sharing one is exactly the double-start failure above; distinct folders make the two
  instances independent, and nothing is left in `cef_user_data` any more.
- **The folder is removed when the helper ends:** the helper removes it itself on a clean exit
  (only a folder directly inside a directory named `web-profile`, so a stray argument cannot cost
  files), the app removes it when it drops the web layer or sees the helper gone, and **at every
  spawn the app removes the `web-profile/<pid>-*` folders whose pid is no longer alive**
  (`kill(pid, 0)`), because a SIGKILLed app and helper cannot clean up. A pid that was reused by
  an unrelated process keeps its stale folder until that process ends (disk space only).
- **`on_already_running_app_relaunch` returns true** ("handled, do nothing") and `--no-first-run`
  is set, so even if a second process ever did find a locked profile, no window opens. Belt and
  braces: with distinct profiles the path should never be taken.
- **`--disable-extensions`** makes the empty `extensions` folder next to the binary go away.
  What creates it is most likely Chromium's external-extensions directory (`<exe dir>/extensions`),
  which Chromium creates when it resolves the path at extension-system start-up; that is from
  memory of Chromium's source, not verified. What was verified is the effect: with the switch the
  folder is not created (removed, run, absent), without it it appears next to the helper binary
  (`target/release/extensions`, not next to the runtime folder).
  *Why it is fine to switch extensions off:* nothing in an overlay theme uses them.
- Background work switched off, each by a one-word switch: `--disable-background-networking`
  (Chromium's switch for background requests such as component, Safe Browsing and
  optimisation-guide fetches), `--disable-component-update` (no component updater),
  `--disable-sync`, `--no-default-browser-check`. A theme's own network access is a later phase (off by default
  there); no request blocking is built now. Safe Browsing and the optimisation-guide model
  folders are still created in the profile but stay empty (0 KB).

**Weight of the profile folder, running** (after the fixes, one helper, 8 s): **2.4 MB**, 155
files (`Default` 2.2 MB: the GPU/Dawn caches and a few databases, `GPUPersistentCache` 100 KB,
`segmentation_platform` 96 KB); 2.3 MB with `disable-gpu`. It is gone after the run. Nothing is
written to `XDG_CONFIG_HOME` or `XDG_CACHE_HOME` by the helper (checked with both redirected:
no `cef_user_data`, no `chrome_debug.log`). The switches were set together; only
`--disable-extensions` was isolated.

**Alloy runtime.** CEF 158's header (`cef_types_runtime.h`) says windowless rendering **always
uses Alloy style**; the helper's browser is already Alloy style, and the Chrome-style window
UI is never created. The switch that used to select the old runtime at start-up
(`--disable-chrome-runtime`) is accepted in 158 without any message in the log but **changes
nothing**: the profile had the same size (2400 KiB, 155 files) with and without it, so the
profile content is not decided by the browser style. There is no flag-level way to shrink the profile
further this way; it is not used.

**Double start, result** (headless sway, `XDG_*_HOME` redirected, two apps with
`FORZA_OVERLAY_WEBTEST=1` at once on the same output): both helpers start, both log frames
(first frame 0.41 to 0.60 s), the screenshot shows the page, `swaymsg -t get_tree` lists only
the two apps' own (hidden) windows and the backdrop **before and after**, no Chromium window.
SIGTERM to both apps: all 20 processes (2 apps, 2 helpers, their CEF children) gone after 0.5 s,
no forza file in `/dev/shm`, `web-profile/` empty. SIGKILL to both apps: same, 0.5 s. SIGKILL to
the apps and all their helper processes: the two profile folders stay, and the next app start
logs and removes both.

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
  **Decided by the user after the spike: (c).** See "Runtime delivery decision" below.
- Hence also: the runtime download must be **version-locked** to the helper (a mismatch fails at
  start), and updating the `cef` crate means a new runtime download for everybody.

### Runtime delivery decision (made by the user after the spike)

**The runtime download is the official CEF archive, stripped on the user's machine after it is
downloaded. The project hosts no repack.** *Why:* the official archive is 340 MB and unpacks to
1.6 GB only because `libcef.so` carries debug info; stripped, the files the helper needs are
about 310 MB. Not hosting a repack means no place to host and no re-upload per CEF update: the
archive comes from the CEF build server the `cef` crate already uses.

*What stripping needs at run time (a finding for the phase that builds the download; nothing was
built here):* `strip --strip-unneeded` from binutils is what the spike used (1,493,531,824 to
284,933,280 bytes). On this machine `strip` is `/usr/bin/strip` from the `binutils` package, but
a normal user install does **not** guarantee it: binutils comes with a developer toolchain
(`build-essential`, `base-devel`), not with a desktop. So the app cannot assume it. Options:
(1) use `strip` when found and otherwise fall back to (2) or (3); (2) strip in-process with a
Rust ELF library (the `object` crate has a read/modify/write ELF API, `object::build::elf`;
**not tried**, and `libcef.so` is 1.4 GB, so the memory use of an in-memory rewrite has to be
checked); (3) skip stripping and keep the 1.4 GB file (then the download costs 1.6 GB of disk,
and the cold start reads a bigger file). Deleting the files the helper does not need (the
"Not needed" list above) is plain file removal and works with any of them. A truncated archive
or a failed strip must leave the previous working runtime in place (strip into a new folder,
then rename it over).

### System libraries (not part of the runtime download)

`libcef.so` links dynamically against system libraries that the CEF archive does **not**
contain. `readelf -d libcef.so | grep NEEDED` on the stripped file (CEF 158.0.6) prints 32
entries; five of them are the C library itself (`libdl.so.2`, `libpthread.so.0`, `libm.so.6`,
`libc.so.6`, `ld-linux-x86-64.so.2`) and are always there. The other 27, exactly:

```
libglib-2.0.so.0     libgobject-2.0.so.0  libgio-2.0.so.0      libnspr4.so
libnss3.so           libnssutil3.so       libsmime3.so         libatk-1.0.so.0
libatk-bridge-2.0.so.0  libatspi.so.0     libdbus-1.so.3       libcups.so.2
libX11.so.6          libXcomposite.so.1   libXdamage.so.1      libXext.so.6
libXfixes.so.3       libXrandr.so.2       libgbm.so.1          libexpat.so.1
libxcb.so.1          libxkbcommon.so.0    libcairo.so.2        libpango-1.0.so.0
libudev.so.1         libasound.so.2       libgcc_s.so.1
```

The helper binary itself needs only `libcef.so` and `libgcc_s.so.1` beyond libc. If one is
missing the dynamic loader stops the helper with exit status 127 ("error while loading shared
libraries"), **even in offscreen mode**: no window is ever opened, but the libraries are
linked anyway. Neither the runtime download nor the app brings them. A minimal Wayland-only
install may lack `libcups`, `libnss3` (with `libnssutil3`, `libsmime3`, `libnspr4`),
`libatk-bridge-2.0` (with `libatspi`) and the X11 libraries (`libX11`, `libXcomposite`,
`libXdamage`, `libXext`, `libXfixes`, `libXrandr`, `libxcb`). **The real feature must check for
them before it starts the helper** (read `libcef.so`'s `NEEDED` list, or `dlopen` each name)
**and tell the user which ones are missing**, with
the package name for the distribution, instead of letting the helper die with a loader message
in a log. Verified here only that all of them resolve on this machine
(Arch based, full desktop); the "may lack" list is an expectation, not a test.

### Sandbox (open decision, not tested)

The helper runs with `no_sandbox = 1`. The first version of this page justified that with "the
page is a theme file from the user's own disk". That is not honest: **themes are third-party
HTML and JavaScript** that people download and share, and a theme may later be allowed network
access (off by default, a later phase). With the sandbox off, a bug in Chromium's renderer that
a page can trigger means **code running as the user**, with the user's files and session.
Enabling the sandbox is **not decided**: it is for the user to choose before themes ship.

What enabling it would need, from the CEF documentation and headers, **researched, not
tested**: remove `no_sandbox` (and the `--no-sandbox` switch it implies) and have one of the
two Linux mechanisms: (a) **unprivileged user namespaces**, which Chromium uses when the kernel
allows them (many distributions do, some restrict them, e.g. Ubuntu 23.10+ by AppArmor policy,
and containers and Flatpak need their own arrangements); or (b) the **setuid-root
`chrome-sandbox`** binary next to the helper (mode 4755, owner root), which needs root once
and cannot be created by an app that runs as the user. The distribution contains
`chrome-sandbox` (it is in `CEF_BINARY_FILES` of the CMake files, 32 KB), but the minimal file
set the spike keeps leaves it out. The CEF header only says `no_sandbox` disables the sandbox
for sub-processes and points at `cef_sandbox_win.h` for Windows; the Linux requirements above
are Chromium's documented ones, taken from reading, not from a run: unverified. To check in that phase: that the renderer still works with the sandbox on while
reading the theme folder and (when allowed) the network, and what the sandbox does to the GPU
process. If neither mechanism is available at run time the feature would have to refuse to
start, or the user would have to accept the unsandboxed mode knowingly.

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
| Helper present, runtime missing | the loader's own line plus `overlay: webtest: helper pipe closed (exit status: 127); no frame was ever shown, the surface stays empty`; app keeps running, shm file removed. (With the helper's `RUNPATH` finding `libcef.so` but no resources the helper aborts instead: `signal: 5 (SIGTRAP)`.) |
| Helper killed with SIGKILL | after the fix: `overlay: webtest: helper pipe closed (signal: 9 (SIGKILL)); the surface is cleared (transparent) from now on`; the app reaps the helper (no zombie: `ps --ppid <app>` is empty), keeps running, and the surface goes transparent (screenshot: one colour, the backdrop's). All Chromium child processes exit by themselves within seconds |
| App killed with SIGKILL | the helper sees EOF on stdin and exits, with its children, in about 0.5 s; nothing left in `/dev/shm`; its profile folder is removed by the helper (the app could not) |
| App SIGTERM | same (the overlay thread's drop does not run, the helper cleans itself up) |
| Helper and app both SIGKILLed | the profile folder `web-profile/<pid>-<n>` stays; the **next app start removes it** (log line `removing the profile folder ... of the dead process N`) |

*Helper death, as first built (QC finding):* `helper_gone()` called `try_wait` right at the pipe's
EOF, which races with the exit: the log said "(still running)" and a SIGKILLed helper stayed a
zombie until the overlay dropped, and the line claimed the last frame stays on screen even when
there never was one. Now, after EOF, the app waits at most 0.5 s for the exit status (5 ms
polls, so the overlay thread is never stalled for long), kills and waits for a helper that
closed its pipe but lives on, and logs the real status. Once the helper is gone `WebLayer::draw`
clears the surface instead of drawing the frozen last frame (a few lines, so it was done now;
the real feature still has to decide about restarting the helper or falling back to the HUD).

## Known gaps (spike scope)

- **Hide / show: not tested live.** `OverlayCmd::Hide` destroys the surface; the helper keeps
  painting and waking the overlay meanwhile (it draws nothing: `maybe_render` finds no surface).
  The dev switch cannot trigger Hide or Show headlessly (they come from the HUD's visibility
  logic, which the web test bypasses), so this is read from the code, not run. The real feature
  must tell the helper (`was_hidden(true)` or pause) and stop its frames while the HUD is hidden.
  A show re-creates the surface and re-uploads the existing texture, which lives in the context.
- **Helper death.** Fixed in this version: the app reaps the helper (no zombie, no "(still
  running)"), logs its real exit status and clears the surface instead of freezing on the last
  frame (see "Process-level behaviour"). Still open for the real feature: restart the helper or
  fall back to the built-in HUD, and a restart limit.
- **No input**: the surface is click-through, the helper gets no mouse or keys. Data in
  (telemetry to the page) is not built: that is the next phase's protocol.
- **Resize**: `size W H` on stdin makes the helper resize (`was_resized`); frames of the old size
  are dropped until the new size arrives. QC tested live mode changes (see "Proof"): every
  change recovered with a correct first frame about 0.1 s later.
- **X11 backend and Windows**: not wired. **Read from the code, not run:** the switch's check
  (`dev_test_requested()`, `src/overlay/mod.rs`) is true on every Linux backend, and
  `spawn_dev_test` starts whichever backend `FORZA_OVERLAY_BACKEND` (or the automatic choice)
  picks. The web layer lives only in `wayland.rs`, so on the X11 backend the real HUD is
  suppressed and the **static test pattern** is shown (as for `FORZA_OVERLAY_TEST=1`), no helper
  is started and no `FORZA_WEB_*` variable is read. (It is not "does nothing".) `web.rs` and the
  helper's start-up are POSIX (`/dev/shm`, `libc::dup2`); the Windows port needs a named file
  mapping behind `proto::Shm` and a pipe or event for the wake-up. The `proto.rs` layout is
  portable as is.
- **Multi-output**: a second helper at the same time **works**: two apps with the switch, each
  with its own helper and profile folder, both show their page and neither opens a window (see
  "Profile directory"; this needed the profile fix). What is not built is several helpers inside
  one app, one per overlay surface: the overlay thread owns one `WebLayer`. The profile folder
  naming (`<app pid>-<n>`) already allows more than one per app.
- **Scale factor / 10-bit outputs**: scale 1 only, like the HUD (`ponytail` in `wayland.rs`).
- **VRR (280 Hz) pacing**: the web path inherits the HUD's rule (a frame per helper frame, 60 per
  second, never per monitor refresh); not tested on a VRR output here (headless sway has none).
- **Real GPU contention under a running game: not measured.** QC's numbers were taken with a game
  running on the machine, but only CPU use and our own latency were recorded, not the game's
  frame times or the GPU time the default configuration takes from it. The default
  configuration's GPU process used 8.6 to 16.9 % of a core (idle desktop); `disable-gpu` stops
  the helper using the real GPU (the GPU process itself stays, software compositing, 1.5 to 2 %).
- **Anti-aliased edges not examined.** The pixel checks cover hard-edged rectangles and
  half-transparent areas (0 pixels off by more than 3 levels). Text and curves with anti-aliased
  edges (a possible premultiplication fringe over a bright backdrop) were not compared.
- **Small `/dev/shm`** (containers, Flatpak): untested; the mapping is 2 x 132 MB sparse.
- Frames are copied in full; CEF's dirty rects and its accelerated (dmabuf) paint are unused.
- `proto::Shm::pixels` hands out a slice of memory the helper may rewrite; torn frames are
  detected after the fact by `still_valid` and never drawn (see "Shared memory"), which is the
  usual seqlock trade (the bytes are never interpreted, only uploaded).
- The first start after a cold disk cache took 3 s once and 0.5 s in QC's cache-dropped test; the
  real feature should show progress and not block the overlay on it.
- **Open decisions and checks for the real feature**, described above: the sandbox
  (`no_sandbox`), the system-library check before the helper starts, stripping `libcef.so` on the
  user's machine, and `FORZA_WEB_FLAGS=disable-gpu` as a default.
