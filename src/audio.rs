//! Listens to what the computer plays, and works out how loud the low and the high notes are.
//!
//! Wallpapers that move with the music get 64 numbers for the left side and 64 for the right one, from the lowest notes
//! to the highest. They are worked out in the same way as in Wallpaper Engine, as the wallpapers are made for that: from
//! 1280 samples at a time, with ranges that get wider for higher notes, and with a loudness that is evened out, so that
//! quiet music moves a wallpaper as much as loud music.

use std::f32::consts::{PI, TAU};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::{Interface, PWSTR};

/// The loudness of each range of notes, on the left and on the right.
pub type Bands = [[f32; 64]; 2];

/// What wallpapers get to know about the music. The values go from 0 to 1, but they can be a bit higher for a moment.
#[derive(Clone, Copy, Debug)]
pub struct Spectrum {
    pub bands16: [[f32; 16]; 2],
    pub bands32: [[f32; 32]; 2],
    pub bands64: Bands,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self::new([[0.0; 64]; 2])
    }
}

impl Spectrum {
    fn new(bands64: Bands) -> Self {
        fn halved<const FROM: usize, const TO: usize>(bands: [[f32; FROM]; 2]) -> [[f32; TO]; 2] {
            bands.map(|side| std::array::from_fn(|band| side[band * 2].max(side[band * 2 + 1])))
        }
        let bands32 = halved(bands64);
        Self { bands16: halved(bands32), bands32, bands64 }
    }

    pub fn side(&self, bands: usize, right: bool) -> &[f32] {
        let side = usize::from(right);
        match bands {
            16 => &self.bands16[side],
            32 => &self.bands32[side],
            _ => &self.bands64[side],
        }
    }

    pub fn is_silent(&self) -> bool {
        self.bands16.iter().flatten().all(|&loudness| loudness == 0.0)
    }
}

/// What the user can set.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The name that Windows has for a device, or nothing for the one that everything is played with.
    pub device: Option<String>,
    /// A factor for the loudness.
    pub volume: f32,
    /// How loud something has to be before the wallpapers react to it, from 0 to 1.
    pub threshold: f32,
}

static SETTINGS: Mutex<Settings> = Mutex::new(Settings { device: None, volume: 1.0, threshold: 0.0 });

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the settings for all wallpapers.
pub fn set(settings: Settings) {
    *lock(&SETTINGS) = settings;
}

/// Somebody who wants to know what is played. The sound is only recorded while there is one, and only once for all.
pub struct Listener {
    ear: Arc<Ear>,
    /// The loudest note of each group of eight ranges, which changes slowly.
    loudest: [f32; 16],
    /// The values on their way to the ones that were heard, and the last result.
    near: [f32; 128],
    last: [f32; 128],
}

struct Ear(Mutex<Bands>);

impl Default for Listener {
    fn default() -> Self {
        static EAR: Mutex<Weak<Ear>> = Mutex::new(Weak::new());
        let mut shared = lock(&EAR);
        let ear = shared.upgrade().unwrap_or_else(|| {
            let ear = Arc::new(Ear(Mutex::new([[0.0; 64]; 2])));
            let weak = Arc::downgrade(&ear);
            _ = std::thread::Builder::new().name("audio".to_owned()).spawn(move || record(&weak));
            ear
        });
        *shared = Arc::downgrade(&ear);
        Self::with(ear)
    }
}

impl Listener {
    fn with(ear: Arc<Ear>) -> Self {
        Self { ear, loudest: [0.0; 16], near: [0.0; 128], last: [0.0; 128] }
    }

    /// Follows the music for some seconds.
    pub fn listen(&mut self, seconds: f32) -> Spectrum {
        let bands = *lock(&self.ear.0);
        self.follow(&bands, seconds)
    }

    fn follow(&mut self, bands: &Bands, seconds: f32) -> Spectrum {
        let seconds = seconds.min(0.1);
        let bands: [f32; 128] = std::array::from_fn(|band| bands[band / 64][band % 64]);
        let mut peaks: [f32; 16] = std::array::from_fn(|group| highest(&bands[group * 8..][..8]));
        let peak = highest(&peaks);
        if peak < 0.0001 {
            return Spectrum::default();
        }
        if self.loudest[0] < 0.0001 {
            self.loudest = [1.0; 16];
        }
        for (loudest, peak_here) in self.loudest.iter_mut().zip(&mut peaks) {
            let missing = peak_here.max(peak * 0.333) - *loudest;
            *loudest += missing.clamp(-0.5 * seconds, seconds);
        }
        for (band, value) in bands.iter().enumerate() {
            let wanted = value / self.loudest[band / 8].max(0.001);
            self.near[band] += (wanted - self.near[band]) * (20.0 * seconds).min(1.0);
            let most = (40.0 * seconds).min(1.0);
            self.last[band] += (self.near[band] - self.last[band]).clamp(-most, most);
        }
        Spectrum::new(std::array::from_fn(|side| std::array::from_fn(|band| self.last[side * 64 + band])))
    }
}

