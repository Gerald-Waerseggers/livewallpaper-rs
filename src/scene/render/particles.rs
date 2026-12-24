//! Draws systems of particles.
//!
//! The graphics card gets a point for each particle, or for each piece of a band, and its shaders make pictures of them
//! that face the camera. All systems that come from the same file go to the graphics card together.

use super::canvas::Canvas;
use super::chain::{Given, LayerPass, Loader, News, Owner, Scope};
use super::engine::Drawn;
use super::pass::Mesh;
use super::pipeline::Element;
use crate::Result;
use crate::gpu::Gpu;
use crate::scene::material::Material;
use crate::scene::math::{Matrix, add, cross, dot, normalize, subtract, times};
use crate::scene::object::{Instance, Kind, Object};
use crate::scene::particles::file::{Definition, File, Orientation, Reading, Renderer, RendererKind, Triple};
use crate::scene::particles::motion::axes;
use crate::scene::particles::noise::Random;
use crate::scene::particles::{Around, System};
use crate::scene::world::{PassPlace, World};
use std::rc::Rc;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_POINTLIST;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_VERTEX_BUFFER, ID3D11Buffer};
use windows::Win32::Graphics::Dxgi::Common::*;

const THREE: DXGI_FORMAT = DXGI_FORMAT_R32G32B32_FLOAT;
const FOUR: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;

/// A place, the rotation with the size, and the color.
static THIN: [Element; 3] = [
    Element { name: "POSITION", index: 0, format: THREE, offset: 0 },
    Element { name: "TEXCOORD", index: 0, format: FOUR, offset: 12 },
    Element { name: "COLOR", index: 0, format: FOUR, offset: 28 },
];

/// The same with the velocity, and the frame of the texture.
static THICK: [Element; 4] = [
    Element { name: "POSITION", index: 0, format: THREE, offset: 0 },
    Element { name: "TEXCOORD", index: 0, format: FOUR, offset: 12 },
    Element { name: "TEXCOORD", index: 1, format: FOUR, offset: 28 },
    Element { name: "COLOR", index: 0, format: FOUR, offset: 44 },
];

/// A piece of a band between two particles, with the ones before and after them.
static ROPE: [Element; 6] = [
    Element { name: "POSITION", index: 0, format: FOUR, offset: 0 },
    Element { name: "TEXCOORD", index: 0, format: FOUR, offset: 16 },
    Element { name: "TEXCOORD", index: 1, format: FOUR, offset: 32 },
    Element { name: "TEXCOORD", index: 2, format: FOUR, offset: 48 },
    Element { name: "TEXCOORD", index: 3, format: FOUR, offset: 64 },
    Element { name: "COLOR", index: 0, format: FOUR, offset: 80 },
];

/// A piece of the band that shows where a particle has been.
static PATH: [Element; 5] = [
    Element { name: "POSITION", index: 0, format: FOUR, offset: 0 },
    Element { name: "TEXCOORD", index: 0, format: FOUR, offset: 16 },
    Element { name: "TEXCOORD", index: 1, format: FOUR, offset: 32 },
    Element { name: "TEXCOORD", index: 2, format: THREE, offset: 48 },
    Element { name: "COLOR", index: 0, format: FOUR, offset: 60 },
];

/// One way in which the particles of a file are drawn.
struct Brush {
    pass: LayerPass,
    elements: &'static [Element],
    /// The number of values for each point.
    stride: usize,
    /// The size of a frame as a part of the texture, how many there are, and how much higher they are than wide.
    sheet: Option<[f32; 4]>,
    /// The points of this frame, and the ones that the graphics card has.
    points: Vec<f32>,
    sent: Vec<f32>,
    buffer: Option<(ID3D11Buffer, usize)>,
}

/// The points of one system, which are drawn at once.
#[derive(Clone, Debug, PartialEq)]
struct Call {
    file: usize,
    renderer: usize,
    start: usize,
    count: usize,
    model: Matrix,
    has_perspective: bool,
    orientation: [Triple; 3],
    /// What the shaders have to know about bands.
    band: [f32; 4],
}

/// An object that is made of particles.
pub struct Dust {
    file: File,
    flat: bool,
    hdr: bool,
    /// The settings that the system follows.
    instance: Instance,
    system: System,
    has_started: bool,
    was_playing: bool,
    jumps: u32,
    /// For every file, its renderers. One that cannot be used is missing.
    brushes: Vec<Vec<Option<Brush>>>,
    calls: Vec<Call>,
    view_projections: [Matrix; 2],
    pub hears_music: bool,
}

