//! The things in a scene, with all properties that users, scripts and animations can change.

use super::math::Matrix;
use super::value::{Value, Vector};
use serde_json::Value as Json;

/// A field that can be read and changed as a [`Value`].
trait Property {
    fn put(&mut self, value: &Value);
    fn value(&self) -> Value;
}

impl Property for bool {
    fn put(&mut self, value: &Value) {
        *self = value.as_bool();
    }

    fn value(&self) -> Value {
        Value::Bool(*self)
    }
}

impl Property for f32 {
    fn put(&mut self, value: &Value) {
        *self = value.as_f32();
    }

    fn value(&self) -> Value {
        Value::Number(f64::from(*self))
    }
}

impl Property for i32 {
    fn put(&mut self, value: &Value) {
        *self = value.as_number() as i32;
    }

    fn value(&self) -> Value {
        Value::Number(f64::from(*self))
    }
}

impl Property for String {
    fn put(&mut self, value: &Value) {
        *self = value.as_text();
    }

    fn value(&self) -> Value {
        Value::Text(self.clone())
    }
}

impl<const N: usize> Property for [f32; N] {
    fn put(&mut self, value: &Value) {
        *self = value.as_floats();
    }

    fn value(&self) -> Value {
        Value::Vector(Vector::new(*self))
    }
}

/// Lists the names that scene files and scripts use for the fields of a type.
macro_rules! properties {
    ($type:ident { $($name:literal => $field:ident),* $(,)? }) => {
        impl $type {
            pub const NAMES: &'static [&'static str] = &[$($name),*];

            /// Changes a property by its name. Says whether there is such a property.
            pub fn set(&mut self, name: &str, value: &Value) -> bool {
                match name {
                    $($name => self.$field.put(value),)*
                    _ => return false,
                }
                true
            }

            pub fn get(&self, name: &str) -> Option<Value> {
                Some(match name {
                    $($name => self.$field.value(),)*
                    _ => return None,
                })
            }
        }
    };
}

/// The settings of the whole scene.
#[derive(Clone, Debug)]
pub struct General {
    pub clear: bool,
    pub clear_color: [f32; 3],
    pub ambient_color: [f32; 3],
    pub skylight_color: [f32; 3],
    pub hdr: bool,
    pub bloom: bool,
    pub bloom_strength: f32,
    pub bloom_threshold: f32,
    pub bloom_tint: [f32; 3],
    pub bloom_hdr_feather: f32,
    pub bloom_hdr_iterations: i32,
    pub bloom_hdr_scatter: f32,
    pub bloom_hdr_strength: f32,
    pub bloom_hdr_threshold: f32,
    pub fade: bool,
    pub parallax: bool,
    pub parallax_amount: f32,
    pub parallax_delay: f32,
    pub parallax_mouse: f32,
    pub shake: bool,
    pub shake_amplitude: f32,
    pub shake_roughness: f32,
    pub shake_speed: f32,
    /// The height of the view in degrees, for scenes with depth.
    pub fov: f32,
    /// The same for single layers with depth in a flat scene.
    pub layer_fov: f32,
    pub near: f32,
    pub far: f32,
    pub zoom: f32,
    pub gravity_direction: [f32; 3],
    pub gravity_strength: f32,
    pub wind: bool,
    pub wind_direction: [f32; 3],
    pub wind_strength: f32,
    pub fog_distance: bool,
    pub fog_distance_color: [f32; 3],
    pub fog_distance_start: f32,
    pub fog_distance_end: f32,
    pub fog_distance_exponent: f32,
    pub fog_distance_start_density: f32,
    pub fog_distance_end_density: f32,
    pub fog_height: bool,
    pub fog_height_color: [f32; 3],
    pub fog_height_start: f32,
    pub fog_height_end: f32,
    pub fog_height_exponent: f32,
    pub fog_height_start_density: f32,
    pub fog_height_end_density: f32,
}

