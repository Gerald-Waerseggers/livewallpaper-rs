//! Systems of particles: rain, snow, fire, stars and everything else that is made of many small pictures.
//!
//! [`file`] reads what a system is like. A [`System`] is what comes to life from it: `birth` makes new particles and
//! `motion` moves them. Particles have their places either in the world or in the space of the object that they belong
//! to; then they move together with the object.
//!
//! Systems can have others as children. Some of these are always there, and others come and go with the particles: one
//! that follows every particle, or one for each particle that is born or dies.

mod birth;
pub mod file;
pub mod motion;
pub mod noise;

use crate::audio::Spectrum;
use crate::random::Random;
use crate::scene::math::Matrix;
use birth::Source;
use file::{AT_POINTER, Child, Definition, FROM_PARENT, PLACED_IN_WORLD, Triple, UNCHANGED, When};
use motion::Place;
use std::cell::LazyCell;
use std::rc::Rc;

/// Systems with more particles than this start with longer steps.
const MANY: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    /// Grows with every particle that is born.
    id: u64,
    pub age: f32,
    pub lifetime: f32,
    /// Which part of an animated texture is shown, from 0 to 1. It starts over after that.
    pub frame: f32,
    /// A number from 0 to 1 that stays the same for all its life.
    random: f32,
    pub size: f32,
    pub color: Triple,
    pub alpha: f32,
    pub rotation: Triple,
    pub spin: Triple,
    pub place: Triple,
    pub velocity: Triple,
    /// Where it was in the last frame.
    last: Triple,
    /// The size, the color and the alpha that it was born with. In each frame everything starts from them.
    first: (f32, Triple, f32),
    /// How many of its earlier places are known.
    pub known: usize,
}

impl Particle {
    /// How much of its life is over, from 0 to 1.
    pub fn life(&self) -> f32 {
        self.age / self.lifetime
    }
}

/// What the systems have to know about the world around them.
pub struct Around<'a> {
    /// The seconds since the scene began.
    pub time: f32,
    /// The seconds since the last frame, whatever speed the system has.
    pub frame_time: f32,
    /// The part of the day that is over, from 0 to 1.
    pub daytime: f32,
    pub spectrum: &'a Spectrum,
    pub pointer: Triple,
    pub eye: Triple,
    /// The left, lower, right and upper edge of a flat scene.
    pub edges: Option<[f32; 4]>,
}

/// A control point as it is right now, and as it was in the last frame.
#[derive(Clone, Copy, Debug, Default)]
struct Point {
    now: Matrix,
    last: Matrix,
    /// Whether an operator has taken it over.
    is_held: bool,
}

/// All systems that belong to one of the children in the file.
#[derive(Default)]
struct Brood {
    active: Vec<System>,
    /// Systems that have come to an end. They are used again.
    idle: Vec<System>,
}

pub struct System {
    pub definition: Rc<Definition>,
    /// In the order of their birth.
    pub particles: Vec<Particle>,
    /// How the space of the system lies in the world.
    pub model: Matrix,
    /// Where each particle has been, the latest place first. All of them have the same number of places.
    pub trails: Vec<Triple>,
    /// The seconds until all trails take the next place.
    until_place: f32,
    /// How often that has happened.
    pub places: u64,
    /// How many particles have died.
    pub deaths: u64,
    births: u64,
    /// How many seconds the system has been running.
    time: f32,
    /// Counts the steps.
    count: usize,
    sources: Vec<Source>,
    /// How far each of the starting values that go step by step has come, and whether it is on its way back.
    sequences: Vec<(f32, bool)>,
    points: Vec<Point>,
    broods: Vec<Brood>,
    /// The particle of the parent that this system was made for, and whether that one is still alive.
    leader: Option<(Particle, bool)>,
    /// Whether it stays with that particle.
    follows: bool,
    /// The first of the control points that are where the particles of the parent are, if any.
    points_from: Option<usize>,
    random: Random,
}

impl System {
    pub fn new(definition: &Rc<Definition>, random: Random) -> Self {
        let mut system = Self {
            definition: definition.clone(),
            particles: Vec::new(),
            model: Matrix::IDENTITY,
            trails: Vec::new(),
            until_place: 0.0,
            places: 0,
            deaths: 0,
            births: 0,
            time: 0.0,
            count: 0,
            sources: Vec::new(),
            sequences: Vec::new(),
            points: vec![Point::default(); definition.points.len()],
            broods: definition.children.iter().map(|_| Brood::default()).collect(),
            leader: None,
            follows: false,
            points_from: None,
            random,
        };
        system.reset();
        system
    }

