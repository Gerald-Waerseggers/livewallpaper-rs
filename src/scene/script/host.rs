//! The functions that `host.js` calls. They work on the scene that is in the [`Host`] while scripts run.

use super::Storage;
use super::value::Js;
use crate::audio::Spectrum;
use crate::scene::files::Files;
use crate::scene::math::Matrix;
use crate::scene::media;
use crate::scene::object::{General, Object, Playback};
use crate::scene::render::engine::Frame;
use crate::scene::value::Value;
use crate::scene::world::{PassPlace, Place, Request, World};
use rquickjs::prelude::{Func, List, Rest};
use rquickjs::{Ctx, TypedArray};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// All values that a wallpaper keeps may have this size together.
const STORAGE_LIMIT: usize = 100_000;

pub struct Host {
    pub world: RefCell<World>,
    pub messages: RefCell<Vec<String>>,
    pub storage: RefCell<Storage>,
    pub storage_changed: Cell<bool>,
    /// Whether a script has asked for the music.
    pub takes_music: Cell<bool>,
    files: Rc<Files>,
    now: RefCell<Now>,
}

/// What scripts can ask about the moment.
#[derive(Default)]
struct Now {
    seconds: f32,
    time: f32,
    daytime: f32,
    size: [f32; 2],
    screen: [f32; 2],
    /// Where the mouse is in the scene, and on the screen.
    cursor: [f32; 2],
    pointer: [f32; 2],
    pointer_down: bool,
    spectrum: Spectrum,
}

/// Gives functions to JavaScript. The first name in each of them is the host.
macro_rules! functions {
    ($object:ident, $host:expr, { $($name:literal => |$it:ident $(, $argument:ident: $type:ty)*| $body:expr),* $(,)? }) => {
        $({
            let $it = $host.clone();
            $object.set($name, Func::from(move |$($argument: $type),*| $body))?;
        })*
    };
}

impl Host {
    pub fn new(storage: Storage, files: Rc<Files>) -> Self {
        Self {
            world: RefCell::default(),
            messages: RefCell::default(),
            storage: RefCell::new(storage),
            storage_changed: Cell::new(false),
            takes_music: Cell::new(false),
            files,
            now: RefCell::default(),
        }
    }

    pub fn log(&self, message: &str) {
        let mut messages = self.messages.borrow_mut();
        if messages.len() < 200 {
            messages.push(message.trim_end().to_owned());
        }
    }

    pub fn look(&self, world: &World, frame: &Frame, cursor: [f32; 2]) {
        *self.now.borrow_mut() = Now {
            seconds: frame.frame_time,
            time: frame.time,
            daytime: frame.daytime,
            size: world.size.unwrap_or(frame.screen),
            screen: frame.screen,
            cursor,
            pointer: [frame.pointer[0] * frame.screen[0], frame.pointer[1] * frame.screen[1]],
            pointer_down: frame.pointer_down,
            spectrum: frame.spectrum,
        };
    }

    /// Does something with an object, if there is one with this number.
    fn with<T: Default>(&self, index: i32, action: impl FnOnce(&mut Object) -> T) -> T {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        self.world.borrow_mut().objects.get_mut(index).map(action).unwrap_or_default()
    }

    /// Finds the first object that something is true for.
    fn find(&self, matches: impl Fn(&Object) -> bool) -> i32 {
        let world = self.world.borrow();
        number(world.objects.iter().position(|object| !object.removed && matches(object)))
    }

    fn constant(layer: i32, effect: i32, pass: i32, name: String) -> Option<Place> {
        let pass = PassPlace { effect: usize::try_from(effect).ok(), pass: usize::try_from(pass).ok()? };
        Some(Place::Constant { object: usize::try_from(layer).ok()?, pass, name })
    }

    /// What plays in a layer. The texture has to be read when nobody did that until now.
    fn playback<T: Default>(&self, layer: i32, part: i32, action: impl FnOnce(&mut Playback) -> T) -> T {
        self.with(layer, |object| {
            if part >= 0 {
                return object.players.get_mut(part as usize).map(action).unwrap_or_default();
            }
            if object.playback.is_none() {
                object.playback = media::playback(&self.files, object).map(Box::new);
            }
            object.playback.as_deref_mut().map(action).unwrap_or_default()
        })
    }

