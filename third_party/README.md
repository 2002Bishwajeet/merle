# Patched copies

Published crates that Merle builds from a changed copy, because the fix can't wait for a release. `[patch.crates-io]` in `Cargo.toml` puts them in place. `rustfmt.toml` keeps `cargo fmt` out of them, so a diff against the published crate shows only our change.

## gpui-pre-linux 0.3.16

**Let go of the GPU when the last window closes** (#737).

Why: the published crate keeps the GPU context the windows share until the program ends. A Merle in the tray then holds the graphics driver's code, heap and video memory for a window it doesn't have. The Windows crate already lets go (`detach_gpu`).

- `src/linux/wayland/client.rs`, `src/linux/x11/client.rs`: `drop_window` drops the context with the last window; the next window's renderer makes a new one. `open_window` keeps the hint about the compositor's GPU, which it gave to the first window only, so the new context picks the same GPU.
- `src/linux/wayland/window.rs`, `src/linux/x11/window.rs`, `src/linux/x11/clipboard.rs`: `// guard:` comments only, which mark published lint exceptions for our gate.

## gpui-pre-wgpu 0.3.16

**Start OpenGL only when no Vulkan GPU can draw to the window** (#736).

Why: the published crate starts Vulkan and OpenGL together and draws with one. Starting OpenGL loads a second graphics driver, which costs 14 MB or more of memory. We try Vulkan alone, then both with a new surface when Vulkan has no adapter that can draw to the window or only a software one.

- `src/adapter_choice.rs` (new): the attempts, the order of the adapters (moved out of `wgpu_context.rs`) and the tests.
- `src/wgpu_context.rs`: `for_window` makes the instance, the surface and the context for each attempt.
- `src/wgpu_renderer.rs`: `new` and `recover` call `for_window`.
- `src/shared_context.rs` (new): `release_unused_context`, which gpui-pre-linux calls (#737), and its tests.
- `src/gpui_wgpu.rs`: the new modules. `// guard:` comments mark published lint exceptions for our gate.
- `Cargo.toml`: test targets for `adapter_choice.rs` and `shared_context.rs`. The crate's own unit tests are off: they need fonts it doesn't ship.

## Moving to a new engine version

A GPUI Kit upgrade that needs another version leaves the patch unused, and the gate fails (`scripts/harness/patches.sh`). The two copies take the same version, and gpui-pre-linux's change needs gpui-pre-wgpu's. For each `<crate>`:

1. Check whether the new release makes the change unnecessary. If so, delete the copy and its `[patch.crates-io]` line.
2. Unpack the old and the new version's `.crate` files from crates.io into `old/` and `new/`, and save our change: `diff -ruN old/<crate>-<version> third_party/<crate> > ours.patch`. Both paths need two parts, for the `-p2` below.
3. Replace the copy with the new version as published, and commit it alone.
4. Run `patch -p2 -d third_party/<crate> < ours.patch`, fix what doesn't apply, and commit. Every changed file keeps its "Modified by Merle" line.
5. Run `cargo update <crate>` and `cargo nextest run -p <crate>`, and update this file and `THIRD_PARTY_NOTICES.md`.
