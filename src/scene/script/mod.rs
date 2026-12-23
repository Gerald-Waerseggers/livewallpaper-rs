//! Runs the scripts of a scene.
//!
//! A script belongs to one value in the scene file. It is a module of JavaScript, and may have a function `update` that
//! gets the value for each frame and returns the new one. There are more functions for things that happen, such as a
//! click or the next song. What scripts can do with the scene is written in `host.js`.

mod host;
mod value;

use super::files::Files;
use super::render::engine::Frame;
use super::world::World;
use crate::Result;
use host::Host;
use rquickjs::context::EvalOptions;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{CatchResultExt, Context, Ctx, Function, Module, Object, Persistent, Runtime};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The time that scripts may take for one frame, so that a broken one does not stop everything.
const PATIENCE: Duration = Duration::from_secs(3);

/// Puts the layer that a script belongs to into variables of its own. This has to stay on the first line, so that the
/// lines in messages are right.
const BEGINNING: &str = "const thisLayer=__layer,thisObject=__object;";

/// What scripts can keep for the next time, for this wallpaper only and for all of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Storage {
    pub own: BTreeMap<String, String>,
    pub shared: BTreeMap<String, String>,
}

pub struct Scripts {
    // The order matters, as nothing may be left of the scripts when the runtime ends.
    functions: Persistent<Object<'static>>,
    context: Context,
    host: Rc<Host>,
    deadline: Rc<Cell<Option<Instant>>>,
    /// The number of changing values that have been searched for scripts.
    known: usize,
    started: usize,
    /// What all scripts have been told, for those that come later.
    told: BTreeMap<&'static str, String>,
    /// Whether any script wants to know about the songs that are played.
    pub hears_media: bool,
}

/// The functions of scripts that are called for songs.
const MEDIA: [&str; 5] = [
    "mediaStatusChanged",
    "mediaPlaybackChanged",
    "mediaPropertiesChanged",
    "mediaThumbnailChanged",
    "mediaTimelineChanged",
];

