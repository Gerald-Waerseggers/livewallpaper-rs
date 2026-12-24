//! What happens to the particles from frame to frame.

use super::file::{
    Blend, Collision, Inherit, Mix, Obstacle, Operator, Part, Quantity, Reaction, Remap, Ring, Sway, Triple, Vortex,
    Wave,
};
use super::noise::{layers, space};
use super::{Around, Particle, Point, System};
use crate::scene::math::{Matrix, add, cross, dot, length, mix, normalize, subtract, times};
use std::f32::consts::{PI, TAU};

/// A direction, and two others at right angles to it and to each other.
pub fn axes(axis: Triple) -> [Triple; 3] {
    let axis = if length(axis) > 0.0 { normalize(axis) } else { [0.0, 0.0, 1.0] };
    let side = if axis[0] == 0.0 && axis[1] == 0.0 { [1.0, 0.0, 0.0] } else { normalize([axis[1], -axis[0], 0.0]) };
    [axis, side, cross(axis, side)]
}

/// Turns something around an axis.
pub(super) fn turn_around(what: Triple, axis: Triple, angle: f32) -> Triple {
    let axis = normalize(axis);
    let (sine, cosine) = angle.sin_cos();
    let along = times(axis, dot(axis, what) * (1.0 - cosine));
    add(add(times(what, cosine), times(cross(axis, what), sine)), along)
}

/// Where and when something happens.
pub(super) struct Place<'a> {
    around: &'a Around<'a>,
    model: Matrix,
    in_world: bool,
    time: f32,
}

impl<'a> Place<'a> {
    pub fn new(model: Matrix, in_world: bool, around: &'a Around<'a>, time: f32) -> Self {
        Self { around, model, in_world, time }
    }

    pub fn world(&self, place: Triple) -> Triple {
        if self.in_world { place } else { self.model.project(place) }
    }

    fn own(&self, place: Triple) -> Triple {
        if self.in_world { place } else { self.model.inverse().project(place) }
    }
}

/// Does something with all particles. It is told how far the operator has been faded in for each of them.
fn each(particles: &mut [Particle], blend: Option<Blend>, mut change: impl FnMut(&mut Particle, f32)) {
    for particle in particles {
        let amount = blend.map_or(1.0, |blend| blend.at(particle.life()));
        change(particle, amount);
    }
}

impl Sway {
    /// How far the swaying has come, and how strong it is.
    fn at(&self, random: f32) -> (f32, f32, f32) {
        (self.phase.at(random), self.frequency.at(random), self.scale.at(random))
    }

    /// Goes from the smallest to the largest scale and back.
    fn factor(&self, particle: &Particle) -> f32 {
        let (phase, frequency, scale) = self.at(particle.random);
        self.scale.min + (scale - self.scale.min) * 0.5 * (1.0 + ((phase + particle.age) * frequency).sin())
    }
}

impl System {
    /// Lets all operators do their work.
    pub(super) fn work(&mut self, around: &Around, seconds: f32) {
        let definition = self.definition.clone();
        let place = Place::new(self.model, definition.in_world(), around, self.time);
        // Forces that slow particles down are weaker when there are few frames.
        let pull = seconds * (0.025 / around.frame_time.max(0.001)).min(1.0).powf(0.7);
        for particle in &mut self.particles {
            (particle.size, particle.color, particle.alpha) = particle.first;
            particle.last = particle.place;
        }
        for step in &definition.steps {
            let (particles, blend) = (&mut self.particles[..], step.blend);
            match &step.what {
                Operator::Remap(remap) => {
                    each(particles, blend, |particle, amount| remap.apply(particle, &place, &mut self.points, amount));
                }
                Operator::Inherit(inherit) => {
                    if let Some((leader, true)) = &self.leader {
                        each(particles, None, |particle, _| inherit.apply(particle, leader));
                    }
                }
                Operator::Flock { .. } => step.what.flock(particles, blend, self.count, pull),
                Operator::Collide(collision) => collision.apply(particles, &self.points, &place),
                what => what.apply(particles, blend, &self.points, &place, seconds, pull),
            }
        }
    }
}

