//! Finds out what the user listens to.
//!
//! Music and video players tell Windows the title, the artist and a picture, and Windows shows them next to its volume
//! control. Wallpapers can show them too, and take their own colors from the picture.

use crate::picture::Picture;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Media::MediaPlaybackType;
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

/// The numbers are the ones that wallpapers know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Playback {
    #[default]
    Stopped = 0,
    Playing = 1,
    Paused = 2,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genres: String,
    /// "music", "video", "image" or nothing.
    pub kind: &'static str,
}

/// Where the player is, in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timeline {
    pub position: f64,
    pub duration: f64,
}

/// The picture of a song.
pub struct Cover {
    /// The file as it came from the player.
    pub file: Vec<u8>,
    pub picture: Picture,
    pub colors: Colors,
}

/// Something that has changed.
pub enum News {
    /// Whether wallpapers may know anything.
    Enabled(bool),
    Song(Song),
    Cover(Option<Arc<Cover>>),
    Playback(Playback),
    Timeline(Timeline),
}

/// What the user can set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    /// Players that wallpapers never hear of, by a part of the names that Windows has for them.
    pub blocked: Vec<String>,
}

static SETTINGS: Mutex<Settings> = Mutex::new(Settings { enabled: true, blocked: Vec::new() });
static BOARD: Mutex<Weak<Board>> = Mutex::new(Weak::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the settings for all wallpapers.
pub fn set(settings: Settings) {
    *lock(&SETTINGS) = settings;
    if let Some(board) = lock(&BOARD).upgrade() {
        _ = lock(&board.changes).send(Change::Players);
    }
}

/// Somebody who wants to know what is played. The players are only watched while there is one.
pub struct Listener {
    board: Arc<Board>,
    seen: [u32; 5],
}

/// Everything that is known, for all listeners.
struct Board {
    media: Mutex<Media>,
    changes: Mutex<Sender<Change>>,
}

#[derive(Default)]
struct Media {
    enabled: bool,
    song: Song,
    cover: Option<Arc<Cover>>,
    playback: Playback,
    timeline: Timeline,
    /// How often each of them has changed.
    versions: [u32; 5],
}

enum Change {
    Players,
    Song,
    Playback,
    Timeline,
    End,
}

impl Drop for Board {
    fn drop(&mut self) {
        _ = lock(&self.changes).send(Change::End);
    }
}

impl Default for Listener {
    fn default() -> Self {
        let mut shared = lock(&BOARD);
        let board = shared.upgrade().unwrap_or_else(|| {
            let (sender, receiver) = channel();
            let board = Arc::new(Board { media: Mutex::default(), changes: Mutex::new(sender.clone()) });
            let weak = Arc::downgrade(&board);
            _ = std::thread::Builder::new().name("media".to_owned()).spawn(move || {
                _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                // Without this service of Windows there is nothing to hear of.
                _ = watch(&weak, &sender, &receiver);
            });
            board
        });
        *shared = Arc::downgrade(&board);
        Self { board, seen: [0; 5] }
    }
}

impl Listener {
    /// What has changed since the last call. The first time, this is everything that is known.
    pub fn news(&mut self) -> Vec<News> {
        let media = lock(&self.board.media);
        let mut news = Vec::new();
        for (index, (seen, version)) in self.seen.iter_mut().zip(media.versions).enumerate() {
            if *seen == version {
                continue;
            }
            *seen = version;
            news.push(match index {
                0 => News::Enabled(media.enabled),
                1 => News::Song(media.song.clone()),
                2 => News::Cover(media.cover.clone()),
                3 => News::Playback(media.playback),
                _ => News::Timeline(media.timeline),
            });
        }
        news
    }
}

/// Follows the players until nobody listens any more.
fn watch(board: &Weak<Board>, sender: &Sender<Change>, changes: &Receiver<Change>) -> windows::core::Result<()> {
    let manager = Manager::RequestAsync()?.join()?;
    let told = sender.clone();
    let current = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        _ = told.send(Change::Players);
        Ok(())
    }))?;
    let told = sender.clone();
    let others = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        _ = told.send(Change::Players);
        Ok(())
    }))?;
    let mut player: Option<Player> = None;
    let [mut players, mut song, mut playback, mut timeline] = [true; 4];
    'watching: loop {
        let settings = lock(&SETTINGS).clone();
        if players || playback {
            let found = if settings.enabled { choose(&manager, &settings.blocked) } else { None };
            if found != player.as_ref().map(|player| player.session.clone()) {
                player = found.and_then(|session| Player::new(session, sender).ok());
                [song, playback, timeline] = [true; 3];
            }
        }
        // Whatever takes long is done before the others have to wait for it.
        let session = player.as_ref().map(|player| &player.session);
        let new_song = song.then(|| session.and_then(|session| read_song(session).ok()).unwrap_or_default());
        {
            let Some(board) = board.upgrade() else { break };
            let old = lock(&board.media).cover.clone();
            let cover = new_song.as_ref().map(|(_, file)| match (file, old) {
                (Some(file), Some(old)) if old.file == *file => Some(old),
                (Some(file), _) => Cover::new(file.clone()).map(Arc::new),
                (None, _) => None,
            });
            let mut media = lock(&board.media);
            let Media { versions, .. } = &mut *media;
            let first = versions[0] == 0;
            let mut changed = [first; 5];
            changed[0] |= media.enabled != settings.enabled;
            media.enabled = settings.enabled;
            if let Some((song, _)) = new_song {
                changed[1] |= media.song != song;
                media.song = song;
            }
            if let Some(cover) = cover {
                let same = match (&cover, &media.cover) {
                    (Some(new), Some(old)) => Arc::ptr_eq(new, old),
                    (None, None) => true,
                    _ => false,
                };
                changed[2] |= !same;
                media.cover = cover;
            }
            if playback {
                let state = session.map(read_playback).unwrap_or_default();
                changed[3] |= media.playback != state;
                media.playback = state;
            }
            if timeline || playback {
                let place = session.and_then(|session| read_timeline(session).ok()).unwrap_or_default();
                changed[4] |= media.timeline != place;
                media.timeline = place;
            }
            for (version, changed) in media.versions.iter_mut().zip(changed) {
                *version += u32::from(changed);
            }
        }
        [players, song, playback, timeline] = [false; 4];
        let mut wait = Duration::MAX;
        // Players tell several things one after the other when a new song starts.
        while let Ok(change) = changes.recv_timeout(wait) {
            match change {
                Change::Players => players = true,
                Change::Song => song = true,
                Change::Playback => playback = true,
                Change::Timeline => timeline = true,
                Change::End => break 'watching,
            }
            wait = Duration::from_millis(40);
        }
    }
    drop(player);
    manager.RemoveCurrentSessionChanged(current)?;
    manager.RemoveSessionsChanged(others)
}