    fn child(&mut self, index: usize) -> Self {
        let child = &self.definition.children[index];
        let mut system = Self::new(&child.definition, self.random.split());
        system.follows = child.when == When::Follow;
        if child.points_from.is_some() {
            system.points_from = child.points_from;
            system.points.resize(8, Point::default());
        }
        system
    }

    /// Goes on with other settings for the same file.
    pub fn change(&mut self, definition: &Rc<Definition>) {
        self.definition = definition.clone();
        for (brood, child) in self.broods.iter_mut().zip(&definition.children) {
            brood.active.iter_mut().chain(&mut brood.idle).for_each(|system| system.change(&child.definition));
        }
    }

    /// Does something with all children that are always there.
    fn always(&mut self, change: impl Fn(&mut Self)) {
        for (brood, child) in self.broods.iter_mut().zip(&self.definition.children) {
            if child.when == When::Always {
                brood.active.iter_mut().for_each(&change);
            }
        }
    }

    /// Lets the emitters begin again. The particles that are there stay.
    pub fn reset(&mut self) {
        self.time = 0.0;
        self.sources = self.definition.emitters.iter().map(Source::new).collect();
        self.sequences = vec![(0.0, false); self.definition.starts.len()];
        self.points.iter_mut().for_each(|point| point.is_held = false);
        self.always(Self::reset);
    }

    /// Removes all particles, and the systems that belong to them.
    pub fn clear(&mut self) {
        self.particles.clear();
        self.trails.clear();
        for (brood, child) in self.broods.iter_mut().zip(&self.definition.children) {
            brood.active.iter_mut().for_each(Self::clear);
            if child.when != When::Always {
                brood.idle.append(&mut brood.active);
            }
        }
    }

    /// Lets all emitters end. The particles that are there live on.
    pub fn end(&mut self) {
        self.sources.iter_mut().for_each(Source::end);
        self.always(Self::end);
    }

    /// Whether there is still something to see, or something to come.
    pub fn is_alive(&self) -> bool {
        !self.particles.is_empty()
            || self.sources.iter().any(|source| !source.is_over())
            || self.broods.iter().flat_map(|brood| &brood.active).any(Self::is_alive)
    }

    /// Shows the system and all its descendants, in the order in which they are drawn.
    pub fn visit<'a>(&'a self, see: &mut impl FnMut(&'a Self)) {
        see(self);
        self.broods.iter().flat_map(|brood| &brood.active).for_each(|child| child.visit(see));
    }

    /// How much of the time between two places of the trails has gone by, from 0 to 1.
    pub fn since_place(&self) -> f32 {
        self.definition.trail().map_or(0.0, |(_, seconds)| 1.0 - self.until_place.max(0.0) / seconds)
    }

    /// Puts the system into the world, and runs it for as long as its file wants before anybody sees it.
    pub fn start(&mut self, around: &Around, model: Matrix, parent: Option<&Self>) {
        self.model = model;
        self.follow_points(around, parent);
        self.points.iter_mut().for_each(|point| point.last = point.now);
        let step = if self.definition.most >= MANY { 0.2 } else { 0.05 };
        while self.time < self.definition.start_time {
            self.run(around, step, true, false, parent);
        }
        let places = self.definition.trail().map_or(1, |(places, _)| places);
        for (particle, trail) in self.particles.iter_mut().zip(self.trails.chunks_exact_mut(places)) {
            particle.known = 1;
            trail.fill(particle.place);
        }
        self.places = 0;
        let definition = self.definition.clone();
        for (index, child) in definition.children.iter().enumerate().filter(|(_, child)| child.when == When::Always) {
            let mut system = self.broods[index].active.pop().unwrap_or_else(|| self.child(index));
            system.start(around, child.place * self.model, Some(self));
            self.broods[index].active.push(system);
        }
    }

    /// Lets some time go by. New particles only come if it `flows`.
    pub fn advance(&mut self, around: &Around, seconds: f32, flows: bool, model: Matrix, parent: Option<&Self>) {
        self.model = model;
        if seconds > 0.0 {
            self.run(around, seconds, flows, true, parent);
        }
        let definition = self.definition.clone();
        // The children look at their parent while they move.
        let mut broods = std::mem::take(&mut self.broods);
        for (brood, child) in broods.iter_mut().zip(&definition.children) {
            for system in &mut brood.active {
                let model = match child.when {
                    When::Always => child.place * self.model,
                    _ => self.lead(system, child),
                };
                system.advance(around, seconds, flows, model, Some(self));
            }
            if child.when != When::Always {
                brood.idle.extend(brood.active.extract_if(.., |system| !system.is_alive()));
            }
        }
        self.broods = broods;
    }

