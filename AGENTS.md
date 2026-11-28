# video-effects-relay

A PipeWire virtual camera with background effects (blur or a solid colour),
using a matting model on the Intel NPU and compositing on the GPU. One Cargo
package, two binaries, Linux only.

## Layout

- `src/lib.rs`: the D-Bus protocol shared by the daemon and its clients
  (bus name, setting types, client proxy). Library crate `video_effects_relay`.
- `src/main.rs`: the daemon (binary `video-effects-relay`). Its modules live
  in `src/` and are declared from `main.rs` only. Don't also declare them in
  `lib.rs`, or they would be compiled twice.
  - `relay.rs`: PipeWire camera input, virtual camera output, capture on demand
  - `worker.rs`, `scheduler.rs`: pipeline and model threads, frames in flight
  - `processor.rs`: CPU/GPU backends behind one stage API, MJPG decode
  - `gpu.rs`, `pipeline.wgsl`: the wgpu compute pipeline;
    `pipeline.rs`: the CPU reference implementation of the same stages
  - `model.rs`: matting models on OpenVINO (RVM, MediaPipe selfie)
  - `dbus.rs`: the daemon's D-Bus interface; `profile.rs`: the GPU profiler
  - `config.rs`: the config file (settings fixed while the daemon runs)
  - `v4l2.rs`: writing frames to a v4l2loopback device, for applications
    that open `/dev/video*` directly; hand-written V4L2 ioctls
- `src/bin/video-effects-relay-gui/`: settings and preview window (gpui).
- `examples/grab_frame.rs`: streams frames from the virtual camera, used by
  the profiling script.
- `tools/`: model conversion scripts (used by `flake.nix`) and profiling
  tools (`profile_gpu.sh`, `gpu_profile_report.py`, `gpu_clients.py`).

## Building and testing

- Work inside the flake's devshell (`nix develop`, or direnv). It provides the
  native libraries and sets `VIDEO_EFFECTS_RELAY_MODEL` and
  `VIDEO_EFFECTS_RELAY_SELFIE_MODEL`. Builds outside it fail in `-sys` crates
  (fontconfig, OpenVINO, PipeWire).
- `cargo build --all-targets`, `cargo clippy --all-targets`, `cargo test`.
  Tests marked `#[ignore]` need real hardware or models and are run by hand.
- Link errors from OpenVINO usually mean a stale `target/`: run `cargo clean`.
- The code is not rustfmt-formatted. Don't run `cargo fmt` over the tree;
  match the surrounding style.

## Nix package and `cargoHash`

`flake.nix` builds the package with `rustPlatform.buildRustPackage`, whose
`cargoHash` covers the vendored dependencies, including the copy of
`Cargo.lock`. Any change to `Cargo.lock` changes the hash. That includes
adding, removing or updating a dependency, and renaming the package or
changing its version. Source-only changes don't.

To check whether it is out of date, compare the lock files:

```sh
diff -q Cargo.lock "$(nix build --no-link --print-out-paths .#default.cargoDeps)/Cargo.lock"
```

`nix build .#default.cargoDeps` succeeding proves nothing on its own: the
vendored dependencies are a fixed-output derivation, so Nix reuses any
existing output with the stated hash, old `Cargo.lock` and all, and the full
build later fails comparing it with the source's.

To update it:
1. Set `cargoHash = "";` in `flake.nix`.
2. Run `nix build --no-link .#default.cargoDeps`. It fails and prints
   `got: sha256-...`.
3. Put that value in `cargoHash`, and run the `diff` above to confirm the
   lock files now match.

The flake builds from the git tree, so new files must be `git add`ed before
Nix can see them.

Only run the full `nix build .#default` if you have a specific reason to
think a change breaks the Nix build, such as new native dependencies, build
scripts, or changes to `flake.nix` itself. It rebuilds every dependency from
scratch and takes a long time. The lock-file check above is enough for
dependency changes.
