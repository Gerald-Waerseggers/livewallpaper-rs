//! Tells the scripts of a scene which layers the mouse is on, and what it does there.

use crate::scene::math::Matrix;
use crate::scene::script::Scripts;
use crate::scene::world::World;

/// What the scene knows of the mouse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    /// From 0 to 1, from the top left corner of the screen.
    pub place: [f32; 2],
    /// Whether the left button is held down.
    pub pressed: bool,
}

impl Default for Pointer {
    fn default() -> Self {
        Self { place: [0.5; 2], pressed: false }
    }
}

#[derive(Default)]
pub struct Mouse {
    last: Pointer,
    /// The layers under the pointer.
    inside: Vec<usize>,
    /// The layers on which the button went down.
    held: Vec<usize>,
}

/// A layer under the pointer, with the pointer in the scene and in the layer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hit {
    layer: usize,
    place: [f32; 3],
    local: [f32; 3],
}

impl Mouse {
    /// Follows the mouse. `view` says how each layer comes to the screen, and `listeners` which of them have scripts
    /// that want to know.
    pub fn follow(
        &mut self,
        world: &mut World,
        scripts: &mut Scripts,
        pointer: Pointer,
        view: impl Fn(&World, usize) -> (Matrix, Matrix),
    ) {
        let last = std::mem::replace(&mut self.last, pointer);
        let quiet = last == pointer && self.inside.is_empty();
        if quiet && self.held.is_empty() {
            return;
        }
        let listeners = scripts.listeners(world);
        if listeners.is_empty() {
            return;
        }
        let hits = find(world, &listeners, pointer.place, view);
        let hit = |layer: usize| hits.iter().copied().find(|hit| hit.layer == layer);
        for layer in std::mem::take(&mut self.inside) {
            if hit(layer).is_none() {
                scripts.cursor(world, "cursorLeave", layer, [0.0; 3], [0.0; 3]);
            } else {
                self.inside.push(layer);
            }
        }
        for Hit { layer, place, local } in hits.iter().copied() {
            if !self.inside.contains(&layer) {
                self.inside.push(layer);
                scripts.cursor(world, "cursorEnter", layer, place, local);
            }
            if last.place != pointer.place {
                scripts.cursor(world, "cursorMove", layer, place, local);
            }
        }
        if pointer.pressed && !last.pressed {
            for &Hit { layer, place, local } in &hits {
                self.held.push(layer);
                scripts.cursor(world, "cursorDown", layer, place, local);
            }
        } else if !pointer.pressed && last.pressed {
            let held = std::mem::take(&mut self.held);
            for &Hit { layer, place, local } in &hits {
                scripts.cursor(world, "cursorUp", layer, place, local);
                if held.contains(&layer) {
                    scripts.cursor(world, "cursorClick", layer, place, local);
                }
            }
        }
    }
}

/// The layers under the pointer that want to know, from the front to the back.
fn find(
    world: &World,
    listeners: &[usize],
    [x, y]: [f32; 2],
    view: impl Fn(&World, usize) -> (Matrix, Matrix),
) -> Vec<Hit> {
    let mut hits = Vec::new();
    for &layer in world.order.iter().rev() {
        let object = &world.objects[layer];
        let Some(look) = object.look().filter(|_| object.shown && object.solid) else { continue };
        let (model, projection) = view(world, layer);
        // Everything on a line belongs to one point of the screen, so take the place where it meets the layer.
        let back = (model * projection).inverse();
        let [near, far] = [0.0, 1.0].map(|depth| back.project([x * 2.0 - 1.0, 1.0 - y * 2.0, depth]));
        let step = far[2] - near[2];
        if step == 0.0 {
            continue;
        }
        let part = -near[2] / step;
        let local = [near[0] + (far[0] - near[0]) * part, near[1] + (far[1] - near[1]) * part, 0.0];
        if local[0].abs() > look.size[0] / 2.0 || local[1].abs() > look.size[1] / 2.0 {
            continue;
        }
        if listeners.contains(&layer) {
            hits.push(Hit { layer, place: model.project(local), local });
        }
        if object.stops_clicks {
            break;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn finds_layers() {
        let scene = json!({
            "camera": {},
            "general": { "orthogonalprojection": { "width": 200, "height": 100 } },
            "objects": [
                { "id": 1, "image": "a", "size": "200 100", "origin": "100 50 0", "solid": true },
                { "id": 2, "image": "b", "size": "20 20", "origin": "150 50 0", "scale": "2 2 1", "solid": true },
                { "id": 3, "image": "c", "size": "20 20", "origin": "150 50 0", "solid": false },
                { "id": 4, "image": "d", "size": "10 10", "origin": "50 50 0", "disablepropagation": true },
            ],
        });
        let world = World::load(&scene, BTreeMap::new()).unwrap();
        let screen = Matrix::orthographic(0.0, 200.0, 0.0, 100.0, -10.0, 10.0);
        let view = |world: &World, index: usize| (world.objects[index].matrix, screen);
        let at = |x: f32, y: f32| find(&world, &[0, 1, 2, 3], [x, y], view);
        let hits = at(0.8, 0.4);
        assert_eq!(hits.iter().map(|hit| hit.layer).collect::<Vec<_>>(), [1, 0]);
        assert!((hits[0].local[0] - 5.0).abs() < 1e-3 && (hits[0].local[1] - 5.0).abs() < 1e-3, "{hits:?}");
        assert!((hits[0].place[0] - 160.0).abs() < 1e-3 && (hits[0].place[1] - 60.0).abs() < 1e-3, "{hits:?}");
        assert_eq!(at(0.25, 0.5).iter().map(|hit| hit.layer).collect::<Vec<_>>(), [3]);
        assert_eq!(at(0.9, 0.5).len(), 1);
    }
}
