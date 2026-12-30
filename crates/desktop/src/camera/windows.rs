//! Media Foundation: the first camera, turned into NV12 by the system.
//!
//! Its libraries are loaded only here. Windows N has none of them, and an app
//! that names them among its imports does not start there at all.

use std::ffi::c_void;
use std::time::Instant;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Error, HRESULT, Interface, PCSTR, PCWSTR, Result, s, w};

use super::{ENOUGH, SILENT, Shot};

const FIRST: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

pub fn film(
    stop: &dyn Fn() -> bool,
    take: &mut dyn FnMut(&Shot),
) -> std::result::Result<(), String> {
    // SAFETY: this thread is ours alone, and each start has its end below;
    // everything made in between is dropped inside `run`.
    unsafe {
        let mf = Mf::load().ok_or("this Windows has no Media Feature Pack, the camera needs it")?;
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| words(&e))?;
        let started = (mf.startup)(MF_VERSION, MFSTARTUP_LITE).ok();
        let done = match &started {
            Ok(()) => run(&mf, stop, take),
            Err(e) => Err(words(e)),
        };
        if started.is_ok() {
            let _ = (mf.shutdown)();
        }
        CoUninitialize();
        done
    }
}

type Out = *mut *mut c_void;

/// The functions of Media Foundation, as Windows has them.
struct Mf {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    attributes: unsafe extern "system" fn(Out, u32) -> HRESULT,
    media_type: unsafe extern "system" fn(Out) -> HRESULT,
    cameras: unsafe extern "system" fn(*mut c_void, *mut Out, *mut u32) -> HRESULT,
    reader: unsafe extern "system" fn(*mut c_void, *mut c_void, Out) -> HRESULT,
}

impl Mf {
    // The fields right above are the types.
    #[allow(clippy::missing_transmute_annotations)]
    fn load() -> Option<Self> {
        let find = |library: PCWSTR, name: PCSTR| {
            // SAFETY: Windows' own libraries, from its own folder, never freed.
            unsafe {
                let library = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
                GetProcAddress(library, name)
            }
        };
        let plat = w!("mfplat.dll");
        // SAFETY: each is cast to the type its documentation gives.
        unsafe {
            use std::mem::transmute;
            Some(Self {
                startup: transmute(find(plat, s!("MFStartup"))?),
                shutdown: transmute(find(plat, s!("MFShutdown"))?),
                attributes: transmute(find(plat, s!("MFCreateAttributes"))?),
                media_type: transmute(find(plat, s!("MFCreateMediaType"))?),
                cameras: transmute(find(w!("mf.dll"), s!("MFEnumDeviceSources"))?),
                reader: transmute(find(
                    w!("mfreadwrite.dll"),
                    s!("MFCreateSourceReaderFromMediaSource"),
                )?),
            })
        }
    }

    /// SAFETY: `make` fills its argument with a new `T`, or fails.
    unsafe fn made<T: Interface>(make: impl FnOnce(Out) -> HRESULT) -> Result<T> {
        let mut new = std::ptr::null_mut();
        make(&mut new).ok()?;
        if new.is_null() {
            return Err(Error::empty());
        }
        // SAFETY: not null, and ours from here on.
        Ok(unsafe { T::from_raw(new) })
    }

    /// SAFETY: after `startup`.
    unsafe fn attributes(&self) -> Result<IMFAttributes> {
        // SAFETY: it makes what it is asked for.
        unsafe { Self::made(|out| (self.attributes)(out, 1)) }
    }
}

fn words(e: &Error) -> String {
    const DENIED: i32 = 0x8007_0005_u32 as i32;
    match e.code() {
        c if c.0 == DENIED => {
            "Windows does not allow it: Settings, Privacy & security, Camera".into()
        }
        MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED => "the camera is gone".into(),
        MF_E_HW_MFT_FAILED_START_STREAMING => "another program uses the camera".into(),
        _ => format!("the camera does not work: {}", e.message()),
    }
}

/// SAFETY: COM and Media Foundation run on this thread.
unsafe fn run(
    mf: &Mf,
    stop: &dyn Fn() -> bool,
    take: &mut dyn FnMut(&Shot),
) -> std::result::Result<(), String> {
    // SAFETY: as above.
    unsafe {
        let source = first(mf).map_err(|e| words(&e))?.ok_or("no camera found")?;
        let done = pictures(mf, &source, stop, take);
        // Only this turns the camera off.
        let _ = source.Shutdown();
        done
    }
}

