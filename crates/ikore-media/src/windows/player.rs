//! A player over `Windows.Media.Playback.MediaPlayer`. Sound goes straight to the system; the
//! pictures of a video are copied, at the size they are shown, to where the app can draw them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{
    IMediaPlaybackSource, MediaPlaybackSession, MediaPlaybackState, MediaPlayer,
    MediaPlayerFailedEventArgs,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_SHARED, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface;
use windows::core::{HSTRING, Interface, Ref};

use super::{storage, stream, told};
use crate::{Frame, LARGEST_PICTURE, Source, State, fit, mime};

/// Pictures are not taken faster than this while it plays.
const BETWEEN_PICTURES: Duration = Duration::from_millis(28);

pub struct Player {
    player: MediaPlayer,
    session: MediaPlaybackSession,
    shared: Arc<Shared>,
}

struct Shared {
    known: Mutex<Known>,
    copier: Mutex<Option<Copier>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Known {
    opened: bool,
    ended: bool,
    error: Option<String>,
    picture: Option<(u32, u32)>,
    room: (u32, u32),
    frame: Option<Frame>,
    taken: Option<Instant>,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

fn span(time: Duration) -> TimeSpan {
    TimeSpan {
        Duration: i64::try_from(time.as_nanos() / 100).unwrap_or(i64::MAX),
    }
}

fn time(span: TimeSpan) -> Duration {
    Duration::from_nanos(
        u64::try_from(span.Duration)
            .unwrap_or(0)
            .saturating_mul(100),
    )
}

impl Player {
    /// Opens it, stopped at its start. `wake` is called from other threads each time there is
    /// something new to show.
    pub fn open(source: Source, wake: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        Self::make(source.settled(), Box::new(wake)).map_err(|error| told(&error))
    }

    fn make(source: Source, wake: Box<dyn Fn() + Send + Sync>) -> windows::core::Result<Self> {
        let player = MediaPlayer::new()?;
        let shared = Arc::new(Shared {
            known: Mutex::new(Known {
                room: LARGEST_PICTURE,
                ..Known::default()
            }),
            copier: Mutex::new(None),
            wake,
        });
        player.SetAutoPlay(false)?;
        // The keys and the panel of the system stay with the player the developer already uses.
        player.CommandManager()?.SetIsEnabled(false)?;
        player.SetIsVideoFrameServerEnabled(true)?;
        let weak = Arc::downgrade(&shared);
        player.MediaOpened(&TypedEventHandler::new({
            let weak = weak.clone();
            move |player: Ref<'_, MediaPlayer>, _| {
                if let (Some(shared), Some(player)) = (weak.upgrade(), player.as_ref()) {
                    let session = player.PlaybackSession()?;
                    let size = (session.NaturalVideoWidth()?, session.NaturalVideoHeight()?);
                    {
                        let mut known = held(&shared.known);
                        known.opened = true;
                        known.picture = (size.0 > 0 && size.1 > 0).then_some(size);
                    }
                    (shared.wake)();
                }
                Ok(())
            }
        }))?;
        player.MediaEnded(&TypedEventHandler::new({
            let weak = weak.clone();
            move |_, _| {
                if let Some(shared) = weak.upgrade() {
                    held(&shared.known).ended = true;
                    (shared.wake)();
                }
                Ok(())
            }
        }))?;
        player.MediaFailed(&TypedEventHandler::new({
            let weak = weak.clone();
            move |_, failure: Ref<'_, MediaPlayerFailedEventArgs>| {
                if let Some(shared) = weak.upgrade() {
                    let words = failure
                        .as_ref()
                        .and_then(|failure| failure.ErrorMessage().ok())
                        .map(|words| words.to_string_lossy())
                        .filter(|words| !words.trim().is_empty())
                        .unwrap_or_else(|| "Windows has no decoder for this file".into());
                    held(&shared.known).error = Some(words.trim().to_owned());
                    (shared.wake)();
                }
                Ok(())
            }
        }))?;
        player.VideoFrameAvailable(&TypedEventHandler::new(
            move |player: Ref<'_, MediaPlayer>, _| {
                if let (Some(shared), Some(player)) = (weak.upgrade(), player.as_ref()) {
                    picture(&shared, player);
                }
                Ok(())
            },
        ))?;
        let media = match &source {
            Source::File(path) => MediaSource::CreateFromStorageFile(&storage(path)?)?,
            Source::Memory { bytes, name } => {
                MediaSource::CreateFromStream(&stream(bytes)?, &HSTRING::from(mime(name)))?
            }
        };
        player.SetSource(&media)?;
        let session = player.PlaybackSession()?;
        // It starts and stops a moment after it is told to.
        let weak = Arc::downgrade(&shared);
        session.PlaybackStateChanged(&TypedEventHandler::new(move |_, _| {
            if let Some(shared) = weak.upgrade() {
                (shared.wake)();
            }
            Ok(())
        }))?;
        Ok(Self {
            player,
            session,
            shared,
        })
    }

    pub fn state(&self) -> State {
        let known = held(&self.shared.known);
        let playing = self.session.PlaybackState().is_ok_and(|state| {
            matches!(
                state,
                MediaPlaybackState::Playing | MediaPlaybackState::Buffering
            )
        });
        let length = self.session.NaturalDuration().map(time).unwrap_or_default();
        State {
            opened: known.opened,
            playing: playing && !known.ended,
            ended: known.ended,
            position: self
                .session
                .Position()
                .map(time)
                .unwrap_or_default()
                .min(length),
            length,
            picture: known.picture,
            error: known.error.clone(),
        }
    }

    /// Plays on, or from the start when it had ended.
    pub fn play(&self) {
        let again = std::mem::take(&mut held(&self.shared.known).ended);
        if again {
            let _ = self.session.SetPosition(TimeSpan::default());
        }
        let _ = self.player.Play();
    }

    pub fn pause(&self) {
        let _ = self.player.Pause();
    }

    pub fn seek(&self, to: Duration) {
        held(&self.shared.known).ended = false;
        let _ = self.session.SetPosition(span(to));
    }

    /// From 0 to 1.
    pub fn volume(&self, volume: f32) {
        let _ = self.player.SetVolume(f64::from(volume.clamp(0.0, 1.0)));
    }

    /// 1 is its own pace.
    pub fn rate(&self, rate: f32) {
        let _ = self
            .session
            .SetPlaybackRate(f64::from(rate.clamp(0.25, 4.0)));
    }

    pub fn repeat(&self, repeat: bool) {
        let _ = self.player.SetIsLoopingEnabled(repeat);
    }

    /// How large the picture is shown, in pixels: no larger one is taken.
    pub fn room(&self, width: u32, height: u32) {
        held(&self.shared.known).room = (
            width.clamp(64, LARGEST_PICTURE.0),
            height.clamp(64, LARGEST_PICTURE.1),
        );
    }

    /// The last picture, once.
    pub fn frame(&self) -> Option<Frame> {
        held(&self.shared.known).frame.take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.player.Pause();
        let _ = self.player.SetSource(None::<&IMediaPlaybackSource>);
        let _ = self.player.Close();
    }
}

