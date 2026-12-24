//! The sounds of a scene: rain, music, or a click that a script wants to be heard.
//!
//! An object for sounds has one or more files and takes any of them. With the mode `loop` the next one follows as soon
//! as it is over, `random` waits for a while in between, and `single` plays only one, whenever a script asks for it.
//! Wallpaper Engine takes the square of the volume of an object, and multiplies it by the volume of the wallpaper.

use super::files::Files;
use super::math::{Matrix, dot, length};
use super::object::{Kind, Sound as Description};
use super::particles::noise::Random;
use super::world::World;
use crate::sound::{Sound, Speaker};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long nothing can be heard until the speakers are opened again. They may have been unplugged.
const PATIENCE: Duration = Duration::from_secs(5);

pub struct Sounds {
    files: Rc<Files>,
    speaker: Option<Rc<Speaker>>,
    /// By the number of the object.
    players: HashMap<usize, Player>,
    volume: f32,
    paused: bool,
    random: Random,
    last: Instant,
    /// How far all sounds were together, and since when. This shows whether the speakers are still there.
    progress: (u64, Instant),
    pub problems: Vec<String>,
}

#[derive(Default)]
struct Player {
    /// The files that have been used.
    sounds: HashMap<String, Sound>,
    current: Option<String>,
    /// The seconds until the next one.
    wait: f32,
    jumps: u32,
}

impl Sounds {
    pub fn new(files: Rc<Files>) -> Self {
        let now = Instant::now();
        Self {
            files,
            speaker: None,
            players: HashMap::new(),
            volume: 0.0,
            paused: false,
            random: Random::default(),
            last: now,
            progress: (0, now),
            problems: Vec::new(),
        }
    }

    /// The volume of the whole wallpaper from 0 to 1.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
    }

    pub fn pause(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.players.values_mut().filter_map(Player::sound).for_each(|sound| sound.pause(true));
        }
    }

    /// Does what the scene and its scripts want. `view` shows where the objects are for somebody who looks at the scene.
    pub fn advance(&mut self, world: &mut World, view: &Matrix) {
        let now = Instant::now();
        let seconds = now.duration_since(std::mem::replace(&mut self.last, now)).as_secs_f32();
        if self.paused {
            return;
        }
        let mut progress = None;
        // Distances in a flat scene are measured in quarters of its size.
        let reach = world.size.map(|[width, height]| (width + height) / 4.0);
        for (index, object) in world.objects.iter_mut().enumerate() {
            let (Kind::Sound(sound), Some(playback)) = (&object.kind, object.playback.as_deref_mut()) else { continue };
            if object.removed {
                self.players.remove(&index);
                continue;
            }
            let volume = (sound.volume * sound.volume * self.volume).clamp(0.0, 1.0);
            // Nothing is loaded for a sound that nobody hears.
            if volume <= 0.0 && !self.players.contains_key(&index) {
                playback.playing &= sound.mode != "single";
                continue;
            }
            let player = self.players.entry(index).or_default();
            if playback.jumps != player.jumps {
                player.jumps = playback.jumps;
                player.stop();
            }
            player.wait -= seconds;
            if let Some(current) = player.sound() {
                current.pause(!playback.playing || volume <= 0.0);
                if !playback.playing || volume <= 0.0 {
                    continue;
                }
                current.set_volume(volume);
                if sound.spatial {
                    let place = object.matrix.origin();
                    let unit = reach.map_or(1.0, |reach| reach - place[2]).max(1e-3);
                    let [x, y, z, _] = view.apply(place);
                    current.set_sides(sides([x, y, z].map(|part| part / unit), sound));
                }
                match current.advance() {
                    Ok(true) => {
                        *progress.get_or_insert(0) += current.progress();
                        continue;
                    }
                    Ok(false) => {}
                    Err(error) => self.problems.push(format!("\"{}\": {error}", object.name)),
                }
                player.stop();
                match sound.mode.as_str() {
                    "single" => playback.playing = false,
                    "random" => player.wait = self.random.between(sound.min_time, sound.max_time),
                    _ => {}
                }
            }
            if !playback.playing || player.wait > 0.0 {
                continue;
            }
            if volume <= 0.0 {
                playback.playing &= sound.mode != "single";
                continue;
            }
            if self.speaker.is_none() {
                match Speaker::open() {
                    Ok(speaker) => self.speaker = Some(speaker),
                    // Another attempt is made later, in case that somebody connects a headset.
                    Err(_) => player.wait = PATIENCE.as_secs_f32(),
                }
            }
            let Some(speaker) = &self.speaker else { continue };
            if let Err(error) = player.start(&self.files, speaker, sound, volume, &mut self.random) {
                self.problems.push(format!("\"{}\": {error}", object.name));
                playback.playing = false;
            }
        }
        match progress {
            Some(progress) if progress == self.progress.0 => {
                if now.duration_since(self.progress.1) > PATIENCE {
                    self.players.clear();
                    self.speaker = None;
                }
            }
            _ => self.progress = (progress.unwrap_or_default(), now),
        }
    }
}

