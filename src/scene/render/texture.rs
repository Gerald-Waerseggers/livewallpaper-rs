//! Textures on the graphics card. Several threads unpack them while the rest of the scene is being read.

use crate::Result;
use crate::gpu::{Gpu, Pixels, Surface};
use crate::picture::Picture;
use crate::scene::files::Files;
use crate::scene::tex::{self, Format, Frame, Packing};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::Graphics::Dxgi::Common::*;

pub struct Texture {
    pub name: String,
    /// One for each picture in the file. Empty until a thread has unpacked it, or when it cannot be read.
    views: OnceLock<Views>,
    /// The size of the texture, and of the picture in its top left corner.
    pub resolution: [f32; 4],
    pub format: Format,
    /// Which of its colors are masks for a material, as bits.
    pub masks: u32,
    pub unfiltered: bool,
    pub clamped: bool,
    pub mips: usize,
    pub frames: Vec<Frame>,
    /// The time at which each frame ends.
    ends: Vec<f32>,
    /// The size of an animated picture.
    pub frame_size: Option<[f32; 2]>,
    /// Whether it is a video, and whether that shows something else than in the frame before.
    pub is_film: bool,
    fresh: AtomicBool,
}

struct Views(Vec<ID3D11ShaderResourceView>);

// Direct3D allows to use its textures from every thread.
unsafe impl Send for Views {}
unsafe impl Sync for Views {}

impl Texture {
    fn describe(name: &str, texture: &tex::Texture) -> Self {
        let first = texture.images.first().and_then(|mips| mips.first());
        // Pictures that are stored as PNG have no padding, whatever the header says.
        let (width, height) = first.map_or((texture.width, texture.height), |mip| (mip.width, mip.height));
        let mut end = 0.0;
        let ends = texture.frames.iter().map(|frame| {
            end += frame.seconds.max(0.0);
            end
        });
        let frame_size = texture.frame_size.map(|(width, height)| [width as f32, height as f32]);
        let first = texture.frames.first().map(|frame| [length(frame.across), length(frame.down)]);
        Self {
            name: name.to_owned(),
            views: OnceLock::new(),
            resolution: [width, height, texture.image_width, texture.image_height].map(|side| side.max(1) as f32),
            format: texture.format,
            masks: texture.flags.masks(),
            unfiltered: texture.flags.unfiltered(),
            clamped: texture.flags.clamped(),
            mips: texture.images.first().map_or(1, Vec::len),
            ends: ends.collect(),
            frames: texture.frames.clone(),
            frame_size: frame_size.filter(|size| size[0] > 0.0 && size[1] > 0.0).or(first),
            is_film: texture.packing == Packing::Mp4,
            fresh: AtomicBool::new(false),
        }
    }

    /// A picture file that the user chose.
    pub fn open(gpu: &Gpu, path: &Path) -> Result<Self> {
        let data = std::fs::read(path).map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
        // Direct3D does not take larger textures.
        let picture = Picture::decode_within(&data, 16384)?;
        Self::from_picture(gpu, &path.to_string_lossy(), &picture)
    }

    /// A texture that does not belong to a scene.
    pub fn load(gpu: &Gpu, path: &Path) -> Result<Self> {
        let data = std::fs::read(path).map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
        Self::read(gpu, &path.to_string_lossy(), &data)
    }

    pub fn read(gpu: &Gpu, name: &str, data: &[u8]) -> Result<Self> {
        let file = tex::Texture::read(data)?;
        let texture = Self::describe(name, &file);
        texture.upload(gpu, &file)?;
        Ok(texture)
    }

