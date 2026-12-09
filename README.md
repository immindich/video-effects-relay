This project is a very experimental daemon, written in Rust, which
takes frames from a PipeWire camera node, applies effects to the
frames, and presents the output as a virtual camera, independent of
any specific videoconferencing application. It also supports sending
its output to the V4L2 loopback device, meaning that it works with
applications like Zoom and Chromium/Electron, which do not use
PipeWire.

At the moment, this is mainly designed to support my hardware
configuration, which is a laptop with an Intel NPU. Right now the only
effect available is blurring the background, which is accomplished by
running a matting model on the NPU with OpenVINO. All other stages of
the pipeline are run on the GPU.

## Usage

The project produces two binaries: `video-effects-relay`, which runs
as a daemon, and `video-effects-relay-gui`, which can control the
daemon via D-Bus.

## Configuration

The configuration file `~/.config/video-effects-relay/config.toml`
currently only supports turning on V4L2 loopback support, which is off
by default.

    [v4l2-loopback]
    enabled = true
