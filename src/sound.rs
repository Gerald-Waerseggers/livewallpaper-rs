//! Plays sound files.
//!
//! Short sounds are unpacked once and then kept, so that they can start at any moment. Long ones are unpacked piece by
//! piece while they are played, and start again without a gap. XAudio2 mixes everything and gives it to the speakers. It
//! also follows when the user chooses other ones.

use crate::Result;
use crate::mapped::Contents;
use crate::video::Platform;
use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use windows::Win32::Media::Audio::XAudio2::*;
use windows::Win32::Media::Audio::{AudioCategory_Other, WAVEFORMATEX};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{GUID, HRESULT, PCWSTR, s, w};

/// Sounds up to this length in seconds are kept as a whole.
const SHORT: f64 = 5.0;

/// How long the pieces of long sounds are, and how much of a sound is unpacked before it is needed.
const PIECE: f64 = 0.25;
const AHEAD: f64 = 1.5;

/// The stream of a file that is read. It is the first one with sound.
const STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/// Where all sounds go.
pub struct Speaker {
    engine: IXAudio2,
    output: IXAudio2MasteringVoice,
    channels: u32,
    /// The number of sounds that are playing. Without any, nothing has to be mixed.
    playing: Cell<usize>,
    _platform: Platform,
}

impl Speaker {
    pub fn open() -> Result<Rc<Self>> {
        type Create = unsafe extern "system" fn(*mut Option<IXAudio2>, u32, u32) -> HRESULT;
        let open = || unsafe {
            // This is only loaded for wallpapers that have sounds.
            let library = LoadLibraryExW(w!("xaudio2_9.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let create = GetProcAddress(library, s!("XAudio2Create")).ok_or_else(windows::core::Error::from_thread)?;
            let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create);
            let platform = Platform::start()?;
            let mut engine = None;
            create(&mut engine, 0, XAUDIO2_USE_DEFAULT_PROCESSOR).ok()?;
            let engine: IXAudio2 = engine.ok_or_else(windows::core::Error::empty)?;
            engine.StopEngine();
            let mut output = None;
            engine.CreateMasteringVoice(
                &mut output,
                XAUDIO2_DEFAULT_CHANNELS,
                XAUDIO2_DEFAULT_SAMPLERATE,
                0,
                PCWSTR::null(),
                None,
                AudioCategory_Other,
            )?;
            let output = output.ok_or_else(windows::core::Error::empty)?;
            let channels = output.GetVoiceDetails().InputChannels;
            Ok(Rc::new(Self { engine, output, channels, playing: Cell::new(0), _platform: platform }))
        };
        open().map_err(|error: windows::core::Error| format!("there is nothing that plays sound: {}", error.message()))
    }

    fn count(&self, change: isize) {
        let playing = self.playing.get().saturating_add_signed(change);
        match (self.playing.replace(playing), playing) {
            // When this fails, nothing is heard until the speakers are opened again.
            (0, 1) => _ = unsafe { self.engine.StartEngine() },
            (1, 0) => unsafe { self.engine.StopEngine() },
            _ => {}
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe { self.output.DestroyVoice() };
    }
}

/// A sound file that can be played any number of times, but only once at a time.
pub struct Sound {
    // The voice has to go first, because it still looks at the data.
    voice: Option<Voice>,
    source: Source,
    /// A `WAVEFORMATEX` with everything that comes after it.
    format: Vec<u8>,
    speaker: Rc<Speaker>,
}

enum Source {
    Whole(Vec<u8>),
    Long(Reader),
}

/// A sound while it is played.
struct Voice {
    voice: IXAudio2SourceVoice,
    /// What has been given to XAudio2, which still needs it.
    pieces: VecDeque<Vec<u8>>,
    looped: bool,
    /// Whether nothing more comes.
    complete: bool,
    paused: bool,
    volume: f32,
    speaker: Rc<Speaker>,
}

impl Sound {
    pub fn open(speaker: &Rc<Speaker>, file: &Contents) -> Result<Self> {
        let mut reader = Reader::open(file)?;
        let format = reader.format.clone();
        let source = if reader.duration > 0.0 && reader.duration <= SHORT {
            let mut whole = Vec::with_capacity((reader.duration * reader.speed as f64) as usize + 4096);
            while reader.read(&mut whole)? {}
            Source::Whole(whole)
        } else {
            Source::Long(reader)
        };
        Ok(Self { voice: None, source, format, speaker: speaker.clone() })
    }

    /// Plays from the start.
    pub fn start(&mut self, volume: f32, looped: bool) -> Result<()> {
        self.stop();
        if let Source::Long(reader) = &mut self.source {
            reader.restart()?;
        }
        let mut voice = None;
        let format = self.format.as_ptr().cast::<WAVEFORMATEX>();
        let create = unsafe {
            self.speaker.engine.CreateSourceVoice(&mut voice, format, 0, XAUDIO2_DEFAULT_FREQ_RATIO, None, None, None)
        };
        create.map_err(failed)?;
        let mut voice = Voice {
            voice: voice.ok_or("the sound has no voice")?,
            pieces: VecDeque::new(),
            looped,
            complete: false,
            paused: true,
            volume: 1.0,
            speaker: self.speaker.clone(),
        };
        voice.set_volume(volume);
        if let Source::Whole(data) = &self.source {
            voice.submit(data, if looped { XAUDIO2_LOOP_INFINITE } else { 0 }).map_err(failed)?;
            voice.complete = true;
        }
        self.voice = Some(voice);
        self.advance()?;
        self.pause(false);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.voice = None;
    }

    pub fn pause(&mut self, paused: bool) {
        if let Some(voice) = &mut self.voice {
            voice.pause(paused);
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        if let Some(voice) = &mut self.voice {
            voice.set_volume(volume);
        }
    }

    /// How loud the sound is on the left and on the right side.
    pub fn set_sides(&mut self, sides: [f32; 2]) {
        let Some(voice) = &self.voice else { return };
        let from = u32::from(unsafe { &*self.format.as_ptr().cast::<WAVEFORMATEX>() }.nChannels);
        let to = self.speaker.channels;
        if to < 2 {
            return;
        }
        // There is a row for each speaker, with the part of each channel of the file.
        let mut levels = vec![0.0; (from * to) as usize];
        for (side, level) in sides.into_iter().enumerate() {
            let channel = if from > 1 { side } else { 0 };
            levels[side * from as usize + channel] = level;
        }
        _ = unsafe { voice.voice.SetOutputMatrix(None, from, to, levels.as_ptr(), XAUDIO2_COMMIT_NOW) };
    }

    /// The number of samples that have been heard since the start. It stands still when the speakers are gone.
    pub fn progress(&self) -> u64 {
        self.voice.as_ref().map_or(0, |voice| voice.state(0).SamplesPlayed)
    }

    /// Unpacks what is needed next, which has to be done about once in a second at least. Says whether the sound is
    /// still played.
    pub fn advance(&mut self) -> Result<bool> {
        let Some(voice) = &mut self.voice else { return Ok(false) };
        let queued = voice.state(XAUDIO2_VOICE_NOSAMPLESPLAYED).BuffersQueued as usize;
        let done = voice.pieces.len().saturating_sub(queued);
        voice.pieces.drain(..done);
        let Source::Long(reader) = &mut self.source else { return Ok(queued > 0) };
        let size = |seconds: f64| (seconds * f64::from(reader.speed)) as usize;
        let (enough, ahead) = (size(PIECE), size(AHEAD));
        let mut waiting: usize = voice.pieces.iter().map(Vec::len).sum();
        let mut is_first = true;
        // One piece for each picture is enough to get far ahead, and does not hold the picture up.
        while !voice.complete && (waiting < enough || is_first && waiting < ahead) {
            is_first = false;
            let mut piece = Vec::with_capacity(enough + enough / 4);
            let mut is_over = false;
            while !is_over && piece.len() < enough {
                is_over = !reader.read(&mut piece)?;
            }
            if is_over && voice.looped {
                reader.restart()?;
            }
            if piece.is_empty() {
                // A file without any sound would be read forever.
                voice.complete = !voice.looped || waiting == 0;
                continue;
            }
            voice.complete = is_over && !voice.looped;
            voice.submit(&piece, 0).map_err(failed)?;
            waiting += piece.len();
            voice.pieces.push_back(piece);
        }
        Ok(!voice.pieces.is_empty())
    }
}

impl Voice {
    fn state(&self, flags: u32) -> XAUDIO2_VOICE_STATE {
        let mut state = XAUDIO2_VOICE_STATE::default();
        unsafe { self.voice.GetState(&mut state, flags) };
        state
    }

    /// The data has to stay where it is until it has been played, or the voice is gone.
    fn submit(&self, data: &[u8], repeats: u32) -> windows::core::Result<()> {
        let buffer = XAUDIO2_BUFFER {
            AudioBytes: data.len() as u32,
            pAudioData: data.as_ptr(),
            LoopCount: repeats,
            ..Default::default()
        };
        unsafe { self.voice.SubmitSourceBuffer(&buffer, None) }
    }

    fn pause(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        let result = unsafe {
            if paused { self.voice.Stop(0, XAUDIO2_COMMIT_NOW) } else { self.voice.Start(0, XAUDIO2_COMMIT_NOW) }
        };
        if result.is_ok() {
            self.paused = paused;
            self.speaker.count(if paused { -1 } else { 1 });
        }
    }

    fn set_volume(&mut self, volume: f32) {
        if volume != self.volume && unsafe { self.voice.SetVolume(volume, XAUDIO2_COMMIT_NOW) }.is_ok() {
            self.volume = volume;
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.pause(true);
        // This waits until nothing looks at the data any more.
        unsafe { self.voice.DestroyVoice() };
    }
}

/// Unpacks a file.
struct Reader {
    reader: IMFSourceReader,
    format: Vec<u8>,
    /// The number of bytes for one second.
    speed: u32,
    /// The length in seconds, or 0 if the file does not say it.
    duration: f64,
    _platform: Platform,
}

impl Reader {
    fn open(file: &Contents) -> Result<Self> {
        let open = || unsafe {
            let platform = Platform::start()?;
            let bytes = MFCreateMFByteStreamOnStream(&file.stream())?;
            let reader = MFCreateSourceReaderFromByteStream(&bytes, None)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(STREAM, true)?;
            let choose = |format: &GUID| {
                let kind = MFCreateMediaType()?;
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                kind.SetGUID(&MF_MT_SUBTYPE, format)?;
                reader.SetCurrentMediaType(STREAM, None, &kind)
            };
            choose(&MFAudioFormat_PCM).or_else(|_| choose(&MFAudioFormat_Float))?;
            let (mut format, mut size) = (std::ptr::null_mut::<WAVEFORMATEX>(), 0);
            let kind = reader.GetCurrentMediaType(STREAM)?;
            MFCreateWaveFormatExFromMFMediaType(&kind, &mut format, Some(&mut size), 0)?;
            let bytes = std::slice::from_raw_parts(format.cast::<u8>(), size as usize).to_vec();
            let speed = (*format).nAvgBytesPerSec.max(1);
            CoTaskMemFree(Some(format.cast::<c_void>()));
            let duration = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok();
            let duration = duration.and_then(|value| u64::try_from(&value).ok()).unwrap_or_default();
            Ok(Self { reader, format: bytes, speed, duration: duration as f64 / 1e7, _platform: platform })
        };
        open().map_err(|error: windows::core::Error| format!("Windows cannot play this sound: {}", error.message()))
    }

    /// Adds the next few milliseconds. Says whether there is more.
    fn read(&mut self, target: &mut Vec<u8>) -> Result<bool> {
        let (mut flags, mut sample) = (0, None);
        let mut read = || unsafe {
            self.reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = &sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                target.extend_from_slice(std::slice::from_raw_parts(data, length as usize));
                buffer.Unlock()?;
            }
            Ok(())
        };
        read().map_err(|error: windows::core::Error| format!("the sound is damaged: {}", error.message()))?;
        Ok(flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0)
    }

    fn restart(&mut self) -> Result<()> {
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(0_i64)) }.map_err(failed)
    }
}

fn failed(error: windows::core::Error) -> String {
    format!("the sound cannot be played: {}", error.message())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::Duration;

    /// A file with a tone that is too quiet for people.
    pub fn tone(seconds: f32) -> Vec<u8> {
        let samples = (44100.0 * seconds) as u32;
        let mut file = b"RIFF".to_vec();
        file.extend((36 + samples * 2).to_le_bytes());
        file.extend(b"WAVEfmt ");
        for number in [16, 1 << 16 | 1, 44100, 88200, 16 << 16 | 2] {
            file.extend(u32::to_le_bytes(number));
        }
        file.extend(b"data");
        file.extend((samples * 2).to_le_bytes());
        file.extend((0..samples).flat_map(|at| (((at as f32 * 0.05).sin() * 8.0) as i16).to_le_bytes()));
        file
    }

    #[test]
    fn plays_short_and_long_sounds() {
        // There may be a computer without any speakers.
        let Ok(speaker) = Speaker::open() else { return };
        let mut short = Sound::open(&speaker, &tone(0.1).into()).unwrap();
        assert!(matches!(&short.source, Source::Whole(data) if data.len() == 8820));
        let mut long = Sound::open(&speaker, &tone(5.5).into()).unwrap();
        assert!(matches!(long.source, Source::Long(_)));
        assert!(!short.advance().unwrap());
        short.start(0.5, false).unwrap();
        long.start(0.5, true).unwrap();
        assert_eq!(speaker.playing.get(), 2);
        assert!(short.advance().unwrap() && long.advance().unwrap());
        std::thread::sleep(Duration::from_millis(300));
        assert!(!short.advance().unwrap() && long.advance().unwrap());
        assert!(long.progress() > 4410);
        // It is only unpacked as far as it is needed soon.
        for _ in 0..20 {
            long.advance().unwrap();
        }
        let size: usize = long.voice.as_ref().unwrap().pieces.iter().map(Vec::len).sum();
        assert!((88200..88200 * 2).contains(&size), "{size}");
        short.stop();
        long.pause(true);
        assert_eq!(speaker.playing.get(), 0);
    }
}