impl Operator {
    fn apply(
        &self,
        particles: &mut [Particle],
        blend: Option<Blend>,
        points: &[Point],
        place: &Place,
        seconds: f32,
        pull: f32,
    ) {
        let keep = |drag: f32| 1.0 - (drag * pull).min(0.999_999_9);
        let music =
            |music: &Option<super::file::Music>| music.map_or(1.0, |music| music.strength(place.around.spectrum));
        match *self {
            Self::Move { gravity, drag, in_world, limit, only_moving } => {
                let gravity = if in_world && !place.in_world { place.model.inverse().direct(gravity) } else { gravity };
                let (direction, gain, keep) = (normalize(gravity), length(gravity) * seconds, keep(drag));
                each(particles, None, |particle, _| {
                    if !only_moving || particle.velocity != [0.0; 3] {
                        let room = limit.map_or(gain, |limit| (limit - dot(particle.velocity, direction)).max(0.0));
                        particle.velocity = add(particle.velocity, times(direction, gain.min(room)));
                    }
                    particle.place = add(particle.place, times(particle.velocity, seconds));
                    particle.velocity = times(particle.velocity, keep);
                });
            }
            Self::Spin { force, drag } => each(particles, blend, |particle, amount| {
                let spin = add(particle.spin, times(force, seconds * amount));
                particle.rotation = add(particle.rotation, times(spin, seconds * amount));
                particle.spin = times(spin, 1.0 - (drag * pull).min(0.999_999_9) * amount);
            }),
            Self::Fade { rise, fall } => each(particles, None, |particle, _| {
                let life = particle.life();
                particle.alpha *= if life > fall {
                    (1.0 - life) / (1.0 - fall)
                } else if life < rise {
                    life / rise
                } else {
                    1.0
                };
            }),
            Self::Size(change) => each(particles, blend, |particle, amount| {
                particle.size *= mix(1.0, change.value.at(change.time.part(particle.life())), amount);
            }),
            Self::Alpha(change) => each(particles, blend, |particle, amount| {
                particle.alpha *= mix(1.0, change.value.at(change.time.part(particle.life())), amount);
            }),
            Self::Color(change) => each(particles, blend, |particle, amount| {
                let color = change.value.at([change.time.part(particle.life()); 3]);
                particle.color = std::array::from_fn(|part| particle.color[part] * mix(1.0, color[part], amount));
            }),
            Self::SwayPlace { sway, mask, only_moving } => each(particles, blend, |particle, amount| {
                if only_moving && particle.velocity == [0.0; 3] {
                    return;
                }
                let (phase, frequency, scale) = sway.at(particle.random);
                for axis in 0..3 {
                    // Up and down goes at another time than left and right.
                    let phase = if axis == 1 { phase + TAU * particle.random } else { phase };
                    let at = |age: f32| ((phase + age) * frequency).sin();
                    let way = at(particle.age) - at(particle.age - seconds);
                    particle.place[axis] += mask[axis] * scale * way * amount;
                }
            }),
            Self::SwayAlpha(sway) => {
                each(particles, blend, |particle, amount| particle.alpha *= mix(1.0, sway.factor(particle), amount));
            }
            Self::SwaySize(sway) => {
                each(particles, blend, |particle, amount| particle.size *= mix(1.0, sway.factor(particle), amount));
            }
            Self::Attract { point, scale, threshold, reach, limited } => {
                let center = points[point].now.origin();
                each(particles, blend, |particle, amount| {
                    let way = subtract(particle.place, center);
                    let distance = length(way);
                    if distance > 0.0 && distance < threshold {
                        let strength = (1.0 - distance / threshold) * scale * pull;
                        let strength = if limited { strength.min(distance) } else { strength };
                        particle.velocity = subtract(particle.velocity, times(way, strength / distance * amount));
                    }
                    if reach.is_some_and(|reach| passes(particle, center) <= reach) {
                        particle.age = particle.lifetime;
                    }
                });
            }
            Self::KeepDistance { point, distance, strength } => {
                let Point { now, last, .. } = points[point];
                let (center, moved) = (now.origin(), subtract(now.origin(), last.origin()));
                let strength = if strength == 0.0 { 1.0 } else { (strength * seconds).clamp(0.0, 1.0) };
                each(particles, blend, |particle, amount| {
                    let place = add(particle.place, times(moved, amount));
                    let way = subtract(place, center);
                    let factor = (distance / length(way).max(f32::EPSILON) - 1.0) * strength * amount;
                    particle.place = add(place, times(way, factor));
                });
            }
            Self::FollowPoints { points: [start, end] } => {
                let way = |of: fn(&Point) -> Matrix| {
                    let (start, end) = (of(&points[start]).origin(), of(&points[end]).origin());
                    (start, subtract(end, start))
                };
                let ((before, old), (now, new)) = (way(|point| point.last), way(|point| point.now));
                let (direction, distance) = (normalize(old), length(old).max(f32::EPSILON));
                each(particles, blend, |particle, amount| {
                    let along = dot(subtract(particle.place, before), direction);
                    let moved = subtract(times(new, (along / distance).clamp(0.0, 1.0)), times(direction, along));
                    particle.place = add(particle.place, times(add(moved, subtract(now, before)), amount));
                });
            }
            Self::Slow { point, distance, reduction } => {
                let center = points[point].now.origin();
                each(particles, blend, |particle, amount| {
                    let part = distance.part(length(subtract(particle.place, center)));
                    let slower = (pull * reduction.at(part)).clamp(0.0, 1.0);
                    particle.velocity = times(particle.velocity, 1.0 - slower * amount);
                });
            }
            Self::Turbulence { mask, scale, timescale, speed, phase, music: of } => {
                let strength = pull * music(&of);
                each(particles, blend, |particle, amount| {
                    let apart = timescale * place.around.time + phase.at(particle.random);
                    let [x, y, z] = particle.place.map(|part| (part + apart) * scale);
                    let speed = speed.at(particle.random) * strength * amount;
                    for (axis, at) in [[x, y, z], [z, x, y], [y, z, x]].into_iter().enumerate() {
                        if mask[axis] != 0.0 {
                            particle.velocity[axis] += mask[axis] * speed * space(at);
                        }
                    }
                });
            }
            Self::Vortex(vortex) => {
                let pull = pull * music(&vortex.music);
                vortex.apply(particles, blend, &points[vortex.point], seconds, pull);
            }
            Self::LimitSpeed(most) => each(particles, blend, |particle, amount| {
                let factor = most / length(particle.velocity).max(f32::EPSILON);
                particle.velocity = times(particle.velocity, 1.0 + (factor - 1.0).min(0.0) * amount);
            }),
            // These need more than the others.
            Self::Flock { .. } | Self::Remap(_) | Self::Inherit(_) | Self::Collide(_) => {}
        }
    }