impl Default for General {
    fn default() -> Self {
        Self {
            clear: true,
            clear_color: [0.7; 3],
            ambient_color: [0.3; 3],
            skylight_color: [0.3; 3],
            hdr: false,
            bloom: true,
            bloom_strength: 2.0,
            bloom_threshold: 0.65,
            bloom_tint: [1.0; 3],
            bloom_hdr_feather: 0.1,
            bloom_hdr_iterations: 8,
            bloom_hdr_scatter: 1.619,
            bloom_hdr_strength: 2.0,
            bloom_hdr_threshold: 1.0,
            fade: true,
            parallax: false,
            parallax_amount: 0.5,
            parallax_delay: 0.1,
            parallax_mouse: 0.5,
            shake: false,
            shake_amplitude: 0.5,
            shake_roughness: 1.0,
            shake_speed: 3.0,
            fov: 50.0,
            layer_fov: 95.0,
            near: 0.1,
            far: 10000.0,
            zoom: 1.0,
            gravity_direction: [0.0, -1.0, 0.0],
            gravity_strength: 1.0,
            wind: false,
            wind_direction: [0.707, 0.707, 0.0],
            wind_strength: 1.0,
            fog_distance: false,
            fog_distance_color: [1.0; 3],
            fog_distance_start: 0.0,
            fog_distance_end: 100.0,
            fog_distance_exponent: 1.0,
            fog_distance_start_density: 0.0,
            fog_distance_end_density: 1.0,
            fog_height: false,
            fog_height_color: [1.0; 3],
            fog_height_start: 0.0,
            fog_height_end: 100.0,
            fog_height_exponent: 1.0,
            fog_height_start_density: 0.0,
            fog_height_end_density: 1.0,
        }
    }
}

properties!(General {
    "clearenabled" => clear,
    "clearcolor" => clear_color,
    "ambientcolor" => ambient_color,
    "skylightcolor" => skylight_color,
    "hdr" => hdr,
    "bloom" => bloom,
    "bloomstrength" => bloom_strength,
    "bloomthreshold" => bloom_threshold,
    "bloomtint" => bloom_tint,
    "bloomhdrfeather" => bloom_hdr_feather,
    "bloomhdriterations" => bloom_hdr_iterations,
    "bloomhdrscatter" => bloom_hdr_scatter,
    "bloomhdrstrength" => bloom_hdr_strength,
    "bloomhdrthreshold" => bloom_hdr_threshold,
    "camerafade" => fade,
    "cameraparallax" => parallax,
    "cameraparallaxamount" => parallax_amount,
    "cameraparallaxdelay" => parallax_delay,
    "cameraparallaxmouseinfluence" => parallax_mouse,
    "camerashake" => shake,
    "camerashakeamplitude" => shake_amplitude,
    "camerashakeroughness" => shake_roughness,
    "camerashakespeed" => shake_speed,
    "fov" => fov,
    "perspectiveoverridefov" => layer_fov,
    "nearz" => near,
    "farz" => far,
    "zoom" => zoom,
    "gravitydirection" => gravity_direction,
    "gravitystrength" => gravity_strength,
    "windenabled" => wind,
    "winddirection" => wind_direction,
    "windstrength" => wind_strength,
    "fogdistance" => fog_distance,
    "fogdistancecolor" => fog_distance_color,
    "fogdistancestart" => fog_distance_start,
    "fogdistanceend" => fog_distance_end,
    "fogdistanceexponent" => fog_distance_exponent,
    "fogdistancestartdensity" => fog_distance_start_density,
    "fogdistanceenddensity" => fog_distance_end_density,
    "fogheight" => fog_height,
    "fogheightcolor" => fog_height_color,
    "fogheightstart" => fog_height_start,
    "fogheightend" => fog_height_end,
    "fogheightexponent" => fog_height_exponent,
    "fogheightstartdensity" => fog_height_start_density,
    "fogheightenddensity" => fog_height_end_density,
});