    fn matrix(&self, index: i32) -> Matrix {
        let world = self.world.borrow();
        let mut matrix = Matrix::IDENTITY;
        let mut next = usize::try_from(index).ok();
        for _ in 0..100 {
            let Some(object) = next.and_then(|index| world.objects.get(index)) else { break };
            matrix = matrix * Matrix::placed(object.origin, object.angles, object.scale);
            next = object.parent;
        }
        matrix
    }

    pub fn object<'js>(self: &Rc<Self>, ctx: &Ctx<'js>) -> rquickjs::Result<rquickjs::Object<'js>> {
        let it = rquickjs::Object::new(ctx.clone())?;
        self.give_layers(&it)?;
        self.give_materials(&it)?;
        self.give_playback(&it)?;
        self.give_scene(&it)?;
        self.give_rest(&it)?;
        Ok(it)
    }

    fn give_layers(self: &Rc<Self>, it: &rquickjs::Object) -> rquickjs::Result<()> {
        functions!(it, self, {
            "get" => |host, layer: i32, name: String| host.with(layer, |object| {
                Js(object.property(&name).map(|value| outside(&name, value)).unwrap_or_default())
            }),
            "set" => |host, layer: i32, name: String, value: Js| {
                host.with(layer, |object| object.change(&name, &inside(&name, value.0)));
            },
            "layerAt" => |host, position: i32| {
                let world = host.world.borrow();
                number(usize::try_from(position).ok().and_then(|position| world.order.get(position).copied()))
            },
            "findLayer" => |host, name: String| host.find(|object| object.name == name),
            "layerById" => |host, id: f64| host.find(|object| object.id == id as i64),
            "exists" => |host, layer: i32| host.with(layer, |object| !object.removed),
            "parent" => |host, layer: i32| host.with(layer, |object| number(object.parent) + 1) - 1,
            "children" => |host, layer: i32| {
                let world = host.world.borrow();
                let own = |&index: &usize| !world.objects[index].removed && number(world.objects[index].parent) == layer;
                (0..world.objects.len()).filter(own).map(|index| index as i32).collect::<Vec<_>>()
            },
            "setParent" => |host, layer: i32, parent: i32, attachment: String, stays: bool| {
                let mut world = host.world.borrow_mut();
                let count = world.objects.len() as i32;
                if (0..count).contains(&layer) && parent < count {
                    world.arrange();
                    world.set_parent(layer as usize, usize::try_from(parent).ok(), stays);
                    world.objects[layer as usize].attachment = attachment;
                }
            },
            "matrix" => |host, layer: i32| host.matrix(layer).0.as_flattened().to_vec(),
            "rotate" => |host, layer: i32, angles: Js| host.with(layer, |object| {
                let angles = angles.0.as_floats().map(f32::to_radians);
                object.angles = (Matrix::turned(angles) * Matrix::turned(object.angles)).parts().1;
            }),
            "lookAt" => |host, layer: i32, center: Js, up: Js, speed: f64, upright: bool| {
                let turn = match speed {
                    0.0 => 1.0,
                    speed => 1.0 - (-speed as f32 * host.now.borrow().seconds).exp(),
                };
                let mut world = host.world.borrow_mut();
                if (0..world.objects.len() as i32).contains(&layer) {
                    world.look_at(layer as usize, center.0.as_floats(), up.0.as_floats(), turn, upright);
                }
            },
            "bones" => |_host, _layer: i32| 0,
            "bone" => |_host, _layer: i32, _name: String| -1,
            "boneParent" => |_host, _layer: i32, _bone: i32| -1,
            "boneMatrix" => |_host, _layer: i32, _bone: i32, _local: bool| Matrix::IDENTITY.0.as_flattened().to_vec(),
            "setBoneMatrix" => |_host, _layer: i32, _bone: i32, _matrix: Vec<f32>, _local: bool| (),
            "bonePart" => |_host, _layer: i32, _bone: i32, _name: String| vec![0.0_f32; 3],
            "setBonePart" => |_host, _layer: i32, _bone: i32, _name: String, _value: Js| (),
        });
        Ok(())
    }

    fn give_materials(self: &Rc<Self>, it: &rquickjs::Object) -> rquickjs::Result<()> {
        functions!(it, self, {
            "effects" => |host, layer: i32| host.with(layer, |object| object.effects().len()),
            "findEffect" => |host, layer: i32, name: String| {
                host.with(layer, |object| number(object.effects().iter().position(|effect| effect.name == name)) + 1) - 1
            },
            "effect" => |host, layer: i32, effect: i32, what: String| host.with(layer, |object| {
                let Some(effect) = object.effects().get(effect as usize) else { return Js::default() };
                Js(match what.as_str() {
                    "name" => Value::Text(effect.name.clone()),
                    "passes" => Value::Number(effect.passes.len().max(1) as f64),
                    _ => Value::Bool(effect.visible),
                })
            }),
            "setEffect" => |host, layer: i32, effect: i32, visible: bool| host.with(layer, |object| {
                if let Some(effect) = object.effects_mut().get_mut(effect as usize) {
                    effect.visible = visible;
                }
            }),
            "constant" => |host, layer: i32, effect: i32, pass: i32, name: Option<String>| {
                let place = Self::constant(layer, effect, pass, name.unwrap_or_default());
                Js(place.and_then(|place| host.world.borrow().get(&place)).unwrap_or_default())
            },
            "setConstant" => |host, layer: i32, effect: i32, pass: i32, name: String, value: Js| {
                if let Some(place) = Self::constant(layer, effect, pass, name) {
                    host.world.borrow_mut().put(&place, &value.0);
                }
            },
            "materialFunction" => |host, layer: i32, effect: i32, name: String| {
                let request = Request::Function { object: layer as usize, effect: effect as usize, name };
                host.world.borrow_mut().requests.push(request);
            },
        });
        Ok(())
    }

    fn give_playback(self: &Rc<Self>, it: &rquickjs::Object) -> rquickjs::Result<()> {
        functions!(it, self, {
            "findAnimation" => |host, layer: i32, name: String| {
                let world = host.world.borrow();
                let own = |place: &Place| place.object().map_or(-1, |object| object as i32) == layer;
                number(world.dynamics.iter().position(|dynamic| {
                    let animation = dynamic.animation.as_ref();
                    own(&dynamic.place) && animation.is_some_and(|it| name.is_empty() || it.name == name)
                }))
            },
            "animation" => |host, index: i32, what: String| {
                let world = host.world.borrow();
                let animation = world.dynamics.get(index as usize).and_then(|dynamic| dynamic.animation.as_ref());
                let Some(animation) = animation else { return Js::default() };
                Js(match what.as_str() {
                    "name" => Value::Text(animation.name.clone()),
                    "playing" => Value::Bool(animation.playing),
                    "fps" => Value::Number(animation.frames_per_second.into()),
                    "frames" => Value::Number(animation.length.into()),
                    "rate" => Value::Number(animation.rate.into()),
                    _ => Value::Number(animation.frame().into()),
                })
            },
            "animate" => |host, index: i32, action: String, value: f64| {
                let mut world = host.world.borrow_mut();
                let animation = world.dynamics.get_mut(index as usize).and_then(|dynamic| dynamic.animation.as_mut());
                let Some(animation) = animation else { return };
                match action.as_str() {
                    "play" => animation.play(),
                    "pause" => animation.playing = false,
                    "stop" => animation.stop(),
                    "rate" => animation.rate = value as f32,
                    _ => animation.go_to(value as f32),
                }
                world.refresh(index as usize);
            },
            "playback" => |host, layer: i32, part: i32, what: String| host.playback(layer, part, |playback| {
                let truth = |value: bool| f64::from(u8::from(value));
                match what.as_str() {
                    "frames" => playback.frames.len() as f64,
                    "frame" => playback.frame() as f64,
                    "duration" => playback.duration.into(),
                    "seconds" => playback.seconds.into(),
                    "rate" => playback.rate.into(),
                    "playing" => truth(playback.playing),
                    "loop" => truth(playback.looped),
                    "ended" => truth(playback.ended),
                    "video" => truth(playback.medium == crate::scene::object::Medium::Video),
                    _ => 0.0,
                }
            }),
            "play" => |host, layer: i32, part: i32, action: String, value: f64| {
                if action == "emit" {
                    let request = Request::Emit { object: layer as usize, count: value as usize };
                    return host.world.borrow_mut().requests.push(request);
                }
                let time = host.now.borrow().time;
                host.playback(layer, part, |playback| match action.as_str() {
                    "play" => playback.play(),
                    "pause" => playback.playing = false,
                    "stop" => playback.stop(),
                    "rate" => playback.rate = value as f32,
                    "loop" => playback.looped = value != 0.0,
                    "seconds" => playback.go_to(value as f32),
                    "frame" => playback.go_to_frame(value as usize),
                    _ => {
                        playback.go_to(time.rem_euclid(playback.duration.max(1e-3)));
                        playback.playing = true;
                    }
                });
            },
            "animationLayers" => |host, layer: i32| {
                host.with(layer, |object| object.animation_layers().map_or(0, Vec::len))
            },
            "findAnimationLayer" => |host, layer: i32, name: String| host.with(layer, |object| {
                let layers = object.animation_layers();
                number(layers.and_then(|layers| layers.iter().position(|layer| layer.name == name))) + 1
            }) - 1,
            "animationLayer" => |host, layer: i32, part: i32, name: String| host.with(layer, |object| {
                let part = object.animation_layers().and_then(|layers| layers.get(part as usize));
                Js(part.and_then(|part| part.get(&name)).unwrap_or_default())
            }),
            "setAnimationLayer" => |host, layer: i32, part: i32, name: String, value: Js| host.with(layer, |object| {
                if let Some(part) = object.animation_layers_mut().and_then(|layers| layers.get_mut(part as usize)) {
                    part.set(&name, &value.0);
                }
            }),
            "addAnimationLayer" => |_host, _layer: i32, _json: String, _single: bool| -1,
            "camera" => |host, layer: i32, action: String, path: String| {
                if !matches!(action.as_str(), "paths" | "finished") {
                    host.world.borrow_mut().requests.push(Request::Camera { object: layer as usize, action, path });
                }
                0
            },
        });
        Ok(())
    }

    fn give_scene(self: &Rc<Self>, it: &rquickjs::Object) -> rquickjs::Result<()> {
        functions!(it, self, {
            "generalNames" => |_host| General::NAMES.to_vec(),
            "general" => |host, name: String| Js(host.world.borrow().general.get(&name).unwrap_or_default()),
            "setGeneral" => |host, name: String, value: Js| {
                host.world.borrow_mut().general.set(&name, &value.0);
            },
            "order" => |host| host.world.borrow().order.iter().map(|&index| index as i32).collect::<Vec<_>>(),
            "sort" => |host, layer: i32, position: i32| {
                let order = &mut host.world.borrow_mut().order;
                let Some(old) = order.iter().position(|&index| index as i32 == layer) else { return false };
                let index = order.remove(old);
                order.insert((position.max(0) as usize).min(order.len()), index);
                true
            },
            "create" => |host, json: String, position: i32| match serde_json::from_str(&json) {
                Ok(json) => host.world.borrow_mut().create(&json, usize::try_from(position).ok()) as i32,
                Err(_) => -1,
            },
            "duplicate" => |host, layer: i32| {
                let mut world = host.world.borrow_mut();
                let Some(json) = world.description(layer as usize).cloned() else { return -1 };
                let position = world.order.iter().position(|&index| index as i32 == layer).map(|index| index + 1);
                world.create(&json, position) as i32
            },
            "destroy" => |host, layer: i32| {
                let mut world = host.world.borrow_mut();
                let exists = world.objects.get(layer as usize).is_some_and(|object| !object.removed);
                if exists {
                    world.remove(layer as usize);
                }
                exists
            },
            "description" => |host, layer: i32| {
                host.world.borrow().description(layer as usize).map(serde_json::Value::to_string).unwrap_or_default()
            },
            "activeCamera" => |host| number(host.world.borrow().active_camera()),
            "setActiveCamera" => |host, layer: i32| {
                host.world.borrow_mut().chosen_camera = usize::try_from(layer).ok();
                true
            },
            "view" => |host| {
                let world = host.world.borrow();
                let view = &world.camera;
                List((view.eye.to_vec(), view.center.to_vec(), view.up.to_vec(), world.general.zoom))
            },
            "setView" => |host, eye: Js, center: Js, up: Js, zoom: Js| {
                let mut world = host.world.borrow_mut();
                let view = &mut world.camera;
                for (part, value) in [(&mut view.eye, eye), (&mut view.center, center), (&mut view.up, up)] {
                    if !value.0.is_none() {
                        *part = value.0.as_floats();
                    }
                }
                if !zoom.0.is_none() {
                    world.general.zoom = zoom.0.as_f32();
                }
                true
            },
            "value" => |host, index: i32| {
                let world = host.world.borrow();
                let Some(dynamic) = world.dynamics.get(index as usize) else { return Js::default() };
                Js(world.get(&dynamic.place).map(|value| outside(dynamic.place.name(), value)).unwrap_or_default())
            },
            "setValue" => |host, index: i32, value: Js| {
                let mut world = host.world.borrow_mut();
                let Some(place) = world.dynamics.get(index as usize).map(|dynamic| dynamic.place.clone()) else { return };
                let value = inside(place.name(), value.0);
                if !value.is_none() {
                    world.put(&place, &value);
                }
            },
        });
        Ok(())
    }

    fn give_rest(self: &Rc<Self>, it: &rquickjs::Object) -> rquickjs::Result<()> {
        functions!(it, self, {
            "engine" => |host, name: String| {
                let now = host.now.borrow();
                f64::from(match name.as_str() {
                    "frametime" => now.seconds,
                    "runtime" => now.time,
                    "timeOfDay" => now.daytime,
                    "width" => now.size[0],
                    "height" => now.size[1],
                    "screenWidth" => now.screen[0],
                    "screenHeight" => now.screen[1],
                    "cursorX" => now.cursor[0],
                    "cursorY" => now.cursor[1],
                    "pointerX" => now.pointer[0],
                    "pointerY" => now.pointer[1],
                    "pointerDown" => f32::from(u8::from(now.pointer_down)),
                    _ => 0.0,
                })
            },
            "spectrum" => |host, size: usize, arrays: Rest<TypedArray<f32>>| {
                host.takes_music.set(true);
                let now = host.now.borrow();
                let sides = [now.spectrum.side(size, false), now.spectrum.side(size, true)];
                let [left, right, average] = arrays.0.as_slice() else { return };
                fill(left, sides[0].iter().copied());
                fill(right, sides[1].iter().copied());
                fill(average, sides[0].iter().zip(sides[1]).map(|(left, right)| (left + right) / 2.0));
            },
            "open" => |host, name: String| {
                host.world.borrow_mut().requests.push(Request::Open(name));
                true
            },
            "log" => |host, message: String| host.log(&message),
            "store" => |host, shared: bool, key: String, value: String| {
                let mut storage = host.storage.borrow_mut();
                let values = if shared { &mut storage.shared } else { &mut storage.own };
                let others = values.iter().filter(|(name, _)| **name != key).map(|(name, value)| name.len() + value.len());
                if others.sum::<usize>() + key.len() + value.len() > STORAGE_LIMIT {
                    return host.log("there is no more room in the storage for scripts");
                }
                let same = values.get(&key) == Some(&value);
                values.insert(key, value);
                host.storage_changed.set(host.storage_changed.get() || !same);
            },
            "stored" => |host, shared: bool, key: String| {
                let storage = host.storage.borrow();
                if shared { &storage.shared } else { &storage.own }.get(&key).cloned()
            },
            "forget" => |host, shared: bool, key: Option<String>| {
                let mut storage = host.storage.borrow_mut();
                let values = if shared { &mut storage.shared } else { &mut storage.own };
                let changed = match key {
                    Some(key) => values.remove(&key).is_some(),
                    None => !std::mem::take(values).is_empty(),
                };
                host.storage_changed.set(host.storage_changed.get() || changed);
                changed
            },
        });
        Ok(())
    }
}

/// JavaScript gets -1 when there is nothing.
fn number(index: Option<usize>) -> i32 {
    index.map_or(-1, |index| index as i32)
}

/// Scripts have angles in degrees.
fn outside(name: &str, value: Value) -> Value {
    if name == "angles" { Value::vector(value.as_floats::<3>().map(f32::to_degrees)) } else { value }
}

fn inside(name: &str, value: Value) -> Value {
    if name == "angles" && !value.is_none() {
        Value::vector(value.as_floats::<3>().map(f32::to_radians))
    } else {
        value
    }
}

fn fill(array: &TypedArray<f32>, values: impl Iterator<Item = f32>) {
    let Some(bytes) = array.as_raw() else { return };
    // SAFETY: the memory belongs to the array, and no script can run while it is written to.
    let bytes = unsafe { &mut *bytes.as_ptr() };
    for (place, value) in bytes.as_chunks_mut().0.iter_mut().zip(values) {
        *place = value.to_le_bytes();
    }
}