    /// Makes a texture that also looks good when it is much smaller on the screen.
    pub fn from_picture(gpu: &Gpu, name: &str, Picture { width, height, pixels }: &Picture) -> Result<Self> {
        let surface = gpu.surface(*width, *height, DXGI_FORMAT_R8G8B8A8_UNORM, true);
        let surface = surface.map_err(|error| format!("{name} does not fit on the graphics card: {error}"))?;
        let pixels = Pixels { data: pixels, pitch: *width as usize * 4, slice: 0 };
        gpu.write(&surface, &pixels).map_err(|error| format!("{name} cannot be brought there: {error}"))?;
        unsafe { gpu.context.GenerateMips(&surface.view) };
        Ok(Self::from_surface(name, &surface))
    }

    /// A texture with whatever is drawn to a surface.
    pub fn from_surface(name: &str, surface: &Surface) -> Self {
        let (width, height) = (surface.width as f32, surface.height as f32);
        Self {
            name: name.to_owned(),
            views: OnceLock::from(Views(vec![surface.view.clone()])),
            resolution: [width, height, width, height],
            format: Format::Rgba8,
            masks: 0,
            unfiltered: false,
            clamped: true,
            mips: surface.mips as usize,
            frames: Vec::new(),
            ends: Vec::new(),
            frame_size: None,
            is_film: false,
            fresh: AtomicBool::new(false),
        }
    }

    /// Makes a texture without smaller sizes from rows of pixels that follow each other without gaps.
    pub fn from_pixels(
        gpu: &Gpu,
        name: &str,
        [width, height]: [u32; 2],
        format: Format,
        pixels: &[u8],
    ) -> Result<Self> {
        let level = Pixels { data: pixels, pitch: format.layout(width, height).0, slice: 0 };
        let view = gpu.texture(width, height, dxgi(format), &[level]);
        let view = view.map_err(|error| format!("{name} does not fit on the graphics card: {error}"))?;
        let (width, height) = (width as f32, height as f32);
        Ok(Self {
            name: name.to_owned(),
            views: OnceLock::from(Views(vec![view])),
            resolution: [width, height, width, height],
            format,
            masks: 0,
            unfiltered: false,
            clamped: true,
            mips: 1,
            frames: Vec::new(),
            ends: Vec::new(),
            frame_size: None,
            is_film: false,
            fresh: AtomicBool::new(false),
        })
    }

    /// Shows a surface from now on, if there is nothing else to see yet.
    pub fn show(&self, surface: &Surface) {
        _ = self.views.set(Views(vec![surface.view.clone()]));
    }

    /// Whether it shows something else than in the frame before.
    pub fn is_fresh(&self) -> bool {
        self.fresh.load(Ordering::Relaxed)
    }

    pub fn set_fresh(&self, fresh: bool) {
        self.fresh.store(fresh, Ordering::Relaxed);
    }

    /// The picture that has a frame. Textures without frames only have the first one.
    pub fn view(&self, image: usize) -> Option<&ID3D11ShaderResourceView> {
        self.views.get().and_then(|views| views.0.get(image))
    }

    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    /// The seconds that all frames take together.
    pub fn duration(&self) -> f32 {
        self.ends.last().copied().unwrap_or_default()
    }

    /// The frame to show after a number of seconds. The animation starts again when it is over.
    pub fn frame_at(&self, seconds: f32) -> usize {
        let duration = self.duration();
        if duration <= 0.0 {
            return 0;
        }
        let seconds = seconds.rem_euclid(duration);
        self.ends.partition_point(|&end| end <= seconds).min(self.frames.len().saturating_sub(1))
    }

    /// Where a frame is, as the shaders want it: its horizontal and vertical edge, and its corner.
    pub fn place(&self, frame: usize) -> ([f32; 4], [f32; 2]) {
        let [width, height, ..] = self.resolution;
        match self.frames.get(frame) {
            Some(Frame { across, down, x, y, .. }) => {
                let rotation = [across[0] / width, across[1] / height, down[0] / width, down[1] / height];
                (rotation, [x / width, y / height])
            }
            None => ([1.0, 0.0, 0.0, 1.0], [0.0; 2]),
        }
    }