impl Dust {
    /// Loads the files of an object. Also returns everything that is wrong with them.
    pub fn load(loader: &Loader, world: &mut World, object: usize) -> Result<(Self, Vec<String>)> {
        let Kind::Particles(particles) = &world.objects[object].kind else {
            return Err("it has no particles".to_owned());
        };
        let particles = particles.clone();
        let mut problems = Vec::new();
        let file = File::load(loader.files, &particles.file, &mut problems)?;
        let (flat, hdr) = (world.size.is_some(), loader.hdr);
        let mut reading = Reading::new(flat, hdr, &particles.instance);
        let definition = file.read(&mut reading);
        let missing = reading.unknown.iter().map(|name| format!("particles with {name} are not supported"));
        problems.extend(missing);
        let mut brushes = Vec::new();
        load_brushes(loader, world, object, &definition, &mut brushes, &mut problems);
        let dust = Self {
            flat,
            hdr,
            system: System::new(&definition, Random::default()),
            instance: particles.instance,
            has_started: false,
            was_playing: true,
            jumps: 0,
            brushes,
            calls: Vec::new(),
            view_projections: [Matrix::IDENTITY; 2],
            hears_music: definition.hears_music(),
            file,
        };
        Ok((dust, problems))
    }

    /// Lets the particles go on. `count` more are wanted by a script.
    pub fn advance(&mut self, object: &mut Object, around: &Around, count: usize) {
        let Kind::Particles(particles) = &object.kind else { return };
        if particles.instance != self.instance {
            self.instance = particles.instance.clone();
            let definition = self.file.read(&mut Reading::new(self.flat, self.hdr, &self.instance));
            self.system.change(&definition);
        }
        if !object.shown {
            if !self.system.particles.is_empty() {
                self.system.clear();
                self.system.reset();
            }
            return;
        }
        if !self.has_started {
            self.has_started = true;
            self.system.start(around, object.matrix, None);
        }
        let mut flows = true;
        if let Some(playback) = &mut object.playback {
            if playback.jumps != self.jumps {
                self.jumps = playback.jumps;
                self.system.clear();
                self.system.reset();
                self.system.end();
            }
            if playback.playing && !self.system.is_alive() {
                // Either it has just come to its end, or a script wants to see it once more.
                if self.was_playing {
                    playback.playing = false;
                } else {
                    self.system.reset();
                }
            }
            flows = playback.playing;
            self.was_playing = playback.playing;
        }
        if count > 0 {
            self.system.burst(around, count);
        }
        self.system.advance(around, around.frame_time * self.instance.rate.max(0.0), flows, object.matrix, None);
    }

    /// Gets everything ready for drawing. Says whether it looks different from the last time.
    ///
    /// `offset` is how far the object has moved with the mouse, and the matrices are for systems without and with
    /// perspective. `behind` says whether something changed that was drawn before.
    pub fn prepare(&mut self, scope: &Scope, offset: Triple, view_projections: [Matrix; 2], behind: bool) -> bool {
        let mut calls = Vec::with_capacity(self.calls.len());
        let mut brushes = std::mem::take(&mut self.brushes);
        brushes.iter_mut().flatten().flatten().for_each(|brush| brush.points.clear());
        self.system.visit(&mut |system| {
            let definition = &system.definition;
            let model = if definition.in_world() { Matrix::IDENTITY } else { system.model };
            for (index, renderer) in definition.renderers.iter().enumerate() {
                let Some(brush) = &mut brushes[definition.number][index] else { continue };
                let start = brush.points.len() / brush.stride;
                let band = brush.add(system, renderer, scope.frame.frame_time);
                let count = brush.points.len() / brush.stride - start;
                if count > 0 {
                    calls.push(Call {
                        file: definition.number,
                        renderer: index,
                        start,
                        count,
                        model: model * Matrix::moved(offset),
                        has_perspective: definition.has_perspective(),
                        orientation: orientation(renderer, &model, &scope.frame.view),
                        band,
                    });
                }
            }
        });
        self.brushes = brushes;
        let mut changed = calls != self.calls || view_projections != self.view_projections;
        (self.calls, self.view_projections) = (calls, view_projections);
        changed |= self.brushes.iter().flatten().flatten().any(|brush| brush.points != brush.sent);
        // Other values than the places can change too, such as the time.
        for index in 0..self.calls.len() {
            changed |= self.prepare_call(scope, index, behind || changed);
        }
        changed
    }