/// The player that Windows shows, unless it is blocked or silent while another one plays.
fn choose(manager: &Manager, blocked: &[String]) -> Option<Session> {
    let is_allowed = |session: &Session| {
        let name = session.SourceAppUserModelId().unwrap_or_default().to_string().to_lowercase();
        !blocked.iter().any(|word| !word.is_empty() && name.contains(&word.to_lowercase()))
    };
    let mut sessions: Vec<Session> = manager.GetCurrentSession().into_iter().collect();
    sessions.extend(manager.GetSessions().into_iter().flatten());
    sessions.retain(is_allowed);
    let playing = sessions.iter().position(|session| read_playback(session) == Playback::Playing);
    (!sessions.is_empty()).then(|| sessions.swap_remove(playing.unwrap_or(0)))
}

/// The names that Windows has for the players that are open now.
pub fn players() -> Vec<String> {
    let names = || -> windows::core::Result<Vec<String>> {
        let sessions = Manager::RequestAsync()?.join()?.GetSessions()?;
        Ok(sessions.into_iter().filter_map(|session| Some(session.SourceAppUserModelId().ok()?.to_string())).collect())
    };
    names().unwrap_or_default()
}

/// A player whose changes are followed.
struct Player {
    session: Session,
    tokens: [i64; 3],
}