/// How loud some programs are at the moment, from 0 to 1. `is_meant` gets the number of each process that plays something.
/// The thread has to use COM.
pub fn loudness(is_meant: impl Fn(u32) -> bool) -> f32 {
    let meant = players().into_iter().filter(|(process, _)| is_meant(*process));
    meant.map(|(_, loudness)| loudness).fold(0.0, f32::max)
}

/// The programs that play something, and how loud they are at the moment.
pub fn players() -> Vec<(u32, f32)> {
    let measure = || unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut players = Vec::new();
        for device in 0..devices.GetCount()? {
            let manager: IAudioSessionManager2 = devices.Item(device)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for session in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(session)?.cast()?;
                if session.GetState()? == AudioSessionStateActive {
                    let loudness = session.cast::<IAudioMeterInformation>()?.GetPeakValue()?;
                    players.push((session.GetProcessId()?, loudness));
                }
            }
        }
        Ok::<_, windows::core::Error>(players)
    };
    measure().unwrap_or_default()
}

fn highest(values: &[f32]) -> f32 {
    values.iter().fold(0.0, |highest, value| value.max(highest))
}

/// Records what is played until nobody listens any more.
fn record(ear: &Weak<Ear>) {
    _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    while ear.strong_count() > 0 {
        // Without a device there may be one later.
        let Ok(mut recorder) = Recorder::open() else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        loop {
            // There is no need to look often while nothing is played.
            std::thread::sleep(Duration::from_millis(if recorder.is_silent() { 60 } else { 13 }));
            let Some(ear) = ear.upgrade() else { return };
            match recorder.read() {
                Ok(Some(bands)) => *lock(&ear.0) = bands,
                Ok(None) => {}
                Err(_) => {
                    *lock(&ear.0) = [[0.0; 64]; 2];
                    break;
                }
            }
        }
    }
}

struct Recorder {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    /// How many samples are made into one, as nobody needs to know about notes that nobody hears.
    merged: usize,
    analyzer: Analyzer,
    /// What was heard since the last result, for the left and the right side.
    samples: Vec<[f32; 2]>,
    heard: Instant,
    silent: bool,
    settings: Settings,
    device: String,
    checked: Instant,
}

impl Recorder {
    fn open() -> windows::core::Result<Self> {
        let settings = lock(&SETTINGS).clone();
        unsafe {
            let device = find_device(&settings)?;
            let name = name_of(&device)?;
            let is_microphone = {
                let endpoint: IMMEndpoint = windows::core::Interface::cast(&device)?;
                endpoint.GetDataFlow()? == eCapture
            };
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = Allocated(client.GetMixFormat()?);
            let WAVEFORMATEX { nChannels, nSamplesPerSec, wBitsPerSample, .. } = *format.0;
            if wBitsPerSample != 32 || nChannels == 0 {
                return Err(AUDCLNT_E_UNSUPPORTED_FORMAT.into());
            }
            let flags = if is_microphone { 0 } else { AUDCLNT_STREAMFLAGS_LOOPBACK };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, format.0, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            let merged = (nSamplesPerSec as f32 / 48000.0).round().max(1.0) as usize;
            let rate = nSamplesPerSec as f32 / merged as f32;
            Ok(Self {
                client,
                capture,
                channels: nChannels.into(),
                merged,
                analyzer: Analyzer::new(rate),
                samples: Vec::new(),
                heard: Instant::now(),
                silent: true,
                settings,
                device: name,
                checked: Instant::now(),
            })
        }
    }

    fn is_silent(&self) -> bool {
        self.silent
    }