    fn prepare_call(&mut self, scope: &Scope, index: usize, behind: bool) -> bool {
        let call = &self.calls[index];
        let brush = self.brushes[call.file][call.renderer].as_mut().expect("there are no calls without a brush");
        let mut render_vars = [[0.0; 4]; 5];
        (render_vars[0], render_vars[1]) = (call.band, brush.sheet.unwrap_or_default());
        let mut drawn = Drawn {
            model: call.model,
            view_projection: self.view_projections[usize::from(call.has_perspective)],
            render_vars,
            orientation: call.orientation,
            ..Drawn::default()
        };
        (drawn.layer_model, drawn.layer_view_projection) = (drawn.model, drawn.view_projection);
        let news = News { previous: false, behind, buffers: &[], nominal: [1.0; 2] };
        brush.pass.prepare(scope, &mut drawn, &news)
    }

    /// Draws what [`Dust::prepare`] worked out.
    pub fn draw(&mut self, scope: &Scope, canvas: &mut Canvas) -> Result<()> {
        for brush in self.brushes.iter_mut().flatten().flatten() {
            brush.send(&scope.painter.gpu)?;
        }
        for index in 0..self.calls.len() {
            // Several calls share the values of a brush.
            self.prepare_call(scope, index, false);
            let call = &self.calls[index];
            let brush = self.brushes[call.file][call.renderer].as_mut().expect("there are no calls without a brush");
            let Some((vertices, _)) = &brush.buffer else { continue };
            let mesh = Mesh {
                vertices: vertices.clone(),
                stride: brush.stride as u32 * 4,
                elements: brush.elements,
                indices: None,
                start: call.start as u32,
                count: call.count as u32,
                topology: D3D11_PRIMITIVE_TOPOLOGY_POINTLIST,
            };
            brush.pass.draw(scope, canvas, None, Given::default(), &mesh)?;
        }
        Ok(())
    }

    /// Whether the particles need the picture that is behind them.
    pub fn reads_screen(&self) -> bool {
        self.brushes.iter().flatten().flatten().any(|brush| brush.pass.reads_screen())
    }
}

/// Loads the brushes of a file and its children, in the order of their numbers.
fn load_brushes(
    loader: &Loader,
    world: &mut World,
    object: usize,
    definition: &Rc<Definition>,
    all: &mut Vec<Vec<Option<Brush>>>,
    problems: &mut Vec<String>,
) {
    let number = definition.number;
    let mut brushes = Vec::new();
    match Material::load(loader.files, &definition.material) {
        Ok(material) => {
            for renderer in &definition.renderers {
                let place = PassPlace { effect: None, pass: number };
                let brush = Brush::load(loader, world, object, place, &material, renderer, definition);
                brushes.push(brush.map_err(|error| problems.push(error)).ok());
            }
        }
        Err(error) => {
            problems.push(error);
            brushes.resize_with(definition.renderers.len(), || None);
        }
    }
    all.push(brushes);
    for child in &definition.children {
        load_brushes(loader, world, object, &child.definition, all, problems);
    }
}