/// One thing in the scene. Other things can be fixed to it, and then move together with it.
#[derive(Clone, Debug)]
pub struct Object {
    pub id: i64,
    pub name: String,
    pub parent: Option<usize>,
    /// The part of a puppet that the object is fixed to.
    pub attachment: String,
    pub origin: [f32; 3],
    /// In radians.
    pub angles: [f32; 3],
    pub scale: [f32; 3],
    pub visible: bool,
    /// How much the object moves when the camera does.
    pub parallax_depth: [f32; 2],
    /// Whether the object notices the mouse.
    pub solid: bool,
    /// Whether the mouse does not reach what is behind the object.
    pub stops_clicks: bool,
    /// The place in the order of drawing, in scenes that have an order of their own.
    pub sort_order: i32,
    pub kind: Kind,
    /// What plays in the object, as far as that is known already.
    pub playback: Option<Box<Playback>>,
    /// How far the animations of a puppet are, one for each of its animation layers.
    pub players: Vec<Playback>,
    /// Whether a script removed the object from the scene.
    pub removed: bool,
    /// Where the object is, together with everything that it is fixed to. Worked out for each frame.
    pub matrix: Matrix,
    /// Whether the object and everything that it is fixed to are visible.
    pub shown: bool,
}

#[derive(Clone, Debug, Default)]
pub enum Kind {
    /// Only holds other things together.
    #[default]
    Group,
    Image(Box<Image>),
    Text(Box<Text>),
    Particles(Box<Particles>),
    Sound(Box<Sound>),
    Light(Box<Light>),
    Model(Box<Model>),
    Camera(Box<Camera>),
}

impl Default for Object {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            parent: None,
            attachment: String::new(),
            origin: [0.0; 3],
            angles: [0.0; 3],
            scale: [1.0; 3],
            visible: true,
            parallax_depth: [1.0; 2],
            solid: true,
            stops_clicks: false,
            sort_order: 0,
            kind: Kind::Group,
            playback: None,
            players: Vec::new(),
            removed: false,
            matrix: Matrix::IDENTITY,
            shown: true,
        }
    }
}

properties!(Object {
    "name" => name,
    "origin" => origin,
    "angles" => angles,
    "scale" => scale,
    "visible" => visible,
    "parallaxDepth" => parallax_depth,
    "solid" => solid,
    "disablepropagation" => stops_clicks,
    "sortorder" => sort_order,
    "attachment" => attachment,
});

/// The frames of an animated texture, a video, a sound or a system of particles, and how far it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Playback {
    pub medium: Medium,
    pub playing: bool,
    pub rate: f32,
    pub looped: bool,
    pub seconds: f32,
    /// Zero as long as nobody knows.
    pub duration: f32,
    /// When each frame of a texture begins.
    pub frames: Vec<f32>,
    /// Whether it came to its end since the last frame of the scene.
    pub ended: bool,
    /// Counts how often a script went to another place, so that a player notices.
    pub jumps: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Medium {
    Frames,
    Video,
    Sound,
    Particles,
}

impl Playback {
    pub fn new(medium: Medium) -> Self {
        Self {
            medium,
            playing: true,
            rate: 1.0,
            looped: true,
            seconds: 0.0,
            duration: 0.0,
            frames: Vec::new(),
            ended: false,
            jumps: 0,
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        self.ended = false;
        if !self.playing || self.duration <= 0.0 {
            return;
        }
        let next = self.seconds + seconds * self.rate;
        self.ended = !(0.0..self.duration).contains(&next);
        self.seconds = if self.looped { next.rem_euclid(self.duration) } else { next.clamp(0.0, self.duration) };
        self.playing = self.looped || !self.ended;
    }

    /// The number of the frame that is shown.
    pub fn frame(&self) -> usize {
        self.frames.partition_point(|&start| start <= self.seconds).saturating_sub(1)
    }

    pub fn go_to(&mut self, seconds: f32) {
        self.seconds = seconds.clamp(0.0, self.duration.max(0.0));
        self.jumps += 1;
    }

    /// Goes on, or starts again after the end. A sound that is still playing starts again, too.
    pub fn play(&mut self) {
        let is_over = !self.looped && self.duration > 0.0 && self.seconds >= self.duration;
        if is_over || (self.medium == Medium::Sound && self.playing) {
            self.go_to(0.0);
        }
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.go_to(0.0);
    }

    pub fn go_to_frame(&mut self, frame: usize) {
        if let Some(&start) = self.frames.get(frame) {
            self.go_to(start);
        }
    }
}

/// What pictures and texts have in common.
#[derive(Clone, Debug)]
pub struct Look {
    /// Negative as long as only the picture says how large the layer is.
    pub size: [f32; 2],
    pub color: [f32; 3],
    pub alpha: f32,
    pub brightness: f32,
    /// How the layer changes the colors behind it, by the numbers of the shader file `common_blending.h`.
    pub blend_mode: i32,
    pub copy_background: bool,
    /// Whether parts that are farther away look smaller, in a scene that is flat otherwise.
    pub perspective: bool,
    pub alignment: String,
    pub clamp: bool,
    pub unfiltered: bool,
    pub cast_shadow: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            size: [-1.0; 2],
            color: [1.0; 3],
            alpha: 1.0,
            brightness: 1.0,
            blend_mode: 0,
            copy_background: false,
            perspective: false,
            alignment: String::new(),
            clamp: false,
            unfiltered: false,
            cast_shadow: false,
        }
    }
}