    /// Puts the pixels on the graphics card.
    fn upload(&self, gpu: &Gpu, texture: &tex::Texture) -> Result<()> {
        let views = texture.images.iter().map(|mips| upload(gpu, texture, mips)).collect::<Result<Vec<_>>>();
        let views = views.map_err(|error| format!("{}: {error}", self.name))?;
        let _ = self.views.set(Views(views));
        Ok(())
    }
}

fn length([x, y]: [f32; 2]) -> f32 {
    x.hypot(y)
}

fn upload(gpu: &Gpu, texture: &tex::Texture, mips: &[tex::Mip]) -> Result<ID3D11ShaderResourceView> {
    let first = mips.first().ok_or("the texture has no picture")?;
    let failed = |error| format!("the texture does not fit on the graphics card: {error}");
    if let Packing::Picture(_) = texture.packing {
        let mut pictures = Vec::with_capacity(mips.len());
        for (level, mip) in mips.iter().enumerate() {
            let picture = Picture::decode(&mip.data()?)?;
            // Each level has to be half as large as the one before. The rest is not needed if one is not.
            if level > 0 && (picture.width, picture.height) != half(&pictures[level - 1]) {
                break;
            }
            pictures.push(picture);
        }
        let (width, height) = (pictures[0].width, pictures[0].height);
        let pitch = width as usize * 4;
        if texture.depth > 1 {
            let slice = pitch * height as usize / texture.depth as usize;
            let pixels = Pixels { data: &pictures[0].pixels, pitch, slice };
            let size = [width, height / texture.depth, texture.depth];
            return gpu.cube(size, DXGI_FORMAT_R8G8B8A8_UNORM, &pixels).map_err(failed);
        }
        let level = |picture: &Picture| (picture.width as usize * 4, picture.width, picture.height);
        let levels: Vec<_> = pictures
            .iter()
            .map(|picture| Pixels { data: &picture.pixels, pitch: level(picture).0, slice: 0 })
            .collect();
        return gpu.texture(width, height, DXGI_FORMAT_R8G8B8A8_UNORM, &levels).map_err(failed);
    }

    let mut data = Vec::with_capacity(mips.len());
    for mip in mips {
        let pixels = mip.data()?;
        let (pitch, rows) = texture.format.layout(mip.width, mip.height);
        if pixels.len() < pitch * rows {
            return Err("the texture is not complete".to_owned());
        }
        data.push(if texture.format == Format::Rgb16f {
            // Direct3D has no format with three of these numbers.
            let pixels = pixels.as_chunks::<6>().0.iter();
            let pixels = pixels.flat_map(|&[a, b, c, d, e, f]| [a, b, c, d, e, f, 0x00, 0x3c]);
            (pixels.collect::<Vec<u8>>().into(), pitch / 6 * 8)
        } else {
            (pixels, pitch)
        });
    }
    let mut levels: Vec<_> = data.iter().map(|(data, pitch)| Pixels { data, pitch: *pitch, slice: 0 }).collect();
    // The full set of levels goes down to a single pixel, and Direct3D does not take more than that.
    levels.truncate((u32::BITS - first.width.max(first.height).leading_zeros()) as usize);
    gpu.texture(first.width, first.height, dxgi(texture.format), &levels).map_err(failed)
}

fn half(picture: &Picture) -> (u32, u32) {
    ((picture.width / 2).max(1), (picture.height / 2).max(1))
}

fn dxgi(format: Format) -> DXGI_FORMAT {
    match format {
        Format::Rgba8 => DXGI_FORMAT_R8G8B8A8_UNORM,
        Format::Dxt5 => DXGI_FORMAT_BC3_UNORM,
        Format::Dxt3 => DXGI_FORMAT_BC2_UNORM,
        Format::Dxt1 => DXGI_FORMAT_BC1_UNORM,
        Format::Rg8 => DXGI_FORMAT_R8G8_UNORM,
        Format::R8 => DXGI_FORMAT_R8_UNORM,
        Format::Rg16f => DXGI_FORMAT_R16G16_FLOAT,
        Format::R16f => DXGI_FORMAT_R16_FLOAT,
        Format::Bc7 => DXGI_FORMAT_BC7_UNORM,
        Format::Rgb10a2 => DXGI_FORMAT_R10G10B10A2_UNORM,
        Format::Rgba16f | Format::Rgb16f => DXGI_FORMAT_R16G16B16A16_FLOAT,
    }
}

