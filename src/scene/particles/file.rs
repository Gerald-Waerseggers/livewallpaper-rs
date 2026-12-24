//! Reads the files that describe systems of particles.
//!
//! A file says where new particles come from (`emitter`), what they are like in the beginning (`initializer`), what
//! happens to them from frame to frame (`operator`) and how they are drawn (`renderer`). Control points are places that
//! all of these can refer to, and a system can have others as its children. What a file leaves out often depends on
//! whether the scene is flat, so that one unit is a pixel, or has depth.

use crate::Result;
use crate::scene::files::Files;
use crate::scene::math::Matrix;
use crate::scene::object::Instance;
use crate::scene::value::{Value, Vector};
use serde_json::Value as Json;
use std::cell::Cell;
use std::rc::Rc;

/// A place, a direction or a color.
pub type Triple = [f32; 3];

/// A system cannot have more particles than this.
const MOST: usize = 100_000;
/// Children can have children of their own, but not without end.
const DEPTH: usize = 10;

/// Flags of a file. The higher ones say which settings of the object do not change it.
pub const IN_WORLD: u32 = 1;
const SUDDEN_FRAMES: u32 = 2;
const PERSPECTIVE: u32 = 4;
const KEEPS_COLOR: u32 = 8;
const KEEPS_SPEED: u32 = 16;
const KEEPS_COUNT: u32 = 32;
const KEEPS_LIFETIME: u32 = 64;
const KEEPS_SIZE: u32 = 128;

/// Flags of a control point.
pub const AT_POINTER: u32 = 1;
pub const PLACED_IN_WORLD: u32 = 2;
pub const FROM_PARENT: u32 = 4;
pub const UNCHANGED: u32 = 8;

/// Limits between which something is chosen for every particle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range<T = f32> {
    pub min: T,
    pub max: T,
}

impl Range {
    pub fn at(self, part: f32) -> f32 {
        self.min + (self.max - self.min) * part
    }

    /// Where a value is between the limits, from 0 to 1.
    pub fn part(self, value: f32) -> f32 {
        // Unlike `clamp`, this also makes a number of what comes out when both limits are the same.
        let part = (value - self.min) / (self.max - self.min);
        // Without a distance between the limits it may be no number at all.
        if part > 0.0 { part.min(1.0) } else { 0.0 }
    }

    fn times(self, factor: f32) -> Self {
        Self { min: self.min * factor, max: self.max * factor }
    }
}

impl Range<Triple> {
    pub fn at(self, parts: Triple) -> Triple {
        std::array::from_fn(|axis| self.min[axis] + (self.max[axis] - self.min[axis]) * parts[axis])
    }

    fn map(self, change: impl Fn(f32) -> f32) -> Self {
        Self { min: self.min.map(&change), max: self.max.map(&change) }
    }
}

/// Everything that a file says about a system of particles.
#[derive(Clone, Debug, Default)]
pub struct Definition {
    /// Tells apart all the files that belong to one object.
    pub number: usize,
    pub material: String,
    pub most: usize,
    pub flags: u32,
    /// How many seconds the system has been running when it is seen for the first time.
    pub start_time: f32,
    /// How often an animated texture plays during the life of a particle.
    pub sequence: f32,
    pub random_frame: bool,
    pub emitters: Vec<Emitter>,
    pub starts: Vec<Start>,
    pub steps: Vec<Step>,
    pub renderers: Vec<Renderer>,
    pub points: Vec<Point>,
    pub children: Vec<Child>,
    /// What the color of all particles is multiplied by.
    pub tint: Triple,
    pub alpha: f32,
}

/// A thing that makes particles.
#[derive(Clone, Debug)]
pub struct Emitter {
    pub shape: Shape,
    pub origin: Triple,
    pub directions: Triple,
    /// How fast new particles fly away from the control point.
    pub speed: Range,
    pub point: usize,
    pub rate: f32,
    pub delay: f32,
    pub duration: f32,
    /// How many particles come at once in the beginning.
    pub instantaneous: usize,
    pub one_per_frame: bool,
    pub period: Option<Period>,
    pub music: Option<Music>,
}

#[derive(Clone, Debug)]
pub enum Shape {
    /// `cone` leaves out a part of the sphere, and `sign` says which half of each axis is used.
    Sphere {
        distance: Range,
        cone: f32,
        sign: Triple,
    },
    Box {
        distance: Range<Triple>,
    },
}

/// For an emitter that stops and starts again and again.
#[derive(Clone, Copy, Debug)]
pub struct Period {
    pub duration: Range,
    pub pause: Range,
    pub most: Option<usize>,
}

/// Lets the music change how strong something is.
#[derive(Clone, Copy, Debug)]
pub struct Music {
    /// Left, right or both sides.
    pub sides: [bool; 2],
    pub bands: [usize; 2],
    pub bounds: Range,
    pub exponent: f32,
}

/// What a new particle is like.
#[derive(Clone, Debug)]
pub enum Start {
    Lifetime {
        range: Range,
        exponent: f32,
    },
    Size {
        range: Range,
        exponent: f32,
    },
    Color {
        range: Range<Triple>,
        exponent: f32,
    },
    /// The colors here are made of hue, saturation and value. Only some hues are used, with `step` between them.
    HsvColor {
        range: Range<Triple>,
        step: f32,
        steps: usize,
    },
    ColorList {
        colors: Vec<Triple>,
        noise: Triple,
    },
    Alpha {
        range: Range,
        exponent: f32,
    },
    Velocity {
        range: Range<Triple>,
        exponent: f32,
    },
    PointVelocity {
        range: Range,
        point: usize,
    },
    TurbulentVelocity(TurbulentVelocity),
    Rotation {
        range: Range<Triple>,
        exponent: f32,
    },
    Offset(Offset),
    Spin {
        range: Range<Triple>,
        exponent: f32,
    },
    Around(Around),
    Between(Between),
    Remap(Remap),
    Inherit(Inherit),
}

#[derive(Clone, Copy, Debug)]
pub struct TurbulentVelocity {
    pub speed: Range,
    pub phase: Range,
    pub timescale: f32,
    pub scale: f32,
    pub offset: f32,
    pub forward: Triple,
    pub right: Triple,
    pub music: Option<Music>,
}

#[derive(Clone, Copy, Debug)]
pub struct Offset {
    pub directions: Triple,
    pub sign: Triple,
    pub scale: f32,
    pub distance: f32,
    pub timescale: f32,
    pub octaves: usize,
}

/// Puts the particles one after the other on a circle around a control point.
#[derive(Clone, Copy, Debug)]
pub struct Around {
    pub count: f32,
    pub bounds: Range,
    pub speed: Range<Triple>,
    pub axis: Triple,
    /// Whether it goes back again instead of starting over.
    pub mirror: bool,
    pub point: usize,
}

/// Puts the particles one after the other on the way between two control points.
#[derive(Clone, Copy, Debug)]
pub struct Between {
    pub count: f32,
    pub bounds: Range,
    pub mirror: bool,
    pub points: [usize; 2],
    pub flags: u32,
    pub arc: f32,
    pub arc_direction: Triple,
    pub reduction: f32,
}

