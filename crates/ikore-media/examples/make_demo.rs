//! Makes the recording and the video of the demonstration of the Workspace, with the encoders
//! of Windows: `cargo run -p ikore-media --example make_demo -- <folder>`. The files are kept in
//! `crates/ikore-ui/assets/demo`, so this only runs when they change.

#[cfg(not(windows))]
fn main() {
    eprintln!("Only Windows makes them.");
}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    let folder = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    make::video(&folder.join("camera-fly.mp4"))?;
    make::audio(&folder.join("release-notes.mp3"))
}

#[cfg(windows)]
mod make {
    use std::path::Path;

    use windows::Win32::Media::MediaFoundation::{
        IMFMediaType, IMFSample, IMFSinkWriter, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
        MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS,
        MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
        MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
        MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_MP3, MFAudioFormat_PCM, MFCreateMediaType,
        MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Audio,
        MFMediaType_Video, MFSTARTUP_LITE, MFStartup, MFT_ENUM_FLAG_ALL,
        MFTranscodeGetAudioOutputAvailableTypes, MFVideoFormat_H264, MFVideoFormat_RGB32,
        MFVideoInterlace_Progressive,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::{HSTRING, Interface, Result};

    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 360;
    const FPS: u32 = 25;
    const SECONDS: f32 = 8.0;
    const RATE: u32 = 44_100;

    fn pack(high: u32, low: u32) -> u64 {
        (u64::from(high) << 32) | u64::from(low)
    }

    /// A quiet arpeggio, so there is something to hear and a wave to see.
    fn sound(seconds: f32) -> Vec<i16> {
        let notes = [220.0, 277.18, 329.63, 440.0, 329.63, 277.18, 246.94, 369.99];
        (0..(seconds * RATE as f32) as usize)
            .flat_map(|at| {
                let t = at as f32 / RATE as f32;
                let beat = t * 4.0;
                let note = notes[beat as usize % notes.len()];
                let fall = (-3.2 * beat.fract()).exp() * (beat.fract() * 60.0).min(1.0);
                let swell = 0.35 + 0.65 * (t / seconds * std::f32::consts::PI).sin();
                let tone = (t * note * std::f32::consts::TAU).sin()
                    + 0.35 * (t * note * 2.0 * std::f32::consts::TAU).sin();
                let value = (tone * fall * swell * 0.24 * f32::from(i16::MAX)) as i16;
                [value, value]
            })
            .collect()
    }

    fn sample(bytes: &[u8], at: i64, lasts: i64) -> Result<IMFSample> {
        // SAFETY: the buffer is as long as the bytes copied into it while it is locked.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(lasts)?;
            Ok(sample)
        }
    }