/// Takes the picture the player is at, unless one was taken a moment ago.
fn picture(shared: &Arc<Shared>, player: &MediaPlayer) {
    let playing = player
        .PlaybackSession()
        .and_then(|session| session.PlaybackState())
        .is_ok_and(|state| state == MediaPlaybackState::Playing);
    let size = {
        let mut known = held(&shared.known);
        if playing
            && known
                .taken
                .is_some_and(|taken| taken.elapsed() < BETWEEN_PICTURES)
        {
            return;
        }
        known.taken = Some(Instant::now());
        let Some(size) = known.picture else { return };
        fit(size, known.room)
    };
    let mut copier = held(&shared.copier);
    if copier.as_ref().is_none_or(|copier| copier.size != size) {
        let device = copier.take().map(|copier| (copier.device, copier.context));
        *copier = Copier::new(device, size).ok();
    }
    let Some(frame) = copier.as_ref().map(|copier| copier.copy(player)) else {
        return;
    };
    match frame {
        Ok(frame) => {
            held(&shared.known).frame = Some(frame);
            (shared.wake)();
        }
        // The graphics card was reset or taken away: the next picture begins on a new one.
        Err(_) => *copier = None,
    }
}

/// Where the pictures of one size come through.
struct Copier {
    size: (u32, u32),
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: ID3D11Texture2D,
    surface: IDirect3DSurface,
    staging: ID3D11Texture2D,
}

// SAFETY: every use is behind the mutex of `Shared`, the context is protected for use from
// several threads, and the surface wraps a texture of that same device.
unsafe impl Send for Copier {}

impl Copier {
    fn new(
        device: Option<(ID3D11Device, ID3D11DeviceContext)>,
        size: (u32, u32),
    ) -> windows::core::Result<Self> {
        let (device, context) = match device {
            Some(device) => device,
            None => Self::device()?,
        };
        let about = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        let read = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..about
        };
        let made = |about: &D3D11_TEXTURE2D_DESC| {
            let mut texture = None;
            // SAFETY: a complete description, and a place for the texture that outlives the call.
            unsafe { device.CreateTexture2D(about, None, Some(&mut texture))? };
            texture.ok_or_else(windows::core::Error::empty)
        };
        let target: ID3D11Texture2D = made(&about)?;
        let staging = made(&read)?;
        let shared: IDXGISurface = target.cast()?;
        // SAFETY: `shared` is the surface of a texture just made.
        let surface = unsafe { CreateDirect3D11SurfaceFromDXGISurface(&shared)? }.cast()?;
        Ok(Self {
            size,
            device,
            context,
            target,
            surface,
            staging,
        })
    }

    fn device() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
        let mut last = windows::core::Error::empty();
        for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let mut device = None;
            let mut context = None;
            // SAFETY: no adapter and no software module, which is how the default device is
            // asked for; both places outlive the call.
            let answer = unsafe {
                D3D11CreateDevice(
                    None,
                    kind,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            match (answer, device, context) {
                (Ok(()), Some(device), Some(context)) => {
                    let threads: ID3D11Multithread = context.cast()?;
                    // SAFETY: pictures come from the threads of the player, and this makes the
                    // context safe to use from them.
                    unsafe {
                        let _ = threads.SetMultithreadProtected(true);
                    }
                    return Ok((device, context));
                }
                (Err(error), ..) => last = error,
                _ => {}
            }
        }
        Err(last)
    }

    fn copy(&self, player: &MediaPlayer) -> windows::core::Result<Frame> {
        player.CopyFrameToVideoSurface(&self.surface)?;
        let (width, height) = self.size;
        let row = width as usize * 4;
        let mut bgra = Vec::with_capacity(row * height as usize);
        // SAFETY: both textures have the same size and format, and the staging one is mapped
        // for reading: each row read is `row` bytes long and inside the `RowPitch` it gives.
        unsafe {
            self.context.CopyResource(&self.staging, &self.target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for line in 0..height as usize {
                let start = mapped
                    .pData
                    .cast::<u8>()
                    .add(line * mapped.RowPitch as usize);
                bgra.extend_from_slice(std::slice::from_raw_parts(start, row));
            }
            self.context.Unmap(&self.staging, 0);
        }
        // What the decoder leaves in the fourth byte is not opacity.
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|pixel| pixel[3] = 255);
        Ok(Frame {
            width,
            height,
            bgra,
        })
    }
}