properties!(Look {
    "size" => size,
    "color" => color,
    "alpha" => alpha,
    "brightness" => brightness,
    "colorBlendMode" => blend_mode,
    "copybackground" => copy_background,
    "perspective" => perspective,
    "alignment" => alignment,
    "clampuvs" => clamp,
    "nointerpolation" => unfiltered,
    "castshadow" => cast_shadow,
});

impl Look {
    /// How far the middle of the layer is from its origin.
    pub fn offset(&self) -> [f32; 2] {
        let [width, height] = self.size.map(|side| side.max(0.0));
        let has = |side: &str| self.alignment.contains(side);
        let part = |low: bool, high: bool| f32::from(u8::from(low)) / 2.0 - f32::from(u8::from(high)) / 2.0;
        [width * part(has("left"), has("right")), height * part(has("bottom"), has("top"))]
    }
}

/// A picture, or a rectangle that shows something else.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub model: String,
    pub look: Look,
    /// What the scene changes about the material of the model.
    pub instance: Json,
    pub effects: Vec<Effect>,
    pub animation_layers: Vec<AnimationLayer>,
    pub config: Json,
}

/// An animation of a puppet, which can play together with others.
#[derive(Clone, Debug)]
pub struct AnimationLayer {
    pub id: i64,
    pub name: String,
    pub animation: i64,
    pub visible: bool,
    pub additive: bool,
    pub blend: f32,
    pub rate: f32,
    pub blend_in: bool,
    pub blend_out: bool,
    pub blend_time: f32,
}

impl Default for AnimationLayer {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            animation: 0,
            visible: true,
            additive: false,
            blend: 1.0,
            rate: 1.0,
            blend_in: false,
            blend_out: false,
            blend_time: 0.5,
        }
    }
}

properties!(AnimationLayer {
    "visible" => visible,
    "additive" => additive,
    "blend" => blend,
    "rate" => rate,
    "blendin" => blend_in,
    "blendout" => blend_out,
    "blendtime" => blend_time,
});

/// An effect on a layer.
#[derive(Clone, Debug, Default)]
pub struct Effect {
    pub id: i64,
    pub name: String,
    pub file: String,
    pub visible: bool,
    /// What the scene changes about the material of each pass.
    pub passes: Vec<Json>,
}

#[derive(Clone, Debug, Default)]
pub struct Text {
    pub look: Look,
    pub effects: Vec<Effect>,
    pub writing: Writing,
}

/// What is written, and in which way.
#[derive(Clone, Debug, PartialEq)]
pub struct Writing {
    pub text: String,
    pub font: String,
    pub point_size: f32,
    pub horizontal: String,
    pub vertical: String,
    /// The edge or corner of the screen from which the text keeps its distance.
    pub anchor: String,
    pub block_align: bool,
    pub limit_rows: bool,
    pub max_rows: i32,
    pub limit_width: bool,
    pub max_width: f32,
    pub ellipsis: bool,
    pub padding: [f32; 2],
    pub spacing: [f32; 2],
    pub background: bool,
    pub background_color: [f32; 3],
    pub background_brightness: f32,
    pub depth_test: bool,
    /// Whether the letters may have an outline, a shadow or soft edges.
    pub styled: bool,
    pub outline: bool,
    pub outline_color: [f32; 3],
    pub outline_width: f32,
    pub shadow: bool,
    pub shadow_color: [f32; 3],
    pub shadow_offset: [f32; 2],
    pub shadow_radius: f32,
    pub shadow_opacity: f32,
    pub blur: bool,
    pub blur_radius: f32,
}