impl Brush {
    fn load(
        loader: &Loader,
        world: &mut World,
        object: usize,
        place: PassPlace,
        material: &Material,
        renderer: &Renderer,
        definition: &Definition,
    ) -> Result<Self> {
        let texture = material.textures.first().cloned().flatten().and_then(|name| loader.textures.get(&name));
        // Many of these textures are only gray, with or without transparency. The shader has to know how to read them.
        let format = texture.as_ref().map_or(0, |texture| texture.format as i32);
        let sheet = texture.filter(|texture| !texture.frames.is_empty()).and_then(|texture| {
            let [width, height, inner, _] = texture.resolution;
            let [across, down] = texture.frame_size?;
            Some(([across / width, down / height, texture.frames.len() as f32, down / across], inner < width))
        });
        let mut material = material.clone();
        let mut combos = vec![("TEX0FORMAT", format)];
        if let Some((_, is_padded)) = sheet {
            combos.push(("SPRITESHEET", 1));
            combos.push(("SPRITESHEETBLEND", i32::from(definition.blends_frames())));
            combos.push(("SPRITESHEETBLENDNPOT", i32::from(is_padded)));
        }
        let turns = ("ORIENTATION", renderer.orientation as i32);
        let elements: &'static [Element] = match renderer.kind {
            RendererKind::Sprite if sheet.is_none() => &THIN,
            RendererKind::Sprite => {
                combos.push(("THICKFORMAT", 1));
                &THICK
            }
            RendererKind::Trail { .. } => {
                combos.extend([("THICKFORMAT", 1), ("TRAILRENDERER", 1)]);
                &THICK
            }
            RendererKind::Rope { subdivision, .. } => {
                combos.extend([("THICKFORMAT", 1), ("TRAILSUBDIVISION", subdivision), turns]);
                &ROPE
            }
            RendererKind::Path { subdivision, scrolling, fade: [alpha, size], .. } => {
                combos.extend([("TRAILRENDERER", 1), ("TRAILSUBDIVISION", subdivision), turns]);
                combos.extend([("TRAILSCROLLALPHA", i32::from(scrolling))]);
                combos.extend([("TRAILFADEALPHA", i32::from(alpha)), ("TRAILFADESIZE", i32::from(size))]);
                &PATH
            }
        };
        if matches!(renderer.kind, RendererKind::Rope { .. } | RendererKind::Path { .. }) {
            material.shader = "genericropeparticle".to_owned();
        }
        if material.blending.preparation() != 0 {
            combos.push(("NATIVEBLENDPREP", material.blending.preparation()));
        }
        let owner = Owner { object, id: world.objects[object].id, place, buffers: &[] };
        let pass = loader.pass(world, &material, &owner, &[], &combos)?;
        if pass.pass.pipeline.geometry.is_none() {
            return Err(format!("the shader {} cannot draw particles", material.shader));
        }
        let last = elements.last().expect("every point has something");
        let stride = (last.offset / 4 + 4) as usize;
        let sheet = sheet.map(|(sheet, _)| sheet);
        Ok(Self { pass, elements, stride, sheet, points: Vec::new(), sent: Vec::new(), buffer: None })
    }

    /// Gives the points to the graphics card, if they are other ones than before.
    fn send(&mut self, gpu: &Gpu) -> Result<()> {
        if self.points == self.sent {
            return Ok(());
        }
        let bytes: &[u8] = as_bytes(&self.points);
        let failed = |error| format!("the graphics card does not take the particles: {error}");
        if self.buffer.as_ref().is_none_or(|(_, size)| *size < bytes.len()) {
            let size = (bytes.len() * 3 / 2).next_multiple_of(4096);
            self.buffer = Some((gpu.changing_buffer(D3D11_BIND_VERTEX_BUFFER, size).map_err(failed)?, size));
        }
        if let Some((buffer, _)) = self.buffer.as_ref().filter(|_| !bytes.is_empty()) {
            gpu.fill(buffer, bytes).map_err(failed)?;
        }
        std::mem::swap(&mut self.points, &mut self.sent);
        self.points.clone_from(&self.sent);
        Ok(())
    }

    /// Adds the points of a system. Returns what the shaders have to know about bands.
    fn add(&mut self, system: &System, renderer: &Renderer, frame_time: f32) -> [f32; 4] {
        match renderer.kind {
            RendererKind::Sprite => {
                self.add_pictures(system);
                [0.0; 4]
            }
            RendererKind::Trail { length, longest, shortest } => {
                self.add_pictures(system);
                [length, longest, shortest, 0.0]
            }
            RendererKind::Rope { smooth, scrolling, scale, .. } => {
                self.add_rope(system, smooth, scrolling, scale, frame_time);
                [0.0, 0.0, 0.0, system.particles.len() as f32]
            }
            RendererKind::Path { segments, scrolling, scale, .. } => {
                let pieces = segments as f32;
                self.add_paths(system, segments, scrolling, scale);
                let length = if scrolling { (pieces - 1.0) / scale } else { pieces - 0.5 };
                [pieces - 1.0, 0.0, system.since_place(), length]
            }
        }
    }

    fn add_pictures(&mut self, system: &System) {
        let is_thick = self.elements.len() == THICK.len();
        self.points.reserve(system.particles.len() * self.stride);
        for particle in &system.particles {
            let ([x, y, z], [turn_x, turn_y, turn_z]) = (particle.place, particle.rotation);
            let ([red, green, blue], [across, up, back]) = (particle.color, particle.velocity);
            self.points.extend_from_slice(&[x, y, z, turn_x, turn_y, turn_z, particle.size]);
            if is_thick {
                self.points.extend_from_slice(&[across, up, back, particle.frame]);
            }
            self.points.extend_from_slice(&[red, green, blue, particle.alpha]);
        }
    }

    fn add_rope(&mut self, system: &System, smooth: bool, scrolling: bool, scale: f32, frame_time: f32) {
        let particles = &system.particles;
        let count = particles.len();
        if count < 2 {
            return;
        }
        // As many particles as there are when it has been going on for a while.
        let (mut rate, lifetime) = (system.definition.rate(), system.definition.lifetime());
        if rate * lifetime > count as f32 && frame_time > 0.0 {
            rate = rate.min(1.0 / frame_time);
        }
        let whole = rate * lifetime - 1.0;
        let (length, first) = if scrolling && whole > 0.0 {
            // The texture stays where it is while the band moves on.
            let length = whole / scale;
            (length, (system.deaths as f64 % f64::from((length - 1.0).max(1.0))) as f32)
        } else if smooth && whole > 0.0 && count as f32 >= whole {
            (whole / scale, ((lifetime - particles[0].age) * rate).clamp(0.0, 1.0) - 1.0)
        } else {
            (count as f32 / scale, 0.0)
        };
        self.points.reserve((count - 1) * self.stride);
        for index in 0..count - 1 {
            let (from, to) = (&particles[index], &particles[index + 1]);
            let (before, after) = (&particles[index.saturating_sub(1)], &particles[(index + 2).min(count - 1)]);
            let mut put = |[x, y, z]: Triple, last: f32| self.points.extend_from_slice(&[x, y, z, last]);
            put(from.place, from.size);
            put(to.place, length);
            put(before.place, index as f32 + first);
            put(after.place, to.size);
            put(to.color, to.alpha);
            put(from.color, from.alpha);
        }
    }

    fn add_paths(&mut self, system: &System, segments: usize, scrolling: bool, scale: f32) {
        // Another renderer of the same file may have the longer trails.
        let Some((places, _)) = system.definition.trail() else { return };
        let whole = f64::from((segments as f32 - 1.0) / scale);
        let shifted = -((system.places as f64 % whole.max(1.0)) as f32);
        for (particle, trail) in system.particles.iter().zip(system.trails.chunks_exact(places)) {
            let known = particle.known.min(segments);
            for index in 0..known {
                let start = if index == 0 { particle.place } else { trail[index - 1] };
                let before = if index < 2 { particle.place } else { trail[index - 2] };
                let after = trail[(index + 1).min(known - 1)];
                let (length, number) = match scrolling {
                    true => (index as f32, shifted + index as f32),
                    false => (known as f32 / scale, index as f32),
                };
                let mut put = |[x, y, z]: Triple, last: f32| self.points.extend_from_slice(&[x, y, z, last]);
                put(start, particle.size);
                put(trail[index], length);
                put(before, number);
                self.points.extend_from_slice(&after);
                let [red, green, blue] = particle.color;
                self.points.extend_from_slice(&[red, green, blue, particle.alpha]);
            }
        }
    }
}

