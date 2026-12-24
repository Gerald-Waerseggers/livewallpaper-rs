//! The lights of a scene, in the form in which shaders get them.
//!
//! There are four kinds. A point shines in all directions, a spot only into a cone, and a tube is a line that shines
//! like many points. All of these reach as far as their radius. The fourth kind is far away like the sun, so that it
//! shines on everything from the same side.

use crate::scene::math::{Matrix, dot, normalize, times};
use crate::scene::object::{Kind, Light};
use crate::scene::shader::program::Combos;
use crate::scene::world::World;

/// The largest number of lights with a place, and of those that are far away.
pub const MOST_LAMPS: usize = 256;
pub const MOST_SUNS: usize = 8;

/// A light with a place.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lamp {
    /// Its place, and how far it reaches.
    pub origin: [f32; 4],
    /// Its color with the brightness, and how fast it gets darker with the distance.
    pub color: [f32; 4],
    /// The way in which a spot shines, with one divided by the width of its soft edge. For a tube, its other end.
    pub direction: [f32; 4],
    /// The first number belongs to the soft edge, too.
    pub extra: [f32; 4],
}

/// A light that is far away.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sun {
    pub color: [f32; 4],
    /// The way to the light.
    pub direction: [f32; 4],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lights {
    /// First all points and spots, then all tubes.
    pub lamps: Vec<Lamp>,
    /// The number of points and spots.
    pub spots: usize,
    pub suns: Vec<Sun>,
    /// The first points, for older shaders.
    pub points: Vec<Lamp>,
}

impl Lights {
    pub fn collect(world: &World) -> Self {
        let mut lights = Self::default();
        let mut tubes = Vec::new();
        for object in world.objects.iter().filter(|object| object.shown) {
            let Kind::Light(light) = &object.kind else { continue };
            match light.light.as_str() {
                "ldirectional" => lights.suns.push(sun(light, &object.matrix)),
                "ltube" => tubes.push(tube(light, &object.matrix)),
                "lspot" => lights.lamps.push(spot(light, &object.matrix)),
                _ => {
                    let point = point(light, &object.matrix);
                    lights.lamps.push(point);
                    lights.points.push(point);
                }
            }
        }
        lights.lamps.truncate(MOST_LAMPS);
        lights.points.truncate(4);
        lights.suns.truncate(MOST_SUNS);
        lights.spots = lights.lamps.len();
        lights.lamps.extend(tubes);
        lights.lamps.truncate(MOST_LAMPS);
        lights
    }

    /// The switches with the number of lights for which shaders have to reserve room. Hidden lights count, too.
    pub fn combos(world: &World) -> Combos {
        let lights = world.objects.iter().filter_map(|object| match &object.kind {
            Kind::Light(light) => Some(light.light.as_str()),
            _ => None,
        });
        let (suns, lamps): (Vec<_>, Vec<_>) = lights.partition(|kind| *kind == "ldirectional");
        // Scripts can only add a few more of them. Rounding up lets different scenes use the same shaders.
        let room = |count: usize, most: usize| if count == 0 { 0 } else { count.next_power_of_two().min(most) as i32 };
        Combos::from([
            ("LAMPS".to_owned(), room(lamps.len(), MOST_LAMPS)),
            ("LIGHTS_DIRECTIONAL".to_owned(), room(suns.len(), MOST_SUNS)),
        ])
    }
}

fn point(light: &Light, matrix: &Matrix) -> Lamp {
    let ([x, y, z], [red, green, blue]) = (matrix.origin(), times(light.color, light.intensity));
    Lamp {
        origin: [x, y, z, light.radius],
        color: [red, green, blue, light.exponent],
        direction: [0.0; 4],
        // Together with a direction of zero, this lets the light through everywhere.
        extra: [1.0, 0.0, 0.0, 0.0],
    }
}

fn spot(light: &Light, matrix: &Matrix) -> Lamp {
    let [x, y, z] = forward(matrix);
    let [inner, outer] = [light.inner_cone, light.outer_cone].map(|angle| angle.to_radians().cos());
    let sharpness = 1.0 / (inner - outer).max(0.001);
    Lamp { direction: [x, y, z, sharpness], extra: [-outer * sharpness, 0.0, 0.0, 0.0], ..point(light, matrix) }
}

fn tube(light: &Light, matrix: &Matrix) -> Lamp {
    let [x, y, z, _] = matrix.apply(light.control_point);
    Lamp { direction: [x, y, z, 0.0], ..point(light, matrix) }
}

fn sun(light: &Light, matrix: &Matrix) -> Sun {
    let ([x, y, z], [red, green, blue]) = (forward(matrix), times(light.color, light.intensity));
    Sun { color: [red, green, blue, 0.0], direction: [-x, -y, -z, 0.0] }
}

/// Lights shine along the first axis of their object.
fn forward(matrix: &Matrix) -> [f32; 3] {
    let way = matrix.direct([1.0, 0.0, 0.0]);
    if dot(way, way) > 0.0 { normalize(way) } else { [1.0, 0.0, 0.0] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn collects_lights() {
        let scene = json!({ "camera": {}, "general": {}, "objects": [
            { "id": 1, "light": "ltube", "origin": "1 0 0", "controlpoint": "0 5 0", "radius": 7 },
            { "id": 2, "light": "lspot", "innercone": 20, "outercone": 60, "color": "1 0.5 0", "intensity": 2 },
            { "id": 3, "light": "ldirectional", "angles": "0 0 1.5707963" },
            { "id": 4, "light": "lpoint", "visible": false },
            { "id": 5, "light": "point", "origin": "1 2 3", "exponent": 3 },
        ] });
        let world = World::load(&scene, BTreeMap::new()).unwrap();
        let lights = Lights::collect(&world);
        assert_eq!((lights.lamps.len(), lights.spots, lights.suns.len(), lights.points.len()), (3, 2, 1, 1));
        let [spot, point, tube] = lights.lamps[..] else { panic!() };
        assert_eq!((spot.color, point.origin), ([2.0, 1.0, 0.0, 2.0], [1.0, 2.0, 3.0, 1000.0]));
        assert_eq!((tube.origin, tube.direction), ([1.0, 0.0, 0.0, 7.0], [1.0, 5.0, 0.0, 0.0]));
        // In the middle of the edge, half of the light gets through.
        let edge = |angle: f32| angle.to_radians().cos() * spot.direction[3] + spot.extra[0];
        assert!((edge(20.0) - 1.0).abs() < 1e-4 && edge(60.0).abs() < 1e-4);
        // It shines upwards, so the way to it goes down.
        assert!((lights.suns[0].direction[1] + 1.0).abs() < 1e-4);
        let combos = Lights::combos(&world);
        assert_eq!((combos["LAMPS"], combos["LIGHTS_DIRECTIONAL"]), (4, 1));
    }
}