    /// Particles that keep together like birds: not too close, and in the same direction.
    fn flock(&self, particles: &mut [Particle], blend: Option<Blend>, frame: usize, pull: f32) {
        let Self::Flock { separation, neighbors, most_speed, factors } = *self else { return };
        // Large flocks take turns.
        let turns = particles.len() / 64 + 1;
        let pull = pull * turns as f32;
        for index in (frame % turns..particles.len()).step_by(turns) {
            let me = particles[index];
            let (mut away, mut close) = ([0.0; 3], 0.0);
            let (mut velocity, mut middle, mut near) = ([0.0; 3], [0.0; 3], 0.0);
            for other in particles.iter().skip(frame / turns % turns).step_by(turns) {
                let way = subtract(me.place, other.place);
                let distance = length(way);
                if other.id == me.id || distance == 0.0 {
                    continue;
                }
                if distance < separation {
                    away = add(away, times(way, separation / distance - 1.0));
                    close += 1.0;
                }
                if distance < neighbors {
                    velocity = add(velocity, other.velocity);
                    middle = add(middle, other.place);
                    near += 1.0;
                }
            }
            let amount = pull * blend.map_or(1.0, |blend| blend.at(me.life()));
            let mut new = me.velocity;
            if close > 0.0 {
                new = add(new, times(away, factors[0] * amount / close));
            }
            if near > 0.0 {
                let turn = subtract(times(velocity, 1.0 / near), me.velocity);
                let join = subtract(times(middle, 1.0 / near), me.place);
                new = add(new, add(times(turn, factors[1] * amount), times(join, factors[2] * amount)));
            }
            if let Some(most) = most_speed.filter(|&most| length(new) > most.max(length(me.velocity))) {
                new = times(normalize(new), most);
            }
            particles[index].velocity = new;
        }
    }
}