impl Player {
    fn new(session: Session, sender: &Sender<Change>) -> windows::core::Result<Self> {
        let [song, playback, timeline] = [0; 3].map(|_| sender.clone());
        let tokens = [
            session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                _ = song.send(Change::Song);
                Ok(())
            }))?,
            session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                _ = playback.send(Change::Playback);
                Ok(())
            }))?,
            session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                _ = timeline.send(Change::Timeline);
                Ok(())
            }))?,
        ];
        Ok(Self { session, tokens })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

fn read_song(session: &Session) -> windows::core::Result<(Song, Option<Vec<u8>>)> {
    let found = session.TryGetMediaPropertiesAsync()?.join()?;
    let genres: Vec<_> = found.Genres().into_iter().flatten().map(|genre| genre.to_string()).collect();
    let kind = match found.PlaybackType().and_then(|kind| kind.Value()) {
        Ok(MediaPlaybackType::Music) => "music",
        Ok(MediaPlaybackType::Video) => "video",
        Ok(MediaPlaybackType::Image) => "image",
        _ => "",
    };
    let song = Song {
        title: found.Title()?.to_string(),
        subtitle: found.Subtitle()?.to_string(),
        artist: found.Artist()?.to_string(),
        album: found.AlbumTitle()?.to_string(),
        album_artist: found.AlbumArtist()?.to_string(),
        genres: genres.join(", "),
        kind,
    };
    let file = found.Thumbnail().and_then(|picture| read_file(&picture)).ok();
    Ok((song, file.filter(|file| !file.is_empty())))
}

fn read_file(picture: &IRandomAccessStreamReference) -> windows::core::Result<Vec<u8>> {
    /// No picture of a song is this large.
    const LIMIT: u64 = 64 << 20;
    let stream = picture.OpenReadAsync()?.join()?;
    let size = stream.Size()?.min(LIMIT) as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let mut file = vec![0; reader.LoadAsync(size)?.join()? as usize];
    reader.ReadBytes(&mut file)?;
    Ok(file)
}

fn read_playback(session: &Session) -> Playback {
    match session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()) {
        Ok(Status::Playing) => Playback::Playing,
        Ok(Status::Paused | Status::Changing) => Playback::Paused,
        _ => Playback::Stopped,
    }
}

fn read_timeline(session: &Session) -> windows::core::Result<Timeline> {
    let seconds = |ticks: i64| ticks as f64 / 1e7;
    let found = session.GetTimelineProperties()?;
    let start = found.StartTime()?.Duration;
    let duration = seconds(found.EndTime()?.Duration - start).max(0.0);
    let mut position = seconds(found.Position()?.Duration - start);
    let info = session.GetPlaybackInfo()?;
    if info.PlaybackStatus()? == Status::Playing {
        // Many players only say where they are when they start.
        let now = unsafe { GetSystemTimeAsFileTime() };
        let now = (i64::from(now.dwHighDateTime) << 32) | i64::from(now.dwLowDateTime);
        let age = seconds(now - found.LastUpdatedTime()?.UniversalTime);
        if (0.0..86400.0).contains(&age) {
            position += age * info.PlaybackRate().and_then(|rate| rate.Value()).unwrap_or(1.0);
        }
    }
    Ok(Timeline { position: position.clamp(0.0, duration), duration })
}

impl Cover {
    /// More than this is never needed, not even on a large screen.
    const LARGEST: u32 = 1024;

    pub fn new(file: Vec<u8>) -> Option<Self> {
        let picture = Picture::decode_within(&file, Self::LARGEST).ok()?;
        let colors = Colors::of(&picture);
        Some(Self { file, picture, colors })
    }

    /// The picture as an address for web pages.
    pub fn address(&self) -> String {
        let kind = match &self.file[..] {
            [0xff, 0xd8, ..] => "jpeg",
            [b'G', b'I', b'F', ..] => "gif",
            [b'B', b'M', ..] => "bmp",
            [b'R', b'I', b'F', b'F', ..] => "webp",
            _ => "png",
        };
        format!("data:image/{kind};base64,{}", base64(&self.file))
    }
}

