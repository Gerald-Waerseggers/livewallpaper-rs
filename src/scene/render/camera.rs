//! From where a scene is seen, and what moves that: the camera flies along paths, shakes, and follows the mouse.
//!
//! In a flat scene the camera does not turn, and layers move a little with the mouse, the more the closer they are.

use super::engine::Frame;
use crate::builtin::Fit;
use crate::scene::files::Files;
use crate::scene::math::{Matrix, add, length, mix, times};
use crate::scene::object::Kind;
use crate::scene::value::Value;
use crate::scene::world::{View, World};
use serde_json::Value as Json;

/// How near and how far a flat scene can be seen.
const DEPTH: f32 = 2000.0;
/// The seconds that the camera needs for fading in at the start of a path, and out at its end.
const FADE: f32 = 0.5;

#[derive(Default)]
pub struct Camera {
    flight: Flight,
    shake: [f32; 3],
    /// What the scene is moved for, on its way to where the mouse is, in the units of the scene.
    focus: Option<[f32; 2]>,
    /// The edges of what the screen shows of a flat scene: left, bottom, right and top.
    pub edges: Option<[f32; 4]>,
    /// The way to the screen for layers with a perspective of their own in a flat scene.
    pub deep: Matrix,
}

/// The paths that the camera takes, one after the other.
#[derive(Default)]
struct Flight {
    paths: Vec<Path>,
    path: usize,
    seconds: f32,
}

struct Path {
    duration: f32,
    stops: Vec<Stop>,
}

struct Stop {
    time: f32,
    view: View,
    zoom: f32,
}

impl Flight {
    fn load(files: &Files, names: &Json, problems: &mut Vec<String>) -> Self {
        let mut paths = Vec::new();
        for name in names.as_array().into_iter().flatten().filter_map(|name| name.as_str()) {
            match files.json(name) {
                Ok(json) => paths.extend(json["paths"].as_array().into_iter().flatten().filter_map(Path::read)),
                Err(error) => problems.push(error),
            }
        }
        Self { paths, ..Self::default() }
    }

    fn advance(&mut self, seconds: f32) {
        let Some(path) = self.paths.get(self.path) else { return };
        self.seconds += seconds;
        if self.seconds > path.duration {
            (self.path, self.seconds) = ((self.path + 1) % self.paths.len(), 0.0);
        }
    }

    fn now(&self) -> Option<(View, f32)> {
        self.paths.get(self.path)?.at(self.seconds)
    }
}

impl Path {
    fn read(json: &Json) -> Option<Self> {
        let stop = |json: &Json| {
            let place = |name: &str| Value::from_json(&json[name]).as_floats();
            Stop {
                time: json["timestamp"].as_f64().unwrap_or_default() as f32,
                view: View { eye: place("eye"), center: place("center"), up: place("up") },
                zoom: json["zoom"].as_f64().unwrap_or(1.0) as f32,
            }
        };
        let mut stops: Vec<Stop> = json["transforms"].as_array()?.iter().map(stop).collect();
        stops.sort_by(|a, b| a.time.total_cmp(&b.time));
        let last = stops.last()?.time;
        Some(Self { duration: json["duration"].as_f64().map_or(last, |duration| duration as f32), stops })
    }

    fn at(&self, seconds: f32) -> Option<(View, f32)> {
        let next = self.stops.partition_point(|stop| stop.time <= seconds);
        let from = self.stops.get(next.saturating_sub(1))?;
        let Some(to) = self.stops.get(next).filter(|_| next > 0) else { return Some((from.view, from.zoom)) };
        let part = (seconds - from.time) / (to.time - from.time);
        // The flight starts and ends with half of its usual speed.
        let part = part * 0.5 + part * part * 1.5 - part * part * part;
        let between = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|axis| mix(a[axis], b[axis], part));
        let view = View {
            eye: between(from.view.eye, to.view.eye),
            center: between(from.view.center, to.view.center),
            up: between(from.view.up, to.view.up),
        };
        Some((view, mix(from.zoom, to.zoom, part)))
    }
}

impl Camera {
    pub fn load(files: &Files, names: &Json, problems: &mut Vec<String>) -> Self {
        Self { flight: Flight::load(files, names, problems), ..Self::default() }
    }

