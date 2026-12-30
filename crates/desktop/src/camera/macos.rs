//! AVFoundation: the default camera, on a queue of the system's.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, channel, sync_channel};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset640x480, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

use super::{ENOUGH, SILENT, Shot};

/// A copy: the system wants its own back at once.
struct Copy {
    size: (usize, usize),
    /// Each plane with the length of its rows.
    planes: [(Vec<u8>, usize); 2],
}

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = SyncSender<Copy>]
    struct Taker;

    // SAFETY: nothing beyond being an object is asked for.
    unsafe impl NSObjectProtocol for Taker {}

    // SAFETY: the signature is the protocol's.
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Taker {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn took(&self, _: &AVCaptureOutput, sample: &CMSampleBuffer, _: &AVCaptureConnection) {
            // SAFETY: the sample is alive for this call.
            if let Some(picture) = unsafe { sample.image_buffer() }
                && let Some(copy) = copy(&picture)
            {
                // The one before still waits: this one is skipped.
                let _ = self.ivars().try_send(copy);
            }
        }
    }
);

fn copy(picture: &CVPixelBuffer) -> Option<Copy> {
    if CVPixelBufferGetPixelFormatType(picture) != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        || CVPixelBufferGetPlaneCount(picture) != 2
    {
        return None;
    }
    let plane = |n| {
        let row = CVPixelBufferGetBytesPerRowOfPlane(picture, n);
        let long = row * CVPixelBufferGetHeightOfPlane(picture, n);
        let start = CVPixelBufferGetBaseAddressOfPlane(picture, n).cast::<u8>();
        // SAFETY: the buffer is locked below, and a plane is its rows.
        let bytes = (!start.is_null()).then(|| unsafe { std::slice::from_raw_parts(start, long) });
        Some((bytes?.to_vec(), row))
    };
    // SAFETY: locked for reading, and unlocked the same way.
    unsafe {
        if CVPixelBufferLockBaseAddress(picture, CVPixelBufferLockFlags::ReadOnly)
            != kCVReturnSuccess
        {
            return None;
        }
        let planes = plane(0).zip(plane(1));
        CVPixelBufferUnlockBaseAddress(picture, CVPixelBufferLockFlags::ReadOnly);
        let size = (
            CVPixelBufferGetWidth(picture),
            CVPixelBufferGetHeight(picture),
        );
        planes.map(|(y, uv)| Copy {
            size,
            planes: [y, uv],
        })
    }
}

/// Open for as long as it lives.
struct Camera {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    _taker: Retained<Taker>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Drop for Camera {
    fn drop(&mut self) {
        // SAFETY: both are ours, and nothing else uses them.
        unsafe {
            self.output.setSampleBufferDelegate_queue(None, None);
            self.session.stopRunning();
        }
    }
}

pub fn film(stop: &dyn Fn() -> bool, take: &mut dyn FnMut(&Shot)) -> Result<(), String> {
    if !allowed(stop)? {
        return Ok(());
    }
    let (_camera, pictures) = open()?;
    let mut seen = Instant::now();
    while !stop() {
        match pictures.recv_timeout(Duration::from_millis(100)) {
            Ok(p) => {
                seen = Instant::now();
                if p.size.0 < ENOUGH.0 as usize || p.size.1 < ENOUGH.1 as usize {
                    return Err("its pictures are too small".into());
                }
                let [(y, y_row), (uv, uv_row)] = &p.planes;
                take(&Shot::nv12(p.size, (y, *y_row), (uv, *uv_row), false));
            }
            Err(RecvTimeoutError::Timeout) if seen.elapsed() < SILENT => {}
            Err(_) => return Err("the camera gives no picture".into()),
        }
    }
    Ok(())
}

/// Asks the person the first time. `false`: `stop` came before the answer.
fn allowed(stop: &dyn Fn() -> bool) -> Result<bool, String> {
    const NO: &str = "macOS does not allow it: System Settings, Privacy & Security, Camera";
    // SAFETY: a constant of the system, and two calls any thread may make.
    unsafe {
        let video = AVMediaTypeVideo.ok_or("no camera found")?;
        match AVCaptureDevice::authorizationStatusForMediaType(video) {
            AVAuthorizationStatus::Authorized => return Ok(true),
            AVAuthorizationStatus::NotDetermined => {}
            _ => return Err(NO.into()),
        }
        let (tx, answer) = channel();
        let asked = RcBlock::new(move |yes: Bool| {
            let _ = tx.send(yes.as_bool());
        });
        AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &asked);
        while !stop() {
            match answer.recv_timeout(Duration::from_millis(100)) {
                Ok(true) => return Ok(true),
                Err(RecvTimeoutError::Timeout) => {}
                _ => return Err(NO.into()),
            }
        }
        Ok(false)
    }
}

fn open() -> Result<(Camera, Receiver<Copy>), String> {
    let refused = || String::from("macOS did not open the camera");
    // SAFETY: calls on objects made here; the settings name a format as the
    // number the key asks for, and the taker outlives its queue's calls.
    unsafe {
        let video = AVMediaTypeVideo.ok_or("no camera found")?;
        let device = AVCaptureDevice::defaultDeviceWithMediaType(video).ok_or("no camera found")?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|e| e.localizedDescription().to_string())?;
        let session = AVCaptureSession::new();
        if session.canSetSessionPreset(AVCaptureSessionPreset640x480) {
            session.setSessionPreset(AVCaptureSessionPreset640x480);
        }
        if !session.canAddInput(&input) {
            return Err(refused());
        }
        session.addInput(&input);
        let output = AVCaptureVideoDataOutput::new();
        let key: &NSString =
            (&*std::ptr::from_ref(kCVPixelBufferPixelFormatTypeKey).cast::<NSString>()) as _;
        let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        let format: Retained<AnyObject> =
            Retained::into_super(Retained::into_super(Retained::into_super(format)));
        output.setVideoSettings(Some(&NSDictionary::from_retained_objects(
            &[key],
            &[format],
        )));
        let (tx, pictures) = sync_channel(1);
        let taker = Taker::alloc().set_ivars(tx);
        let taker: Retained<Taker> = msg_send![super(taker), init];
        let queue = DispatchQueue::new("app.termchat.camera", None);
        output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*taker)), Some(&queue));
        if !session.canAddOutput(&output) {
            return Err(refused());
        }
        session.addOutput(&output);
        session.startRunning();
        let camera = Camera {
            session,
            output,
            _taker: taker,
            _queue: queue,
        };
        Ok((camera, pictures))
    }
}