/// How close a particle has come to a place on its way since the last frame.
fn passes(particle: &Particle, place: Triple) -> f32 {
    let way = subtract(particle.place, particle.last);
    let from = subtract(place, particle.last);
    let part = (dot(from, way) / dot(way, way).max(f32::EPSILON)).clamp(0.0, 1.0);
    length(subtract(from, times(way, part)))
}

impl Vortex {
    fn apply(&self, particles: &mut [Particle], blend: Option<Blend>, point: &Point, seconds: f32, pull: f32) {
        let center = add(point.now.origin(), self.offset);
        let axis = if self.turns { point.now.direct(self.axis) } else { self.axis };
        let axis = if length(axis) > 0.0001 { normalize(axis) } else { [0.0, 0.0, 1.0] };
        each(particles, blend, |particle, amount| {
            let mut way = subtract(particle.place, center);
            if self.endless {
                way = subtract(way, times(axis, dot(way, axis)));
            }
            let distance = length(way);
            if distance <= 0.0 {
                return;
            }
            let part = match self.ring {
                Some(ring) => (((ring.radius - distance).abs() - ring.width) / ring.distance).clamp(0.0, 1.0),
                None => self.distance.part(distance),
            };
            let around = times(cross(way, axis), self.speed.at(part) * pull * amount / distance);
            let mut velocity = add(particle.velocity, around);
            if self.center != 0.0 || self.ring.is_some() {
                // Without a force, a particle flies straight on and gets away from the middle.
                let mut next = add(way, times(particle.velocity, seconds));
                if self.endless {
                    next = subtract(next, times(axis, dot(next, axis)));
                }
                let back = (distance / length(next).max(f32::EPSILON) - 1.0) * self.center / seconds;
                let to_ring = self.ring.map_or(0.0, |ring| ring.pull(distance, part) * seconds);
                velocity = add(velocity, times(next, (back + to_ring) * amount));
            }
            particle.velocity = velocity;
        });
    }
}

impl Ring {
    fn pull(self, distance: f32, part: f32) -> f32 {
        if part > 0.0 { (1.0 - part) * self.force * (self.radius - distance).signum() } else { 0.0 }
    }
}

impl Inherit {
    pub(super) fn apply(&self, particle: &mut Particle, from: &Particle) {
        let one = |old: f32, new: f32| match self.mix {
            Mix::Set => new,
            Mix::Multiply => old * new,
            Mix::Add => old + new,
            Mix::Subtract => old - new,
        };
        let all = |old: Triple, new: Triple| std::array::from_fn(|axis| one(old[axis], new[axis]));
        if self.color {
            particle.color = all(particle.color, from.color);
        }
        if self.alpha {
            particle.alpha = one(particle.alpha, from.alpha);
        }
        if self.velocity {
            particle.velocity = all(particle.velocity, from.velocity);
        }
        if self.size {
            particle.size = one(particle.size, from.size);
        }
        if self.rotation {
            particle.rotation = all(particle.rotation, from.rotation);
        }
        if self.spin {
            particle.spin = all(particle.spin, from.spin);
        }
    }
}