/// SAFETY: as `run`.
unsafe fn first(mf: &Mf) -> Result<Option<IMFMediaSource>> {
    // SAFETY: the system fills `list` with `count` cameras; each is taken out
    // of it once, then the list itself is freed.
    unsafe {
        let want = mf.attributes()?;
        want.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        let (mut list, mut count): (Out, u32) = (std::ptr::null_mut(), 0);
        (mf.cameras)(want.as_raw(), &mut list, &mut count).ok()?;
        let cameras: Vec<_> = (0..count as usize)
            .map(|n| IMFActivate::from_raw(*list.add(n)))
            .collect();
        CoTaskMemFree(Some(list.cast_const().cast()));
        match cameras.first() {
            Some(camera) => camera.ActivateObject().map(Some),
            None => Ok(None),
        }
    }
}

/// SAFETY: as `run`.
unsafe fn pictures(
    mf: &Mf,
    source: &IMFMediaSource,
    stop: &dyn Fn() -> bool,
    take: &mut dyn FnMut(&Shot),
) -> std::result::Result<(), String> {
    // SAFETY: a buffer is read only between its Lock and Unlock.
    unsafe {
        let (reader, size) = open(mf, source).map_err(|e| words(&e))?;
        let mut seen = Instant::now();
        while !stop() {
            let (mut flags, mut sample) = (0, None);
            reader
                .ReadSample(FIRST, 0, None, Some(&mut flags), None, Some(&mut sample))
                .map_err(|e| words(&e))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Err("the camera stopped".into());
            }
            let Some(sample) = sample else {
                if seen.elapsed() > SILENT {
                    return Err("the camera gives no picture".into());
                }
                continue;
            };
            seen = Instant::now();
            let buffer = sample.ConvertToContiguousBuffer().map_err(|e| words(&e))?;
            let (mut start, mut long) = (std::ptr::null_mut(), 0);
            buffer
                .Lock(&mut start, None, Some(&mut long))
                .map_err(|e| words(&e))?;
            if !start.is_null() {
                let bytes = std::slice::from_raw_parts(start, long as usize);
                // Three halves of the height, all rows of one length.
                let row = bytes.len() / (size.1 + size.1 / 2);
                let (y, uv) = bytes.split_at(row * size.1);
                take(&Shot::nv12(size, (y, row), (uv, row), true));
            }
            let _ = buffer.Unlock();
        }
        Ok(())
    }
}

/// SAFETY: as `run`.
unsafe fn open(mf: &Mf, source: &IMFMediaSource) -> Result<(IMFSourceReader, (usize, usize))> {
    // SAFETY: calls with what the system gave just before.
    unsafe {
        let set = mf.attributes()?;
        // From whatever the camera gives, JPEG too, into NV12.
        set.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader: IMFSourceReader =
            Mf::made(|out| (mf.reader)(source.as_raw(), set.as_raw(), out))?;
        let both = |t: &IMFMediaType, what| -> Result<(u32, u32)> {
            let v = t.GetUINT64(what)?;
            Ok(((v >> 32) as u32, v as u32))
        };
        // The smallest that is enough and keeps to the pace.
        let mut best: Option<(u64, IMFMediaType)> = None;
        for n in 0.. {
            let Ok(kind) = reader.GetNativeMediaType(FIRST, n) else {
                break;
            };
            let Ok((w, h)) = both(&kind, &MF_MT_FRAME_SIZE) else {
                continue;
            };
            let slow = both(&kind, &MF_MT_FRAME_RATE).is_ok_and(|(n, d)| n < d.saturating_mul(15));
            let points = u64::from(w) * u64::from(h);
            if w >= ENOUGH.0
                && h >= ENOUGH.1
                && !slow
                && best.as_ref().is_none_or(|(p, _)| points < *p)
            {
                best = Some((points, kind));
            }
        }
        if let Some((_, kind)) = best {
            let ex: IMFSourceReaderEx = reader.cast()?;
            ex.SetNativeMediaType(FIRST, &kind)?;
        }
        let nv12: IMFMediaType = Mf::made(|out| (mf.media_type)(out))?;
        nv12.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        nv12.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(FIRST, None, &nv12)?;
        let (w, h) = both(&reader.GetCurrentMediaType(FIRST)?, &MF_MT_FRAME_SIZE)?;
        if w < ENOUGH.0 || h < ENOUGH.1 {
            return Err(Error::new(
                MF_E_INVALIDMEDIATYPE,
                "its pictures are too small",
            ));
        }
        Ok((reader, (w as usize, h as usize)))
    }
}