    /// Tells a child how its particle is doing. Returns where the child belongs.
    fn lead(&self, system: &mut Self, child: &Child) -> Matrix {
        if let Some((leader, is_alive @ true)) = &mut system.leader {
            match self.particles.binary_search_by_key(&leader.id, |particle| particle.id) {
                Ok(index) => *leader = self.particles[index],
                Err(_) => *is_alive = false,
            }
            if child.when == When::Follow {
                if *is_alive {
                    return self.beside(leader, child.place);
                }
                system.end();
            }
        }
        system.model
    }

    /// Where a child is that belongs to a particle.
    fn beside(&self, particle: &Particle, place: Matrix) -> Matrix {
        let placed = place * Matrix::moved(particle.place);
        if self.definition.in_world() { placed } else { placed * self.model }
    }

    /// Makes a child for something that happens to a particle.
    fn raise(&mut self, around: &Around, index: usize, particle: Particle) {
        let definition = self.definition.clone();
        let child = &definition.children[index];
        if self.broods[index].active.len() >= child.most || self.random.part() > child.probability {
            return;
        }
        let mut system = self.broods[index].idle.pop().unwrap_or_else(|| self.child(index));
        system.reset();
        system.leader = Some((particle, child.when != When::Death));
        system.start(around, self.beside(&particle, child.place), Some(self));
        self.broods[index].active.push(system);
    }

    /// One step: some particles die, others are born, and all of them move.
    ///
    /// Only what is born or dies while somebody watches `raises` children.
    fn run(&mut self, around: &Around, seconds: f32, flows: bool, raises: bool, parent: Option<&Self>) {
        self.time += seconds;
        self.count = self.count.wrapping_add(1);
        self.grow_older(around, seconds, raises);
        self.remember_places(seconds);
        self.follow_points(around, parent);
        if flows {
            self.emit(around, seconds, 0, raises);
        }
        // With few frames in a second everything goes in two steps.
        let steps = if around.frame_time >= 0.05 { 2 } else { 1 };
        (0..steps).for_each(|_| self.work(around, seconds / steps as f32));
        self.points.iter_mut().for_each(|point| point.last = point.now);
    }

    /// Makes particles right now, because a script wants them.
    pub fn burst(&mut self, around: &Around, count: usize) {
        self.emit(around, 0.0, count, true);
    }

    fn grow_older(&mut self, around: &Around, seconds: f32, raises: bool) {
        let definition = self.definition.clone();
        let places = definition.trail().map_or(0, |(places, _)| places);
        let raises = raises && definition.children.iter().any(|child| child.when == When::Death);
        let mut dead = Vec::new();
        let mut kept = 0;
        for index in 0..self.particles.len() {
            let mut particle = self.particles[index];
            particle.age += seconds;
            if particle.age > particle.lifetime {
                self.deaths += 1;
                if raises {
                    dead.push(particle);
                }
                continue;
            }
            if !definition.random_frame {
                particle.frame = particle.life() * definition.sequence;
            }
            self.particles[kept] = particle;
            if kept != index {
                self.trails.copy_within(index * places..(index + 1) * places, kept * places);
            }
            kept += 1;
        }
        self.particles.truncate(kept);
        self.trails.truncate(kept * places);
        for particle in dead {
            for (index, _) in definition.children.iter().enumerate().filter(|(_, child)| child.when == When::Death) {
                self.raise(around, index, particle);
            }
        }
    }

    /// From time to time, all trails take the places where their particles are.
    fn remember_places(&mut self, seconds: f32) {
        let Some((places, between)) = self.definition.trail() else { return };
        self.until_place -= seconds;
        if self.until_place > 0.0 {
            return;
        }
        self.until_place = between;
        self.places += 1;
        for (particle, trail) in self.particles.iter_mut().zip(self.trails.chunks_exact_mut(places)) {
            trail.copy_within(..places - 1, 1);
            trail[0] = particle.place;
            particle.known = (particle.known + 1).min(places);
        }
    }

