// What web pages expect from the program that shows them as a wallpaper. This runs in every frame before anything of the
// page itself. The names that start with "wallpaper" are the ones that Wallpaper Engine gives to pages.
(() => {
	'use strict';
	const KEY = Symbol.for('livewallpaper');
	if (window[KEY]) return;
	const isTop = window === window.top;
	const channel = isTop ? window.chrome?.webview : undefined;
	const tell = message => channel?.postMessage(message);
	const attempt = work => {
		try {
			return work();
		} catch (error) {
			later(() => { throw error; });
		}
	};

	// Everything that changes with time can be stopped, and goes on later as if nothing had been.
	let paused = false;
	const later = window.setTimeout.bind(window), repeat = window.setInterval.bind(window);
	const forget = window.clearTimeout.bind(window);
	const postponed = new Map();
	const run = (work, values) => typeof work === 'function' ? work.apply(window, values) : (0, eval)(String(work));
	window.setTimeout = (work, delay, ...values) => {
		const ticket = later(function due() {
			if (paused) postponed.set(ticket, due);
			else run(work, values);
		}, delay);
		return ticket;
	};
	window.setInterval = (work, delay, ...values) => repeat(() => { if (!paused) run(work, values); }, delay);
	window.clearTimeout = window.clearInterval = ticket => {
		postponed.delete(ticket);
		forget(ticket);
	};

	// Pages want to draw as often as the browser does. Here they are held back when the user wants them to be slower.
	const frame = window.requestAnimationFrame.bind(window);
	let interval = 0, due = 0, planned = false, tickets = 0, waiting = new Map(), running = new Map();
	const draw = now => {
		planned = false;
		if (paused) return;
		if (now < due - interval / 4) return plan();
		due = Math.max(due + interval, now + interval / 2);
		[running, waiting] = [waiting, new Map()];
		for (const [ticket, work] of running) if (running.delete(ticket)) attempt(() => work(now));
	};
	const plan = () => {
		if (planned || paused || !waiting.size) return;
		planned = true;
		const rest = due - interval / 4 - performance.now();
		if (rest > 5) later(() => frame(draw), rest);
		else frame(draw);
	};
	window.requestAnimationFrame = work => {
		waiting.set(++tickets, work);
		plan();
		return tickets;
	};
	window.cancelAnimationFrame = ticket => { waiting.delete(ticket) || running.delete(ticket); };

	// Sound gets quieter for the whole page, whatever volume the page wants for its parts.
	let volume = 1;
	const wanted = new WeakMap(), known = new WeakSet(), players = new Set(), mixers = new Set();
	const living = set => {
		const found = [];
		for (const reference of set) {
			const thing = reference.deref();
			if (thing) found.push(thing);
			else set.delete(reference);
		}
		return found;
	};
	const Media = HTMLMediaElement.prototype, loudness = Object.getOwnPropertyDescriptor(Media, 'volume');
	const adjust = player => loudness.set.call(player, (wanted.get(player) ?? 1) * volume);
	const meet = player => {
		if (known.has(player)) return;
		known.add(player);
		players.add(new WeakRef(player));
		adjust(player);
	};
	Object.defineProperty(Media, 'volume', {
		...loudness,
		get() { return wanted.get(this) ?? 1; },
		set(value) {
			// The browser complains about wrong values here.
			loudness.set.call(this, value);
			wanted.set(this, Number(value));
			adjust(this);
		},
	});
	const play = Media.play;
	Media.play = function () {
		meet(this);
		return play.call(this);
	};
	document.addEventListener('play', event => { if (event.target instanceof HTMLMediaElement) meet(event.target); }, true);

	const gains = new WeakMap(), { connect, disconnect } = AudioNode.prototype;
	const gain = context => {
		let node = gains.get(context);
		if (!node) {
			node = new GainNode(context, { gain: volume });
			connect.call(node, context.destination);
			gains.set(context, node);
			mixers.add(new WeakRef(context));
		}
		return node;
	};
	const isEnd = node => node instanceof AudioDestinationNode && node.context instanceof AudioContext;
	AudioNode.prototype.connect = function (target, ...ports) {
		if (!isEnd(target)) return connect.call(this, target, ...ports);
		connect.call(this, gain(target.context), ...ports);
		return target;
	};
	AudioNode.prototype.disconnect = function (...target) {
		if (isEnd(target[0])) target[0] = gain(target[0].context);
		return disconnect.apply(this, target);
	};

	let resting = { animations: [], players: [], mixers: [] };
	const pause = () => {
		paused = true;
		resting = {
			animations: document.getAnimations().filter(animation => animation.playState === 'running'),
			players: living(players).filter(player => !player.paused),
			mixers: living(mixers).filter(context => context.state === 'running'),
		};
		for (const thing of [...resting.animations, ...resting.players]) attempt(() => thing.pause());
		for (const context of resting.mixers) context.suspend();
	};
	const resume = () => {
		paused = false;
		for (const animation of resting.animations) attempt(() => animation.play());
		for (const player of resting.players) play.call(player).catch(() => {});
		for (const context of resting.mixers) context.resume();
		const works = [...postponed.values()];
		postponed.clear();
		for (const work of works) later(work);
		plan();
	};

	const listeners = {}, media = ['Status', 'Properties', 'Thumbnail', 'Playback', 'Timeline'];
	const listen = (kind, wants) => listener => {
		if (typeof listener !== 'function') return;
		(listeners[kind] ??= []).push(listener);
		const { known, tell } = window.top[KEY] ?? {};
		tell?.({ wants });
		// Whoever comes late hears what is known already.
		if (known?.[kind]) later(() => listener(known[kind]));
	};
	for (const name of media) window[`wallpaperRegisterMedia${name}Listener`] = listen(name.toLowerCase(), 'media');
	window.wallpaperRegisterAudioListener = listen('audio', 'audio');
	window.wallpaperMediaIntegration = { PLAYBACK_STOPPED: 0, PLAYBACK_PLAYING: 1, PLAYBACK_PAUSED: 2 };
	const questions = new Map();
	window.wallpaperRequestRandomFileForProperty = (name, answer) => {
		questions.set(name, answer);
		window.top[KEY]?.tell?.({ random: name });
	};
	const inform = (name, ...values) => {
		const listener = window.wallpaperPropertyListener;
		if (typeof listener?.[name] === 'function') attempt(() => listener[name](...values));
	};

	const album = new Map();
	const orders = {
		pause: value => {
			if (value === paused) return;
			if (value) {
				inform('setPaused', true);
				pause();
			} else {
				resume();
				inform('setPaused', false);
			}
		},
		fps: value => inform('applyGeneralProperties', { fps: value }),
		interval: value => { interval = value; },
		volume: value => {
			volume = value;
			living(players).forEach(adjust);
			for (const context of living(mixers)) gains.get(context).gain.value = value;
		},
		filter: value => { if (isTop && document.documentElement) document.documentElement.style.filter = value; },
		set: values => inform('applyUserProperties', values),
		// All files of the folders that the page wants to know completely.
		files: folders => {
			for (const [name, files] of Object.entries(folders)) {
				const old = album.get(name) ?? [];
				const removed = old.filter(file => !files.includes(file)), added = files.filter(file => !old.includes(file));
				album.set(name, files);
				if (removed.length) inform('userDirectoryFilesRemoved', name, removed);
				if (added.length) inform('userDirectoryFilesAddedOrChanged', name, added);
			}
		},
		random: ([name, file]) => {
			const answer = questions.get(name);
			questions.delete(name);
			if (typeof answer === 'function') attempt(() => answer(name, file));
		},
	};
	const obey = message => {
		for (const [order, value] of Object.entries(message)) {
			if (orders[order]) orders[order](value);
			else for (const listener of listeners[order] ?? []) attempt(() => listener(value));
		}
	};

	if (!isTop) {
		// The page at the top passes on what it hears.
		window[KEY] = {};
		attempt(() => {
			const { frames, known } = window.top[KEY];
			frames.add(obey);
			window.addEventListener('pagehide', () => frames.delete(obey));
			const { interval, volume, pause } = known;
			obey({ interval, volume, pause });
		});
		return;
	}

	const frames = new Set(), all = {};
	window[KEY] = { frames, known: all, tell };
	let complete = false, listener;
	const start = () => {
		if (!listener) return;
		album.clear();
		const { fps, set, files } = all;
		if (fps) orders.fps(fps);
		if (set) orders.set(set);
		if (files) orders.files(files);
	};
	channel?.addEventListener('message', ({ data }) => {
		const { set, files, audio, random, ...others } = data;
		Object.assign(all, others);
		if (set) all.set = { ...all.set, ...set };
		if (files) all.files = { ...all.files, ...files };
		// Settings are for pages that have loaded everything.
		const news = complete ? data : others;
		obey(news);
		for (const frame of frames) attempt(() => frame(news));
	});
	// Some pages only know after a while that they want settings.
	Object.defineProperty(window, 'wallpaperPropertyListener', {
		configurable: true,
		enumerable: true,
		get: () => listener,
		set: value => {
			listener = value;
			if (complete) later(start);
		},
	});
	const finish = () => {
		if (complete) return;
		complete = true;
		start();
		// Two pictures later there is certainly something to see.
		frame(() => frame(() => tell({ ready: true })));
	};
	document.addEventListener('DOMContentLoaded', () => {
		if (all.filter) orders.filter(all.filter);
		later(finish, 5000);
	});
	window.addEventListener('load', () => later(finish));
	tell({ hello: true });
})();