impl Default for Writing {
    fn default() -> Self {
        Self {
            text: String::new(),
            font: String::new(),
            point_size: 32.0,
            horizontal: "center".to_owned(),
            vertical: "center".to_owned(),
            anchor: "none".to_owned(),
            block_align: false,
            limit_rows: false,
            max_rows: 1,
            limit_width: false,
            max_width: 500.0,
            ellipsis: false,
            padding: [0.0; 2],
            spacing: [0.0; 2],
            background: false,
            background_color: [0.0; 3],
            background_brightness: 1.0,
            depth_test: false,
            styled: false,
            outline: false,
            outline_color: [0.0; 3],
            outline_width: 1.0,
            shadow: false,
            shadow_color: [0.0; 3],
            shadow_offset: [2.0; 2],
            shadow_radius: 1.0,
            shadow_opacity: 1.0,
            blur: false,
            blur_radius: 1.0,
        }
    }
}

properties!(Writing {
    "text" => text,
    "font" => font,
    "pointsize" => point_size,
    "horizontalalign" => horizontal,
    "verticalalign" => vertical,
    "anchor" => anchor,
    "blockalign" => block_align,
    "limitrows" => limit_rows,
    "maxrows" => max_rows,
    "limitwidth" => limit_width,
    "maxwidth" => max_width,
    "limituseellipsis" => ellipsis,
    "padding" => padding,
    "spacing" => spacing,
    "opaquebackground" => background,
    "backgroundcolor" => background_color,
    "backgroundbrightness" => background_brightness,
    "depthtest" => depth_test,
    "msdf" => styled,
    "outline" => outline,
    "outlinecolor" => outline_color,
    "outlinethickness" => outline_width,
    "dropshadow" => shadow,
    "dropshadowcolor" => shadow_color,
    "dropshadowoffset" => shadow_offset,
    "dropshadowsize" => shadow_radius,
    "dropshadowopacity" => shadow_opacity,
    "blur" => blur,
    "blursize" => blur_radius,
});

/// Many small pictures that move by rules.
#[derive(Clone, Debug, Default)]
pub struct Particles {
    pub file: String,
    pub instance: Instance,
}

/// What a scene changes about a system of particles.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub alpha: f32,
    pub size: f32,
    pub count: f32,
    pub speed: f32,
    pub lifetime: f32,
    pub rate: f32,
    pub brightness: f32,
    /// Replaces the color of the particles when there is one.
    pub color: Option<[f32; 3]>,
    pub points: [Option<[f32; 3]>; 8],
    pub point_angles: [Option<[f32; 3]>; 8],
}

impl Default for Instance {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            size: 1.0,
            count: 1.0,
            speed: 1.0,
            lifetime: 1.0,
            rate: 1.0,
            brightness: 1.0,
            color: None,
            points: [None; 8],
            point_angles: [None; 8],
        }
    }
}

impl Instance {
    pub fn set(&mut self, name: &str, value: &Value) -> bool {
        let number = match name {
            "alpha" => &mut self.alpha,
            "size" => &mut self.size,
            "count" => &mut self.count,
            "speed" => &mut self.speed,
            "lifetime" => &mut self.lifetime,
            "rate" => &mut self.rate,
            "brightness" => &mut self.brightness,
            "colorn" => {
                self.color = Some(value.as_floats());
                return true;
            }
            // Older files count from 0 to 255.
            "color" => {
                self.color = Some(value.as_floats().map(|part: f32| part / 255.0));
                return true;
            }
            _ => {
                let (points, index) = match name.strip_prefix("controlpointangle") {
                    Some(index) => (&mut self.point_angles, index),
                    None => (&mut self.points, name.strip_prefix("controlpoint").unwrap_or_default()),
                };
                let Some(point) = index.parse().ok().and_then(|index: usize| points.get_mut(index)) else {
                    return false;
                };
                *point = Some(value.as_floats());
                return true;
            }
        };
        *number = value.as_f32();
        true
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        Some(match name {
            "alpha" => self.alpha.value(),
            "size" => self.size.value(),
            "count" => self.count.value(),
            "speed" => self.speed.value(),
            "lifetime" => self.lifetime.value(),
            "rate" => self.rate.value(),
            "brightness" => self.brightness.value(),
            "colorn" => self.color.unwrap_or([1.0; 3]).value(),
            "color" => self.color.unwrap_or([1.0; 3]).map(|part| part * 255.0).value(),
            _ => {
                let (points, index) = match name.strip_prefix("controlpointangle") {
                    Some(index) => (&self.point_angles, index),
                    None => (&self.points, name.strip_prefix("controlpoint")?),
                };
                points.get(index.parse::<usize>().ok()?)?.unwrap_or_default().value()
            }
        })
    }
}