impl Scripts {
    /// Gets ready for running scripts. The classes for them come from the files of Wallpaper Engine.
    pub fn new(files: Rc<Files>, storage: Storage) -> Result<Self> {
        let failed = |error: rquickjs::Error| format!("cannot run scripts: {error}");
        let runtime = Runtime::new().map_err(failed)?;
        runtime.set_memory_limit(256 << 20);
        runtime.set_max_stack_size(1 << 20);
        runtime.set_loader(Modules, ModuleFiles(files.clone()));
        let deadline = Rc::new(Cell::new(None::<Instant>));
        let end = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || end.get().is_some_and(|end| Instant::now() > end))));
        let context = Context::full(&runtime).map_err(failed)?;
        let host = Rc::new(Host::new(storage, files.clone()));
        let classes = files.text("scripts/jsclasses/baseclasses.js")?;
        let functions = context.with(|ctx| {
            let mut options = EvalOptions::default();
            options.strict = false;
            let build = || {
                ctx.eval_with_options::<(), _>(classes, options)?;
                let build: Function = ctx.eval(include_str!("host.js"))?;
                let functions: Object = build.call((host.object(&ctx)?,))?;
                Ok(Persistent::save(&ctx, functions))
            };
            build().catch(&ctx).map_err(|error| format!("cannot run scripts: {error}"))
        })?;
        Ok(Self { functions, context, host, deadline, known: 0, started: 0, told: BTreeMap::new(), hears_media: false })
    }

    /// Lets something run that may read and change the scene.
    fn run<T>(
        &mut self,
        world: &mut World,
        action: impl for<'js> FnOnce(&Ctx<'js>, &Object<'js>) -> rquickjs::Result<T>,
    ) -> Option<T> {
        std::mem::swap(&mut *self.host.world.borrow_mut(), world);
        self.deadline.set(Some(Instant::now() + PATIENCE));
        let result = self.context.with(|ctx| {
            let functions = self.functions.clone().restore(&ctx)?;
            let result = action(&ctx, &functions).catch(&ctx).map_err(|error| error.to_string());
            // A job that fails is a promise that nobody waits for.
            while ctx.drain_jobs().is_err() {}
            Ok::<_, rquickjs::Error>(result)
        });
        self.deadline.set(None);
        std::mem::swap(&mut *self.host.world.borrow_mut(), world);
        match result.map_err(|error| error.to_string()).flatten() {
            Ok(value) => Some(value),
            Err(error) => {
                self.host.log(&error);
                None
            }
        }
    }

    /// Loads the scripts of all values that came to the scene since the last time.
    pub fn load(&mut self, world: &mut World) {
        while self.known < world.dynamics.len() {
            let new = self.known..world.dynamics.len();
            self.known = world.dynamics.len();
            for index in new {
                self.load_one(world, index);
            }
            let from = self.started;
            let started = self.run(world, |_, functions| functions.get::<_, Function>("start")?.call((from,)));
            self.started = started.unwrap_or(from);
            let hears = |_: &Ctx, functions: &Object| functions.get::<_, Function>("hears")?.call((MEDIA.to_vec(),));
            self.hears_media |= self.run(world, hears).unwrap_or(false);
            for (name, value) in self.told.clone() {
                self.tell(world, name, value, from);
            }
        }
    }

    fn load_one(&mut self, world: &mut World, index: usize) {
        let dynamic = &world.dynamics[index];
        let Some(script) = &dynamic.script else { return };
        let (owner, effect, pass) = dynamic.place.parts();
        let object = usize::try_from(owner).ok().and_then(|owner| world.objects.get(owner));
        let name = object.map_or("scene", |object| object.name.as_str());
        let name = format!("{name}, {}", dynamic.place.name());
        let source = format!("{BEGINNING}{}", script.source);
        let properties = resolve(&script.properties, world);
        self.run(world, |ctx, functions| {
            functions.get::<_, Function>("begin")?.call::<_, ()>((index, name.as_str(), owner, effect, pass))?;
            let module = Module::declare(ctx.clone(), format!("{index}: {name}"), source)?;
            let (module, promise) = module.eval()?;
            promise.finish::<()>()?;
            functions.get::<_, Function>("loaded")?.call::<_, ()>((module.namespace()?, properties))
        });
    }

    /// Runs everything that scripts do for a new frame.
    pub fn tick(&mut self, world: &mut World, frame: &Frame, cursor: [f32; 2]) {
        self.host.look(world, frame, cursor);
        self.load(world);
        let seconds = frame.frame_time;
        self.run(world, |_, functions| functions.get::<_, Function>("tick")?.call::<_, ()>((seconds,)));
        self.load(world);
    }

    /// Tells all scripts that something happened. Scripts that come later will hear of it too.
    pub fn event(&mut self, world: &mut World, name: &'static str, value: String) {
        self.tell(world, name, value.clone(), 0);
        self.told.insert(name, value);
    }

    fn tell(&mut self, world: &mut World, name: &'static str, value: String, from: usize) {
        self.run(world, |_, functions| {
            if name == "applyUserProperties" {
                functions.get::<_, Function>(name)?.call::<_, ()>((value, from))
            } else {
                functions.get::<_, Function>("event")?.call::<_, ()>((name, value, from))
            }
        });
    }

    /// Tells scripts about properties that the user changed. `all` has the others too.
    pub fn apply_properties(&mut self, world: &mut World, changed: String, all: String) {
        self.tell(world, "applyUserProperties", changed, 0);
        self.told.insert("applyUserProperties", all);
    }

    pub fn resize(&mut self, world: &mut World, [width, height]: [f32; 2]) {
        self.run(world, |_, functions| functions.get::<_, Function>("resize")?.call::<_, ()>((width, height)));
    }

    /// The layers that want to know what the mouse does.
    pub fn listeners(&mut self, world: &mut World) -> Vec<usize> {
        let list = self.run(world, |_, functions| functions.get::<_, Function>("listeners")?.call::<_, Vec<i32>>(()));
        list.unwrap_or_default().into_iter().filter_map(|index| usize::try_from(index).ok()).collect()
    }

    /// Tells the scripts of a layer what the mouse did.
    pub fn cursor(&mut self, world: &mut World, name: &str, layer: usize, place: [f32; 3], local: [f32; 3]) {
        let (place, local) = (place.to_vec(), local.to_vec());
        self.run(world, |_, functions| {
            functions.get::<_, Function>("cursor")?.call::<_, ()>((name, layer, place, local))
        });
    }

    /// Whether any script has looked at the music since the last call.
    pub fn takes_music(&self) -> bool {
        self.host.takes_music.replace(false)
    }

    /// What scripts wrote to the log, and what went wrong in them.
    pub fn messages(&self) -> Vec<String> {
        std::mem::take(&mut self.host.messages.borrow_mut())
    }

    /// What scripts want to keep, if that changed since the last time.
    pub fn storage(&self) -> Option<Storage> {
        self.host.storage_changed.take().then(|| self.host.storage.borrow().clone())
    }

    pub fn end(&mut self, world: &mut World) {
        self.run(world, |_, functions| functions.get::<_, Function>("end")?.call::<_, ()>(()));
    }
}