    /// Finds out where the control points are now.
    fn follow_points(&mut self, around: &Around, parent: Option<&Self>) {
        let (definition, model) = (self.definition.clone(), self.model);
        let in_world = definition.in_world();
        let inverse = LazyCell::new(|| model.inverse());
        let mut particles = parent.into_iter().flat_map(|parent| &parent.particles);
        for (index, point) in self.points.iter_mut().enumerate().filter(|(_, point)| !point.is_held) {
            let file::Point { flags, rest, parent: number } = definition.points.get(index).copied().unwrap_or_default();
            let theirs = parent.filter(|_| flags & FROM_PARENT != 0);
            let theirs = theirs.and_then(|parent| Some((parent, parent.points.get(number)?.now)));
            point.now = if flags & AT_POINTER != 0 {
                let place = if in_world { around.pointer } else { inverse.project(around.pointer) };
                rest.moved_to(place)
            } else if let Some((parent, theirs)) = theirs {
                match (in_world, parent.definition.in_world()) {
                    _ if flags & UNCHANGED != 0 => theirs,
                    (true, true) => theirs,
                    (true, false) => theirs * parent.model,
                    (false, true) => theirs * *inverse,
                    (false, false) => theirs * parent.model * *inverse,
                }
            } else if self.points_from.is_some_and(|first| index >= first) {
                // A child that follows a particle has its own middle there.
                let is_first = self.points_from == Some(index);
                if is_first && self.follows && self.leader.is_some_and(|(_, is_alive)| is_alive) {
                    if in_world { model } else { Matrix::IDENTITY }
                } else if let (Some(particle), Some(parent)) = (particles.next(), parent) {
                    let place =
                        Place::new(parent.model, parent.definition.in_world(), around, 0.0).world(particle.place);
                    Matrix::moved(if in_world { place } else { inverse.project(place) })
                } else {
                    continue;
                }
            } else if (flags & PLACED_IN_WORLD != 0 && index != 0) == in_world {
                rest
            } else if in_world {
                rest * model
            } else {
                rest * *inverse
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::file::{File, Reading};
    use super::*;
    use crate::scene::math::{length, subtract};
    use crate::scene::object::Instance;
    use serde_json::{Value as Json, json};

    const FRAME: f32 = 1.0 / 64.0;

    struct Test {
        file: File,
        system: System,
        spectrum: Spectrum,
        model: Matrix,
        pointer: Triple,
        time: f32,
    }

    impl Test {
        fn new(json: Json, children: impl IntoIterator<Item = File>) -> Self {
            let file = File::new(json, children);
            let definition = file.read(&mut Reading::new(true, false, &Instance::default()));
            let system = System::new(&definition, Random::new(7));
            let (spectrum, model) = (Spectrum::default(), Matrix::IDENTITY);
            Self { file, system, spectrum, model, pointer: [0.0; 3], time: 0.0 }
        }

        fn with(&mut self, act: impl FnOnce(&mut System, &Around, Matrix)) -> &mut Self {
            let around = Around {
                time: self.time,
                frame_time: FRAME,
                daytime: 0.5,
                spectrum: &self.spectrum,
                pointer: self.pointer,
                eye: [0.0, 0.0, 1.0],
                edges: Some([0.0, 0.0, 100.0, 100.0]),
            };
            act(&mut self.system, &around, self.model);
            self
        }

        fn start(mut self) -> Self {
            self.with(|system, around, model| system.start(around, model, None));
            self
        }

        fn run(&mut self, frames: usize) -> &mut Self {
            for _ in 0..frames {
                self.time += FRAME;
                self.with(|system, around, model| system.advance(around, FRAME, true, model, None));
            }
            self
        }

        fn children(&self) -> &[System] {
            &self.system.broods[0].active
        }
    }

    fn near(a: Triple, b: Triple, most: f32) {
        assert!(length(subtract(a, b)) <= most, "{a:?} is not {b:?}");
    }

    fn lives(seconds: f32) -> Json {
        json!({ "name": "lifetimerandom", "min": seconds, "max": seconds })
    }

    /// One particle at the beginning.
    fn single(more: Json) -> Json {
        let mut file = json!({
            "maxcount": 10,
            "emitter": [{ "name": "sphererandom", "rate": 0, "instantaneous": 1, "distancemax": 0 }],
            "initializer": [lives(2.0)],
        });
        more.as_object().unwrap().iter().for_each(|(key, value)| file[key] = value.clone());
        file
    }

    #[test]
    fn particles_come_and_go() {
        let file = json!({
            "maxcount": 100,
            "emitter": [{ "name": "sphererandom", "rate": 16, "distancemin": 5, "distancemax": 5 }],
            "initializer": [lives(1.0)],
        });
        let mut test = Test::new(file, []).start();
        test.run(64);
        assert_eq!((test.system.particles.len(), test.system.deaths), (16, 0));
        test.run(128);
        assert!((15..=17).contains(&test.system.particles.len()));
        assert!(test.system.deaths >= 31);
        for particle in &test.system.particles {
            near(particle.place, [0.0; 3], 5.001);
            assert_eq!(particle.place[2], 0.0);
        }
        let ids: Vec<_> = test.system.particles.iter().map(|particle| particle.id).collect();
        assert!(ids.is_sorted());
    }

    #[test]
    fn never_has_too_many() {
        let file = json!({
            "maxcount": 5,
            "emitter": [{ "name": "boxrandom", "rate": 1000 }],
            "initializer": [lives(9.0)],
        });
        assert_eq!(Test::new(file, []).start().run(20).system.particles.len(), 5);
    }

    #[test]
    fn begins_and_ends() {
        let mut test = Test::new(single(json!({})), []).start();
        assert!(test.system.is_alive());
        assert_eq!(test.run(1).system.particles.len(), 1);
        assert!(test.system.is_alive());
        test.run(140);
        assert!(!test.system.is_alive());
        test.with(|system, around, _| system.burst(around, 3));
        assert_eq!(test.system.particles.len(), 3);
        test.system.clear();
        assert!(!test.system.is_alive());
        test.system.reset();
        assert_eq!(test.run(1).system.particles.len(), 1);
    }

    #[test]
    fn emitters_have_breaks() {
        let file = json!({
            "maxcount": 1000,
            "emitter": [{
                "name": "sphererandom", "rate": 64, "flags": 4,
                "minperiodicduration": 0.5, "maxperiodicduration": 0.5,
                "minperiodicdelay": 1, "maxperiodicdelay": 1,
            }],
            "initializer": [lives(100.0)],
        });
        let mut test = Test::new(file, []).start();
        let count = |test: &mut Test, frames| test.run(frames).system.particles.len() as i32;
        let first = count(&mut test, 40);
        assert!((first - 32).abs() <= 2, "{first}");
        assert_eq!(count(&mut test, 40), first);
        assert!((count(&mut test, 64) - 2 * first).abs() <= 3);
    }

    #[test]
    fn falls_and_slows_down() {
        let falls = json!({ "operator": [{ "name": "movement", "gravity": "0 -10 0" }] });
        let test = &mut Test::new(single(falls), []).start();
        let particle = test.run(64).system.particles[0];
        near(particle.velocity, [0.0, -10.0, 0.0], 0.2);
        near(particle.place, [0.0, -5.0, 0.0], 0.2);

        let slows = json!({
            "initializer": [lives(9.0), { "name": "velocityrandom", "min": "8 0 0", "max": "8 0 0" }],
            "operator": [{ "name": "movement", "drag": 2 }],
        });
        let mut test = Test::new(single(slows), []).start();
        let particle = test.run(256).system.particles[0];
        assert!(particle.velocity[0] < 0.1);
        near(particle.place, [4.0, 0.0, 0.0], 0.2);
    }

    #[test]
    fn fades_in_and_out() {
        let fades = json!({ "operator": [{ "name": "alphafade", "fadeintime": 0.25, "fadeouttime": 0.75 }] });
        let mut test = Test::new(single(fades), []).start();
        let mut alpha = |frames| test.run(frames).system.particles[0].alpha;
        assert!(alpha(1) < 0.05);
        assert!((alpha(16) - 0.5).abs() < 0.05);
        assert_eq!(alpha(40), 1.0);
        assert!((alpha(55) - 0.5).abs() < 0.05);
    }

    #[test]
    fn trails_know_where_the_particle_was() {
        let trail = json!({
            "initializer": [lives(9.0), { "name": "velocityrandom", "min": "64 0 0", "max": "64 0 0" }],
            "operator": [{ "name": "movement" }],
            "renderer": [{ "name": "ropetrail", "length": 0.5, "segments": 4 }],
        });
        let mut test = Test::new(single(trail), []).start();
        let system = &test.run(100).system;
        let (places, seconds) = system.definition.trail().unwrap();
        assert_eq!((places, system.trails.len()), (4, 4));
        assert_eq!(system.particles[0].known, 4);
        let ways: Vec<_> = system.trails.windows(2).map(|pair| pair[0][0] - pair[1][0]).collect();
        assert!(ways.iter().all(|way| (way - seconds * 64.0).abs() <= 1.5), "{ways:?} in {seconds}");
        assert!(system.trails[0][0] <= system.particles[0].place[0]);
        assert!((0.0..=1.0).contains(&system.since_place()));
    }

    #[test]
    fn has_been_running_for_a_while() {
        let file = json!({
            "maxcount": 100, "starttime": 10,
            "emitter": [{ "name": "sphererandom", "rate": 5 }],
            "initializer": [lives(4.0)],
        });
        let count = Test::new(file, []).start().system.particles.len();
        assert!((19..=21).contains(&count), "{count}");
    }

    #[test]
    fn goes_on_with_other_settings() {
        let file = json!({
            "maxcount": 1000,
            "emitter": [{ "name": "sphererandom", "rate": 64 }],
            "initializer": [lives(100.0), { "name": "sizerandom", "min": 2, "max": 2 }],
        });
        let mut test = Test::new(file, []).start();
        test.run(64);
        let instance = Instance { count: 0.5, size: 3.0, ..Instance::default() };
        let definition = test.file.read(&mut Reading::new(true, false, &instance));
        test.system.change(&definition);
        test.run(64);
        let particles = &test.system.particles;
        assert!((95..=97).contains(&particles.len()), "{}", particles.len());
        assert_eq!((particles[0].size, particles.last().unwrap().size), (1.0, 3.0));
    }

    fn child(kind: &str) -> Json {
        json!({
            "initializer": [lives(1.0), { "name": "velocityrandom", "min": "64 0 0", "max": "64 0 0" }],
            "operator": [{ "name": "movement" }],
            "children": [{ "name": "child", "type": kind }],
        })
    }

    #[test]
    fn a_child_follows_its_particle() {
        let steady = json!({
            "maxcount": 50,
            "emitter": [{ "name": "sphererandom", "rate": 64, "distancemax": 0 }],
            "initializer": [lives(0.5)],
        });
        let mut test = Test::new(single(child("eventfollow")), [File::new(steady, [])]).start();
        test.run(32);
        assert_eq!(test.children().len(), 1);
        let leader = test.system.particles[0];
        near(test.children()[0].model.origin(), leader.place, 0.01);
        assert!(test.children()[0].particles.len() > 20);
        // The child ends with its particle, but what it has made lives on.
        test.run(36);
        assert!(test.system.particles.is_empty());
        let rest = test.children()[0].particles.len();
        assert!(rest > 20);
        assert!(test.run(8).children()[0].particles.len() < rest);
        assert!(test.run(40).children().is_empty());
        assert_eq!(test.system.broods[0].idle.len(), 1);
    }

    #[test]
    fn a_child_comes_when_a_particle_goes() {
        let mut test = Test::new(single(child("eventdeath")), [File::new(single(json!({})), [])]).start();
        test.model = Matrix::moved([100.0, 0.0, 0.0]);
        test.run(60);
        assert!(test.children().is_empty());
        test.run(8);
        assert_eq!(test.children()[0].particles.len(), 1);
        near(test.children()[0].model.origin(), [164.0, 0.0, 0.0], 2.0);
    }

    #[test]
    fn some_children_are_always_there() {
        let mut file = child("static");
        file["children"][0]["origin"] = json!("0 5 0");
        file["children"][0]["type"] = json!("static");
        let mut test = Test::new(single(file), [File::new(single(json!({})), [])]);
        test.model = Matrix::moved([1.0, 2.0, 0.0]);
        let mut test = test.start();
        test.run(4);
        near(test.children()[0].model.origin(), [1.0, 7.0, 0.0], 0.001);
        let mut order = Vec::new();
        test.system.visit(&mut |system| order.push(system.definition.number));
        assert_eq!(order, [0, 1]);
    }

    #[test]
    fn follows_the_pointer() {
        let file = single(json!({
            "controlpoint": [{ "flags": 1 }],
            "emitter": [{ "name": "sphererandom", "rate": 64, "distancemax": 0 }],
        }));
        let mut test = Test::new(file, []);
        test.model = Matrix::moved([10.0, 0.0, 0.0]);
        test.pointer = [30.0, 40.0, 0.0];
        let mut test = test.start();
        near(test.run(2).system.particles[0].place, [20.0, 40.0, 0.0], 0.001);
    }
}