/// How a new value goes together with the one that is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mix {
    Set,
    Multiply,
    Add,
    Subtract,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Quantity {
    LifetimeFraction,
    Lifetime,
    Size,
    Opacity,
    Speed,
    Rotation,
    Spin,
    PointDistance,
    CameraDistance,
    BetweenPoints,
    Runtime,
    Daytime,
    LayerTime,
    Color,
    Place,
    Velocity,
    Point,
    PointDelta,
    PointDirection,
    LayerOrigin,
}

/// Which part of a vector is meant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    All,
    Axis(usize),
    Sum,
    Average,
    Max,
    Min,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wave {
    None,
    Sine,
    Square,
    Saw,
    Triangle,
    Noise,
    Layers,
}

/// Works out one value of a particle from another one.
#[derive(Clone, Copy, Debug)]
pub struct Remap {
    pub mix: Mix,
    pub input: Quantity,
    pub output: Quantity,
    pub input_part: Part,
    pub output_part: Part,
    pub from: Range<Triple>,
    pub to: Range<Triple>,
    pub input_points: [usize; 2],
    pub output_points: [usize; 2],
    pub wave: Wave,
    pub scale: f32,
    pub octaves: usize,
    pub clamps: [bool; 2],
}

/// Takes a value from the particle of the parent that the system belongs to.
#[derive(Clone, Copy, Debug)]
pub struct Inherit {
    pub mix: Mix,
    pub color: bool,
    pub alpha: bool,
    pub velocity: bool,
    pub size: bool,
    pub rotation: bool,
    pub spin: bool,
}

/// Something that happens to all particles in each frame.
#[derive(Clone, Debug)]
pub struct Step {
    pub what: Operator,
    /// Fades the operator in and out during the life of a particle.
    pub blend: Option<Blend>,
}

#[derive(Clone, Copy, Debug)]
pub struct Blend {
    pub rise: Range,
    pub fall: Range,
}