    unsafe fn pcm() -> Result<IMFMediaType> {
        // SAFETY: plain attributes of a new type.
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
            Ok(kind)
        }
    }

    unsafe fn encoded(subtype: &windows::core::GUID, bytes: u32) -> Result<IMFMediaType> {
        // SAFETY: plain attributes of a new type.
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
            Ok(kind)
        }
    }

    /// The encoder only takes the types it lists: the lightest at this rate.
    fn mp3() -> Result<IMFMediaType> {
        // SAFETY: a list the platform gives, read by its own count.
        unsafe {
            let list = MFTranscodeGetAudioOutputAvailableTypes(
                &MFAudioFormat_MP3,
                MFT_ENUM_FLAG_ALL.0 as u32,
                None,
            )?;
            let mut best: Option<(u32, IMFMediaType)> = None;
            for at in 0..list.GetElementCount()? {
                let kind: IMFMediaType = list.GetElement(at)?.cast()?;
                let fits = kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? == RATE
                    && kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? == 2;
                let bytes = kind.GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)?;
                if fits && bytes >= 8_000 && best.as_ref().is_none_or(|(least, _)| bytes < *least) {
                    best = Some((bytes, kind));
                }
            }
            best.map(|(_, kind)| kind)
                .ok_or_else(windows::core::Error::empty)
        }
    }

    unsafe fn write_sound(writer: &IMFSinkWriter, stream: u32, samples: &[i16]) -> Result<()> {
        for (at, part) in samples.chunks(RATE as usize / 5).enumerate() {
            let bytes: Vec<u8> = part.iter().flat_map(|value| value.to_le_bytes()).collect();
            let lasts = part.len() as i64 / 2 * 10_000_000 / i64::from(RATE);
            let at = at as i64 * (RATE as i64 / 10) * 10_000_000 / i64::from(RATE);
            // SAFETY: a sample of the type the stream was told.
            unsafe { writer.WriteSample(stream, &sample(&bytes, at, lasts)?)? };
        }
        Ok(())
    }

    pub fn audio(path: &Path) -> Result<()> {
        // SAFETY: the calls of a sink writer in the order its documentation gives.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, None)?;
            let kind = mp3()?;
            let stream = writer.AddStream(&kind)?;
            writer.SetInputMediaType(stream, &pcm()?, None)?;
            writer.BeginWriting()?;
            write_sound(&writer, stream, &sound(12.0))?;
            writer.Finalize()
        }
    }

    struct Picture(Vec<u8>);

    impl Picture {
        fn block(&mut self, (x, y, w, h): (f32, f32, f32, f32), ink: [u8; 3], solid: f32) {
            let span = |from: f32, to: f32, most: u32| {
                (from.max(0.0) as u32).min(most)..(to.max(0.0) as u32).min(most)
            };
            for row in span(y, y + h, HEIGHT) {
                for column in span(x, x + w, WIDTH) {
                    // Rows go up in this format.
                    let at = (((HEIGHT - 1 - row) * WIDTH + column) * 4) as usize;
                    for (channel, value) in ink.iter().rev().enumerate() {
                        let under = f32::from(self.0[at + channel]);
                        self.0[at + channel] = (under + (f32::from(*value) - under) * solid) as u8;
                    }
                }
            }
        }
    }

    /// The canvas of the app, and the camera flying from one block to another.
    fn frame(part: f32) -> Vec<u8> {
        let mut picture = Picture([24, 17, 13, 255].repeat((WIDTH * HEIGHT) as usize));
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let away = (part * std::f32::consts::PI).sin();
        let zoom = 1.9 - 1.0 * away;
        let along = ease(((part - 0.2) / 0.6).clamp(0.0, 1.0));
        let (cx, cy) = (150.0 + 560.0 * along, 130.0 + 210.0 * along);
        let place = |x: f32, y: f32, w: f32, h: f32| {
            (
                (x - cx) * zoom + WIDTH as f32 / 2.0,
                (y - cy) * zoom + HEIGHT as f32 / 2.0,
                w * zoom,
                h * zoom,
            )
        };
        for column in -10..30 {
            for row in -10..20 {
                let dot = place(column as f32 * 40.0, row as f32 * 40.0, 1.6, 1.6);
                picture.block(dot, [52, 62, 76], 1.0);
            }
        }
        for (x, y, ink) in [
            (60.0, 80.0, [74, 222, 128]),
            (270.0, 40.0, [96, 165, 250]),
            (270.0, 170.0, [167, 139, 250]),
            (480.0, 110.0, [251, 146, 60]),
            (620.0, 290.0, [34, 211, 238]),
        ] {
            let (left, top, w, h) = place(x, y, 180.0, 84.0);
            picture.block((left - 1.5, top - 1.5, w + 3.0, h + 3.0), [62, 74, 92], 1.0);
            picture.block((left, top, w, h), [22, 27, 34], 1.0);
            picture.block(place(x + 14.0, y + 16.0, 14.0, 14.0), ink, 1.0);
            picture.block(place(x + 40.0, y + 19.0, 100.0, 7.0), [201, 209, 217], 0.9);
            picture.block(place(x + 14.0, y + 48.0, 140.0, 5.0), [110, 120, 134], 0.8);
            picture.block(place(x + 14.0, y + 61.0, 96.0, 5.0), [110, 120, 134], 0.8);
        }
        picture.0
    }

    pub fn video(path: &Path) -> Result<()> {
        // SAFETY: the calls of a sink writer in the order its documentation gives.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, None)?;
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, 140_000)?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(WIDTH, HEIGHT))?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(FPS, 1))?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            let pictures = writer.AddStream(&out)?;
            let given = MFCreateMediaType()?;
            given.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            given.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            given.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            given.SetUINT64(&MF_MT_FRAME_SIZE, pack(WIDTH, HEIGHT))?;
            given.SetUINT64(&MF_MT_FRAME_RATE, pack(FPS, 1))?;
            given.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            writer.SetInputMediaType(pictures, &given, None)?;
            let kind = encoded(&MFAudioFormat_AAC, 12_000)?;
            let heard = writer.AddStream(&kind)?;
            writer.SetInputMediaType(heard, &pcm()?, None)?;
            writer.BeginWriting()?;
            let count = (SECONDS * FPS as f32) as i64;
            let lasts = 10_000_000 / i64::from(FPS);
            for at in 0..count {
                let picture = frame(at as f32 / count as f32);
                writer.WriteSample(pictures, &sample(&picture, at * lasts, lasts)?)?;
            }
            write_sound(&writer, heard, &sound(SECONDS))?;
            writer.Finalize()
        }
    }
}
