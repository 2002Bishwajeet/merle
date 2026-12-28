# Patched copies

Published crates that Merle builds from a changed copy, because the fix can't wait for a release. `[patch.crates-io]` in `Cargo.toml` puts them in place. `rustfmt.toml` keeps `cargo fmt` out of them, so a diff against the published crate shows only our change.

## gpui-pre-wgpu 0.3.16

**Start OpenGL only when no Vulkan GPU can draw to the window** (#736).

Why: the published crate starts Vulkan and OpenGL together and draws with one. Starting OpenGL loads a second graphics driver, which costs 14 MB or more of memory. We try Vulkan alone, then both with a new surface when Vulkan has no adapter that can draw to the window or only a software one.

- `src/adapter_choice.rs` (new): the attempts, the order of the adapters (moved out of `wgpu_context.rs`) and the tests.
- `src/wgpu_context.rs`: `for_window` makes the instance, the surface and the context for each attempt.
- `src/wgpu_renderer.rs`: `new` and `recover` call `for_window`.
- `src/gpui_wgpu.rs`: the new module. `// guard:` comments mark published lint exceptions for our gate.
- `Cargo.toml`: a test target for `adapter_choice.rs`. The crate's own unit tests are off: they need fonts it doesn't ship.

**Give the memory of large textures back** (#717).

Why: textures share blocks of memory, and the published crate's setting lets those grow to 64 MB. A block stays until the last texture in it goes, so the prints of the first launch left 12 MB behind for as long as Merle ran. With blocks of 4 MB, the smallest wgpu takes, a larger texture gets memory of its own, which goes back to the system with it.

- `src/wgpu_context.rs`: `MEMORY_BLOCK`, in the memory hints of the device. `scripts/ui/memory.sh` checks it.

## gpui-pre-apple 0.3.16

**Let go of the graphics buffers when a window closes** (#743).

Why: the buffers that carry a frame's data to the GPU, 2 MB or more each, are in a pool that lives as long as the app. The published crate keeps them after the last window closed, so a Merle in the menu bar holds on to them. We drop them, also those a frame still uses at that moment, and the next window makes new ones.

- `src/buffer_pool.rs` (new): the pool (moved out of `metal_renderer.rs`), what closing a window does to it, and the tests.
- `src/metal_renderer.rs`: `destroy`, which a closing window calls, tells the pool. Each buffer knows whether it may come back.
- `src/gpui_apple.rs`: the new module.
- `build.rs`, `vendor/gpui/src/platform.rs` and `window.rs`: `// guard:` comments only, as above.
- `Cargo.toml`: a test target for `buffer_pool.rs`. The rest of the crate is empty on Linux, where our tests run; the macOS job builds it.

## gpui-pre-linux 0.3.16

**Let a resting window's refresh loop rest, under X11** (#814).

Why: the published crate runs a timer at the display's refresh rate for as long as a window shows, so a Merle with nothing to draw woke 62 times a second. The loop now keeps that rate only for 1.1 seconds after something asks for a frame: GPUI, through the `frame_waker` it already uses on macOS and the web, or input. Then it looks 4 times a second, which also bounds the delay of anything that asks without saying so. Wayland draws on demand as published.

- `src/linux/x11/frame_demand.rs` (new): when the next tick is due, and the tests.
- `src/linux/x11/client.rs`: the timer asks for the next tick, and a ping restarts a resting loop.
- `src/linux/x11/window.rs`: `frame_waker`, and input counts as demand.
- `src/linux/x11.rs`: the new module. `// guard:` comments mark published lint exceptions for our gate.
- `Cargo.toml`: a test target for `frame_demand.rs`. The crate's own unit tests are off.
- Every file with published unit tests: they are cut out. They would not run, and our gate takes them for new tests of ours.

`scripts/ui/memory.sh` checks the wake-ups at rest.

## Moving to a new engine version

A GPUI Kit upgrade that needs another version leaves a patch unused, and the gate fails (`scripts/harness/patches.sh`). Then, for each copy (`gpui-pre-wgpu` here):

1. Check whether the new release makes the change unnecessary. If so, delete the copy and its `[patch.crates-io]` line.
2. Unpack the old and the new version's `.crate` files from crates.io into `old/` and `new/`, and save our change: `diff -ruN old/gpui-pre-wgpu-<version> third_party/gpui-pre-wgpu > ours.patch`. Both paths need two parts, for the `-p2` below.
3. Replace the copy with the new version as published, and commit it alone.
4. Run `patch -p2 -d third_party/gpui-pre-wgpu < ours.patch`, fix what doesn't apply, and commit. Every changed file keeps its "Modified by Merle" line.
5. Run `cargo update gpui-pre-wgpu` and `cargo nextest run -p gpui-pre-wgpu`, and update this file and `THIRD_PARTY_NOTICES.md`.