impl Blend {
    pub fn at(self, life: f32) -> f32 {
        let part = |Range { min, max }: Range| match max - min {
            // Without a length it happens at once.
            0.0 => f32::from(u8::from(life >= min)),
            length => ((life - min) / length).clamp(0.0, 1.0),
        };
        part(self.rise) * if self.fall.min >= 1.0 { 1.0 } else { 1.0 - part(self.fall) }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Change<T> {
    pub value: Range<T>,
    pub time: Range,
}

#[derive(Clone, Copy, Debug)]
pub struct Sway {
    pub frequency: Range,
    pub scale: Range,
    pub phase: Range,
}

#[derive(Clone, Copy, Debug)]
pub struct Vortex {
    pub point: usize,
    pub offset: Triple,
    pub axis: Triple,
    /// Whether the axis turns together with the control point.
    pub turns: bool,
    /// Whether it goes on without an end along the axis.
    pub endless: bool,
    pub distance: Range,
    /// Close to the middle, and far away from it.
    pub speed: Range,
    pub music: Option<Music>,
    /// The second version of the vortex can hold particles at their distance, and pull them to a ring.
    pub center: f32,
    pub ring: Option<Ring>,
}

#[derive(Clone, Copy, Debug)]
pub struct Ring {
    pub radius: f32,
    pub width: f32,
    pub distance: f32,
    pub force: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum Operator {
    /// `limit` is the highest speed that gravity gives to a particle.
    Move {
        gravity: Triple,
        drag: f32,
        in_world: bool,
        limit: Option<f32>,
        only_moving: bool,
    },
    Spin {
        force: Triple,
        drag: f32,
    },
    Fade {
        rise: f32,
        fall: f32,
    },
    Size(Change<f32>),
    Color(Change<Triple>),
    Alpha(Change<f32>),
    SwayPlace {
        sway: Sway,
        mask: Triple,
        only_moving: bool,
    },
    SwayAlpha(Sway),
    SwaySize(Sway),
    /// `reach` is the distance at which particles disappear.
    Attract {
        point: usize,
        scale: f32,
        threshold: f32,
        reach: Option<f32>,
        limited: bool,
    },
    KeepDistance {
        point: usize,
        distance: f32,
        strength: f32,
    },
    FollowPoints {
        points: [usize; 2],
    },
    Slow {
        point: usize,
        distance: Range,
        reduction: Range,
    },
    Turbulence {
        mask: Triple,
        scale: f32,
        timescale: f32,
        speed: Range,
        phase: Range,
        music: Option<Music>,
    },
    Vortex(Vortex),
    Flock {
        separation: f32,
        neighbors: f32,
        most_speed: Option<f32>,
        factors: Triple,
    },
    LimitSpeed(f32),
    Remap(Remap),
    Inherit(Inherit),
    Collide(Collision),
}

#[derive(Clone, Copy, Debug)]
pub struct Collision {
    pub with: Obstacle,
    pub reaction: Reaction,
    pub bounce: f32,
    pub point: usize,
    pub follows_point: bool,
    pub stops_spin: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Obstacle {
    Plane {
        normal: Triple,
        distance: f32,
    },
    Sphere {
        origin: Triple,
        radius: f32,
    },
    /// The edges of a flat scene.
    Edges,
    Quad {
        origin: Triple,
        normal: Triple,
        forward: Triple,
        size: [f32; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reaction {
    Bounce,
    Slide,
    Stop,
    Delete,
}

#[derive(Clone, Copy, Debug)]
pub struct Renderer {
    pub kind: RendererKind,
    pub orientation: Orientation,
    pub axis: Triple,
    /// Whether the particles do not turn together with the object.
    pub independent: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum RendererKind {
    Sprite,
    /// Pictures that are drawn out in the direction in which they fly.
    Trail {
        length: f32,
        longest: f32,
        shortest: f32,
    },
    /// A band from particle to particle.
    Rope {
        subdivision: i32,
        smooth: bool,
        scrolling: bool,
        scale: f32,
    },
    /// A band along the way that each particle has come.
    Path {
        subdivision: i32,
        seconds: f32,
        segments: usize,
        scrolling: bool,
        scale: f32,
        fade: [bool; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Orientation {
    Screen,
    Upright,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub flags: u32,
    /// Where it is as long as nothing moves it.
    pub rest: Matrix,
    /// The control point of the parent that it follows.
    pub parent: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// It is always there.
    Always,
    /// Every particle has one that goes with it.
    Follow,
    Birth,
    Death,
}

#[derive(Clone, Debug)]
pub struct Child {
    pub definition: Rc<Definition>,
    pub when: When,
    pub place: Matrix,
    pub probability: f32,
    pub most: usize,
    /// The first control point that is put where the particles of the parent are.
    pub points_from: Option<usize>,
}

/// One element of a file.
#[derive(Clone, Copy)]
struct Keys<'a> {
    json: &'a Json,
    flat: bool,
    flags: u32,
    /// How many control points are used.
    points: &'a Cell<usize>,
}

impl<'a> Keys<'a> {
    /// Another element of the same file.
    fn of(&self, json: &'a Json) -> Self {
        Self { json, ..*self }
    }

    fn value(&self, key: &str) -> Option<Value> {
        Some(Value::from_json(&self.json[key])).filter(|value| !value.is_none())
    }

    fn number(&self, key: &str, usual: f32) -> f32 {
        self.value(key).map_or(usual, |value| value.as_f32())
    }

    /// The usual value depends on whether the scene is flat.
    fn either<T>(&self, flat: T, deep: T) -> T {
        if self.flat { flat } else { deep }
    }

    fn whole(&self, key: &str, usual: usize) -> usize {
        self.value(key).map_or(usual, |value| value.as_number().max(0.0) as usize)
    }

    fn triple(&self, key: &str, usual: Triple) -> Triple {
        match self.value(key) {
            // Parts that are missing are zero.
            Some(Value::Text(text)) => {
                let [x, y, z, _] = Vector::parse(&text).unwrap_or_default().parts;
                [x, y, z]
            }
            Some(value) => value.as_floats(),
            None => usual,
        }
    }

    fn text(&self, key: &str) -> &str {
        self.json[key].as_str().unwrap_or_default()
    }

    /// Reads two values such as `speedmin` and `speedmax`.
    fn range(&self, name: &str, min: f32, max: f32) -> Range {
        Range { min: self.number(&format!("{name}min"), min), max: self.number(&format!("{name}max"), max) }
    }

    fn triples(&self, name: &str, min: Triple, max: Triple) -> Range<Triple> {
        Range { min: self.triple(&format!("{name}min"), min), max: self.triple(&format!("{name}max"), max) }
    }

    fn pair(&self, key: &str, usual: [f32; 2]) -> Range {
        let [min, max, _] = self.triple(key, [usual[0], usual[1], 0.0]);
        Range { min, max }
    }

    fn exponent(&self) -> f32 {
        self.number("exponent", 1.0)
    }

    fn has_flag(&self, flag: usize) -> bool {
        self.whole("flags", 0) & flag != 0
    }

    fn point(&self, key: &str, usual: usize) -> usize {
        let point = self.whole(key, usual).min(7);
        self.points.set(self.points.get().max(point + 1));
        point
    }

    /// Whether a setting of the object changes this element. The bits of the file count for all elements.
    fn follows(&self, bit: u32) -> bool {
        let element = match bit {
            KEEPS_SIZE => 1,
            KEEPS_LIFETIME => 2,
            KEEPS_COLOR => 4,
            KEEPS_SPEED => 8,
            _ => 0,
        };
        self.flags & bit == 0 && self.whole("disabledinstanceoverrides", 0) & element == 0
    }

    fn music(&self) -> Option<Music> {
        let sides = match self.whole("audioprocessingmode", 0) {
            0 => return None,
            1 => [true, false],
            2 => [false, true],
            _ => [true, true],
        };
        let band = |key: &str, usual: usize| self.whole(key, usual).min(15);
        let bounds = self.pair("audioprocessingbounds", [0.8, 1.0]);
        Some(Music {
            sides,
            bands: [band("audioprocessingfrequencystart", 0), band("audioprocessingfrequencyend", 1)],
            bounds,
            exponent: self.number("audioprocessingexponent", 2.0),
        })
    }

    fn mirrors(&self) -> bool {
        self.text("limitbehavior") == "mirror"
    }
}

/// How the settings of an object change a file.
struct Tuning<'a> {
    instance: &'a Instance,
    /// The main color of the file and the one that takes its place, as hue, saturation and value.
    colors: Option<(Triple, Triple)>,
}

impl Tuning<'_> {
    fn speed(&self, keys: &Keys) -> f32 {
        if keys.follows(KEEPS_SPEED) { self.instance.speed } else { 1.0 }
    }

    fn count(&self, keys: &Keys) -> f32 {
        if keys.follows(KEEPS_COUNT) { self.instance.count } else { 1.0 }
    }

    fn size(&self, keys: &Keys) -> f32 {
        if keys.follows(KEEPS_SIZE) { self.instance.size } else { 1.0 }
    }

    /// Moves a color as far as the main color of the file is moved.
    fn color(&self, keys: &Keys, color: Triple) -> Triple {
        let Some((from, to)) = self.colors.filter(|_| keys.follows(KEEPS_COLOR)) else { return color };
        let [hue, saturation, value] = to_hsv(color);
        let hue = if saturation >= 0.01 { (hue + to[0] - from[0]).rem_euclid(1.0) } else { to[0] };
        let part = |part: f32, axis: usize| (part + to[axis] - from[axis]).clamp(0.0, 1.0);
        from_hsv([hue, part(saturation, 1), part(value, 2)])
    }

    /// The same for limits that are given as hue, saturation and value. Their middle goes to the new color.
    fn hsv(&self, keys: &Keys, range: Range<Triple>) -> Range<Triple> {
        let Some((from, to)) = self.colors.filter(|_| keys.follows(KEEPS_COLOR)) else { return range };
        let part = |part: f32, axis: usize| match axis {
            0 => part + to[0] - from[0],
            _ => (part + to[axis] - from[axis]).clamp(0.0, 1.0),
        };
        let moved = |color: Triple| std::array::from_fn(|axis| part(color[axis], axis));
        Range { min: moved(range.min), max: moved(range.max) }
    }
}

impl Emitter {
    fn read(name: &str, keys: &Keys, tuning: &Tuning) -> Option<Self> {
        let count = tuning.count(keys);
        let period = keys.has_flag(4).then(|| {
            let ordered = |range: Range| Range { min: range.min.min(range.max), max: range.max };
            let time = |name: &str, min: f32, max: f32| {
                let number = |start: &str, usual: f32| keys.number(&format!("{start}periodic{name}"), usual);
                ordered(Range { min: number("min", min), max: number("max", max) })
            };
            let most = keys.whole("maxtoemitperperiod", 0);
            Period {
                duration: time("duration", 2.0, 3.0),
                pause: time("delay", 1.0, 2.0),
                most: (most > 0).then_some((most as f32 * count) as usize),
            }
        });
        let (shape, directions) = match name {
            "sphererandom" => {
                let distance = keys.range("distance", 0.0, keys.either(256.0, 1.0));
                let (cone, sign) = (keys.number("cone", 0.0), keys.triple("sign", [0.0; 3]));
                (Shape::Sphere { distance, cone, sign }, [1.0, 1.0, 0.0])
            }
            "boxrandom" => {
                let distance = keys.triples("distance", [0.0; 3], keys.either([256.0, 256.0, 0.0], [1.0; 3]));
                (Shape::Box { distance }, keys.either([1.0, 1.0, 0.0], [1.0; 3]))
            }
            _ => return None,
        };
        Some(Self {
            directions: keys.triple("directions", directions),
            shape,
            origin: keys.triple("origin", [0.0; 3]),
            speed: keys.range("speed", 0.0, 0.0).times(tuning.speed(keys)),
            point: keys.point("controlpoint", 0),
            rate: keys.number("rate", 10.0) * count,
            delay: keys.number("delay", 0.0),
            duration: keys.number("duration", 0.0),
            instantaneous: keys.whole("instantaneous", 0),
            one_per_frame: keys.has_flag(2),
            period,
            music: keys.music(),
        })
    }
}

impl Start {
    fn read(name: &str, keys: &Keys, tuning: &Tuning) -> Option<Self> {
        let exponent = keys.exponent();
        let one = [1.0; 3];
        Some(match name {
            "lifetimerandom" => {
                let factor = if keys.follows(KEEPS_LIFETIME) { tuning.instance.lifetime } else { 1.0 };
                Self::Lifetime { range: keys.range("", 0.0, 1.0).times(factor), exponent }
            }
            "sizerandom" => {
                let range = keys.range("", keys.either(5.0, 0.001), keys.either(50.0, 1.0));
                Self::Size { range: range.times(tuning.size(keys)), exponent }
            }
            "colorrandom" => {
                let range = keys.triples("", [0.0; 3], [255.0; 3]).map(|part| part / 255.0);
                let color = |color: Triple| tuning.color(keys, color);
                Self::Color { range: Range { min: color(range.min), max: color(range.max) }, exponent }
            }
            "hsvcolorrandom" => {
                let (range, steps) = (keys.hsv(), keys.whole("huesteps", 6));
                // Without a difference between the limits all hues are meant. Then the last one is also the first one.
                let span = Some(range.max[0] - range.min[0]).filter(|&span| span != 0.0).unwrap_or(1.0);
                let gaps = if span.fract().abs() < 0.001 { steps } else { steps.saturating_sub(1) };
                let step = if steps > 1 { span / gaps as f32 } else { 0.0 };
                Self::HsvColor { range: tuning.hsv(keys, range), step, steps }
            }
            "colorlist" => Self::ColorList {
                colors: keys.colors().into_iter().map(|color| to_hsv(tuning.color(keys, color))).collect(),
                noise: [
                    keys.number("huenoise", 0.0),
                    keys.number("saturationnoise", 0.0),
                    keys.number("valuenoise", 0.0),
                ],
            },
            "alpharandom" => Self::Alpha { range: keys.range("", 0.05, 1.0), exponent },
            "velocityrandom" => {
                let most = keys.either([32.0, 32.0, 0.0], one);
                let speed = tuning.speed(keys);
                Self::Velocity {
                    range: keys.triples("", most.map(|part| -part), most).map(|part| part * speed),
                    exponent,
                }
            }
            "inheritcontrolpointvelocity" => Self::PointVelocity {
                range: keys.range("", 0.1, 0.2).times(tuning.speed(keys)),
                point: keys.point("controlpoint", 0),
            },
            "turbulentvelocityrandom" => Self::TurbulentVelocity(TurbulentVelocity {
                speed: keys.range("speed", keys.either(100.0, 0.5), keys.either(250.0, 1.0)).times(tuning.speed(keys)),
                phase: keys.range("phase", 0.0, 0.1),
                timescale: keys.number("timescale", 1.0) * tuning.instance.rate,
                scale: keys.number("scale", 1.0),
                offset: keys.number("offset", 0.0),
                forward: keys.triple("forward", [0.0, 1.0, 0.0]),
                right: keys.triple("right", [0.0, 0.0, 1.0]),
                music: keys.music(),
            }),
            "rotationrandom" => {
                Self::Rotation { range: keys.triples("", [0.0; 3], [0.0, 0.0, std::f32::consts::TAU]), exponent }
            }
            "positionoffsetrandom" => Self::Offset(Offset {
                directions: keys.triple("directions", keys.either([1.0, 1.0, 0.0], one)),
                sign: keys.triple("sign", [0.0; 3]),
                scale: keys.number("scale", keys.either(0.001, 1.0)),
                distance: keys.number("distance", keys.either(100.0, 0.1)),
                timescale: keys.number("timescale", 1.0),
                octaves: keys.whole("octaves", 3),
            }),
            "angularvelocityrandom" => {
                let speed = tuning.speed(keys);
                let range = keys.triples("", [0.0, 0.0, -5.0], [0.0, 0.0, 5.0]);
                Self::Spin { range: range.map(|part| part * speed), exponent }
            }
            "mapsequencearoundcontrolpoint" => {
                let speed = tuning.speed(keys);
                Self::Around(Around {
                    count: keys.number("count", 32.0) * if keys.has_flag(1) { tuning.count(keys) } else { 1.0 },
                    bounds: keys.pair("bounds", [0.0, 1.0]),
                    speed: keys.triples("speed", [0.0; 3], [0.0; 3]).map(|part| part * speed),
                    axis: keys.triple("axis", [0.0, 0.0, 1.0]),
                    mirror: keys.mirrors(),
                    point: keys.point("controlpoint", 0),
                })
            }
            "mapsequencebetweencontrolpoints" => Self::Between(Between {
                count: keys.number("count", 32.0) * if keys.has_flag(16) { tuning.count(keys) } else { 1.0 },
                bounds: keys.pair("bounds", [0.0, 1.0]),
                mirror: keys.mirrors(),
                points: [keys.point("controlpointstart", 0), keys.point("controlpointend", 1)],
                flags: keys.whole("flags", 0) as u32,
                arc: keys.number("arcamount", 0.3),
                arc_direction: keys.triple("arcdirection", [0.0, 1.0, 0.0]),
                reduction: keys.number("sizereductionamount", 0.9),
            }),
            "remapinitialvalue" => Self::Remap(Remap::read(keys)),
            "inheritinitialvaluefromevent" => Self::Inherit(Inherit::read(keys, "setcolor")?),
            _ => return None,
        })
    }
}

impl Remap {
    fn read(keys: &Keys) -> Self {
        let quantity = |key: &str, usual: Quantity| match keys.text(key) {
            "lifetimefraction" => Quantity::LifetimeFraction,
            "maxlifetime" => Quantity::Lifetime,
            "size" => Quantity::Size,
            "opacity" => Quantity::Opacity,
            "speed" => Quantity::Speed,
            "rotation" => Quantity::Rotation,
            "angularspeed" => Quantity::Spin,
            "distancetocontrolpoint" => Quantity::PointDistance,
            "distancetocamera" => Quantity::CameraDistance,
            "positionbetweentwocontrolpoints" => Quantity::BetweenPoints,
            "runtime" | "particlesystemtime" => Quantity::Runtime,
            "timeofday" => Quantity::Daytime,
            "layertime" => Quantity::LayerTime,
            "color" => Quantity::Color,
            "position" => Quantity::Place,
            "velocity" => Quantity::Velocity,
            "controlpoint" => Quantity::Point,
            "deltatocontrolpoint" => Quantity::PointDelta,
            "directiontocontrolpoint" => Quantity::PointDirection,
            "layerorigin" => Quantity::LayerOrigin,
            _ => usual,
        };
        let part = |key: &str| match keys.text(key) {
            "x" => Part::Axis(0),
            "y" => Part::Axis(1),
            "z" => Part::Axis(2),
            "sum" => Part::Sum,
            "average" => Part::Average,
            "max" => Part::Max,
            "min" => Part::Min,
            _ => Part::All,
        };
        let limit = |key: &str, usual: f32| match keys.value(key) {
            Some(Value::Text(text)) => Value::Text(text).as_floats(),
            _ => [keys.number(key, usual); 3],
        };
        Self {
            mix: match keys.text("operation") {
                "remap" => Mix::Set,
                "add" => Mix::Add,
                "subtract" => Mix::Subtract,
                _ => Mix::Multiply,
            },
            input: quantity("input", Quantity::LifetimeFraction),
            output: quantity("output", Quantity::Size),
            input_part: part("inputcomponent"),
            output_part: part("outputcomponent"),
            from: Range { min: limit("inputrangemin", 0.0), max: limit("inputrangemax", 1.0) },
            to: Range { min: limit("outputrangemin", 0.0), max: limit("outputrangemax", 1.0) },
            input_points: [keys.point("inputcontrolpoint0", 0), keys.point("inputcontrolpoint1", 1)],
            output_points: [keys.point("outputcontrolpoint0", 0), keys.point("outputcontrolpoint1", 1)],
            wave: match keys.text("transformfunction") {
                "sine" => Wave::Sine,
                "square" => Wave::Square,
                "saw" => Wave::Saw,
                "triangle" => Wave::Triangle,
                "simplexnoise" => Wave::Noise,
                "fbmnoise" => Wave::Layers,
                _ => Wave::None,
            },
            scale: keys.number("transforminputscale", 2.0),
            octaves: keys.whole("transformoctaves", 3),
            clamps: [keys.has_flag(1), keys.has_flag(2)],
        }
    }
}

impl Inherit {
    fn read(keys: &Keys, usual: &str) -> Option<Self> {
        let name = Some(keys.text("input")).filter(|name| !name.is_empty()).unwrap_or(usual);
        let (mix, what) = [("set", Mix::Set), ("multiply", Mix::Multiply), ("add", Mix::Add)]
            .into_iter()
            .find_map(|(start, mix)| Some((mix, name.strip_prefix(start)?)))?;
        Some(Self {
            mix,
            color: matches!(what, "color" | "coloropacity"),
            alpha: matches!(what, "opacity" | "coloropacity"),
            velocity: what == "velocity",
            size: what == "size",
            rotation: what == "rotation",
            spin: what == "angularvelocity",
        })
    }
}

impl Step {
    fn read(name: &str, keys: &Keys, tuning: &Tuning) -> Option<Self> {
        let (rise, fall) = (keys.time("blendin", 0.0, 0.0), keys.time("blendout", 1.0, 1.0));
        let everywhere = rise == Range::default() && fall == Range { min: 1.0, max: 1.0 };
        let blend = (!everywhere).then_some(Blend { rise, fall });
        Some(Self { what: Operator::read(name, keys, tuning)?, blend })
    }
}

impl Operator {
    fn read(name: &str, keys: &Keys, tuning: &Tuning) -> Option<Self> {
        let time = Range { min: keys.number("starttime", 0.0), max: keys.number("endtime", 1.0) };
        let speed = tuning.speed(keys);
        let change = |factor: f32| Change {
            value: Range { min: keys.number("startvalue", 1.0), max: keys.number("endvalue", 0.0) }.times(factor),
            time,
        };
        let sway = |frequency: Range, scale: Range| Sway {
            frequency,
            scale,
            phase: keys.range("phase", 0.0, std::f32::consts::TAU),
        };
        let vortex = |second: bool| Vortex {
            point: keys.point("controlpoint", 0),
            offset: if second { [0.0; 3] } else { keys.triple("offset", [0.0; 3]) },
            axis: keys.triple("axis", [0.0, 0.0, 1.0]),
            turns: second,
            endless: keys.has_flag(1),
            distance: Range {
                min: keys.number("distanceinner", keys.either(500.0, 1.0)),
                max: keys.number("distanceouter", keys.either(650.0, 2.0)),
            },
            speed: Range {
                min: keys.number("speedinner", keys.either(2500.0, 1.0)),
                max: keys.number("speedouter", 0.0),
            }
            .times(speed),
            music: keys.music(),
            center: if second && keys.has_flag(2) { keys.number("centerforce", 1.0) } else { 0.0 },
            ring: (second && keys.has_flag(4)).then(|| Ring {
                radius: keys.number("ringradius", keys.either(300.0, 1.0)),
                width: keys.number("ringwidth", keys.either(50.0, 0.2)),
                distance: keys.number("ringpulldistance", keys.either(50.0, 0.25)),
                force: keys.number("ringpullforce", keys.either(10.0, 0.05)),
            }),
        };
        Some(match name {
            "movement" => {
                let limit = keys.number("gravityspeedlimit", 0.0);
                Self::Move {
                    gravity: keys.triple("gravity", [0.0; 3]).map(|part| part * speed),
                    drag: keys.number("drag", 0.0),
                    in_world: keys.has_flag(1),
                    limit: (limit > 0.0).then_some(limit * speed),
                    only_moving: keys.has_flag(2),
                }
            }
            "angularmovement" => Self::Spin {
                force: keys.triple("force", [0.0; 3]).map(|part| part * speed),
                drag: keys.number("drag", 0.0),
            },
            "alphafade" => Self::Fade { rise: keys.number("fadeintime", 0.5), fall: keys.number("fadeouttime", 0.5) },
            "sizechange" => Self::Size(change(tuning.size(keys))),
            "alphachange" => Self::Alpha(change(1.0)),
            "colorchange" => {
                let color = |key: &str, usual: f32| tuning.color(keys, keys.triple(key, [usual; 3]));
                Self::Color(Change {
                    value: Range { min: color("startvalue", 1.0), max: color("endvalue", 0.0) },
                    time,
                })
            }
            "oscillateposition" => Self::SwayPlace {
                sway: sway(
                    keys.range("frequency", 1.0, 5.0).times(speed),
                    keys.range("scale", 0.0, keys.either(10.0, 0.5)),
                ),
                mask: keys.triple("mask", [1.0, 1.0, 0.0]),
                only_moving: keys.value("onlywhenmoving").is_some_and(|value| value.as_bool()),
            },
            "oscillatealpha" => {
                Self::SwayAlpha(sway(keys.range("frequency", 1.0, 10.0), keys.range("scale", 0.0, 1.0)))
            }
            "oscillatesize" => Self::SwaySize(sway(keys.range("frequency", 1.0, 10.0), keys.range("scale", 0.8, 1.2))),
            "controlpointattract" => Self::Attract {
                point: keys.point("controlpoint", 0),
                scale: keys.number("scale", keys.either(512.0, 20.0)) * speed,
                threshold: keys.number("threshold", keys.either(512.0, 5.0)),
                reach: keys.has_flag(1).then(|| keys.number("deletethreshold", keys.either(15.0, 0.5))),
                limited: keys.has_flag(2),
            },
            "maintaindistancetocontrolpoint" => Self::KeepDistance {
                point: keys.point("controlpoint", 0),
                distance: keys.number("distance", keys.either(200.0, 1.0)),
                strength: keys.number("variablestrength", 0.0),
            },
            "maintaindistancebetweencontrolpoints" => {
                Self::FollowPoints { points: [keys.point("controlpointstart", 0), keys.point("controlpointend", 1)] }
            }
            "reducemovementnearcontrolpoint" => Self::Slow {
                point: keys.point("controlpoint", 0),
                distance: Range {
                    min: keys.number("distanceinner", keys.either(100.0, 0.5)),
                    max: keys.number("distanceouter", keys.either(350.0, 1.0)),
                },
                reduction: Range { min: keys.number("reductioninner", 100.0), max: keys.number("reductionouter", 0.0) },
            },
            "turbulence" => Self::Turbulence {
                mask: keys.triple("mask", keys.either([1.0, 1.0, 0.0], [1.0; 3])),
                scale: keys.number("scale", keys.either(0.01, 0.5)),
                timescale: keys.number("timescale", keys.either(20.0, 1.0)) * tuning.instance.rate,
                speed: keys.range("speed", keys.either(500.0, 1.0), keys.either(1000.0, 5.0)).times(speed),
                phase: keys.range("phase", 0.0, 0.0),
                music: keys.music(),
            },
            "vortex" => Self::Vortex(vortex(false)),
            "vortex_v2" => Self::Vortex(vortex(true)),
            "boids" => Self::Flock {
                separation: keys.number("separationthreshold", keys.either(20.0, 0.02)),
                neighbors: keys.number("neighborthreshold", keys.either(50.0, 0.2)),
                most_speed: keys.has_flag(1).then(|| keys.number("maxspeed", keys.either(500.0, 1.0))),
                factors: [
                    keys.number("separationfactor", 15.0),
                    keys.number("alignmentfactor", 1.0),
                    keys.number("cohesionfactor", 2.0),
                ],
            },
            "capvelocity" => Self::LimitSpeed(keys.number("maxspeed", keys.either(100.0, 1.0))),
            "remapvalue" => Self::Remap(Remap::read(keys)),
            "inheritvaluefromevent" => Self::Inherit(Inherit::read(keys, "setcoloropacity")?),
            _ => Self::Collide(Collision::read(name, keys)?),
        })
    }
}

impl Collision {
    fn read(name: &str, keys: &Keys) -> Option<Self> {
        let up = [0.0, 1.0, 0.0];
        let with = match name {
            "collisionplane" => Obstacle::Plane {
                normal: keys.triple("plane", up),
                distance: keys.number("distance", keys.either(-150.0, 0.0)),
            },
            "collisionsphere" => Obstacle::Sphere {
                origin: keys.triple("origin", keys.either([0.0, -200.0, 0.0], [0.0; 3])),
                radius: keys.number("radius", keys.either(50.0, 1.0)),
            },
            "collisionbounds" => Obstacle::Edges,
            "collisionquad" => {
                let [width, height, _] = keys.triple("size", keys.either([200.0, 200.0, 0.0], [1.0, 1.0, 0.0]));
                Obstacle::Quad {
                    origin: keys.triple("origin", keys.either([0.0, -150.0, 0.0], [0.0; 3])),
                    normal: keys.triple("plane", up),
                    forward: keys.triple("forward", [0.0, 0.0, 1.0]),
                    size: [width, height],
                }
            }
            _ => return None,
        };
        Some(Self {
            with,
            reaction: match keys.text("collisionbehavior") {
                "slide" => Reaction::Slide,
                "stop" => Reaction::Stop,
                "delete" => Reaction::Delete,
                _ => Reaction::Bounce,
            },
            bounce: keys.number("bouncefactor", 0.5),
            point: keys.point("controlpoint", 0),
            follows_point: keys.has_flag(1),
            stops_spin: keys.has_flag(2),
        })
    }
}

impl Renderer {
    fn read(name: &str, keys: &Keys) -> Option<Self> {
        let is = |key: &str| keys.value(key).is_some_and(|value| value.as_bool());
        let scale = keys.number("uvscale", 1.0);
        let kind = match name {
            "sprite" => RendererKind::Sprite,
            "spritetrail" => RendererKind::Trail {
                length: keys.number("length", 0.05),
                longest: keys.number("maxlength", 10.0),
                shortest: keys.number("minlength", 0.0),
            },
            "rope" => RendererKind::Rope {
                subdivision: keys.whole("subdivision", 4).min(32) as i32,
                smooth: is("uvsmoothing"),
                scrolling: is("uvscrolling"),
                scale: if scale == 0.0 { 1.0 } else { scale },
            },
            "ropetrail" => RendererKind::Path {
                subdivision: keys.whole("subdivision", 1).min(32) as i32,
                seconds: keys.number("length", 1.0).max(0.001),
                segments: keys.whole("segments", 4).clamp(2, 1000),
                scrolling: is("uvscrolling"),
                scale: if scale == 0.0 { 1.0 } else { scale },
                fade: [is("fadealpha"), is("fadesize")],
            },
            _ => return None,
        };
        let orientation = match keys.text("orientation") {
            "upright" => Orientation::Upright,
            "fixed" => Orientation::Fixed,
            _ => Orientation::Screen,
        };
        Some(Self { kind, orientation, axis: keys.triple("axis", [0.0; 3]), independent: keys.has_flag(1) })
    }
}

impl Keys<'_> {
    /// The limits of `hsvcolorrandom` as hue, saturation and value.
    fn hsv(&self) -> Range<Triple> {
        let ranges = [self.range("hue", 0.0, 1.0), self.range("saturation", 0.5, 1.0), self.range("value", 0.5, 1.0)];
        Range { min: ranges.map(|range| range.min), max: ranges.map(|range| range.max) }
    }

    /// The colors of a `colorlist`.
    fn colors(&self) -> Vec<Triple> {
        let one = |json: &Json| {
            let [red, green, blue, _] = Value::from_json(json).as_vector().parts;
            [red, green, blue]
        };
        match &self.json["colors"] {
            Json::Array(colors) => colors.iter().map(one).collect(),
            Json::Null => vec![[1.0; 3]],
            json => vec![one(json)],
        }
    }

    fn time(&self, name: &str, start: f32, end: f32) -> Range {
        Range { min: self.number(&format!("{name}start"), start), max: self.number(&format!("{name}end"), end) }
    }
}

/// A file as it is, together with the files of its children.
pub struct File {
    json: Json,
    /// `None` for a child that cannot be read.
    children: Vec<Option<File>>,
}

/// What a file is read for.
pub struct Reading<'a> {
    pub flat: bool,
    pub hdr: bool,
    pub instance: &'a Instance,
    /// The names of everything in the files that is not known.
    pub unknown: Vec<String>,
    /// How many files have been read.
    pub count: usize,
}

impl<'a> Reading<'a> {
    pub fn new(flat: bool, hdr: bool, instance: &'a Instance) -> Self {
        Self { flat, hdr, instance, unknown: Vec::new(), count: 0 }
    }
}

impl File {
    pub fn load(files: &Files, name: &str, problems: &mut Vec<String>) -> Result<Self> {
        Self::load_deep(files, name, problems, 0)
    }

    fn load_deep(files: &Files, name: &str, problems: &mut Vec<String>, depth: usize) -> Result<Self> {
        let json = files.json(name)?;
        let mut children = Vec::new();
        if depth < DEPTH {
            for child in json["children"].as_array().into_iter().flatten() {
                let child = Self::load_deep(files, child["name"].as_str().unwrap_or_default(), problems, depth + 1);
                children.push(child.map_err(|error| problems.push(error)).ok());
            }
        }
        Ok(Self { json, children })
    }

    /// A file with children for the tests.
    #[cfg(test)]
    pub fn new(json: Json, children: impl IntoIterator<Item = File>) -> Self {
        Self { json, children: children.into_iter().map(Some).collect() }
    }

    fn list(&self, key: &str) -> impl Iterator<Item = &Json> {
        self.json[key].as_array().into_iter().flatten()
    }

    /// Works out what the file means with the settings of an object.
    pub fn read(&self, reading: &mut Reading) -> Rc<Definition> {
        let Reading { flat, hdr, instance, count: number, .. } = *reading;
        reading.count += 1;
        let points = Cell::new(1);
        let flags = self.json["flags"].as_u64().unwrap_or_default() as u32;
        let file = Keys { json: &self.json, flat, flags, points: &points };

        let main = self.color(&file);
        // Only a color that differs from the one in the file counts.
        let differs = |(new, old): (f32, f32)| (new - old).abs() >= 0.9 / 255.0;
        let color = instance.color.filter(|_| flags & KEEPS_COLOR == 0);
        let color = color.filter(|color| color.iter().copied().zip(main.unwrap_or([1.0; 3])).any(differs));
        let tuning = Tuning { instance, colors: main.zip(color).map(|(main, color)| (to_hsv(main), to_hsv(color))) };
        let brightness = if hdr && flags & KEEPS_COLOR == 0 { instance.brightness } else { 1.0 };

        let unknown = &mut reading.unknown;
        let emitters = self.elements("emitter", file, unknown, |name, keys| Emitter::read(name, keys, &tuning));
        let starts = self.elements("initializer", file, unknown, |name, keys| Start::read(name, keys, &tuning));
        let steps = self.elements("operator", file, unknown, |name, keys| Step::read(name, keys, &tuning));
        let mut renderers = self.elements("renderer", file, unknown, Renderer::read);
        if renderers.is_empty() {
            renderers.extend(Renderer::read("sprite", &file.of(&Json::Null)));
        }

        let mut children = Vec::new();
        for (json, child) in self.list("children").zip(&self.children) {
            let Some(child) = child else { continue };
            let child = Child::read(&file.of(json), child.read(reading));
            for point in child.definition.points.iter().filter(|point| point.flags & FROM_PARENT != 0) {
                points.set(points.get().max(point.parent + 1));
            }
            children.push(child);
        }
        let point = |index: usize| match self.json["controlpoint"].get(index) {
            Some(json) => Point::read(&file.of(json), index, instance),
            None => Point::read(&file.of(&Json::Null), index, instance),
        };
        Rc::new(Definition {
            number,
            material: file.text("material").to_owned(),
            most: file.whole("maxcount", 0).min(MOST),
            flags,
            start_time: file.number("starttime", 0.0),
            sequence: file.number("sequencemultiplier", 1.0),
            random_frame: file.text("animationmode") == "randomframe",
            emitters,
            starts,
            steps,
            renderers,
            points: (0..points.get()).map(point).collect(),
            children,
            tint: match color.filter(|_| main.is_none()) {
                Some(color) => color.map(|part| part * brightness),
                None => [brightness; 3],
            },
            alpha: instance.alpha,
        })
    }

    /// Reads all elements of one kind, and remembers the names that are not known.
    fn elements<'a, T>(
        &'a self,
        key: &str,
        file: Keys<'a>,
        unknown: &mut Vec<String>,
        read: impl Fn(&str, &Keys) -> Option<T>,
    ) -> Vec<T> {
        let mut all = Vec::new();
        for json in self.list(key) {
            let name = json["name"].as_str().unwrap_or_default();
            match read(name, &file.of(json)) {
                Some(element) => all.push(element),
                // Boxes do not stop anything in Wallpaper Engine either.
                None if name == "collisionbox" || unknown.iter().any(|known| known == name) => {}
                None => unknown.push(name.to_owned()),
            }
        }
        all
    }

    /// The color that the particles have on the whole, if the file gives them one.
    fn color(&self, file: &Keys) -> Option<Triple> {
        let middle = |range: Range<Triple>| range.at([0.5; 3]);
        let first = self.list("initializer").filter_map(|json| {
            let keys = file.of(json);
            match keys.text("name") {
                "colorrandom" => Some(middle(keys.triples("", [0.0; 3], [255.0; 3])).map(|part| part / 255.0)),
                "hsvcolorrandom" => Some(from_hsv(middle(keys.hsv()))),
                "colorlist" => keys.colors().first().copied(),
                _ => None,
            }
        });
        first.last().or_else(|| {
            let change =
                self.list("operator").map(|json| file.of(json)).find(|keys| keys.text("name") == "colorchange");
            change.map(|keys| keys.triple("startvalue", [1.0; 3]))
        })
    }
}

impl Point {
    fn read(keys: &Keys, index: usize, instance: &Instance) -> Self {
        let flags = keys.whole("flags", 0) as u32;
        let mine = |of: &[Option<Triple>; 8]| {
            of.get(index).copied().flatten().filter(|_| flags & (AT_POINTER | FROM_PARENT) == 0)
        };
        let offset = mine(&instance.points).unwrap_or_else(|| keys.triple("offset", [0.0; 3]));
        let angles = mine(&instance.point_angles).unwrap_or_else(|| keys.triple("angles", [0.0; 3]));
        Self {
            flags,
            rest: Matrix::placed(offset, angles, [1.0; 3]),
            parent: keys.whole("parentcontrolpoint", 0).min(7),
        }
    }
}

impl Child {
    fn read(keys: &Keys, definition: Rc<Definition>) -> Self {
        let (origin, angles) = (keys.triple("origin", [0.0; 3]), keys.triple("angles", [0.0; 3]));
        let first = keys.whole("controlpointstartindex", 0);
        Self {
            definition,
            when: match keys.text("type") {
                "eventfollow" => When::Follow,
                "eventspawn" => When::Birth,
                "eventdeath" => When::Death,
                _ => When::Always,
            },
            place: Matrix::placed(origin, angles, keys.triple("scale", [1.0; 3])),
            probability: keys.number("probability", 1.0),
            most: keys.whole("maxcount", 10),
            points_from: keys.has_flag(1).then_some(if first < 8 { first } else { 0 }),
        }
    }
}

impl Definition {
    pub fn in_world(&self) -> bool {
        self.flags & IN_WORLD != 0
    }

    /// Whether the system is drawn so that things look smaller in the distance, also in a flat scene.
    pub fn has_perspective(&self) -> bool {
        self.flags & PERSPECTIVE != 0
    }

    /// Whether the frames of an animated texture fade into each other.
    pub fn blends_frames(&self) -> bool {
        self.flags & SUDDEN_FRAMES == 0 && !self.random_frame
    }

    /// Whether the system or one of its children follows the music.
    pub fn hears_music(&self) -> bool {
        self.emitters.iter().any(|emitter| emitter.music.is_some())
            || self
                .starts
                .iter()
                .any(|start| matches!(start, Start::TurbulentVelocity(velocity) if velocity.music.is_some()))
            || self.steps.iter().any(|step| match &step.what {
                Operator::Turbulence { music, .. } | Operator::Vortex(Vortex { music, .. }) => music.is_some(),
                _ => false,
            })
            || self.children.iter().any(|child| child.definition.hears_music())
    }

    /// How many particles come in a second.
    pub fn rate(&self) -> f32 {
        self.emitters.iter().map(|emitter| emitter.rate).sum()
    }

    /// The longest time that a particle lives.
    pub fn lifetime(&self) -> f32 {
        let mut lifetimes = self.starts.iter().filter_map(|start| match start {
            Start::Lifetime { range, .. } => Some(range.max.max(range.min)),
            _ => None,
        });
        lifetimes.next_back().unwrap_or(1.0)
    }

    /// The number of positions that each particle has to remember, and how much time is between them.
    pub fn trail(&self) -> Option<(usize, f32)> {
        self.renderers.iter().rev().find_map(|renderer| match renderer.kind {
            RendererKind::Path { segments, seconds, .. } => Some((segments, seconds / segments as f32)),
            _ => None,
        })
    }
}

/// Turns red, green and blue into hue, saturation and value, all from 0 to 1.
pub fn to_hsv([red, green, blue]: Triple) -> Triple {
    let (max, min) = (red.max(green).max(blue), red.min(green).min(blue));
    let spread = max - min;
    if spread < 0.00001 || max <= 0.0 {
        return [0.0, 0.0, max];
    }
    let hue = if red >= max {
        (green - blue) / spread
    } else if green >= max {
        2.0 + (blue - red) / spread
    } else {
        4.0 + (red - green) / spread
    };
    [(hue / 6.0).rem_euclid(1.0), spread / max, max]
}

pub fn from_hsv([hue, saturation, value]: Triple) -> Triple {
    let sector = hue.rem_euclid(1.0) * 6.0;
    let part = sector.fract();
    let (low, falling, rising) =
        (value * (1.0 - saturation), value * (1.0 - saturation * part), value * (1.0 - saturation * (1.0 - part)));
    match sector as i32 {
        0 => [value, rising, low],
        1 => [falling, value, low],
        2 => [low, value, rising],
        3 => [low, falling, value],
        4 => [rising, low, value],
        _ => [value, low, falling],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(json: Json) -> File {
        File::new(json, [])
    }

    fn near(a: Triple, b: Triple) {
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3), "{a:?} is not {b:?}");
    }

    #[test]
    fn converts_colors() {
        for color in [[1.0, 0.5, 0.25], [0.1, 0.9, 0.3], [0.0, 0.2, 0.8], [0.7, 0.1, 0.6], [0.4; 3], [0.0; 3]] {
            near(from_hsv(to_hsv(color)), color);
        }
        near(to_hsv([0.0, 0.0, 0.5]), [2.0 / 3.0, 1.0, 0.5]);
    }

    #[test]
    fn follows_the_settings_of_the_object() {
        let file = file(json!({
            "maxcount": 20,
            "emitter": [{ "name": "boxrandom", "rate": 4, "speedmax": 10 }],
            "initializer": [
                { "name": "sizerandom", "min": 2, "max": 4 },
                { "name": "lifetimerandom", "min": 1, "max": 2, "disabledinstanceoverrides": 2 },
                { "name": "colorrandom", "min": "255 0 0", "max": "255 0 0" },
            ],
            "operator": [{ "name": "sizechange" }, { "name": "collisionbox" }, { "name": "dance" }],
        }));
        let color = Some([0.0, 0.0, 1.0]);
        let instance = Instance { size: 2.0, count: 0.5, speed: 3.0, lifetime: 9.0, color, ..Instance::default() };
        let mut reading = Reading::new(true, false, &instance);
        let definition = file.read(&mut reading);
        assert_eq!(reading.unknown, ["dance"]);
        let emitter = &definition.emitters[0];
        assert_eq!((emitter.rate, emitter.speed.max, definition.most), (2.0, 30.0, 20));
        let Shape::Box { distance } = &emitter.shape else { panic!() };
        assert_eq!(distance.max, [256.0, 256.0, 0.0]);
        assert_eq!(definition.lifetime(), 2.0);
        let Start::Size { range, .. } = definition.starts[0] else { panic!() };
        assert_eq!(range, Range { min: 4.0, max: 8.0 });
        let Start::Color { range, .. } = definition.starts[2] else { panic!() };
        near(range.min, [0.0, 0.0, 1.0]);
        let Operator::Size(change) = definition.steps[0].what else { panic!() };
        assert_eq!(change.value, Range { min: 2.0, max: 0.0 });
        assert!(matches!(definition.renderers[..], [Renderer { kind: RendererKind::Sprite, .. }]));
        assert_eq!(definition.tint, [1.0; 3]);
    }

    #[test]
    fn keeps_what_the_file_wants_to_keep() {
        let file = file(json!({
            "flags": 248,
            "emitter": [{ "name": "sphererandom" }],
            "initializer": [{ "name": "sizerandom" }],
        }));
        let instance = Instance { size: 2.0, count: 0.5, color: Some([1.0, 0.0, 0.0]), ..Instance::default() };
        let definition = file.read(&mut Reading::new(false, false, &instance));
        assert_eq!(definition.emitters[0].rate, 10.0);
        let Start::Size { range, .. } = definition.starts[0] else { panic!() };
        assert_eq!(range, Range { min: 0.001, max: 1.0 });
        assert_eq!(definition.tint, [1.0; 3]);
    }

    #[test]
    fn colors_everything_when_the_file_has_no_color() {
        let mut instance = Instance { brightness: 2.0, color: Some([1.0, 0.5, 0.0]), ..Instance::default() };
        instance.points[1] = Some([7.0, 8.0, 9.0]);
        let file = file(json!({
            "controlpoint": [{}, {}, { "offset": "1 2 3" }],
            "operator": [{ "name": "vortex", "controlpoint": 2 }],
        }));
        let definition = file.read(&mut Reading::new(true, true, &instance));
        assert_eq!(definition.tint, [2.0, 1.0, 0.0]);
        assert_eq!(definition.points.len(), 3);
        assert_eq!(definition.points[1].rest.origin(), [7.0, 8.0, 9.0]);
        assert_eq!(definition.points[2].rest.origin(), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn fades_operators() {
        let blend = Blend { rise: Range { min: 0.0, max: 0.5 }, fall: Range { min: 0.8, max: 1.0 } };
        let parts = [0.0, 0.25, 0.6, 0.9, 1.0].map(|life| blend.at(life));
        assert!(parts.iter().zip([0.0, 0.5, 1.0, 0.5, 0.0]).all(|(a, b)| (a - b).abs() < 1e-5), "{parts:?}");
    }
}
