// What the scripts of a scene see of it.
//
// `host` has the functions that are written in Rust. Vectors come from there as arrays. Rust calls the functions of
// the object at the end, and everything else here is for the scripts. Vectors and matrices are classes that come with
// Wallpaper Engine.
(function (host) {
	'use strict';

	const Vectors = [, , Vec2, Vec3, Vec4];
	const wrap = (value) => (Array.isArray(value) ? new Vectors[value.length](...value) : value);
	const plain = (name) => (typeof name === 'symbol' ? undefined : name);

	function accessors(type, names, get, set) {
		for (const name of names) {
			Object.defineProperty(type.prototype, name, {
				configurable: true,
				enumerable: true,
				get() { return wrap(get(this, name)); },
				set(value) { set(this, name, value); },
			});
		}
	}

	function hidden(object, values) {
		for (const name in values) Object.defineProperty(object, name, { value: values[name], writable: true });
		return object;
	}

	// The script that is running at the moment.
	let current = null;

	// ---- Animations ----

	// An animation that belongs to a property.
	class Animation {
		constructor(index) { hidden(this, { __index: index }); }
		get name() { return host.animation(this.__index, 'name'); }
		get fps() { return host.animation(this.__index, 'fps'); }
		get frameCount() { return host.animation(this.__index, 'frames'); }
		get duration() { return this.frameCount / this.fps; }
		get rate() { return host.animation(this.__index, 'rate'); }
		set rate(value) { host.animate(this.__index, 'rate', +value); }
		play() { host.animate(this.__index, 'play', 0); }
		pause() { host.animate(this.__index, 'pause', 0); }
		stop() { host.animate(this.__index, 'stop', 0); }
		isPlaying() { return host.animation(this.__index, 'playing'); }
		getFrame() { return host.animation(this.__index, 'frame'); }
		setFrame(frame) { host.animate(this.__index, 'frame', +frame); }
	}

	const animations = new Map();
	function animation(owner, name) {
		const own = name === undefined && current ? current.index : -1;
		const index = own >= 0 && host.animation(own, 'fps') ? own : host.findAnimation(owner, name === undefined ? '' : String(name));
		if (index < 0) return null;
		if (!animations.has(index)) animations.set(index, new Animation(index));
		return animations.get(index);
	}

	// What plays in a layer: the frames of its texture, a video, a sound or an animation of a puppet.
	class Playback {
		constructor(layer, part) { hidden(this, { __layer: layer, __part: part, __ended: [] }); }
		get frameCount() { return host.playback(this.__layer, this.__part, 'frames'); }
		get duration() { return host.playback(this.__layer, this.__part, 'duration'); }
		get fps() { return this.duration > 0 ? this.frameCount / this.duration : 0; }
		get rate() { return host.playback(this.__layer, this.__part, 'rate'); }
		set rate(value) { host.play(this.__layer, this.__part, 'rate', +value); }
		get loop() { return host.playback(this.__layer, this.__part, 'loop') !== 0; }
		set loop(value) { host.play(this.__layer, this.__part, 'loop', value ? 1 : 0); }
		play() { host.play(this.__layer, this.__part, 'play', 0); }
		pause() { host.play(this.__layer, this.__part, 'pause', 0); }
		stop() { host.play(this.__layer, this.__part, 'stop', 0); }
		// Goes back to the frame that all layers with the same texture show.
		join() { host.play(this.__layer, this.__part, 'join', 0); }
		isPlaying() { return host.playback(this.__layer, this.__part, 'playing') !== 0; }
		getFrame() { return host.playback(this.__layer, this.__part, 'frame'); }
		setFrame(frame) { host.play(this.__layer, this.__part, 'frame', +frame); }
		getCurrentTime() { return host.playback(this.__layer, this.__part, 'seconds'); }
		setCurrentTime(time) { host.play(this.__layer, this.__part, 'seconds', +time); }
		addEndedCallback(callback) {
			if (!this.__ended.length) ending.push(this);
			this.__ended.push(callback);
		}
	}
	const ending = [];

	class AnimationLayer extends Playback {
		getAnimation(name) { return animation(this.__layer, name); }
		setBlendParameter() { return false; }
		getBlendParameter() { return 0; }
		resetBlendParameter() { return false; }
		resetBlendParameters() { return false; }
		requestTarget() { return false; }
		getTarget() { return ''; }
		getState() { return ''; }
		getAvailableTargetRequests() { return []; }
	}
	accessors(AnimationLayer, ['name', 'blend', 'visible', 'additive', 'blendin', 'blendout', 'blendtime'],
		(self, name) => host.animationLayer(self.__layer, self.__part, name),
		(self, name, value) => host.setAnimationLayer(self.__layer, self.__part, name, value));

	// ---- Effects and materials ----

	const materials = new Map();
	function material(layer, effect, pass) {
		const key = layer + '/' + effect + '/' + pass;
		if (!materials.has(key)) {
			const methods = { getAnimation: (name) => animation(layer, name) };
			materials.set(key, new Proxy(methods, {
				get: (target, name) => (name in target ? target[name] : wrap(host.constant(layer, effect, pass, plain(name)))),
				set(target, name, value) {
					host.setConstant(layer, effect, pass, String(name), value);
					return true;
				},
			}));
		}
		return materials.get(key);
	}

	class Effect {
		constructor(layer, index) { hidden(this, { __layer: layer, __index: index }); }
		get name() { return host.effect(this.__layer, this.__index, 'name'); }
		get visible() { return host.effect(this.__layer, this.__index, 'visible'); }
		set visible(value) { host.setEffect(this.__layer, this.__index, !!value); }
		getMaterialCount() { return host.effect(this.__layer, this.__index, 'passes'); }
		getMaterial(pass) {
			const index = typeof pass === 'number' ? pass : 0;
			return index < this.getMaterialCount() ? material(this.__layer, this.__index, index) : null;
		}
		setMaterialProperty(name, value) {
			for (let pass = 0; pass < this.getMaterialCount(); pass++) {
				host.setConstant(this.__layer, this.__index, pass, String(name), value);
			}
		}
		executeMaterialFunction(name) { host.materialFunction(this.__layer, this.__index, String(name)); }
		getAnimation(name) { return animation(this.__layer, name); }
	}

	// ---- Layers ----

	const layers = [];
	const layer = (index) => (index < 0 ? null : (layers[index] ??= new Layer(index)));
	const index = (given) => {
		if (given instanceof Layer) return given.__index;
		if (typeof given === 'number') return host.layerAt(given);
		return given === undefined || given === null ? -1 : host.findLayer(String(given));
	};

	class Instance {
		constructor(layer) { hidden(this, { __index: layer }); }
		getAnimation(name) { return animation(this.__index, name); }
	}
	const points = [0, 1, 2, 3, 4, 5, 6, 7].flatMap((point) => ['controlpoint' + point, 'controlpointangle' + point]);
	accessors(Instance, ['alpha', 'size', 'count', 'speed', 'lifetime', 'rate', 'brightness', 'colorn', ...points],
		(self, name) => host.get(self.__index, name), (self, name, value) => host.set(self.__index, name, value));

	class Layer {
		constructor(index) { hidden(this, { __index: index, __effects: [], __parts: {} }); }
		get instance() { return (this.__parts.instance ??= new Instance(this.__index)); }
		getAnimation(name) { return animation(this.__index, name); }

		getParent() { return layer(host.parent(this.__index)); }
		setParent(parent, attachment, adjust) {
			if (typeof attachment === 'boolean') [attachment, adjust] = [undefined, attachment];
			host.setParent(this.__index, index(parent), attachment === undefined ? '' : String(attachment), adjust !== false);
		}
		getChildren() { return host.children(this.__index).map(layer); }
		getTransformMatrix() { return new Mat4(host.matrix(this.__index)); }
		getAttachmentIndex() { return -1; }
		getAttachmentMatrix() { return this.getTransformMatrix(); }
		getAttachmentOrigin() { return this.getTransformMatrix().translation(); }
		getAttachmentAngles() { return new Vec3(0, 0, 0); }
		rotateObjectSpace(angles) { host.rotate(this.__index, angles); }
		lookAt(center, up) { host.lookAt(this.__index, center, up ?? [0, 1, 0], 0, false); }
		lookAtSmooth(center, speed, up) { host.lookAt(this.__index, center, up ?? [0, 1, 0], speed ?? 5, false); }
		lookAtYaw(center, up) { host.lookAt(this.__index, center, up ?? [0, 1, 0], 0, true); }
		lookAtYawSmooth(center, speed, up) { host.lookAt(this.__index, center, up ?? [0, 1, 0], speed ?? 5, true); }

		getEffectCount() { return host.effects(this.__index); }
		getEffect(name) {
			const index = typeof name === 'number' ? name : host.findEffect(this.__index, String(name));
			if (index < 0 || index >= this.getEffectCount()) return null;
			return (this.__effects[index] ??= new Effect(this.__index, index));
		}
		transformAttachmentToTexture() { return new Mat3(); }

		getTextureAnimation() {
			if (!host.playback(this.__index, -1, 'frames')) return null;
			return (this.__parts.texture ??= new Playback(this.__index, -1));
		}
		getVideoTexture() {
			if (host.playback(this.__index, -1, 'video') !== 1) return null;
			return (this.__parts.video ??= new Playback(this.__index, -1));
		}
		play() { host.play(this.__index, -1, 'play', 0); }
		pause() { host.play(this.__index, -1, 'pause', 0); }
		stop() { host.play(this.__index, -1, 'stop', 0); }
		isPlaying() { return host.playback(this.__index, -1, 'playing') !== 0; }
		emitParticles(count) { host.play(this.__index, -1, 'emit', count ?? 1); }

		getAnimationLayerCount() { return host.animationLayers(this.__index); }
		getAnimationLayer(name) {
			const index = typeof name === 'number' ? name : host.findAnimationLayer(this.__index, String(name));
			if (index < 0 || index >= this.getAnimationLayerCount()) return null;
			return (this.__parts['animation' + index] ??= new AnimationLayer(this.__index, index));
		}
		createAnimationLayer(animation, config) {
			const description = typeof animation === 'object' ? animation : { animation: String(animation), ...config };
			const index = host.addAnimationLayer(this.__index, JSON.stringify(description), false);
			return index < 0 ? null : this.getAnimationLayer(index);
		}
		playSingleAnimation(animation, config) {
			const description = typeof animation === 'object' ? animation : { animation: String(animation), ...config };
			const index = host.addAnimationLayer(this.__index, JSON.stringify(description), true);
			return index < 0 ? null : this.getAnimationLayer(index);
		}
		destroyAnimationLayer(given) {
			const part = given instanceof AnimationLayer ? given : this.getAnimationLayer(given);
			if (part) part.visible = false;
			return !!part;
		}

		getBoneCount() { return host.bones(this.__index); }
		getBoneIndex(name) { return host.bone(this.__index, String(name)); }
		getBoneParentIndex(bone) { return host.boneParent(this.__index, this.__bone(bone)); }
		__bone(bone) { return typeof bone === 'number' ? bone : this.getBoneIndex(bone); }
		getBoneTransform(bone) { return new Mat4(host.boneMatrix(this.__index, this.__bone(bone), false)); }
		setBoneTransform(bone, matrix) { host.setBoneMatrix(this.__index, this.__bone(bone), matrix.m, false); }
		getLocalBoneTransform(bone) { return new Mat4(host.boneMatrix(this.__index, this.__bone(bone), true)); }
		setLocalBoneTransform(bone, matrix) { host.setBoneMatrix(this.__index, this.__bone(bone), matrix.m, true); }
		getLocalBoneAngles(bone) { return wrap(host.bonePart(this.__index, this.__bone(bone), 'angles')); }
		setLocalBoneAngles(bone, angles) { host.setBonePart(this.__index, this.__bone(bone), 'angles', angles); }
		getLocalBoneOrigin(bone) { return wrap(host.bonePart(this.__index, this.__bone(bone), 'origin')); }
		setLocalBoneOrigin(bone, origin) { host.setBonePart(this.__index, this.__bone(bone), 'origin', origin); }
		applyBonePhysicsImpulse() {}
		resetBonePhysicsSimulation() {}
		getBlendShapeIndex() { return -1; }
		getBlendShapeWeight() { return 0; }
		setBlendShapeWeight() {}

		// Cameras with paths.
		getPathCount() { return host.camera(this.__index, 'paths', ''); }
		getPath() { return null; }
		getCurrentPath() { return null; }
		playPath(path) { return host.camera(this.__index, 'play', String(path?.id ?? path)) > 0; }
		queuePath(path) { return host.camera(this.__index, 'queue', String(path?.id ?? path)) > 0; }
		skipPath() { host.camera(this.__index, 'skip', ''); }
		restartSequence() { host.camera(this.__index, 'restart', ''); }
		isSequenceFinished() { return host.camera(this.__index, 'finished', '') > 0; }
	}
	accessors(Layer, [
		'name', 'origin', 'angles', 'scale', 'parallaxDepth', 'visible', 'solid', 'disablepropagation', 'size', 'color',
		'alpha', 'brightness', 'alignment', 'perspective', 'copybackground', 'text', 'pointsize', 'font', 'padding',
		'horizontalalign', 'verticalalign', 'anchor', 'limitrows', 'maxrows', 'limitwidth', 'maxwidth',
		'backgroundbrightness', 'limituseellipsis', 'blockalign', 'spacing', 'opaquebackground', 'backgroundcolor',
		'depthtest', 'outline', 'outlinecolor', 'outlinethickness', 'dropshadow', 'dropshadowcolor', 'dropshadowoffset',
		'dropshadowsize', 'dropshadowopacity', 'blur', 'blursize', 'volume', 'playbackmode', 'mintime', 'maxtime',
		'light', 'intensity', 'radius', 'exponent', 'innercone', 'outercone', 'density', 'volumetricsexponent',
		'castvolumetrics', 'controlpoint', 'fov', 'zoom', 'queuemode', 'skin',
	], (self, name) => host.get(self.__index, name), (self, name, value) => host.set(self.__index, name, value));

	// ---- The scene ----

	const configure = (value) => (typeof value === 'object' ? _Internal.stringifyConfig(value ?? {}) : JSON.stringify(String(value)));
	class Scene {
		getLayer(name) { return layer(index(name)); }
		getLayerByID(id) { return layer(host.layerById(+id)); }
		getLayerCount() { return host.order().length; }
		enumerateLayers() { return host.order().map(layer); }
		getLayerIndex(given) { return host.order().indexOf(index(given)); }
		sortLayer(given, position) { return host.sort(index(given), +position); }
		createLayer(configuration, position) {
			const own = current ? host.order().indexOf(current.layer) : -1;
			const places = { before: own, after: own < 0 ? -1 : own + 1 };
			const place = typeof position === 'number' ? position : (places[position] ?? -1);
			return layer(host.create(configure(configuration ?? {}), place));
		}
		duplicateLayer(given) { return layer(host.duplicate(index(given))); }
		destroyLayer(given) {
			const gone = index(given);
			for (const script of scripts.filter((script) => script.layer === gone)) {
				if (typeof script.exports.destroy === 'function') attempt(script, 'destroy', script.exports.destroy);
				scripts.splice(scripts.indexOf(script), 1);
			}
			return host.destroy(gone);
		}
		getInitialLayerConfig(given) {
			const text = host.description(index(given));
			return text ? JSON.parse(text) : null;
		}
		getActiveCamera() { return layer(host.activeCamera()); }
		setActiveCamera(camera) { return host.setActiveCamera(index(camera)); }
		getCameraTransforms() {
			const [eye, center, up, zoom] = host.view();
			return { eye: wrap(eye), center: wrap(center), up: wrap(up), zoom };
		}
		setCameraTransforms({ eye, center, up, zoom }) { return host.setView(eye, center, up, zoom); }
		getAnimation(name) { return animation(-1, name); }
		createModelData() { return new IModelData(); }
		destroyModelData() {}
	}
	accessors(Scene, host.generalNames(), (_, name) => host.general(name), (_, name, value) => host.setGeneral(name, value));

	// ---- Time ----

	let time = 0;
	const timers = new Set();
	function timer(callback, delay, repeated) {
		if (typeof callback !== 'function') return null;
		const seconds = Math.max(0, +delay || 0) / 1000;
		const item = { callback, at: time + seconds, every: repeated ? seconds : 0, script: current };
		timers.add(item);
		return () => timers.delete(item);
	}

	const easings = {
		linear: (part) => part,
		easeIn: (part) => part * part,
		easeOut: (part) => 1 - (1 - part) * (1 - part),
		easeInOut: (part) => (part < 0.5 ? 2 * part * part : 1 - 2 * (1 - part) * (1 - part)),
	};
	const between = (from, to, part) => (typeof from === 'object' ? from.mix(to, part) : from + (to - from) * part);
	const running = new Set();
	function animate(target, property, ...rest) {
		const options = rest.pop();
		const to = rest.pop();
		const get = typeof target === 'function' ? target : () => target[property];
		const set = typeof target === 'function' ? property : (value) => { target[property] = value; };
		const seconds = (name) => options['milli' + name] / 1000;
		const length = options.seconds ?? options.duration ?? (seconds('seconds') || 0);
		const delay = options.delayseconds ?? options.delay ?? (options.delaymilliseconds / 1000 || 0);
		const item = {
			get, set, to, from: rest.length ? rest[0] : undefined, start: time + delay, length, script: current,
			ease: easings[options.easing] ?? easings.linear, done: options.onComplete ? [options.onComplete] : [],
		};
		running.add(item);
		const handle = () => {
			const cancelled = running.delete(item);
			if (cancelled) options.onCancelled?.();
			return cancelled;
		};
		handle.then = (callback) => {
			item.done.push(callback);
			return handle;
		};
		return handle;
	}

	function pass(seconds) {
		time += seconds;
		for (const item of [...timers]) {
			if (item.at > time || !timers.has(item)) continue;
			if (item.every > 0) item.at = Math.max(item.at + item.every, time);
			else timers.delete(item);
			attempt(item.script, 'a timer', item.callback);
		}
		for (const item of [...running]) {
			if (item.start > time || !running.has(item)) continue;
			attempt(item.script, 'an animation', () => {
				item.from ??= item.get();
				const part = item.length > 0 ? Math.min((time - item.start) / item.length, 1) : 1;
				item.set(part < 1 ? between(item.from, item.to, item.ease(part)) : item.to);
				if (part < 1) return;
				running.delete(item);
				for (const callback of item.done) callback();
			});
		}
		for (const item of ending) {
			if (host.playback(item.__layer, item.__part, 'ended')) {
				for (const callback of item.__ended) attempt(null, 'the end of a video', callback);
			}
		}
	}

	// ---- What scripts find in their surroundings ----

	const buffers = new Map();
	let properties = {};
	const engine = {
		AUDIO_RESOLUTION_16: 16,
		AUDIO_RESOLUTION_32: 32,
		AUDIO_RESOLUTION_64: 64,
		get frametime() { return host.engine('frametime'); },
		get runtime() { return host.engine('runtime'); },
		get timeOfDay() { return host.engine('timeOfDay'); },
		get canvasSize() { return new Vec2(host.engine('width'), host.engine('height')); },
		get screenResolution() { return new Vec2(host.engine('screenWidth'), host.engine('screenHeight')); },
		get userProperties() { return properties; },
		isRunningInEditor: () => false,
		isPortrait: () => host.engine('screenWidth') < host.engine('screenHeight'),
		isLandscape: () => host.engine('screenWidth') >= host.engine('screenHeight'),
		isDesktopDevice: () => true,
		isMobileDevice: () => false,
		isWallpaper: () => host.engine('screensaver') === 0,
		isScreensaver: () => host.engine('screensaver') !== 0,
		registerAudioBuffers(resolution) {
			const size = resolution === 16 || resolution === 32 ? resolution : 64;
			if (!buffers.has(size)) {
				const make = () => new Float32Array(size);
				buffers.set(size, { left: make(), right: make(), average: make() });
			}
			return buffers.get(size);
		},
		// Files are read when a layer needs them, so their names are enough.
		registerAsset: (file) => String(file),
		setTimeout: (callback, delay) => timer(callback, delay, false),
		setInterval: (callback, delay) => timer(callback, delay, true),
		animate,
		openUserShortcut: (name) => host.open(String(name)),
		isObjectValid: (object) => object instanceof Layer ? host.exists(object.__index) : !!object,
	};
	const input = {
		get cursorWorldPosition() { return new Vec3(host.engine('cursorX'), host.engine('cursorY'), 0); },
		get cursorScreenPosition() { return new Vec2(host.engine('pointerX'), host.engine('pointerY')); },
		get cursorLeftDown() { return host.engine('pointerDown') !== 0; },
	};
	const text = (value) => {
		if (typeof value !== 'object' || value === null) return String(value);
		if (value instanceof Error) return value + '\n' + value.stack;
		return Object.hasOwn(Object.getPrototypeOf(value) ?? {}, 'toString') ? value.toString() : JSON.stringify(value);
	};
	const localStorage = {
		LOCATION_GLOBAL: 'global',
		LOCATION_SCREEN: 'screen',
		set(key, value, location) { host.store(location === 'global', String(key), JSON.stringify(value) ?? 'null'); },
		get(key, location) {
			const value = host.stored(location === 'global', String(key));
			return value === undefined || value === null ? undefined : JSON.parse(value);
		},
		delete: (key, location) => host.forget(location === 'global', String(key)),
		clear: (location) => host.forget(location === 'global', undefined),
	};
	hidden(globalThis, {
		thisScene: new Scene(), engine, input, localStorage,
		console: {
			log: (...values) => host.log(values.map(text).join(' ')),
			error: (...values) => host.log(values.map(text).join(' ')),
		},
		setTimeout: engine.setTimeout, setInterval: engine.setInterval,
	});

	// ---- Running the scripts ----

	const scripts = [];
	const errors = new Map();

	function attempt(script, name, call, ...values) {
		const before = current;
		current = script;
		try {
			return call(...values);
		} catch (error) {
			const place = (script ? script.name + ', ' : '') + name;
			const count = (errors.get(place) ?? 0) + 1;
			errors.set(place, count);
			if (count === 1) host.log(place + ': ' + text(error));
		} finally {
			current = before;
		}
	}

	// Calls a function of a script that may give a new value for the property.
	function change(script, name, ...values) {
		const call = script.exports[name];
		if (typeof call !== 'function') return;
		const result = attempt(script, name, call, ...values, wrap(host.value(script.index)));
		if (result !== undefined) host.setValue(script.index, result);
	}

	return {
		// Scripts ask for these before anything else in them runs.
		begin(index, name, owner, effect, pass) {
			current = { index, name, layer: owner, exports: {} };
			let object = layer(owner);
			if (effect >= 0 && pass < 0) object = object.getEffect(effect);
			else if (pass >= 0) object = material(owner, effect, pass);
			hidden(globalThis, { __layer: object && layer(owner), __object: object ?? thisScene });
		},
		loaded(exports, values) {
			current.exports = exports;
			if (exports.scriptProperties && values) _Internal.updateScriptProperties(exports, values);
			scripts.push(current);
			current = null;
		},
		start(from) {
			for (const script of scripts.slice(from)) change(script, 'init');
			return scripts.length;
		},
		tick(seconds) {
			for (const [size, { left, right, average }] of buffers) host.spectrum(size, left, right, average);
			pass(seconds);
			for (const script of [...scripts]) if (script.exports.update) change(script, 'update');
		},
		// Tells scripts about something, as in `mediaPlaybackChanged({ state: 1 })`.
		event(name, value, from) {
			const colors = ['primaryColor', 'secondaryColor', 'tertiaryColor', 'textColor', 'highContrastColor'];
			const event = JSON.parse(value);
			for (const color of colors) if (event[color]) event[color] = new Vec3(event[color]);
			for (const script of scripts.slice(from)) {
				if (typeof script.exports[name] === 'function') attempt(script, name, script.exports[name], event);
			}
		},
		// Whether any script wants to hear about one of these things.
		hears: (names) => scripts.some((script) => names.some((name) => typeof script.exports[name] === 'function')),
		// The first time, these are all properties. Later they are only those that changed.
		applyUserProperties(changed, from) {
			const values = _Internal.convertUserProperties(changed);
			properties = { ...properties, ...values };
			for (const script of scripts.slice(from)) {
				const call = script.exports.applyUserProperties;
				if (typeof call === 'function') attempt(script, 'applyUserProperties', call, values);
			}
		},
		resize(width, height) {
			for (const script of scripts) {
				const call = script.exports.resizeScreen;
				if (typeof call === 'function') attempt(script, 'resizeScreen', call, new Vec2(width, height));
			}
		},
		// Which layers want to know what the mouse does.
		listeners() {
			const names = ['cursorEnter', 'cursorLeave', 'cursorMove', 'cursorDown', 'cursorUp', 'cursorClick'];
			const listens = (script) => names.some((name) => typeof script.exports[name] === 'function');
			return [...new Set(scripts.filter(listens).map((script) => script.layer))];
		},
		cursor(name, layer, world, local) {
			for (const script of scripts) {
				const call = script.exports[name];
				if (script.layer !== layer || typeof call !== 'function') continue;
				attempt(script, name, call, { worldPosition: new Vec3(...world), localPosition: new Vec3(...local) });
			}
		},
		end() {
			for (const script of scripts) {
				if (typeof script.exports.destroy === 'function') attempt(script, 'destroy', script.exports.destroy);
			}
		},
	};
})