impl Remap {
    pub(super) fn apply(&self, particle: &mut Particle, place: &Place, points: &mut [Point], amount: f32) {
        let [first, second] = self.input_points.map(|point| points[point].now.origin());
        let to_point = subtract(first, particle.place);
        let vector = match self.input {
            Quantity::Color => Some(particle.color),
            Quantity::Place => Some(particle.place),
            Quantity::Velocity => Some(particle.velocity),
            Quantity::Point => Some(first),
            Quantity::PointDelta => Some(to_point),
            Quantity::PointDirection => Some(normalize(to_point)),
            Quantity::LayerOrigin => Some(place.model.origin()),
            _ => None,
        };
        let number = match self.input {
            Quantity::LifetimeFraction => particle.life(),
            Quantity::Lifetime => particle.lifetime,
            Quantity::Size => particle.size,
            Quantity::Opacity => particle.alpha,
            Quantity::Speed => length(particle.velocity),
            Quantity::Rotation => particle.rotation[2],
            Quantity::Spin => particle.spin[2],
            Quantity::PointDistance => length(to_point),
            Quantity::CameraDistance => length(subtract(place.world(particle.place), place.around.eye)),
            Quantity::BetweenPoints => {
                let way = subtract(second, first);
                -dot(to_point, way) / dot(way, way).max(f32::EPSILON)
            }
            Quantity::Runtime => place.time,
            Quantity::Daytime => place.around.daytime,
            _ => place.around.time,
        };
        let input = vector.map_or([number; 3], |vector| self.input_part.of(vector));
        let value = std::array::from_fn(|axis| {
            let (min, max) = (self.from.min[axis], self.from.max[axis]);
            let span = if max == min { f32::EPSILON } else { max - min };
            let part = (input[axis] - min) / span;
            let part = if self.clamps[0] { part.clamp(0.0, 1.0) } else { part };
            let part = self.wave.at(part, self.scale, self.octaves, particle.random);
            let (low, high) = (self.to.min[axis], self.to.max[axis]);
            let value = part * (high - low) + low;
            if self.clamps[1] { value.clamp(low.min(high), high.max(low)) } else { value }
        });
        self.write(particle, points, value, amount);
    }

    fn write(&self, particle: &mut Particle, points: &mut [Point], value: Triple, amount: f32) {
        let mixed = |old: f32, new: f32| {
            let new = match self.mix {
                Mix::Set => new,
                Mix::Multiply => old * new,
                Mix::Add => old + new,
                Mix::Subtract => old - new,
            };
            mix(old, new, amount)
        };
        let parts = |old: Triple| {
            std::array::from_fn(|axis| match self.output_part {
                Part::Axis(only) if only != axis => old[axis],
                _ => mixed(old[axis], value[axis]),
            })
        };
        let [first, second] = self.output_points;
        let center = points[first].now.origin();
        let along = |from: Triple, way: Triple, distance: f32| add(from, times(normalize(way), distance));
        match self.output {
            Quantity::Lifetime => particle.lifetime = mixed(particle.lifetime, value[0]).max(0.001),
            Quantity::Size => particle.size = mixed(particle.size, value[0]),
            Quantity::Opacity => particle.alpha = mixed(particle.alpha, value[0]),
            Quantity::Rotation => particle.rotation[2] = mixed(particle.rotation[2], value[0]),
            Quantity::Spin => particle.spin[2] = mixed(particle.spin[2], value[0]),
            Quantity::Speed => {
                let speed = mixed(length(particle.velocity), value[0]);
                particle.velocity = times(normalize(particle.velocity), speed);
            }
            Quantity::PointDistance => {
                let way = subtract(particle.place, center);
                particle.place = along(center, way, mixed(length(way), value[0]));
            }
            Quantity::BetweenPoints => {
                let way = subtract(points[second].now.origin(), center);
                let part = dot(subtract(particle.place, center), way) / dot(way, way).max(f32::EPSILON);
                particle.place = add(particle.place, times(way, mixed(part, value[0]) - part));
            }
            Quantity::Color => particle.color = parts(particle.color),
            Quantity::Place => particle.place = parts(particle.place),
            Quantity::Velocity => particle.velocity = parts(particle.velocity),
            Quantity::PointDelta => {
                particle.place = subtract(center, parts(subtract(center, particle.place)));
            }
            Quantity::PointDirection => {
                let way = subtract(center, particle.place);
                particle.place = along(center, times(parts(normalize(way)), -1.0), length(way));
            }
            Quantity::Point => {
                points[first].now = points[first].now.moved_to(parts(center));
                points[first].is_held = true;
            }
            _ => {}
        }
    }
}

impl Part {
    fn of(self, vector: Triple) -> Triple {
        let [x, y, z] = vector;
        let one = match self {
            Self::All => return vector,
            Self::Axis(axis) => vector[axis],
            Self::Sum => x + y + z,
            Self::Average => (x + y + z) / 3.0,
            Self::Max => x.max(y).max(z),
            Self::Min => x.min(y).min(z),
        };
        [one; 3]
    }
}

