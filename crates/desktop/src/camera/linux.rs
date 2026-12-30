//! V4L2: the first camera that gives plain pictures (YUYV).

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use linuxvideo::format::{PixFormat, PixelFormat};
use linuxvideo::{BufType, CapabilityFlags, Device, Fract, VideoCaptureDevice};

use super::{ENOUGH, SILENT, Shot};

pub fn film(stop: &dyn Fn() -> bool, take: &mut dyn FnMut(&Shot)) -> Result<(), String> {
    let camera = open()?;
    let _ = camera.set_frame_interval(Fract::new(1, 15));
    let format = camera.format();
    let size = (format.width() as usize, format.height() as usize);
    let row = format.bytes_per_line() as usize;
    let lost = |e: std::io::Error| format!("the camera stopped: {e}");
    let mut stream = camera.into_stream().map_err(|e| match e.kind() {
        ErrorKind::ResourceBusy => "another program uses the camera".into(),
        _ => lost(e),
    })?;
    let mut seen = Instant::now();
    while !stop() {
        if stream.will_block().map_err(lost)? {
            if seen.elapsed() > SILENT {
                return Err("the camera gives no picture".into());
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        seen = Instant::now();
        let took = stream.dequeue(|picture| {
            if !picture.is_error() {
                take(&Shot::yuyv(size, &picture, row));
            }
            Ok(())
        });
        took.map_err(lost)?;
    }
    Ok(())
}

fn open() -> Result<VideoCaptureDevice, String> {
    let mut why = "no camera found";
    let mut paths: Vec<_> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.to_str().is_some_and(|p| p.starts_with("/dev/video")))
        .collect();
    // video2 before video10.
    paths.sort_by_key(|p| (p.as_os_str().len(), p.clone()));
    for path in paths {
        let device = match Device::open(&path) {
            Ok(d) => d,
            Err(e) => {
                if e.kind() == ErrorKind::PermissionDenied {
                    why = "this user may not use the camera (on many systems the group \"video\" may)";
                }
                continue;
            }
        };
        // A camera has more such files than one, not all of them give pictures.
        let films = device.capabilities().is_ok_and(|c| {
            c.device_capabilities()
                .contains(CapabilityFlags::VIDEO_CAPTURE)
        });
        if !films {
            continue;
        }
        why = "this camera is not supported yet";
        let plain = device
            .formats(BufType::VIDEO_CAPTURE)
            .any(|f| f.is_ok_and(|f| f.pixel_format() == PixelFormat::YUYV));
        if !plain {
            continue;
        }
        match device.video_capture(PixFormat::new(640, 480, PixelFormat::YUYV)) {
            Ok(c) => {
                let f = c.format();
                if f.pixel_format() == PixelFormat::YUYV
                    && f.width() >= ENOUGH.0
                    && f.height() >= ENOUGH.1
                {
                    return Ok(c);
                }
            }
            Err(e) if e.kind() == ErrorKind::ResourceBusy => {
                why = "another program uses the camera";
            }
            Err(_) => {}
        }
    }
    Err(why.into())
}