#[derive(Clone, Debug)]
pub struct Sound {
    pub files: Vec<String>,
    /// `loop`, `random` or `single`.
    pub mode: String,
    pub volume: f32,
    pub min_time: f32,
    pub max_time: f32,
    pub silent_start: bool,
    /// Whether it gets quieter with the distance, and comes from the side where the object is.
    pub spatial: bool,
    pub attenuation: f32,
    /// Closer than this it does not get louder.
    pub min_distance: f32,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            mode: "loop".to_owned(),
            volume: 1.0,
            min_time: 1.0,
            max_time: 5.0,
            silent_start: false,
            spatial: false,
            attenuation: 1.0,
            min_distance: 1.0,
        }
    }
}

properties!(Sound {
    "playbackmode" => mode,
    "volume" => volume,
    "mintime" => min_time,
    "maxtime" => max_time,
    "startsilent" => silent_start,
    "spatialization" => spatial,
    "attenuation" => attenuation,
    "mindistance" => min_distance,
});

#[derive(Clone, Debug)]
pub struct Light {
    /// `lpoint`, `lspot`, `ltube` or `ldirectional`, and for older scenes `point`.
    pub light: String,
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
    pub exponent: f32,
    pub inner_cone: f32,
    pub outer_cone: f32,
    pub cast_shadow: bool,
    pub cast_volumetrics: bool,
    pub density: f32,
    pub volumetrics_exponent: f32,
    pub control_point: [f32; 3],
}

impl Default for Light {
    fn default() -> Self {
        Self {
            light: String::new(),
            color: [1.0; 3],
            intensity: 1.0,
            radius: 1000.0,
            exponent: 2.0,
            inner_cone: 0.0,
            outer_cone: 45.0,
            cast_shadow: false,
            cast_volumetrics: false,
            density: 1.0,
            volumetrics_exponent: 1.0,
            control_point: [0.0; 3],
        }
    }
}

properties!(Light {
    "light" => light,
    "color" => color,
    "intensity" => intensity,
    "radius" => radius,
    "exponent" => exponent,
    "innercone" => inner_cone,
    "outercone" => outer_cone,
    "castshadow" => cast_shadow,
    "castvolumetrics" => cast_volumetrics,
    "density" => density,
    "volumetricsexponent" => volumetrics_exponent,
    "controlpoint" => control_point,
});

/// A body with three dimensions.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub file: String,
    pub skin: i32,
    pub cast_shadow: bool,
    pub animation_layers: Vec<AnimationLayer>,
}

properties!(Model { "skin" => skin, "castshadow" => cast_shadow });

#[derive(Clone, Debug)]
pub struct Camera {
    pub fov: f32,
    pub zoom: f32,
    pub path: String,
    pub queue_mode: String,
}

impl Default for Camera {
    fn default() -> Self {
        Self { fov: 50.0, zoom: 1.0, path: String::new(), queue_mode: String::new() }
    }
}

properties!(Camera { "fov" => fov, "zoom" => zoom, "path" => path, "queuemode" => queue_mode });

