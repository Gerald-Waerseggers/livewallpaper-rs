//! Plays video files with the media engine of Windows, which is the one that Edge uses. The graphics card does the
//! decoding, and the frames never leave it.

use crate::Result;
use crate::gpu::{Gpu, Surface};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Foundation::{RECT, S_OK};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{BSTR, HRESULT, Interface, implement};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The size and the length are known.
    Loaded,
    /// There is something to see.
    Ready,
    /// The end is reached. A video that is repeated goes on at the start.
    Finished,
    Failed(String),
}

pub struct Video {
    engine: IMFMediaEngineEx,
    events: Receiver<Event>,
    // These two have to live as long as the engine.
    _manager: IMFDXGIDeviceManager,
    _platform: Platform,
}

/// Media Foundation is started as long as one of these exists.
struct Platform;

impl Platform {
    fn start() -> windows::core::Result<Self> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
        Ok(Self)
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        _ = unsafe { MFShutdown() };
    }
}

/// Hears from the engine, on one of its own threads.
#[implement(IMFMediaEngineNotify)]
struct Ear {
    events: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
}

impl IMFMediaEngineNotify_Impl for Ear_Impl {
    fn EventNotify(&self, event: u32, kind: usize, code: u32) -> windows::core::Result<()> {
        let event = match MF_MEDIA_ENGINE_EVENT(event as i32) {
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => Event::Loaded,
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY => Event::Ready,
            MF_MEDIA_ENGINE_EVENT_ENDED => Event::Finished,
            MF_MEDIA_ENGINE_EVENT_ERROR => Event::Failed(explain(kind, HRESULT(code as i32))),
            MF_MEDIA_ENGINE_EVENT_RESOURCELOST => Event::Failed("the graphics card was reset".to_owned()),
            _ => return Ok(()),
        };
        _ = self.events.send(event);
        (self.wake)();
        Ok(())
    }
}

fn explain(kind: usize, code: HRESULT) -> String {
    match MF_MEDIA_ENGINE_ERR(kind as i32) {
        MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED => {
            format!("Windows cannot play this kind of video, or a codec from the Microsoft Store is missing ({code:?})")
        }
        MF_MEDIA_ENGINE_ERR_DECODE => format!("the video is damaged ({code:?})"),
        _ => format!("the video cannot be played: {}", code.message()),
    }
}

fn broken(error: windows::core::Error) -> String {
    format!("the media engine of Windows does not start: {error}")
}

impl Video {
    /// Opens a file and starts to play it. `wake` is called when there is a new event.
    pub fn open(gpu: &Gpu, file: &Path, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let video = Self::new(gpu, wake)?;
        // A plain path would be taken for a part of a web address if there is a # in it.
        let source = BSTR::from(file.as_os_str().to_string_lossy().as_ref());
        unsafe { video.engine.SetSource(&source).and_then(|()| video.engine.Load()) }.map_err(broken)?;
        Ok(video)
    }

    /// Plays a file that is in memory.
    pub fn read(gpu: &Gpu, data: &[u8], wake: impl Fn() + Send + 'static) -> Result<Self> {
        let video = Self::new(gpu, wake)?;
        let load = || unsafe {
            let stream = SHCreateMemStream(Some(data)).ok_or_else(windows::core::Error::empty)?;
            let bytes = MFCreateMFByteStreamOnStream(&stream)?;
            video.engine.SetSourceFromByteStream(&bytes, &BSTR::from("video.mp4"))
        };
        load().map_err(broken)?;
        Ok(video)
    }

    fn new(gpu: &Gpu, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let (sender, events) = channel();
        let open = || unsafe {
            let platform = Platform::start()?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or_else(windows::core::Error::empty)?;
            manager.ResetDevice(&gpu.device, token)?;
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
            let ear: IMFMediaEngineNotify = Ear { events: sender, wake: Box::new(wake) }.into();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &ear)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &attributes)?.cast()?;
            Ok(Self { engine, events, _manager: manager, _platform: platform })
        };
        open().map_err(broken)
    }

    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.try_iter()
    }

    /// The width and the height. They are known as soon as the video is loaded.
    pub fn size(&self) -> [u32; 2] {
        let (mut width, mut height) = (0, 0);
        _ = unsafe { self.engine.GetNativeVideoSize(Some(&mut width), Some(&mut height)) };
        [width, height]
    }

    /// The time in seconds.
    pub fn position(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    pub fn duration(&self) -> f64 {
        unsafe { self.engine.GetDuration() }
    }

    pub fn seek(&self, seconds: f64) {
        _ = unsafe { self.engine.SetCurrentTime(seconds) };
    }

    pub fn play(&self) {
        _ = unsafe { self.engine.Play() };
    }

    pub fn pause(&self) {
        _ = unsafe { self.engine.Pause() };
    }

    pub fn repeat(&self, repeat: bool) {
        _ = unsafe { self.engine.SetLoop(repeat) };
    }

    pub fn set_rate(&self, rate: f64) {
        unsafe {
            // A video that starts again takes the default rate.
            _ = self.engine.SetDefaultPlaybackRate(rate);
            _ = self.engine.SetPlaybackRate(rate);
        }
    }

    /// The volume goes from 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        unsafe {
            _ = self.engine.SetMuted(volume <= 0.0);
            _ = self.engine.SetVolume(f64::from(volume));
        }
    }

    /// How many frames the video has in a second.
    pub fn frame_rate(&self) -> Option<f64> {
        let count = unsafe { self.engine.GetNumberOfStreams() }.ok()?;
        (0..count).find_map(|stream| {
            // The number of frames is in the upper half, and the seconds in the lower one.
            let value = unsafe { self.engine.GetStreamAttribute(stream, &MF_MT_FRAME_RATE) }.ok()?;
            let ratio = u64::try_from(&value).ok()?;
            let (frames, seconds) = ((ratio >> 32) as f64, (ratio & 0xffff_ffff) as f64);
            (frames > 0.0 && seconds > 0.0).then_some(frames / seconds)
        })
    }

    /// Whether another frame is due.
    pub fn has_frame(&self) -> bool {
        let mut time = 0;
        // The function of the crate does not tell apart whether there is one.
        let result = unsafe {
            let engine: &IMFMediaEngine = &self.engine;
            (Interface::vtable(engine).OnVideoStreamTick)(engine.as_raw(), &mut time)
        };
        result == S_OK
    }

    /// Copies the frame that is due, or the last one if there is no new one. `part` is what is taken of it, with the
    /// left, top, right and bottom edge from 0 to 1. It has to have the same shape as the surface.
    pub fn draw(&self, to: &Surface, [left, top, right, bottom]: [f32; 4]) -> Result<()> {
        let texture: &ID3D11Texture2D = &to.texture;
        let area = RECT { left: 0, top: 0, right: to.width as i32, bottom: to.height as i32 };
        let part = MFVideoNormalizedRect { left, top, right, bottom };
        let draw = unsafe { self.engine.TransferVideoFrame(texture, Some(&part), &area, None) };
        draw.map_err(|error| format!("the video cannot be drawn: {error}"))
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        _ = unsafe { self.engine.Shutdown() };
    }
}