/// Which way the pictures of the particles face, in the space of the system: their right, upper and front side.
fn orientation(renderer: &Renderer, model: &Matrix, view: &Matrix) -> [Triple; 3] {
    let rows: [Triple; 3] = std::array::from_fn(|row| std::array::from_fn(|column| model.0[row][column]));
    let look: Triple = std::array::from_fn(|row| -view.0[row][2]);
    let axis = if renderer.axis == [0.0; 3] { [0.0, 1.0, 0.0] } else { renderer.axis };
    let [axis, _, third] = axes(axis).map(|axis| if renderer.independent { axis } else { model.direct(axis) });
    let (front, up) = match renderer.orientation {
        Orientation::Screen => {
            let up = if renderer.independent { std::array::from_fn(|row| view.0[row][1]) } else { rows[1] };
            let front = times(look, -1.0);
            (front, subtract(up, times(front, dot(up, front))))
        }
        Orientation::Upright => {
            let up = if renderer.independent { [0.0, 1.0, 0.0] } else { axis };
            (cross(cross(look, up), up), up)
        }
        Orientation::Fixed => (axis, third),
    };
    let own = |way: Triple| normalize(rows.map(|row| dot(way, row)));
    let (front, up) = (own(front), own(up));
    [normalize(cross(up, front)), up, front]
}

/// The bytes of numbers, as the graphics card wants them.
fn as_bytes(numbers: &[f32]) -> &[u8] {
    // Every pattern of bits is a valid byte.
    unsafe { std::slice::from_raw_parts(numbers.as_ptr().cast(), size_of_val(numbers)) }
}

/// Where the pointer is for particles: on the plane of a flat scene.
pub fn pointer_place(view_projection: &Matrix, [x, y]: [f32; 2], offset: Triple) -> Triple {
    let [x, y, _] = view_projection.inverse().project([x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0]);
    add([x, y, 0.0], times(offset, -1.0))
}