/// How loud a sound is on the left and on the right side. `place` is seen from the listener: x goes to the right, y up
/// and z back.
fn sides(place: [f32; 3], sound: &Description) -> [f32; 2] {
    const QUIETEST: f32 = 0.2;
    let distance = length(place);
    let direction = place.map(|part| part / distance.max(1e-6));
    let nearest = sound.min_distance.max(1e-3);
    let volume = nearest / (nearest + sound.attenuation.max(0.0) * (distance.max(nearest) - nearest));
    let diagonal = std::f32::consts::FRAC_1_SQRT_2;
    [-diagonal, diagonal].map(|side| {
        let facing = dot(direction, [side, 0.0, -diagonal]) / 2.0 + 0.5;
        volume * facing.max(QUIETEST)
    })
}

impl Player {
    fn sound(&mut self) -> Option<&mut Sound> {
        self.sounds.get_mut(self.current.as_ref()?)
    }

    fn stop(&mut self) {
        if let Some(sound) = self.sound() {
            sound.stop();
        }
        (self.current, self.wait) = (None, 0.0);
    }

    /// Plays one of the files.
    fn start(
        &mut self,
        files: &Files,
        speaker: &Rc<Speaker>,
        description: &Description,
        volume: f32,
        random: &mut Random,
    ) -> crate::Result<()> {
        let name = description.files.get(random.below(description.files.len())).ok_or("there is no file")?;
        let sound = match self.sounds.entry(name.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let sound = Sound::open(speaker, &files.read(name)?).map_err(|error| format!("{name}: {error}"))?;
                entry.insert(sound)
            }
        };
        let is_alone = description.files.len() == 1 && !matches!(description.mode.as_str(), "single" | "random");
        sound.start(volume, is_alone).map_err(|error| format!("{name}: {error}"))?;
        self.current = Some(name.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::tests::tone;
    use serde_json::json;

    #[test]
    fn comes_from_a_side() {
        let sound = Description::default();
        let close = |[a, b]: [f32; 2], [c, d]: [f32; 2]| (a - c).abs() < 1e-3 && (b - d).abs() < 1e-3;
        assert!(close(sides([0.0, 0.0, -1.0], &sound), [0.8536, 0.8536]));
        assert!(close(sides([4.0, 0.0, 0.0], &sound), [0.05, 0.2134]));
        let far = Description { min_distance: 10.0, ..sound };
        assert!(close(sides([-4.0, 0.0, 0.0], &far), [0.8536, 0.2]));
    }

    #[test]
    fn follows_the_modes() {
        if Speaker::open().is_err() {
            return;
        }
        let folder = std::env::temp_dir().join(format!("livewallpaper-rs-sounds-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("tone.wav"), tone(0.1)).unwrap();
        std::fs::write(folder.join("broken.wav"), "RIFF?").unwrap();
        let sound = |id: i32, mode: &str, file: &str, silent: bool, volume: f32| {
            json!({ "id": id, "sound": [file], "playbackmode": mode, "startsilent": silent, "volume": volume,
                "mintime": 5, "maxtime": 6 })
        };
        let scene = json!({
            "camera": {},
            "general": {},
            "objects": [
                sound(1, "loop", "tone.wav", false, 1.0),
                sound(2, "random", "tone.wav", false, 1.0),
                sound(3, "single", "tone.wav", true, 1.0),
                sound(4, "single", "tone.wav", false, 0.0),
                sound(5, "loop", "broken.wav", false, 1.0),
            ],
        });
        let mut world = World::load(&scene, Default::default()).unwrap();
        let mut sounds = Sounds::new(Rc::new(Files::assets(&folder)));
        let is_playing = |world: &World| -> Vec<bool> {
            world.objects.iter().map(|object| object.playback.as_ref().unwrap().playing).collect()
        };
        let is_heard =
            |sounds: &Sounds, index: usize| sounds.players.get(&index).is_some_and(|player| player.current.is_some());
        sounds.advance(&mut world, &Matrix::IDENTITY);
        assert!(sounds.speaker.is_none(), "nothing is loaded for a silent wallpaper");
        sounds.set_volume(1.0);
        sounds.advance(&mut world, &Matrix::IDENTITY);
        assert_eq!(is_playing(&world), [true, true, false, false, false]);
        assert_eq!([0, 1, 2, 3, 4].map(|index| is_heard(&sounds, index)), [true, true, false, false, false]);
        assert_eq!(sounds.problems.len(), 1, "{:?}", sounds.problems);
        // A script lets the third one play.
        world.objects[2].playback.as_mut().unwrap().play();
        sounds.advance(&mut world, &Matrix::IDENTITY);
        assert!(is_heard(&sounds, 2));
        std::thread::sleep(Duration::from_millis(300));
        sounds.advance(&mut world, &Matrix::IDENTITY);
        assert_eq!(is_playing(&world), [true, true, false, false, false]);
        assert_eq!([0, 1, 2].map(|index| is_heard(&sounds, index)), [true, false, false]);
        assert!((4.0..=6.0).contains(&sounds.players[&1].wait), "{}", sounds.players[&1].wait);
        // And the first one stops.
        world.objects[0].playback.as_mut().unwrap().stop();
        sounds.advance(&mut world, &Matrix::IDENTITY);
        assert!(!is_heard(&sounds, 0));
        drop(sounds);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
