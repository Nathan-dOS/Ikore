//! How loud a recording is along its length, for the wave the reader draws.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFMediaType, IMFSample, IMFSourceReader, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION, MFAudioFormat_Float, MFMediaType_Audio,
    MFSTARTUP_LITE,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCSTR, PCWSTR, w};

use super::{stream, told};
use crate::{Source, mime};

/// Past this the wave is not worth the reading: the bar alone is drawn.
const LONGEST_SECONDS: f64 = 45.0 * 60.0;

/// `MF_BYTESTREAM_CONTENT_TYPE`, which says what a stream without a name holds.
const CONTENT_TYPE: GUID = GUID::from_u128(0xfc35_8289_3cb6_460c_a424_b668_1260_375a);

/// The functions of Media Foundation, found as they are needed.
struct Foundation {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    media_type: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    byte_stream: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    from_url: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT,
    from_stream: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

impl Foundation {
    fn load() -> Option<Self> {
        // SAFETY: each name is a documented export of the library it is asked of, and each type
        // above is the signature the Windows SDK gives it. The libraries are never unloaded.
        unsafe {
            let platform = LoadLibraryW(w!("mfplat.dll")).ok()?;
            let reader = LoadLibraryW(w!("mfreadwrite.dll")).ok()?;
            let find = |library, name: &'static [u8]| GetProcAddress(library, PCSTR(name.as_ptr()));
            Some(Self {
                startup: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(u32, u32) -> HRESULT,
                >(find(platform, b"MFStartup\0")?),
                media_type: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
                >(find(platform, b"MFCreateMediaType\0")?),
                byte_stream: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
                >(find(
                    platform,
                    b"MFCreateMFByteStreamOnStreamEx\0",
                )?),
                from_url: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT,
                >(find(reader, b"MFCreateSourceReaderFromURL\0")?),
                from_stream: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(
                        *mut c_void,
                        *mut c_void,
                        *mut *mut c_void,
                    ) -> HRESULT,
                >(find(
                    reader,
                    b"MFCreateSourceReaderFromByteStream\0",
                )?),
            })
        }
    }

    /// Calls one that gives an object back.
    fn made<T: Interface>(
        call: impl FnOnce(*mut *mut c_void) -> HRESULT,
    ) -> windows::core::Result<T> {
        let mut object = std::ptr::null_mut();
        call(&mut object).ok()?;
        // SAFETY: the call succeeded, so `object` is a new reference to the interface asked for.
        Ok(unsafe { T::from_raw(object) })
    }

    fn reader(&self, source: &Source) -> windows::core::Result<IMFSourceReader> {
        match source {
            Source::File(path) => {
                let url = HSTRING::from(path.to_string_lossy().trim_start_matches(r"\\?\"));
                // SAFETY: `url` is a string that ends in zero and outlives the call.
                Self::made(|out| unsafe {
                    (self.from_url)(PCWSTR(url.as_ptr()), std::ptr::null_mut(), out)
                })
            }
            Source::Memory { bytes, name } => {
                let held: IUnknown = stream(bytes)?.cast()?;
                // SAFETY: `held` is a stream and is alive for the call.
                let bytes: IMFByteStream =
                    Self::made(|out| unsafe { (self.byte_stream)(held.as_raw(), out) })?;
                let about: IMFAttributes = bytes.cast()?;
                // SAFETY: a plain attribute of an object just made.
                unsafe { about.SetString(&CONTENT_TYPE, &HSTRING::from(mime(name)))? };
                // SAFETY: `bytes` is alive for the call and the reader keeps its own reference.
                Self::made(|out| unsafe {
                    (self.from_stream)(bytes.as_raw(), std::ptr::null_mut(), out)
                })
            }
        }
    }
}

/// The loudest sample of each of `count` stretches, from 0 to 1. `stop` ends it early.
pub fn peaks(source: &Source, count: usize, stop: &AtomicBool) -> Result<Vec<f32>, String> {
    let foundation = Foundation::load().ok_or("This Windows has no media features")?;
    read(&foundation, &source.clone().settled(), count, stop).map_err(|error| told(&error))
}

fn read(
    foundation: &Foundation,
    source: &Source,
    count: usize,
    stop: &AtomicBool,
) -> windows::core::Result<Vec<f32>> {
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    // SAFETY: the usual calls of a source reader, in the order its documentation gives, on
    // objects this function owns. A thread already initialized another way keeps its way.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        (foundation.startup)(MF_VERSION, MFSTARTUP_LITE).ok()?;
        let reader = foundation.reader(source)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(AUDIO, true)?;
        let wanted: IMFMediaType = Foundation::made(|out| (foundation.media_type)(out))?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        reader.SetCurrentMediaType(AUDIO, None, &wanted)?;
        let length = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
        let length = u64::try_from(&length).unwrap_or(0) as f64;
        let mut peaks = vec![0.0_f32; count.max(1)];
        if length <= 0.0 || length / 10_000_000.0 > LONGEST_SECONDS {
            return Ok(Vec::new());
        }
        while !stop.load(Ordering::Relaxed) {
            let mut flags = 0;
            let mut at = 0;
            let mut sample: Option<IMFSample> = None;
            reader.ReadSample(
                AUDIO,
                0,
                None,
                Some(&mut flags),
                Some(&mut at),
                Some(&mut sample),
            )?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut data = std::ptr::null_mut();
            let mut bytes = 0;
            buffer.Lock(&mut data, None, Some(&mut bytes))?;
            let loudest = std::slice::from_raw_parts(data, bytes as usize)
                .as_chunks::<4>()
                .0
                .iter()
                .map(|part| f32::from_le_bytes(*part).abs())
                .fold(0.0, f32::max);
            buffer.Unlock()?;
            let stretch = (at as f64 / length * peaks.len() as f64) as usize;
            let stretch = stretch.min(peaks.len() - 1);
            peaks[stretch] = peaks[stretch].max(loudest);
        }
        // A stretch shorter than a sample is as loud as the one before.
        for at in 1..peaks.len() {
            if peaks[at] == 0.0 {
                peaks[at] = peaks[at - 1] * 0.98;
            }
        }
        let most = peaks.iter().copied().fold(0.0, f32::max);
        if most > 0.0 {
            peaks.iter_mut().for_each(|peak| *peak /= most);
        }
        Ok(peaks)
    }
}