/// The settings of a script, with the values that the user chose.
fn resolve(properties: &serde_json::Value, world: &World) -> Option<String> {
    let mut values = properties.as_object()?.clone();
    for value in values.values_mut().filter(|value| value.is_object()) {
        let setting = super::value::Setting::read(value);
        let chosen = setting.user.and_then(|user| Some(user.apply(world.properties.get(&user.property)?)));
        *value = match chosen.unwrap_or(setting.value) {
            super::value::Value::None => serde_json::Value::Null,
            super::value::Value::Bool(value) => value.into(),
            super::value::Value::Number(value) => value.into(),
            other => other.as_text().into(),
        };
    }
    serde_json::to_string(&values).ok()
}

/// Finds the modules that come with Wallpaper Engine. There are no others.
struct Modules;

impl Resolver for Modules {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        _: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        Ok(name.to_ascii_lowercase())
    }
}

struct ModuleFiles(Rc<Files>);

impl Loader for ModuleFiles {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let source = self.0.text(&format!("scripts/jsmodules/{name}.js"));
        let source = source.map_err(|error| rquickjs::Error::new_loading_message(name, error))?;
        Module::declare(ctx.clone(), name, source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::object::Kind;
    use crate::scene::value::Value;
    use serde_json::json;

    /// The classes of Wallpaper Engine are not part of this project, so these are the few that the test needs.
    const CLASSES: &str = "
        class Vec2 { constructor(x, y) { this.x = x; this.y = y; } }
        class Vec3 { constructor(x, y, z) { if (typeof x === 'string') [x, y, z] = x.split(' ').map(parseFloat);
            this.x = x; this.y = y; this.z = z; }
            add(v) { return new Vec3(this.x + v.x, this.y + v.y, this.z + v.z); } }
        class Vec4 { constructor(x, y, z, w) { this.x = x; this.y = y; this.z = z; this.w = w; } }
        class Mat3 {} class Mat4 { constructor(m) { this.m = m; } } class IModelData {}
        this.createScriptProperties = () => { const vars = {}; const it = {
            addSlider: (o) => { vars[o.name] = o.value; return it; }, finish: () => vars }; return it; };
        this._Internal = {
            updateScriptProperties(script, vars) { Object.assign(script.scriptProperties, JSON.parse(vars)); },
            convertUserProperties(p) { p = JSON.parse(p); const r = {}; for (const k in p) r[k] = p[k].value; return r; },
            stringifyConfig: (value) => JSON.stringify(value) };
        this.shared = {};";

    fn files() -> Rc<Files> {
        let folder = std::env::temp_dir().join(format!("livewallpaper-rs-scripts-{}", std::process::id()));
        for (name, text) in
            [("jsclasses/baseclasses.js", CLASSES), ("jsmodules/wemath.js", "export const half = (v) => v / 2;")]
        {
            let file = folder.join("scripts").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        Rc::new(Files::assets(&folder))
    }

    fn scene() -> World {
        let scene = json!({
            "camera": { "center": "0 0 -1", "eye": "0 0 0", "up": "0 1 0" },
            "general": { "orthogonalprojection": { "width": 200, "height": 100 } },
            "objects": [
                { "id": 1, "name": "Clock", "text": { "value": "", "script": "'use strict';
                    import * as WEMath from 'WEMath';
                    export let scriptProperties = createScriptProperties().addSlider({ name: 'step', value: 1 }).finish();
                    let count = 0;
                    export function init() { shared.name = () => thisLayer.name; return 'started'; }
                    export function update(value) {
                        count += scriptProperties.step;
                        return value + ' ' + WEMath.half(count);
                    }", "scriptproperties": { "step": { "user": "step", "value": 5 } } } },
                { "id": 2, "name": "Box", "image": "models/a.json",
                  "origin": { "value": "10 20 0", "script":
                    "export function update(value) {
                        thisLayer.alpha = 0.5;
                        thisScene.getLayer('Clock').origin = new Vec3(1, 2, 3);
                        engine.userProperties.fast ? value.x += 2 : value.x += 1;
                        return value;
                    }
                    export function cursorClick(event) { thisLayer.name = shared.name() + event.localPosition.x; }" },
                  "angles": { "value": "0 0 1.5707964", "script": "export function update(value) {
                        if (value.z > 89.9 && value.z < 90.1) thisLayer.scale = new Vec3(2, 2, 2);
                        missing.call();
                    }" } },
                { "id": 3, "name": "Timer", "visible": { "value": false, "script":
                    "engine.setTimeout(() => { thisLayer.visible = true; thisScene.createLayer({ image: 'models/new.json' }); }, 500);
                     engine.animate(thisLayer, 'alpha', 1, 3, { duration: 2 });" }, "image": "models/b.json" },
            ],
        });
        World::load(&scene, BTreeMap::from([("step".to_owned(), Value::Number(4.0))])).unwrap()
    }

    #[test]
    fn runs_scripts() {
        let mut world = scene();
        let mut scripts = Scripts::new(files(), Storage::default()).unwrap();
        let mut frame = Frame { frame_time: 0.25, ..Frame::default() };
        let properties = |fast: bool| json!({ "fast": { "type": "bool", "value": fast } }).to_string();
        scripts.apply_properties(&mut world, properties(false), properties(false));
        scripts.tick(&mut world, &frame, [0.0; 2]);
        let Kind::Text(text) = &world.objects[0].kind else { panic!() };
        assert_eq!(text.writing.text, "started 2", "{:?}", scripts.host.messages);
        assert_eq!(world.objects[0].origin, [1.0, 2.0, 3.0]);
        assert_eq!(world.objects[1].origin, [11.0, 20.0, 0.0]);
        assert_eq!(world.objects[1].scale, [2.0; 3]);
        assert_eq!(world.objects[1].look().unwrap().alpha, 0.5);
        assert!(!world.objects[2].visible);

        scripts.apply_properties(&mut world, properties(true), properties(true));
        frame.frame_time = 0.75;
        scripts.tick(&mut world, &frame, [0.0; 2]);
        assert_eq!(world.objects[1].origin, [13.0, 20.0, 0.0]);
        assert!(world.objects[2].visible && world.objects.len() == 4 && world.order == [0, 1, 2, 3]);
        assert_eq!(world.objects[2].look().unwrap().alpha, 2.0);

        assert_eq!(scripts.listeners(&mut world), [1]);
        scripts.cursor(&mut world, "cursorClick", 1, [0.0; 3], [7.0, 0.0, 0.0]);
        assert_eq!(world.objects[1].name, "Clock7");
        let messages = scripts.messages();
        assert!(messages.len() == 1 && messages[0].contains("Box, angles, update") && messages[0].contains("missing"));
        scripts.end(&mut world);
    }

    #[test]
    fn keeps_values() {
        let scene = json!({ "camera": {}, "general": {}, "objects": [{ "id": 1, "image": "a", "alpha": { "value": 1,
            "script": "export function init() { localStorage.set('runs', (localStorage.get('runs') ?? 0) + 1); }" } }] });
        let mut world = World::load(&scene, BTreeMap::new()).unwrap();
        let storage = Storage { own: BTreeMap::from([("runs".to_owned(), "4".to_owned())]), ..Storage::default() };
        let mut scripts = Scripts::new(files(), storage).unwrap();
        scripts.load(&mut world);
        assert_eq!(scripts.storage().unwrap().own["runs"], "5");
        assert_eq!(scripts.storage(), None);
        assert_eq!(scripts.messages(), [""; 0]);
    }
}
