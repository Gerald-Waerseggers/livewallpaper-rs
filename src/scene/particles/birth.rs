//! Where new particles come from, and what they are like.

use super::file::{
    Around as Circle, Between, Emitter, Music, Offset, Range, Shape, Start, Triple, TurbulentVelocity, When, from_hsv,
};
use super::motion::{Place, axes, turn_around};
use super::noise::{layers, line, space};
use super::{Around, Particle, Point, System};
use crate::audio::Spectrum;
use crate::random::Random;
use crate::scene::math::{add, cross, dot, length, mix, normalize, subtract, times};
use std::f32::consts::{PI, TAU};

/// Flags of the start value that puts particles between two control points.
const ARC_NARROWS: u32 = 1;
const ARC_SLOWS: u32 = 2;
const ARC_SHRINKS: u32 = 4;
const ARC: u32 = 8;

/// How far an emitter has come.
#[derive(Clone, Debug)]
pub(super) struct Source {
    /// The seconds until it begins.
    delay: f32,
    /// The seconds until it ends, if it does.
    duration: Option<f32>,
    /// How many particles still have to come at once.
    instantaneous: usize,
    /// The part of the next particle that is already due.
    due: f32,
    /// For an emitter with breaks, the seconds until the next one. In a break it is less than zero.
    period: f32,
    /// How many particles have come since the last break.
    count: usize,
    is_over: bool,
}

impl Source {
    pub fn new(emitter: &Emitter) -> Self {
        Self {
            delay: emitter.delay,
            duration: (emitter.duration > 0.0).then_some(emitter.duration),
            instantaneous: emitter.instantaneous,
            due: 0.0,
            period: 0.0,
            count: 0,
            is_over: false,
        }
    }

    pub fn is_over(&self) -> bool {
        self.is_over
    }

    pub fn end(&mut self) {
        self.is_over = true;
        self.instantaneous = 0;
    }

    /// How many particles come now, and whether everything begins again after a break.
    fn next(&mut self, emitter: &Emitter, random: &mut Random, strength: f32, seconds: f32) -> (usize, bool) {
        if self.delay > 0.0 {
            return (0, false);
        }
        let mut rate = emitter.rate * strength;
        let mut begins = false;
        if let Some(period) = emitter.period {
            if self.period > 0.0 {
                self.period -= seconds;
                if self.period <= 0.0 {
                    self.period = -random.between(period.pause.min, period.pause.max);
                }
            } else {
                self.period += seconds;
                if self.period >= 0.0 {
                    self.period = random.between(period.duration.min, period.duration.max);
                    (self.instantaneous, self.count) = (emitter.instantaneous, 0);
                    begins = true;
                } else {
                    rate = 0.0;
                }
            }
        }
        let at_once = std::mem::take(&mut self.instantaneous);
        self.due += rate * seconds;
        let mut more = if self.due >= 1.0 && !self.is_over { self.due as usize } else { 0 };
        self.due -= (more + at_once) as f32;
        if emitter.one_per_frame {
            more = more.min(1);
        }
        if let Some(most) = emitter.period.and_then(|period| period.most) {
            more = more.min(most.saturating_sub(self.count));
            self.count += more;
        }
        (at_once + more, begins)
    }

    fn pass(&mut self, emitter: &Emitter, seconds: f32) {
        if self.delay > 0.0 {
            self.delay -= seconds;
            return;
        }
        if let Some(left) = &mut self.duration {
            *left -= seconds;
            self.is_over |= *left <= 0.0;
        }
        self.is_over |= emitter.rate <= 0.0 && self.instantaneous == 0 && emitter.period.is_none();
    }
}

impl Music {
    /// How strong the music is, from 0 to 1.
    pub fn strength(&self, spectrum: &Spectrum) -> f32 {
        let loudest = |right: bool| {
            let bands = spectrum.side(16, right);
            let [first, last] = self.bands;
            bands[first..=last.max(first)].iter().fold(0.0, |loudest: f32, &band| loudest.max(band))
        };
        let loudness = match self.sides {
            [true, false] => loudest(false),
            [false, true] => loudest(true),
            _ => (loudest(false) + loudest(true)) / 2.0,
        };
        let part = self.bounds.part(loudness);
        (part * part * (3.0 - 2.0 * part)).powf(self.exponent).clamp(0.0, 1.0)
    }
}

impl System {
    /// Lets the emitters do their work. `extra` particles come in any case.
    pub(super) fn emit(&mut self, around: &Around, seconds: f32, extra: usize, raises: bool) {
        let definition = self.definition.clone();
        for (index, emitter) in definition.emitters.iter().enumerate() {
            let free = definition.most.saturating_sub(self.particles.len());
            if free > 0 {
                let strength = emitter.music.map_or(1.0, |music| music.strength(around.spectrum));
                let (count, begins) = self.sources[index].next(emitter, &mut self.random, strength, seconds);
                if begins {
                    self.sequences.fill((0.0, false));
                }
                (0..(count + extra).min(free)).for_each(|_| self.bear(around, emitter, raises));
            }
            self.sources[index].pass(emitter, seconds);
        }
    }