fn base64(data: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(data.len().div_ceil(3) * 4);
    for bytes in data.chunks(3) {
        let bits = bytes.iter().chain(&[0, 0]).take(3).fold(0, |bits, &byte| bits << 8 | u32::from(byte));
        for index in 0..4 {
            let sign = SIGNS[(bits >> (18 - index * 6)) as usize & 63];
            text.push(if index <= bytes.len() { char::from(sign) } else { '=' });
        }
    }
    text
}

/// The colors that a picture consists of, as red, green and blue from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub primary: [f32; 3],
    pub secondary: [f32; 3],
    pub tertiary: [f32; 3],
    /// A color that can be read on the first one. It is one of the others if possible.
    pub text: [f32; 3],
    /// Black or white, whatever can be read better on the first one.
    pub contrast: [f32; 3],
}

impl Default for Colors {
    fn default() -> Self {
        let [black, white] = [[0.0; 3], [1.0; 3]];
        Self { primary: black, secondary: black, tertiary: black, text: white, contrast: white }
    }
}

impl Colors {
    /// How many groups of similar colors are looked for.
    const GROUPS: usize = 6;
    /// The contrast that texts need to be easy to read.
    const READABLE: f32 = 4.5;

    pub fn of(picture: &Picture) -> Self {
        // A few thousand points are enough to know a picture.
        let (width, height) = (picture.width as usize, picture.height as usize);
        let step = (width.max(height) / 64).max(1);
        let places =
            (step / 2..height).step_by(step).flat_map(|y| (step / 2..width).step_by(step).map(move |x| (x, y)));
        let points: Vec<[f32; 3]> = places
            .map(|(x, y)| &picture.pixels[(y * width + x) * 4..][..4])
            .filter(|pixel| pixel[3] >= 128)
            .map(|pixel| perceived([0, 1, 2].map(|channel| f32::from(pixel[channel]) / 255.0)))
            .collect();
        let mut groups = group(&points, Self::GROUPS);
        groups.sort_by_key(|group| std::cmp::Reverse(group.1));
        // The others have to be common, and differ from those that were chosen before.
        let mut chosen: Vec<[f32; 3]> = groups.first().map(|group| group.0).into_iter().collect();
        while !chosen.is_empty() && chosen.len() < 3 {
            let value = |&(color, count): &([f32; 3], usize)| {
                let difference = chosen.iter().map(|&other| distance(color, other)).fold(f32::MAX, f32::min);
                (count as f32).sqrt() * difference
            };
            let best = groups.iter().max_by(|a, b| value(a).total_cmp(&value(b))).map(|group| group.0);
            chosen.extend(best);
        }
        let [primary, secondary, tertiary] = match chosen[..] {
            [a, b, c] => [a, b, c].map(shown),
            _ => [[0.0; 3]; 3],
        };
        let black_or_white = [[0.0; 3], [1.0; 3]];
        let is_light = contrast(primary, [0.0; 3]) > contrast(primary, [1.0; 3]);
        let strongest = black_or_white[usize::from(!is_light)];
        let readable = [secondary, tertiary].into_iter().find(|&color| contrast(primary, color) >= Self::READABLE);
        Self { primary, secondary, tertiary, text: readable.unwrap_or(strongest), contrast: strongest }
    }
}