    /// Goes on by a time in seconds. The pointer goes from 0 to 1, from the top left corner of the screen.
    pub fn advance(&mut self, world: &World, seconds: f32, time: f32, pointer: [f32; 2], follows: bool) {
        self.flight.advance(seconds);
        let general = &world.general;
        self.shake = [0.0; 3];
        if general.shake {
            let time = general.shake_speed * general.shake_speed * time;
            let mut way = [time.cos(), (time * 1.333).sin(), time.sin()];
            let mut strength = general.shake_amplitude * 0.1;
            if let Some([_, height]) = world.size {
                way[2] = 0.0;
                strength *= height * 0.1;
            }
            let roughness = general.shake_roughness.powi(3);
            if roughness > 0.001 {
                way = times(way, length(way).powf(roughness - 1.0));
            }
            self.shake = times(way, strength);
        }
        let Some(size) = world.size else { return };
        let influence = if follows { general.parallax_mouse } else { 0.0 };
        let pointer = [pointer[0].clamp(0.0, 1.0), 1.0 - pointer[1].clamp(0.0, 1.0)];
        let goal = [0, 1].map(|axis| size[axis] * mix(0.5, pointer[axis], influence) + self.shake[axis]);
        let part = if general.parallax_delay > 0.0 {
            ((1.0 - general.parallax_delay / 3.0) * 10.0 * seconds).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let from = self.focus.unwrap_or(goal);
        self.focus = Some([0, 1].map(|axis| {
            let new = mix(from[axis], goal[axis], part);
            // Without an end, the scene would never come to rest.
            if (goal[axis] - new).abs() < size[1] * 2e-5 { goal[axis] } else { new }
        }));
    }

    /// Writes down how the scene is seen on a screen, whose size the frame knows already.
    pub fn look(&mut self, world: &World, fit: &Fit, frame: &mut Frame) {
        let general = &world.general;
        let [width, height] = frame.screen;
        let active = world.active_camera();
        let camera = active.and_then(|index| match &world.objects[index].kind {
            Kind::Camera(camera) => Some((world.objects[index].matrix, camera)),
            _ => None,
        });
        let flight = self.flight.now();
        let zoom = camera.map_or(1.0, |(_, camera)| camera.zoom) * flight.map_or(1.0, |(_, zoom)| zoom);
        (frame.near, frame.far) = (general.near, general.far);
        let Some(size) = world.size else {
            let mut view = flight.map_or(world.camera, |(view, _)| view);
            let mut fov = general.fov;
            if let Some((matrix, camera)) = camera {
                let ahead = matrix.direct([0.0, 0.0, -1.0]);
                view = View {
                    eye: matrix.origin(),
                    center: add(matrix.origin(), ahead),
                    up: matrix.direct([0.0, 1.0, 0.0]),
                };
                fov = camera.fov;
            }
            frame.eye = add(view.eye, self.shake);
            frame.view = Matrix::look_at(frame.eye, add(view.center, self.shake), view.up);
            frame.projection = Matrix::perspective(angle(fov), width / height, general.near, general.far);
            frame.view_projection = frame.view * frame.projection;
            (self.edges, self.deep) = (None, frame.view_projection);
            return;
        };
        let zoom = (zoom * general.zoom).max(0.01);
        let [left, bottom, right, top] = fit.edges(size, frame.screen);
        let middle = [size[0] / 2.0, size[1] / 2.0];
        // The zoom goes towards the middle of the scene, wherever the screen shows it.
        let closer = |edge: f32, axis: usize| middle[axis] + (edge - middle[axis]) / zoom;
        let edges = [closer(left, 0), closer(bottom, 1), closer(right, 0), closer(top, 1)];
        self.edges = Some(edges);
        frame.eye = add([middle[0], middle[1], DEPTH], self.shake);
        frame.view = Matrix::moved(times(self.shake, -1.0));
        frame.projection = Matrix::orthographic(edges[0], edges[2], edges[1], edges[3], -DEPTH, DEPTH);
        frame.view_projection = frame.view * frame.projection;
        // Layers with perspective have their usual size where they are neither in front of the scene nor behind it.
        let fov = angle(general.layer_fov);
        let distance = (edges[3] - edges[1]) / 2.0 / (fov / 2.0).tan();
        let center = [(left + right) / 2.0 + self.shake[0], (bottom + top) / 2.0 + self.shake[1], distance];
        self.deep = Matrix::moved(times(center, -1.0))
            * Matrix::perspective(fov, width / height, 5.0, (distance + 1000.0).max(15000.0));
        if let Some(focus) = self.focus {
            frame.parallax = [0, 1].map(|axis| (focus[axis] / size[axis]).clamp(0.0, 1.0));
        }
    }

    /// How far an object moves because of where the mouse is. Everything that is fixed together moves together.
    pub fn offset(&self, world: &World, object: usize) -> [f32; 3] {
        let Some(focus) = self.focus.filter(|_| world.general.parallax) else { return [0.0; 3] };
        let mut root = &world.objects[object];
        for _ in 0..100 {
            let Some(parent) = root.parent else { break };
            root = &world.objects[parent];
        }
        let part =
            |axis: usize| (root.origin[axis] - focus[axis]) * world.general.parallax_amount * root.parallax_depth[axis];
        [part(0), part(1), 0.0]
    }

    /// How much is seen of the scene, from 0 to 1. Between two paths it disappears for a moment.
    pub fn visibility(&self, world: &World) -> f32 {
        match self.flight.paths.get(self.flight.path) {
            Some(path) if world.general.fade => {
                (self.flight.seconds.min(path.duration - self.flight.seconds) / FADE).clamp(0.0, 1.0)
            }
            _ => 1.0,
        }
    }
}

/// The angle of the view in radians, as far as it makes sense.
fn angle(degrees: f32) -> f32 {
    degrees.clamp(0.1, 179.9).to_radians()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn world(general: Json) -> World {
        let scene = json!({
            "camera": { "center": "0 0 -1", "eye": "5 5 0", "up": "0 1 0" },
            "general": general,
            "objects": [
                { "id": 1, "origin": "100 50 0", "parallaxDepth": "1 0.5" },
                { "id": 2, "origin": "30 0 0", "parallaxDepth": "9 9", "parent": 1 },
            ],
        });
        World::load(&scene, BTreeMap::new()).unwrap()
    }

    fn flat(more: Json) -> World {
        let mut general = json!({
            "orthogonalprojection": { "width": 400, "height": 200 }, "cameraparallax": true,
            "cameraparallaxamount": 0.5, "cameraparallaxdelay": 0.0, "cameraparallaxmouseinfluence": 1.0,
        });
        general.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        world(general)
    }

    fn seen(world: &World, camera: &mut Camera) -> Frame {
        let mut frame = Frame { screen: [800.0, 400.0], ..Frame::default() };
        camera.look(world, &Fit::default(), &mut frame);
        frame
    }

    fn near(a: &[f32], b: &[f32]) {
        assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3), "{a:?} is not {b:?}");
    }

    #[test]
    fn shows_a_flat_scene() {
        let world = flat(json!({ "zoom": 2.0 }));
        let mut camera = Camera::default();
        let frame = seen(&world, &mut camera);
        near(&frame.view_projection.project([200.0, 100.0, 0.0]), &[0.0, 0.0, 0.5]);
        near(&frame.view_projection.project([300.0, 150.0, 0.0])[..2], &[1.0, 1.0]);
        near(&camera.edges.unwrap(), &[100.0, 50.0, 300.0, 150.0]);
        // A layer with perspective is as large as usual, unless it is closer.
        near(&camera.deep.project([300.0, 150.0, 0.0])[..2], &[1.0, 1.0]);
        assert!(camera.deep.project([300.0, 150.0, 10.0])[0] > 1.05);
    }

    #[test]
    fn follows_the_mouse() {
        let world = flat(json!({}));
        let mut camera = Camera::default();
        camera.advance(&world, 0.0, 0.0, [1.0, 1.0], true);
        near(&camera.offset(&world, 0), &[-150.0, 12.5, 0.0]);
        assert_eq!(camera.offset(&world, 1), camera.offset(&world, 0));
        near(&seen(&world, &mut camera).parallax, &[1.0, 0.0]);
        camera.advance(&world, 0.0, 0.0, [1.0, 1.0], false);
        near(&camera.offset(&world, 0), &[-50.0, -12.5, 0.0]);
    }

    #[test]
    fn follows_the_mouse_slowly() {
        let world = flat(json!({ "cameraparallaxdelay": 1.5 }));
        let mut camera = Camera::default();
        camera.advance(&world, 0.0, 0.0, [0.5, 0.5], true);
        camera.advance(&world, 0.1, 0.1, [1.0, 0.5], true);
        near(&camera.focus.unwrap(), &[300.0, 100.0]);
        for _ in 0..40 {
            camera.advance(&world, 0.1, 0.1, [1.0, 0.5], true);
        }
        assert_eq!(camera.focus.unwrap(), [400.0, 100.0]);
    }

    #[test]
    fn shakes() {
        let world = flat(json!({ "camerashake": true, "camerashakeamplitude": 1.0, "camerashakespeed": 1.0 }));
        let mut camera = Camera::default();
        camera.advance(&world, 0.1, 0.0, [0.5; 2], true);
        near(&camera.shake, &[2.0, 0.0, 0.0]);
        near(&seen(&world, &mut camera).view_projection.project([202.0, 100.0, 0.0])[..2], &[0.0, 0.0]);
    }

    #[test]
    fn flies() {
        let stop = |time: f32, x: f32| json!({ "timestamp": time, "eye": format!("{x} 0 0"), "center": "0 0 -1", "up": "0 1 0" });
        let path = Path::read(&json!({ "duration": 5.0, "transforms": [stop(0.0, 1.0), stop(4.0, 3.0)] })).unwrap();
        let mut camera = Camera { flight: Flight { paths: vec![path], ..Flight::default() }, ..Camera::default() };
        let world = world(json!({}));
        assert_eq!(camera.visibility(&world), 0.0);
        camera.advance(&world, 2.0, 2.0, [0.5; 2], true);
        near(&seen(&world, &mut camera).eye, &[2.0, 0.0, 0.0]);
        assert_eq!(camera.visibility(&world), 1.0);
        camera.advance(&world, 2.75, 4.75, [0.5; 2], true);
        near(&seen(&world, &mut camera).eye, &[3.0, 0.0, 0.0]);
        assert_eq!(camera.visibility(&world), 0.5);
    }
}
