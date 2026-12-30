# Patched copies

Published crates that Merle builds from a changed copy, because the fix can't wait for a release. `[patch.crates-io]` in `Cargo.toml` puts them in place. `rustfmt.toml` keeps `cargo fmt` out of them, so a diff against the published crate shows only our change.

## gpui-pre-wgpu 0.3.16

**Start OpenGL only when no Vulkan GPU can draw to the window** (#736).

Why: the published crate starts Vulkan and OpenGL together and draws with one. Starting OpenGL loads a second graphics driver, which costs 14 MB or more of memory. We try Vulkan alone, then both with a new surface when Vulkan has no adapter that can draw to the window or only a software one.

- `src/adapter_choice.rs` (new): the attempts, the order of the adapters (moved out of `wgpu_context.rs`) and the tests.
- `src/wgpu_context.rs`: `for_window` makes the instance, the surface and the context for each attempt.
- `src/wgpu_renderer.rs`: `new` and `recover` call `for_window`.
- `src/shared_context.rs` (new): `release_unused_context`, which gpui-pre-linux calls (#737), and its tests.
- `src/gpui_wgpu.rs`: the new modules. `// guard:` comments mark published lint exceptions for our gate.
- `Cargo.toml`: test targets for `adapter_choice.rs` and `shared_context.rs`. The crate's own unit tests are off: they need fonts it doesn't ship.

**Start only the driver of the card the display draws on** (#915).

Why: the Vulkan loader loads every installed driver, and they stay for as long as a window is open. On a computer with an AMD and an NVIDIA card that was 71 MB for a card Merle doesn't draw with. The display server names its card, so we hand that card's driver to the loader ourselves (`VK_LUNARG_direct_driver_loading`), which then looks for no other. When that driver can't draw to the window, the attempts above follow with every driver. An older loader, a computer whose driver files we don't find and one whose card we don't know go straight to those. So does a user who set one of the variables that choose a driver or a card (`USER_CHOICES`).

No environment variable is set: the card is only known once other threads run, and programs Merle starts would inherit it.

- `src/card_driver.rs` (new): finds the installed drivers where the loader does, makes an instance with one of them, and the tests.
- `src/adapter_choice.rs`: which drivers belong to the card, and an attempt for each before the others.
- `src/wgpu_context.rs`: `for_window` makes the attempts.
- `src/wgpu_renderer.rs`: `create_surface` passes the display handle, which an instance made this way doesn't have.
- `Cargo.toml`: `ash`, `libloading` and `serde_json`, which the app already has, and a test target for `card_driver.rs`.

**Give the memory of large textures back** (#717).

Why: textures share blocks of memory, and the published crate's setting lets those grow to 64 MB. A block stays until the last texture in it goes, so the prints of the first launch left 12 MB behind for as long as Merle ran. With blocks of 4 MB, the smallest wgpu takes, a larger texture gets memory of its own, which goes back to the system with it.

- `src/wgpu_context.rs`: `MEMORY_BLOCK`, in the memory hints of the device. `scripts/ui/memory.sh` checks it.

**Let go of what a minimised window draws with** (#843).

Why: a window that nobody sees keeps its buffers, its depth texture and the images on the GPU until it closes. We drop them on request and make them again for the next frame. The device and the pipelines stay, as making those is slow.

- `src/wgpu_renderer.rs`: `release_graphics`, `is_released` and `resume`, which gpui-pre-linux calls. A new surface keeps the old one's transparency: the published `recover` can take an opaque one for transparent, which compiles every pipeline again.

## gpui-pre-apple 0.3.16

**Let go of the graphics buffers when a window closes** (#743).

Why: the buffers that carry a frame's data to the GPU, 2 MB or more each, are in a pool that lives as long as the app. The published crate keeps them after the last window closed, so a Merle in the menu bar holds on to them. We drop them, also those a frame still uses at that moment, and the next window makes new ones.

- `src/buffer_pool.rs` (new): the pool (moved out of `metal_renderer.rs`), what closing a window does to it, and the tests.
- `src/metal_renderer.rs`: `destroy`, which a closing window calls, tells the pool. Each buffer knows whether it may come back.
- `src/gpui_apple.rs`: the new module.
- `build.rs`, `vendor/gpui/src/platform.rs` and `window.rs`: `// guard:` comments only, as above.
- `Cargo.toml`: a test target for `buffer_pool.rs`. The rest of the crate is empty on Linux, where our tests run; the macOS job builds it.

**Let go of what a minimised window draws with** (#843).

Why: as in gpui-pre-wgpu. The layer keeps the picture it shows, so a restored window doesn't flash; making the layer's drawing size 1 by 1 drops its other buffers, which nothing else we tried did.

- `src/hidden.rs` (new): `release_hidden_graphics`, which Merle calls, for the windows in the Dock.
- `src/metal_renderer.rs`: the layer and the depth texture, which the next frame restores, the buffer pool and the atlas.
- `src/gpui_apple.rs`: the new module.

## gpui-pre-d3d11 0.3.16

**Let go of what a minimised window draws with** (#843).

Why: as in gpui-pre-wgpu.

- `src/hidden.rs` (new): `release_hidden_graphics`, which Merle calls, and the renderer the published crate's users see, wrapped so that the function reaches it.
- `src/directx_renderer.rs`: `release_if_minimised` drops the swap chain, its targets and the atlas, and has the driver give up its caches (`IDXGIDevice3::Trim`). The next frame makes them again, and a resize without them only keeps the size.
- `src/gpui_d3d11.rs`: the new module.
- `build.rs`: a `// guard:` comment, as above.
- `src/directx_atlas.rs`, `Cargo.toml`: the crate's own unit tests are cut out and off, as in gpui-pre-linux.

## gpui-pre-linux 0.3.16

**Let go of the GPU when the last window closes** (#737).

Why: the published crate keeps the GPU context the windows share until the program ends. A Merle in the tray then holds the graphics driver's code, heap and video memory for a window it doesn't have. The Windows crate already lets go (`detach_gpu`).

- `src/linux/wayland/client.rs`, `src/linux/x11/client.rs`: `drop_window` drops the context with the last window; the next window's renderer makes a new one. `open_window` keeps the hint about the compositor's GPU, which it gave to the first window only, so the new context picks the same GPU.

**Let a resting window's refresh loop rest, under X11** (#814).

Why: the published crate runs a timer at the display's refresh rate for as long as a window shows, so a Merle with nothing to draw woke 62 times a second. The loop now keeps that rate only for 1.1 seconds after something asks for a frame: GPUI, through the `frame_waker` it already uses on macOS and the web, or input. Then it looks 4 times a second, which also bounds the delay of anything that asks without saying so. Wayland draws on demand as published.

- `src/linux/x11/frame_demand.rs` (new): when the next tick is due, and the tests.
- `src/linux/x11/client.rs`: the timer asks for the next tick, and a ping restarts a resting loop.
- `src/linux/x11/window.rs`: `frame_waker`, and input counts as demand.
- `src/linux/x11.rs`: the new module. `// guard:` comments mark published lint exceptions for our gate.
- `Cargo.toml`: a test target for `frame_demand.rs`. The crate's own unit tests are off.
- Every file with published unit tests: they are cut out. They would not run, and our gate takes them for new tests of ours.

`scripts/ui/memory.sh` checks the wake-ups at rest.

**Let go of what a minimised window draws with** (#843).

Why: as in gpui-pre-wgpu, whose functions this calls.

- `src/linux/hidden.rs` (new): `release_hidden_graphics`, which Merle calls, for every window the display server says is hidden.
- `src/linux/wayland/window.rs`, `src/linux/x11/window.rs`: the release, no frames until the window is shown, and a new surface before the first one.
- `src/linux.rs`, `src/gpui_linux.rs`: the new module.

**Let Merle change the programs that open links and files** (#848).

Why: Merle runs without transparent huge pages (#787), and the programs it starts inherit that. Setting them back takes a change between fork and exec. Starting `xdg-open` from the app instead lost the xdg-activation token, which only GPUI can ask for, so on Wayland the browser could stay behind Merle.

- `src/linux/launch.rs` (new): `before_launch`, which Merle calls, and `run_open_commands`, moved from `platform.rs` to apply it, with a test.
- `src/linux/platform.rs`: `open_with_system` applies it, and waits for `xdg-open` without holding a background thread, which some desktops keep until the viewer is closed.
- `src/linux.rs`, `src/gpui_linux.rs`: the new module.
- `Cargo.toml`: a test target for `launch.rs`.

The programs the desktop portal starts, GPUI's last resort, aren't Merle's to change.

**Give the HTML that text was copied with** (#210).

Why: a message being written keeps the formatting of what is pasted, and the published crate reads only plain text from other programs. When a program offers `text/html` beside its text, the string's metadata is now `text/html,` and that HTML. Merle asks macOS and Windows for it itself.

- `src/linux/copied_html.rs` (new): text with its HTML, and the test.
- `src/linux/wayland/clipboard.rs`, `src/linux/x11/clipboard.rs`: ask for it with the text.
- `src/linux.rs`: the new module.
- `Cargo.toml`: a test target for `copied_html.rs`.

## Moving to a new engine version

A GPUI Kit upgrade that needs another version leaves a patch unused, and the gate fails (`scripts/harness/patches.sh`). The copies take the same version, and gpui-pre-linux's changes need gpui-pre-wgpu's. Then, for each `<crate>`:

1. Check whether the new release makes the change unnecessary. If so, delete the copy and its `[patch.crates-io]` line.
2. Unpack the old and the new version's `.crate` files from crates.io into `old/` and `new/`, and save our change: `diff -ruN old/<crate>-<version> third_party/<crate> > ours.patch`. Both paths need two parts, for the `-p2` below.
3. Replace the copy with the new version as published, and commit it alone.
4. Run `patch -p2 -d third_party/<crate> < ours.patch`, fix what doesn't apply, and commit. Every changed file keeps its "Modified by Merle" line.
5. Run `cargo update <crate>` and `cargo nextest run -p <crate>`, and update this file and `THIRD_PARTY_NOTICES.md`.