/// The textures that are in use somewhere in the scene, by their names.
#[derive(Default)]
pub struct Known(RefCell<HashMap<String, Weak<Texture>>>);

impl Known {
    /// The textures that are videos.
    pub fn films(&self) -> Vec<Arc<Texture>> {
        self.0.borrow().values().filter_map(Weak::upgrade).filter(|texture| texture.is_film).collect()
    }
}

/// Hands out textures by name. Their pixels arrive later.
pub struct Textures<'a> {
    files: &'a Files,
    known: &'a Known,
    /// The names that turned out to be of no use, so that each of them is only reported once.
    missing: RefCell<HashSet<String>>,
    queue: Sender<Arc<Texture>>,
    problems: &'a Mutex<Vec<String>>,
}

/// Runs `build` while other threads unpack the textures that it asks for, and returns when all of them are ready.
/// The second result lists what went wrong with single textures, because a scene can do without them.
pub fn with_textures<T>(
    gpu: &Gpu,
    files: &Files,
    known: &Known,
    build: impl FnOnce(&Textures) -> T,
) -> (T, Vec<String>) {
    let problems = Mutex::new(Vec::new());
    let (queue, jobs) = channel();
    let jobs = Mutex::new(jobs);
    let shared = Shared(gpu);
    let threads = std::thread::available_parallelism().map_or(4, |threads| threads.get().clamp(2, 8));
    let result = std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| unpack(&shared, files, &jobs, &problems));
        }
        // The threads end when the queue is gone, which happens at the end of this block.
        build(&Textures { files, known, missing: RefCell::default(), queue, problems: &problems })
    });
    gpu.tidy();
    (result, problems.into_inner().unwrap_or_default())
}

struct Shared<'a>(&'a Gpu);

// The threads only make textures and fill them, and Direct3D allows that from everywhere.
unsafe impl Sync for Shared<'_> {}

fn unpack(gpu: &Shared, files: &Files, jobs: &Mutex<Receiver<Arc<Texture>>>, problems: &Mutex<Vec<String>>) {
    loop {
        let Ok(job) = jobs.lock().expect("no thread panics with the queue").recv() else { break };
        let load = || {
            let data = files.read(&file_name(&job.name))?;
            job.upload(gpu.0, &tex::Texture::read(&data)?)
        };
        if let Err(error) = load() {
            problems.lock().expect("no thread panics with the list").push(error);
        }
    }
}

pub fn file_name(name: &str) -> String {
    format!("materials/{name}.tex")
}

impl Textures<'_> {
    /// Finds a texture by the name that materials use. Nothing is returned for one that is missing or damaged.
    pub fn get(&self, name: &str) -> Option<Arc<Texture>> {
        if let Some(known) = self.known.0.borrow().get(name).and_then(Weak::upgrade) {
            return Some(known);
        }
        if self.missing.borrow().contains(name) {
            return None;
        }
        let load = || {
            let data = self.files.read(&file_name(name))?;
            let texture = tex::Texture::read(&data).map_err(|error| format!("{name}: {error}"))?;
            Ok::<_, String>(Arc::new(Texture::describe(name, &texture)))
        };
        match load() {
            Ok(texture) => {
                // Videos are unpacked while they are played.
                if !texture.is_film {
                    let _ = self.queue.send(texture.clone());
                }
                self.known.0.borrow_mut().insert(name.to_owned(), Arc::downgrade(&texture));
                Some(texture)
            }
            Err(error) => {
                self.problems.lock().expect("no thread panics with the list").push(error);
                self.missing.borrow_mut().insert(name.to_owned());
                None
            }
        }
    }
}