    /// Reads what was played since the last time. Gives a result when there are enough new samples.
    fn read(&mut self) -> windows::core::Result<Option<Bands>> {
        if self.checked.elapsed() > Duration::from_secs(2) {
            self.checked = Instant::now();
            let settings = lock(&SETTINGS).clone();
            let same = settings.device == self.settings.device;
            if !same || name_of(&find_device(&settings)?)? != self.device {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
            self.settings = settings;
        }
        let mut result = None;
        while unsafe { self.capture.GetNextPacketSize()? } > 0 {
            let (mut data, mut count, mut flags) = (std::ptr::null_mut(), 0, 0);
            unsafe { self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, None)? };
            let quiet = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            if !quiet && !data.is_null() {
                let length = count as usize * self.channels;
                let packet = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), length) };
                self.take(packet, &mut result);
            }
            unsafe { self.capture.ReleaseBuffer(count)? };
        }
        if !self.silent && self.heard.elapsed() > Duration::from_millis(300) {
            self.silent = true;
            self.samples.clear();
            return Ok(Some([[0.0; 64]; 2]));
        }
        Ok(result)
    }

    fn take(&mut self, packet: &[f32], result: &mut Option<Bands>) {
        let threshold = self.settings.threshold.max(f32::EPSILON);
        if packet.iter().all(|sample| sample.abs() < threshold) {
            return;
        }
        (self.heard, self.silent) = (Instant::now(), false);
        let (channels, merged) = (self.channels, self.merged);
        for frames in packet.chunks_exact(channels * merged) {
            let side = |channel: usize| {
                let samples = frames.iter().skip(channel.min(channels - 1)).step_by(channels);
                let sum: f32 = samples.sum();
                if sum.is_finite() { sum / merged as f32 } else { 0.0 }
            };
            self.samples.push([side(0), side(1)]);
            if self.samples.len() == self.analyzer.needed() {
                *result = Some(self.analyzer.analyze(&self.samples, self.settings.volume));
                self.samples.clear();
            }
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        _ = unsafe { self.client.Stop() };
    }
}

/// Something that has to be given back to Windows.
struct Allocated<T>(*mut T);

impl<T> Drop for Allocated<T> {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

fn find_device(settings: &Settings) -> windows::core::Result<IMMDevice> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        if let Some(name) = &settings.device
            && let Ok(device) = devices.GetDevice(&windows::core::HSTRING::from(name))
            && device.GetState()? == DEVICE_STATE_ACTIVE
        {
            return Ok(device);
        }
        devices.GetDefaultAudioEndpoint(eRender, eConsole)
    }
}

fn name_of(device: &IMMDevice) -> windows::core::Result<String> {
    let name: PWSTR = unsafe { device.GetId()? };
    let name = Allocated(name.0);
    Ok(unsafe { PWSTR(name.0).to_string() }.unwrap_or_default())
}

/// Splits sound into notes.
struct Analyzer {
    /// The number of samples that are looked at, including the silence behind the ones that were heard.
    size: usize,
    /// Points on a circle, one for each sample.
    circle: Vec<[f32; 2]>,
    /// For each note that is used the range that it belongs to, and how much it counts.
    notes: Vec<(usize, f32)>,
}

impl Analyzer {
    fn new(rate: f32) -> Self {
        // A size like this can be split into small parts again and again, which makes the work quick.
        let size = if rate > 33000.0 {
            1920
        } else if rate > 16500.0 {
            960
        } else {
            480
        };
        let circle = (0..size).map(|index| {
            let (sine, cosine) = (TAU * index as f32 / size as f32).sin_cos();
            [cosine, -sine]
        });
        let last = size / 3 - 1;
        let mut band = 0;
        let notes = (0..last).map(|note| {
            let place = note as f32 / last as f32;
            // Low notes would jump over some of the ranges.
            band = ((place.powf(0.25) * 64.0) as usize).min(63).min(if note == 0 { 0 } else { band + 1 });
            (band, 0.501 - 0.499 * (PI * place).cos())
        });
        Self { size, circle: circle.collect(), notes: notes.collect() }
    }

    /// The number of samples for one result.
    fn needed(&self) -> usize {
        self.size - self.size / 3
    }

    fn analyze(&self, samples: &[[f32; 2]], volume: f32) -> Bands {
        let mut input = samples.to_vec();
        input.resize(self.size, [0.0; 2]);
        let mut waves = vec![[0.0; 2]; self.size];
        self.split(&input, 1, &mut waves);
        let mut bands = [[0.0_f32; 64]; 2];
        let scale = 127.0 * volume * 0.001 * 2.0 / 3.0;
        for (index, &(band, weight)) in self.notes.iter().enumerate() {
            // Both sides were worked out at once, as the two parts of a complex number.
            let (note, mirrored) = (waves[index + 1], waves[self.size - index - 1]);
            let left = [note[0] + mirrored[0], note[1] - mirrored[1]];
            let right = [note[1] + mirrored[1], mirrored[0] - note[0]];
            for (side, wave) in [left, right].into_iter().enumerate() {
                let loudness = (wave[0] * wave[0] + wave[1] * wave[1]) / 4.0;
                let loudness = (loudness * weight).sqrt() * scale;
                bands[side][band] = bands[side][band].max(loudness);
            }
        }
        bands
    }