impl Wave {
    fn at(self, value: f32, scale: f32, octaves: usize, random: f32) -> f32 {
        let part = value * scale;
        let turn = part - part.floor();
        match self {
            Self::None => value,
            Self::Sine => 0.5 * (part * PI - PI / 2.0).sin() + 0.5,
            Self::Square => turn.round(),
            Self::Saw => turn,
            Self::Triangle => 1.0 - (2.0 * part.abs().fract() - 1.0).abs(),
            // Every particle has its own noise.
            Self::Noise => space([random * 97.0, part, 0.0]) * 0.5 + 0.5,
            Self::Layers => layers(octaves, |detail| space([random * 97.0, part * detail, 0.0])) * 0.5 + 0.5,
        }
    }
}

impl Collision {
    fn apply(&self, particles: &mut [Particle], points: &[Point], place: &Place) {
        let point = points[self.point].now;
        let turned = |way: Triple| normalize(if self.follows_point { point.direct(way) } else { way });
        let moved = |origin: Triple| if self.follows_point { point.project(origin) } else { origin };
        match self.with {
            Obstacle::Plane { normal, distance } => {
                let normal = turned(normal);
                let distance = if self.follows_point { distance + dot(point.origin(), normal) } else { distance };
                each(particles, None, |particle, _| {
                    self.push(particle, normal, distance - dot(particle.place, normal));
                });
            }
            Obstacle::Sphere { origin, radius } => {
                let center = if self.follows_point { point.origin() } else { origin };
                each(particles, None, |particle, _| {
                    let way = subtract(particle.place, center);
                    self.push(particle, normalize(way), radius - length(way));
                });
            }
            Obstacle::Edges => {
                let Some([left, bottom, right, top]) = place.around.edges else { return };
                let corner = place.own([left, bottom, 0.0]);
                let sides = [[right, bottom, 0.0], [left, top, 0.0]].map(|other| subtract(place.own(other), corner));
                for side in sides {
                    let (normal, size) = (normalize(side), length(side));
                    let start = dot(corner, normal);
                    each(particles, None, |particle, _| {
                        let at = dot(particle.place, normal) - start;
                        self.push(particle, normal, -at);
                        self.push(particle, times(normal, -1.0), at - size);
                    });
                }
            }
            Obstacle::Quad { origin, normal, forward, size: [width, height] } => {
                let (origin, normal) = (moved(origin), turned(normal));
                let forward = normalize(super::birth::sideways(turned(forward), normal));
                let side = cross(normal, forward);
                each(particles, None, |particle, _| {
                    let height_of = |place: Triple| dot(subtract(place, origin), normal);
                    let (before, now) = (height_of(particle.last), height_of(particle.place));
                    // Only what comes through the front side is stopped.
                    if before < -0.0001 || now >= 0.0 {
                        return;
                    }
                    let part = before / (before - now).max(f32::EPSILON);
                    let hit: Triple = std::array::from_fn(|axis| mix(particle.last[axis], particle.place[axis], part));
                    let hit = subtract(hit, origin);
                    if dot(hit, side).abs() <= width / 2.0 && dot(hit, forward).abs() <= height / 2.0 {
                        self.push(particle, normal, -now);
                    }
                });
            }
        }
    }

    /// Lets a particle react to an obstacle that it is in, if it is.
    fn push(&self, particle: &mut Particle, normal: Triple, depth: f32) {
        if depth <= 0.0 {
            return;
        }
        particle.place = add(particle.place, times(normal, depth));
        let speed = dot(particle.velocity, normal).min(0.0);
        match self.reaction {
            Reaction::Bounce => {
                particle.velocity = subtract(particle.velocity, times(normal, speed * (1.0 + self.bounce)));
            }
            Reaction::Slide => particle.velocity = subtract(particle.velocity, times(normal, speed)),
            Reaction::Stop => particle.velocity = [0.0; 3],
            Reaction::Delete => particle.age = particle.lifetime,
        }
        if self.stops_spin {
            particle.spin = [0.0; 3];
        }
    }
}