    fn bear(&mut self, around: &Around, emitter: &Emitter, raises: bool) {
        let definition = self.definition.clone();
        let random = &mut self.random;
        let turn = |way: Triple| match definition.in_world() || emitter.point != 0 {
            true => self.points[emitter.point].now.direct(way),
            false => way,
        };
        let way = turn(emitter.place(random));
        let place = add(add(way, emitter.origin), self.points[emitter.point].now.origin());
        let direction = match dot(way, way) < 0.0001 {
            true => turn(emitter.directions.map(|part| part * random.between(-1.0, 1.0))),
            false => way,
        };
        let number = random.part();
        let mut particle = Particle {
            id: self.births,
            age: 0.0,
            lifetime: 1.0,
            frame: if definition.random_frame { number } else { 0.0 },
            random: number,
            size: 0.5,
            color: definition.tint,
            alpha: definition.alpha,
            rotation: [0.0; 3],
            spin: [0.0; 3],
            place,
            velocity: times(normalize(direction), emitter.speed.at(random.part())),
            last: place,
            first: Default::default(),
            known: 1,
        };
        self.births += 1;
        for (index, start) in definition.starts.iter().enumerate() {
            self.begin(around, start, index, emitter.point, &mut particle);
        }
        particle.last = particle.place;
        particle.first = (particle.size, particle.color, particle.alpha);
        self.particles.push(particle);
        if let Some((places, _)) = definition.trail() {
            self.trails.extend(std::iter::repeat_n(particle.place, places));
        }
        if raises {
            let children = definition.children.iter().enumerate();
            for (index, _) in children.filter(|(_, child)| matches!(child.when, When::Follow | When::Birth)) {
                self.raise(around, index, particle);
            }
        }
    }

    /// Gives one of its properties to a new particle, which comes from an emitter at a control point.
    fn begin(&mut self, around: &Around, start: &Start, index: usize, point: usize, particle: &mut Particle) {
        let random = &mut self.random;
        let mut one = |range: Range, exponent: f32| range.at(random.part().powf(exponent));
        match start {
            Start::Lifetime { range, exponent } => particle.lifetime = one(*range, *exponent).max(0.001),
            Start::Size { range, exponent } => particle.size *= one(*range, *exponent),
            Start::Alpha { range, exponent } => particle.alpha *= one(*range, *exponent),
            Start::Color { range, exponent } => {
                let part = one(Range { min: 0.0, max: 1.0 }, *exponent);
                particle.color = each(particle.color, range.at([part; 3]));
            }
            Start::HsvColor { range, step, steps } => {
                let [_, saturation, value] = range.at([random.part(), random.part(), random.part()]);
                let hue = range.min[0] + step * random.below(*steps) as f32;
                particle.color = each(particle.color, from_hsv([hue, saturation, value]));
            }
            Start::ColorList { colors, noise } => {
                let Some(color) = colors.get(random.below(colors.len())) else { return };
                let color = std::array::from_fn(|part| {
                    random.between((color[part] - noise[part]).max(0.0), (color[part] + noise[part]).min(1.0))
                });
                particle.color = each(particle.color, from_hsv(color));
            }
            Start::Rotation { range, exponent } => {
                particle.rotation = add(particle.rotation, range.at(random.parts(*exponent)));
            }
            Start::Spin { range, exponent } => particle.spin = add(particle.spin, range.at(random.parts(*exponent))),
            Start::Velocity { range, exponent } => {
                let velocity = self.points[point].now.direct(range.at(random.parts(*exponent)));
                particle.velocity = add(particle.velocity, velocity);
            }
            Start::PointVelocity { range, point } => {
                let Point { now, last, .. } = self.points[*point];
                let factor = range.at(random.part()) / around.frame_time.max(0.001);
                particle.velocity = add(particle.velocity, times(subtract(now.origin(), last.origin()), factor));
            }
            Start::TurbulentVelocity(turbulent) => {
                let velocity = turbulent.velocity(around, random);
                particle.velocity = add(particle.velocity, self.points[point].now.direct(velocity));
            }
            Start::Offset(offset) => particle.place = add(particle.place, offset.at(particle.place, around.time)),
            Start::Around(circle) => circle.put(particle, &self.points, &mut self.sequences[index], random),
            Start::Between(between) => between.put(particle, &self.points, &mut self.sequences[index]),
            Start::Remap(remap) => {
                let place = Place::new(self.model, self.definition.in_world(), around, self.time);
                remap.apply(particle, &place, &mut self.points, 1.0);
            }
            Start::Inherit(inherit) => {
                if let Some((leader, _)) = &self.leader {
                    inherit.apply(particle, leader);
                }
            }
        }
    }
}

fn each(a: Triple, b: Triple) -> Triple {
    std::array::from_fn(|axis| a[axis] * b[axis])
}

impl Random {
    fn parts(&mut self, exponent: f32) -> Triple {
        std::array::from_fn(|_| self.part().powf(exponent))
    }
}