    /// A Fourier transform of every `step`th of the samples.
    fn split(&self, samples: &[[f32; 2]], step: usize, waves: &mut [[f32; 2]]) {
        let size = waves.len();
        let Some(parts) = [2, 3, 5].into_iter().find(|parts| size.is_multiple_of(*parts)) else {
            waves[0] = samples[0];
            return;
        };
        let part = size / parts;
        for (index, waves) in waves.chunks_exact_mut(part).enumerate() {
            self.split(&samples[index * step..], step * parts, waves);
        }
        for wave in 0..part {
            let mut legs = [[0.0; 2]; 5];
            for (index, leg) in legs[..parts].iter_mut().enumerate() {
                *leg = turned(waves[index * part + wave], self.circle[index * wave * step]);
            }
            if parts == 2 {
                let [first, second, ..] = legs;
                waves[wave] = [first[0] + second[0], first[1] + second[1]];
                waves[part + wave] = [first[0] - second[0], first[1] - second[1]];
                continue;
            }
            for result in 0..parts {
                let legs = legs[..parts].iter().enumerate();
                let legs = legs.map(|(index, &leg)| turned(leg, self.circle[index * result * part * step % self.size]));
                waves[result * part + wave] = legs.fold([0.0; 2], |sum, leg| [sum[0] + leg[0], sum[1] + leg[1]]);
            }
        }
    }
}

/// The product of two complex numbers.
fn turned([a, b]: [f32; 2], [c, d]: [f32; 2]) -> [f32; 2] {
    [a * c - b * d, a * d + b * c]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sound_like_the_definition_says() {
        let analyzer = Analyzer::new(16000.0);
        assert_eq!((analyzer.size, analyzer.needed()), (480, 320));
        let samples: Vec<[f32; 2]> =
            (0..480).map(|index| [(index * index % 17) as f32 - 8.0, (index * 7 % 13) as f32]).collect();
        let mut waves = vec![[0.0; 2]; 480];
        analyzer.split(&samples, 1, &mut waves);
        for wave in [0, 1, 7, 160, 333, 479] {
            let parts = samples.iter().enumerate();
            let parts = parts.map(|(index, &sample)| turned(sample, analyzer.circle[index * wave % 480]));
            let sum = parts.fold([0.0; 2], |sum: [f32; 2], part| [sum[0] + part[0], sum[1] + part[1]]);
            assert!((sum[0] - waves[wave][0]).abs() < 0.05 && (sum[1] - waves[wave][1]).abs() < 0.05, "{wave}");
        }
    }

    #[test]
    fn finds_notes_on_their_side() {
        let analyzer = Analyzer::new(48000.0);
        let sine = |index: usize, frequency: f32| (TAU * frequency * index as f32 / 48000.0).sin() * 0.5;
        let samples: Vec<_> = (0..analyzer.needed()).map(|index| [sine(index, 100.0), sine(index, 5000.0)]).collect();
        let [left, right] = analyzer.analyze(&samples, 1.0);
        let loudest = |side: &[f32; 64]| (0..64).max_by(|&a, &b| side[a].total_cmp(&side[b]));
        // The low notes have a range for each 25 Hz, and the high ones share theirs.
        assert_eq!(loudest(&left), Some(3));
        assert_eq!(loudest(&right), Some((64.0 * (199.0_f32 / 639.0).powf(0.25)) as usize));
        // Nothing goes over to the other side.
        assert!(left[47] < right[47] / 50.0 && right[3] < left[3] / 50.0);
        assert_eq!(analyzer.notes.last().map(|note| note.0), Some(63));
    }

    #[test]
    fn evens_out_the_loudness() {
        let hear = |loudness: f32| {
            let mut listener = Listener::with(Arc::new(Ear(Mutex::new([[0.0; 64]; 2]))));
            assert!(listener.listen(0.03).is_silent());
            let mut bands = [[loudness / 2.0; 64]; 2];
            bands[0][5] = loudness;
            (0..200).map(|_| listener.follow(&bands, 0.03)).last().unwrap_or_default()
        };
        for loudness in [0.05, 0.5, 2.0] {
            let spectrum = hear(loudness);
            assert!((spectrum.bands64[0][5] - 1.0).abs() < 0.01, "{loudness}: {:?}", spectrum.bands64[0][5]);
            assert!((spectrum.bands16[0][1] - 1.0).abs() < 0.01 && spectrum.bands32[0][0] < 0.51);
        }
    }

    #[test]
    fn hears_without_a_device() {
        // There may be no device at all, but asking is never a problem.
        let mut listener = Listener::default();
        std::thread::sleep(Duration::from_millis(100));
        assert!(listener.listen(0.1).side(16, true).iter().all(|value| value.is_finite()));
    }
}
