//! Writing frames to a v4l2loopback device, for applications that open
//! `/dev/video*` directly instead of using PipeWire.
//!
//! Only the handful of V4L2 calls this needs, declared by hand from
//! `linux/videodev2.h` (x86_64 layouts, checked against the sizes encoded in
//! the ioctl numbers) and v4l2loopback's own header (0.15).
//!
//! How the loopback behaves, from its source:
//! - With `exclusive_caps=1` (which Chromium needs before it lists the
//!   device), it reports itself as a camera only while a writer is
//!   streaming. So the writer sets the format and writes a frame at once,
//!   and keeps the device open; the format can't change while it's open.
//! - It sends a private event to subscribers when a reader starts or stops
//!   streaming, including when a reader closes the device (or dies).
//! - Its `sustain_framerate` control repeats the last frame at the nominal
//!   rate, so readers keep getting frames when the writer pauses.

use std::{
    ffi::CStr,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, OwnedFd, RawFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
};

// ---- linux/videodev2.h ----

#[repr(C)]
#[derive(Clone, Copy)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

/// `struct v4l2_format`. Its union is 8-byte aligned (it holds pointers in
/// `v4l2_window`), hence the padding after `type`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    type_: u32,
    _pad: u32,
    fmt: FormatUnion,
}

#[repr(C)]
#[derive(Clone, Copy)]
union FormatUnion {
    pix: PixFormat,
    raw: [u8; 200],
    _align: [u64; 25],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Fract {
    numerator: u32,
    denominator: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct OutputParm {
    capability: u32,
    outputmode: u32,
    timeperframe: Fract,
    extendedmode: u32,
    writebuffers: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StreamParm {
    type_: u32,
    parm: StreamParmUnion,
}

#[repr(C)]
#[derive(Clone, Copy)]
union StreamParmUnion {
    output: OutputParm,
    raw: [u8; 200],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Control {
    id: u32,
    value: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EventSubscription {
    type_: u32,
    id: u32,
    flags: u32,
    reserved: [u32; 5],
}

/// `struct v4l2_event`. Its union is 8-byte aligned (`v4l2_event_ctrl` holds
/// an `__s64`).
#[repr(C)]
#[derive(Clone, Copy)]
struct Event {
    type_: u32,
    _pad: u32,
    u: [u64; 8],
    pending: u32,
    sequence: u32,
    timestamp: libc::timespec,
    id: u32,
    reserved: [u32; 8],
}

const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | nr
}
const WRITE: u32 = 1;
const READ: u32 = 2;

const VIDIOC_QUERYCAP: u32 = ioc(READ, 0, size_of::<Capability>());
const VIDIOC_S_FMT: u32 = ioc(READ | WRITE, 5, size_of::<Format>());
const VIDIOC_S_PARM: u32 = ioc(READ | WRITE, 22, size_of::<StreamParm>());
const VIDIOC_S_CTRL: u32 = ioc(READ | WRITE, 28, size_of::<Control>());
const VIDIOC_DQEVENT: u32 = ioc(READ, 89, size_of::<Event>());
const VIDIOC_SUBSCRIBE_EVENT: u32 = ioc(WRITE, 90, size_of::<EventSubscription>());

// The sizes the kernel's ioctl numbers encode, so a layout mistake above is
// a compile error rather than EINVAL (or worse) at run time.
const _: () = {
    assert!(size_of::<Capability>() == 104);
    assert!(size_of::<PixFormat>() == 48);
    assert!(size_of::<Format>() == 208);
    assert!(size_of::<StreamParm>() == 204);
    assert!(size_of::<Control>() == 8);
    assert!(size_of::<EventSubscription>() == 32);
    assert!(size_of::<Event>() == 136);
};

const BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const fn fourcc(s: &[u8; 4]) -> u32 {
    s[0] as u32 | (s[1] as u32) << 8 | (s[2] as u32) << 16 | (s[3] as u32) << 24
}
const PIX_FMT_YUYV: u32 = fourcc(b"YUYV");
const FIELD_NONE: u32 = 1;
/// What our frames are: BT.601, limited range (see `pipeline::pack_yuy2_bt601`).
const COLORSPACE_SMPTE170M: u32 = 1;
const YCBCR_ENC_601: u32 = 1;
const QUANTIZATION_LIM_RANGE: u32 = 2;
const CAP_TIMEPERFRAME: u32 = 0x1000;
const EVENT_SUB_FL_SEND_INITIAL: u32 = 1;

// ---- v4l2loopback.h / v4l2loopback.c ----

const DRIVER: &str = "v4l2 loopback";
/// Sent when the "a reader is streaming" state changes; its payload is a
/// `u32`, 0 or 1.
const EVENT_CLIENT_USAGE: u32 = 0x0800_0000 + 0x08E0_0000 + 1;
const CID_SUSTAIN_FRAMERATE: u32 = (0x0098_0900 | 0xf000) + 1;

/// The format frames are written in: YUY2, rows without padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopbackFormat {
    pub width: u32,
    pub height: u32,
    /// Frames per second.
    pub framerate: u32,
}

impl LoopbackFormat {
    /// Bytes in one frame.
    pub fn frame_size(&self) -> usize {
        self.width as usize * 2 * self.height as usize
    }
}

/// A v4l2loopback device opened as its writer.
pub struct Loopback {
    file: File,
    format: LoopbackFormat,
}

impl Loopback {
    /// The first v4l2loopback device, if there is one. Only virtual video
    /// devices are opened to check, never real cameras.
    pub fn find() -> Option<PathBuf> {
        let mut nodes: Vec<(u32, PathBuf)> = std::fs::read_dir("/sys/devices/virtual/video4linux")
            .ok()?
            .filter_map(|e| {
                let name = e.ok()?.file_name().into_string().ok()?;
                let n = name.strip_prefix("video")?.parse().ok()?;
                Some((n, PathBuf::from("/dev").join(name)))
            })
            .collect();
        nodes.sort();
        nodes.into_iter().map(|(_, path)| path).find(|path| {
            let Ok(file) = File::open(path) else { return false };
            query_driver(&file).is_ok_and(|d| d == DRIVER)
        })
    }

    /// Open `path` as the writer of frames in `format`, and write `first` (a
    /// whole frame) so the device shows up as a camera.
    pub fn open(path: &Path, format: LoopbackFormat, first: &[u8]) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)?;
        let driver = query_driver(&file)?;
        if driver != DRIVER {
            return Err(io::Error::other(format!("{} is a {driver:?} device, not v4l2loopback", path.display())));
        }

        let size = format.frame_size() as u32;
        let mut fmt = Format {
            type_: BUF_TYPE_VIDEO_OUTPUT,
            _pad: 0,
            fmt: FormatUnion { raw: [0; 200] },
        };
        fmt.fmt.pix = PixFormat {
            width: format.width,
            height: format.height,
            pixelformat: PIX_FMT_YUYV,
            field: FIELD_NONE,
            bytesperline: format.width * 2,
            sizeimage: size,
            colorspace: COLORSPACE_SMPTE170M,
            ycbcr_enc: YCBCR_ENC_601,
            quantization: QUANTIZATION_LIM_RANGE,
            ..Default::default()
        };
        ioctl(&file, VIDIOC_S_FMT, &mut fmt, "VIDIOC_S_FMT")?;
        // SAFETY: S_FMT filled in the pix variant it was given.
        let pix = unsafe { fmt.fmt.pix };
        if (pix.width, pix.height, pix.pixelformat, pix.sizeimage) != (format.width, format.height, PIX_FMT_YUYV, size) {
            return Err(io::Error::other(format!(
                "{} won't take {}x{} YUYV (it offered {}x{}, {} bytes); is a reader holding another format?",
                path.display(),
                format.width,
                format.height,
                pix.width,
                pix.height,
                pix.sizeimage
            )));
        }

        let mut parm = StreamParm { type_: BUF_TYPE_VIDEO_OUTPUT, parm: StreamParmUnion { raw: [0; 200] } };
        parm.parm.output = OutputParm {
            capability: CAP_TIMEPERFRAME,
            timeperframe: Fract { numerator: 1, denominator: format.framerate },
            ..Default::default()
        };
        ioctl(&file, VIDIOC_S_PARM, &mut parm, "VIDIOC_S_PARM")?;

        let mut sustain = Control { id: CID_SUSTAIN_FRAMERATE, value: 1 };
        if let Err(e) = ioctl(&file, VIDIOC_S_CTRL, &mut sustain, "sustain_framerate") {
            eprintln!("loopback: {e}; readers may wait for frames while the camera starts");
        }

        let mut sub = EventSubscription { type_: EVENT_CLIENT_USAGE, flags: EVENT_SUB_FL_SEND_INITIAL, ..Default::default() };
        ioctl(&file, VIDIOC_SUBSCRIBE_EVENT, &mut sub, "subscribing to reader events")?;

        let loopback = Self { file, format };
        loopback.write_frame(first)?;
        Ok(loopback)
    }

    /// A duplicate of the device's fd, to poll for reader events
    /// (`POLLPRI`) on a loop that wants to own what it watches. It shares
    /// the open file, so it gets the same events.
    pub fn event_fd(&self) -> io::Result<OwnedFd> {
        Ok(self.file.try_clone()?.into())
    }

    pub fn format(&self) -> LoopbackFormat {
        self.format
    }

    /// Hand readers a frame: YUY2 in [`format`](Self::format), rows without
    /// padding. Never blocks.
    pub fn write_frame(&self, frame: &[u8]) -> io::Result<()> {
        if frame.len() != self.format.frame_size() {
            return Err(io::Error::other(format!(
                "frame is {} bytes, not {}",
                frame.len(),
                self.format.frame_size()
            )));
        }
        // SAFETY: writes from a live slice of the stated length.
        let n = unsafe { libc::write(self.file.as_raw_fd(), frame.as_ptr().cast(), frame.len()) };
        match n {
            n if n < 0 => Err(io::Error::last_os_error()),
            n if n as usize != frame.len() => Err(io::Error::other(format!("short write ({n} of {} bytes)", frame.len()))),
            _ => Ok(()),
        }
    }

    /// Read the pending reader events: whether a reader is streaming now, or
    /// `None` if nothing changed. Call when the device's fd polls with
    /// `POLLPRI`.
    pub fn reader_streaming(&self) -> io::Result<Option<bool>> {
        let mut latest = None;
        loop {
            // SAFETY: Event is plain data, valid when zeroed.
            let mut event: Event = unsafe { std::mem::zeroed() };
            match ioctl(&self.file, VIDIOC_DQEVENT, &mut event, "VIDIOC_DQEVENT") {
                Ok(()) => {
                    if event.type_ == EVENT_CLIENT_USAGE {
                        latest = Some(event.u[0] as u32 != 0);
                    }
                }
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(latest),
                Err(e) => return Err(e),
            }
        }
    }
}

impl AsRawFd for Loopback {
    fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

/// A YUY2 frame of `format` that is black (BT.601 limited range).
pub fn black_frame(format: LoopbackFormat) -> Vec<u8> {
    [16u8, 128].repeat(format.frame_size() / 2)
}

fn query_driver(file: &File) -> io::Result<String> {
    // SAFETY: Capability is plain data, valid when zeroed.
    let mut cap: Capability = unsafe { std::mem::zeroed() };
    ioctl(file, VIDIOC_QUERYCAP, &mut cap, "VIDIOC_QUERYCAP")?;
    Ok(CStr::from_bytes_until_nul(&cap.driver)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default())
}

/// Run the V4L2 ioctl `request` on `file` with `arg`, retrying on EINTR.
fn ioctl<T>(file: &File, request: u32, arg: &mut T, what: &str) -> io::Result<()> {
    loop {
        // SAFETY: every request here is declared with the size of its T.
        let r = unsafe { libc::ioctl(file.as_raw_fd(), request as _, arg as *mut T) };
        if r >= 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(if e.raw_os_error() == Some(libc::ENOENT) { e } else { io::Error::new(e.kind(), format!("{what}: {e}")) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request numbers `linux/videodev2.h` defines.
    #[test]
    fn ioctl_numbers_match_the_kernel() {
        assert_eq!(VIDIOC_QUERYCAP, 0x8068_5600);
        assert_eq!(VIDIOC_S_FMT, 0xc0d0_5605);
        assert_eq!(VIDIOC_S_PARM, 0xc0cc_5616);
        assert_eq!(VIDIOC_S_CTRL, 0xc008_561c);
        assert_eq!(VIDIOC_DQEVENT, 0x8088_5659);
        assert_eq!(VIDIOC_SUBSCRIBE_EVENT, 0x4020_565a);
        assert_eq!(PIX_FMT_YUYV, 0x5659_5559);
    }

    #[test]
    fn black_is_limited_range() {
        let format = LoopbackFormat { width: 4, height: 2, framerate: 30 };
        assert_eq!(black_frame(format), [16, 128].repeat(8));
    }

    /// A reader of the loopback device, with mmap streaming as most
    /// applications use it.
    struct Reader {
        file: File,
    }

    impl Reader {
        const VIDIOC_REQBUFS: u32 = ioc(READ | WRITE, 8, 20);
        const VIDIOC_STREAMON: u32 = ioc(WRITE, 18, 4);
        const VIDIOC_STREAMOFF: u32 = ioc(WRITE, 19, 4);
        const CAPTURE: u32 = 1;
        const MMAP: u32 = 1;

        fn open(path: &Path) -> Self {
            let file = OpenOptions::new().read(true).write(true).open(path).unwrap();
            Self { file }
        }

        fn stream(&self, on: bool) {
            if on {
                // struct v4l2_requestbuffers: count, type, memory, caps, flags+reserved.
                let mut req = [2u32, Self::CAPTURE, Self::MMAP, 0, 0];
                ioctl(&self.file, Self::VIDIOC_REQBUFS, &mut req, "REQBUFS").unwrap();
            }
            let mut ty = Self::CAPTURE;
            let request = if on { Self::VIDIOC_STREAMON } else { Self::VIDIOC_STREAMOFF };
            ioctl(&self.file, request, &mut ty, "STREAM").unwrap();
        }
    }

    /// Wait (briefly) for the loopback's next reader event.
    fn next_state(loopback: &Loopback) -> Option<bool> {
        let mut fds = libc::pollfd { fd: loopback.as_raw_fd(), events: libc::POLLPRI, revents: 0 };
        // SAFETY: one valid pollfd.
        unsafe { libc::poll(&mut fds, 1, 1000) };
        loopback.reader_streaming().unwrap()
    }

    /// Against the real device (it must exist and be unused): run by hand.
    #[test]
    #[ignore]
    fn readers_are_reported_and_get_frames() {
        let path = Loopback::find().expect("no v4l2loopback device");
        let format = LoopbackFormat { width: 64, height: 32, framerate: 30 };
        let loopback = Loopback::open(&path, format, &black_frame(format)).unwrap();
        assert_eq!(next_state(&loopback), Some(false), "the initial state");

        let reader = Reader::open(&path);
        reader.stream(true);
        assert_eq!(next_state(&loopback), Some(true));

        reader.stream(false);
        assert_eq!(next_state(&loopback), Some(false));
        reader.stream(true);
        assert_eq!(next_state(&loopback), Some(true));
        drop(reader);
        assert_eq!(next_state(&loopback), Some(false), "closing the device stops its stream");

        // A reader using read() (not mmap, which can't be mixed with it)
        // gets the frames written.
        let reader = File::open(&path).unwrap();
        let pattern: Vec<u8> = (0..format.frame_size()).map(|i| i as u8).collect();
        loopback.write_frame(&pattern).unwrap();
        let mut got = vec![0u8; format.frame_size()];
        // SAFETY: reads into a live buffer of the stated length.
        let n = unsafe { libc::read(reader.as_raw_fd(), got.as_mut_ptr().cast(), got.len()) };
        assert_eq!(n, got.len() as isize, "read: {}", io::Error::last_os_error());
        assert_eq!(got, pattern);
    }
}