impl Emitter {
    /// A random place, seen from the control point.
    fn place(&self, random: &mut Random) -> Triple {
        match &self.shape {
            Shape::Sphere { distance, cone, sign } => {
                let angle = random.part() * TAU;
                let along = mix(-(cone * PI).cos(), 1.0, random.part());
                let reach = random.part().cbrt();
                let across = reach * (1.0 - along * along).max(0.0).sqrt();
                let place = each([reach * along, across * angle.sin(), across * angle.cos()], self.directions);
                let mut direction = normalize(place);
                for (part, sign) in direction.iter_mut().zip(sign).filter(|(_, sign)| **sign != 0.0) {
                    *part = part.copysign(*sign);
                }
                times(direction, distance.at(length(place)))
            }
            Shape::Box { distance } => std::array::from_fn(|axis| {
                let part = random.between(-1.0, 1.0) * self.directions[axis];
                (part.abs() * (distance.max[axis] - distance.min[axis]) + distance.min[axis]).copysign(part)
            }),
        }
    }
}

impl TurbulentVelocity {
    fn velocity(&self, around: &Around, random: &mut Random) -> Triple {
        let music = self.music.map_or(1.0, |music| music.strength(around.spectrum));
        let phase = random.part() * (self.phase.max - self.phase.min) * music + self.phase.min;
        let angle = line((phase + around.time) * self.timescale) * PI * self.scale + self.offset;
        times(turn_around(self.forward, self.right, angle), self.speed.at(random.part()))
    }
}

impl Offset {
    fn at(&self, place: Triple, time: f32) -> Triple {
        std::array::from_fn(|axis| {
            if self.directions[axis] == 0.0 {
                return 0.0;
            }
            // Every axis has its own noise, far away from the ones of the others.
            let apart = axis as f32 * 71.3 + time * self.timescale;
            let noise = layers(self.octaves, |detail| space(place.map(|part| (part * self.scale + apart) * detail)));
            let noise = if self.sign[axis] == 0.0 { noise } else { noise.abs().copysign(self.sign[axis]) };
            noise * self.directions[axis] * self.distance
        })
    }
}

/// Goes one step further in a sequence from 0 to 1, and back again if it is mirrored.
fn step((part, returns): &mut (f32, bool), size: f32, mirror: bool, start: impl Fn(f32) -> f32) -> f32 {
    let now = *part;
    *part += if *returns { -size } else { size };
    if *part > 1.0 {
        if mirror {
            (*part, *returns) = (2.0 - *part, !*returns);
        } else {
            *part = start(*part);
        }
    } else if *part < 0.0 {
        (*part, *returns) = (-*part, !*returns);
    }
    now
}

impl Circle {
    fn put(&self, particle: &mut Particle, points: &[Point], sequence: &mut (f32, bool), random: &mut Random) {
        let point = points[self.point].now;
        let [axis, side, up] = axes(self.axis).map(|axis| normalize(point.direct(axis)));
        let from = subtract(particle.place, point.origin());
        let along = times(axis, dot(from, axis));
        let radius = length(subtract(from, along));
        let part = step(sequence, 1.0 / self.count.max(1.0), self.mirror, f32::fract);
        let (sine, cosine) = (self.bounds.at(part) * TAU).sin_cos();
        let out = add(times(up, cosine), times(side, sine));
        let onward = subtract(times(side, cosine), times(up, sine));
        particle.place = add(add(times(out, radius), along), point.origin());
        let [forward, outward, upward] = self.speed.at(random.parts(1.0));
        let speed = add(add(times(out, outward), times(onward, forward)), times(axis, upward));
        particle.velocity = add(particle.velocity, speed);
    }
}

impl Between {
    fn put(&self, particle: &mut Particle, points: &[Point], sequence: &mut (f32, bool)) {
        let [start, end] = self.points.map(|point| points[point].now.origin());
        let way = subtract(end, start);
        let distance = length(way);
        let direction = normalize(way);
        let from = subtract(particle.place, start);
        let mut across = subtract(from, times(direction, dot(from, direction)));
        let part = step(sequence, 1.0 / (self.count - 1.0).max(1.0), self.mirror, |_| 0.0);
        // Strongest in the middle, and nothing at the ends.
        let middle = 1.0 - (2.0 * part - 1.0).powi(2);
        if self.flags & ARC_NARROWS != 0 {
            across = times(across, middle);
        }
        let mut place = add(add(across, start), times(direction, distance * self.bounds.at(part)));
        if self.flags & ARC != 0 {
            place = add(place, times(self.arc_direction, middle * distance * self.arc));
        }
        particle.place = place;
        if self.flags & ARC_SLOWS != 0 {
            particle.velocity = times(particle.velocity, middle);
        }
        if self.flags & ARC_SHRINKS != 0 {
            particle.size *= 1.0 - self.reduction + self.reduction * middle;
        }
    }
}

/// The part of a direction that is at a right angle to another one.
pub(super) fn sideways(way: Triple, axis: Triple) -> Triple {
    cross(axis, cross(way, axis))
}