/// Splits points into groups of near ones. Gives the middle and the size of each of them.
fn group(points: &[[f32; 3]], count: usize) -> Vec<([f32; 3], usize)> {
    let Some(&first) = points.first() else { return Vec::new() };
    // The groups start with colors that are as different as possible.
    let mut middles = vec![first];
    while middles.len() < count {
        let away = |point: &[f32; 3]| middles.iter().map(|&middle| distance(*point, middle)).fold(f32::MAX, f32::min);
        match points.iter().map(|point| (point, away(point))).max_by(|a, b| a.1.total_cmp(&b.1)) {
            Some((point, away)) if away > 0.02 => middles.push(*point),
            _ => break,
        }
    }
    let mut groups = Vec::new();
    for _ in 0..12 {
        let mut sums = vec![([0.0_f32; 3], 0_usize); middles.len()];
        for &point in points {
            let away = |middle: &[f32; 3]| distance(point, *middle);
            let nearest = (0..middles.len()).min_by(|&a, &b| away(&middles[a]).total_cmp(&away(&middles[b])));
            let (sum, count) = &mut sums[nearest.unwrap_or(0)];
            *sum = [0, 1, 2].map(|axis| sum[axis] + point[axis]);
            *count += 1;
        }
        sums.retain(|sum| sum.1 > 0);
        groups = sums.into_iter().map(|(sum, count)| (sum.map(|value| value / count as f32), count)).collect();
        middles = groups.iter().map(|group| group.0).collect();
    }
    groups
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    [0, 1, 2].map(|axis| (a[axis] - b[axis]).powi(2)).iter().sum::<f32>().sqrt()
}

/// How much light a value of a screen makes.
fn linear(value: f32) -> f32 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

/// A color in the space Oklab, in which distances are as large as differences look.
fn perceived(color: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = color.map(linear);
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// The way back from [`perceived`].
fn shown([light, a, b]: [f32; 3]) -> [f32; 3] {
    let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let color = [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ];
    color.map(|value| {
        let value = value.clamp(0.0, 1.0);
        if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
    })
}

/// How well one color can be read on another one, from 1 to 21.
fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
    let light = |color: [f32; 3]| {
        let [r, g, b] = color.map(linear);
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(parts: &[(u32, [u8; 3])]) -> Picture {
        let height: u32 = parts.iter().map(|part| part.0).sum();
        let rows = parts.iter().flat_map(|&(rows, [r, g, b])| vec![[r, g, b, 255]; rows as usize * 50]);
        Picture { width: 50, height, pixels: rows.flatten().collect() }
    }

    fn is_near(a: [f32; 3], b: [u8; 3]) -> bool {
        (0..3).all(|channel| (a[channel] - f32::from(b[channel]) / 255.0).abs() < 0.02)
    }

    #[test]
    fn finds_the_colors_of_a_picture() {
        let (navy, orange, green) = ([20, 30, 80], [250, 160, 60], [40, 120, 60]);
        let colors = Colors::of(&painted(&[(30, navy), (12, green), (8, orange)]));
        assert!(is_near(colors.primary, navy), "{colors:?}");
        assert!(is_near(colors.secondary, orange), "{colors:?}");
        assert!(is_near(colors.tertiary, green), "{colors:?}");
        // Orange can be read on dark blue.
        assert_eq!(colors.text, colors.secondary);
        assert_eq!(colors.contrast, [1.0; 3]);
    }

    #[test]
    fn texts_can_always_be_read() {
        let gray = Colors::of(&painted(&[(50, [200, 200, 200])]));
        assert!(is_near(gray.primary, [200; 3]) && is_near(gray.tertiary, [200; 3]));
        assert_eq!(gray.text, [0.0; 3]);
        let similar = Colors::of(&painted(&[(30, [60, 60, 70]), (20, [90, 80, 80])]));
        assert_eq!(similar.text, [1.0; 3]);
        // There is nothing to see at all.
        let empty = Picture { width: 2, height: 2, pixels: vec![0; 16] };
        assert_eq!(Colors::of(&empty).text, [1.0; 3]);
    }

    #[test]
    fn colors_come_back_from_the_other_space() {
        for color in [[0.0; 3], [1.0; 3], [0.9, 0.1, 0.4], [0.02, 0.5, 0.3]] {
            let back = shown(perceived(color));
            assert!((0..3).all(|channel| (back[channel] - color[channel]).abs() < 0.001), "{color:?} {back:?}");
        }
        assert!((contrast([0.0; 3], [1.0; 3]) - 21.0).abs() < 0.01);
    }

    #[test]
    fn writes_files_as_text() {
        for (data, text) in [("", ""), ("M", "TQ=="), ("Ma", "TWE="), ("Man", "TWFu"), ("Many", "TWFueQ==")] {
            assert_eq!(base64(data.as_bytes()), text);
        }
    }
}