impl Object {
    /// Changes any property of the object. Says whether it has one with this name.
    pub fn change(&mut self, name: &str, value: &Value) -> bool {
        self.set(name, value)
            || match &mut self.kind {
                Kind::Image(image) => image.look.set(name, value),
                Kind::Text(text) => text.writing.set(name, value) || text.look.set(name, value),
                Kind::Particles(particles) => particles.instance.set(name, value),
                Kind::Sound(sound) => sound.set(name, value),
                Kind::Light(light) => light.set(name, value),
                Kind::Model(model) => model.set(name, value),
                Kind::Camera(camera) => camera.set(name, value),
                Kind::Group => false,
            }
    }

    /// What any property of the object is at the moment.
    pub fn property(&self, name: &str) -> Option<Value> {
        self.get(name).or_else(|| match &self.kind {
            Kind::Image(image) => image.look.get(name),
            Kind::Text(text) => text.writing.get(name).or_else(|| text.look.get(name)),
            Kind::Particles(particles) => particles.instance.get(name),
            Kind::Sound(sound) => sound.get(name),
            Kind::Light(light) => light.get(name),
            Kind::Model(model) => model.get(name),
            Kind::Camera(camera) => camera.get(name),
            Kind::Group => None,
        })
    }

    pub fn effects(&self) -> &[Effect] {
        match &self.kind {
            Kind::Image(image) => &image.effects,
            Kind::Text(text) => &text.effects,
            _ => &[],
        }
    }

    pub fn effects_mut(&mut self) -> &mut [Effect] {
        match &mut self.kind {
            Kind::Image(image) => &mut image.effects,
            Kind::Text(text) => &mut text.effects,
            _ => &mut [],
        }
    }

    pub fn animation_layers_mut(&mut self) -> Option<&mut Vec<AnimationLayer>> {
        match &mut self.kind {
            Kind::Image(image) => Some(&mut image.animation_layers),
            Kind::Model(model) => Some(&mut model.animation_layers),
            _ => None,
        }
    }

    pub fn animation_layers(&self) -> Option<&Vec<AnimationLayer>> {
        match &self.kind {
            Kind::Image(image) => Some(&image.animation_layers),
            Kind::Model(model) => Some(&model.animation_layers),
            _ => None,
        }
    }

    pub fn look(&self) -> Option<&Look> {
        match &self.kind {
            Kind::Image(image) => Some(&image.look),
            Kind::Text(text) => Some(&text.look),
            _ => None,
        }
    }

    pub fn look_mut(&mut self) -> Option<&mut Look> {
        match &mut self.kind {
            Kind::Image(image) => Some(&mut image.look),
            Kind::Text(text) => Some(&mut text.look),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_properties_by_name() {
        let mut object = Object { kind: Kind::Text(Box::default()), ..Object::default() };
        assert!(object.change("origin", &Value::Text("1 2 3".to_owned())));
        assert!(object.change("pointsize", &Value::Number(12.0)) && object.change("alpha", &Value::Number(0.5)));
        assert!(!object.change("volume", &Value::Number(0.5)));
        assert_eq!(object.property("origin"), Some(Value::vector([1.0, 2.0, 3.0])));
        assert_eq!(object.property("pointsize"), Some(Value::Number(12.0)));
        assert_eq!(object.property("volume"), None);
    }

    #[test]
    fn aligns() {
        let mut look = Look { size: [100.0, 50.0], ..Look::default() };
        assert_eq!(look.offset(), [0.0, 0.0]);
        look.alignment = "topleft".to_owned();
        assert_eq!(look.offset(), [50.0, -25.0]);
        look.alignment = "bottomright".to_owned();
        assert_eq!(look.offset(), [-50.0, 25.0]);
    }

    #[test]
    fn overrides_particles() {
        let mut instance = Instance::default();
        assert!(instance.set("controlpoint3", &Value::vector([1.0, 2.0, 3.0])));
        assert!(instance.set("controlpointangle1", &Value::vector([4.0, 5.0, 6.0])));
        assert!(!instance.set("controlpoint9", &Value::None) && !instance.set("origin", &Value::None));
        assert_eq!((instance.points[3], instance.point_angles[1]), (Some([1.0, 2.0, 3.0]), Some([4.0, 5.0, 6.0])));
        assert_eq!(instance.get("controlpoint3"), Some(Value::vector([1.0, 2.0, 3.0])));
    }
}
