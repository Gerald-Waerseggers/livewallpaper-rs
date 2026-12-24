//! Shows web pages.
//!
//! The pages are drawn by the browser that comes with Windows, in processes of its own. Their pictures go from there
//! straight to the screen. Wallpapers expect some functions that no browser has. A script of this program adds them to
//! every page, and talks to the program about the settings, the music and so on.

use super::Order;
use super::screen::FORMAT;
use super::stage::{SpotKind, Stage};
use crate::Result;
use crate::audio::Listener;
use crate::builtin::Builtin;
use crate::gpu::{Gpu, Pixels, Surface};
use crate::library::is_page;
use crate::media::{self, Cover, News, Song, Timeline};
use crate::picture::Picture;
use crate::scene::files::parse_json;
use crate::scene::render::mouse::Pointer;
use crate::scene::value::Value;
use serde_json::{Map, Value as Json, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_STATE, HANDLE, HWND, POINT, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::DirectComposition::IDCompositionVisual;
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STREAM_SEEK_SET};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::Shell::{SHCreateMemStream, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};

const SCRIPT: &str = include_str!("web.js");

/// What the browser is started with. All pages share its processes, and for that they have to ask for the same.
const ARGUMENTS: &str = concat!(
    // Pages may read the other files of their folder, and ask any server for the weather and the like.
    "--allow-file-access-from-files --disable-web-security --disable-site-isolation-trials ",
    "--autoplay-policy=no-user-gesture-required ",
    // Nobody ever opens or closes a wallpaper, so the browser must not guess whether somebody looks at it.
    "--disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding ",
    // Things that only a browser with tabs needs, and the keys for music, which belong to the player of the user.
    "--disable-back-forward-cache --disable-features=IsolateOrigins,site-per-process,msSmartScreenProtection,",
    "msWebOOUI,msPdfOOUI,HardwareMediaKeyHandling,MediaSessionService,PrivacySandboxAdsAPIs,WebContentsOcclusion,",
    "CalculateNativeWinOcclusion,SpareRendererForSitePerProcess ",
    // One process less.
    "--enable-features=NetworkServiceInProcess2",
);

/// The picture of Wallpaper Engine for songs without one.
const NO_COVER: &str = "materials/util/webthumbnailfallback.png";

/// How long a page may take until it is shown in any case.
const PATIENCE: Duration = Duration::from_secs(15);

pub struct Player {
    /// One for each window, as a page cannot be in several of them.
    views: Vec<View>,
    state: Rc<State>,
    size: [u32; 2],
    /// The descriptions of everything that can be set, as the page gets to see them.
    properties: Map<String, Json>,
    albums: Vec<Album>,
    pointer: Pointer,
    on_desktop: bool,
    /// How often in a second the browser draws at most.
    speed: f64,
    /// Whether the page may know about the music.
    listens: bool,
    listener: Option<Listener>,
    media: Option<media::Listener>,
    /// What is shown for songs that have no picture.
    no_cover: PathBuf,
    /// The seconds since the page was told about the music.
    unheard: f32,
    opened: Instant,
}

struct View {
    controller: ICoreWebView2CompositionController,
    page: ICoreWebView2_19,
}

/// What the pages have to know, and what they have told.
#[derive(Default)]
struct State {
    /// Everything that was sent. When a page goes on to another one, that one gets to know it too.
    known: RefCell<Map<String, Json>>,
    /// The folders and files that the pages may read.
    allowed: RefCell<Vec<PathBuf>>,
    /// The number of pages that have something to show.
    ready: Cell<usize>,
    /// Whether there is a new page since the last look.
    begun: Cell<bool>,
    wants_audio: Cell<bool>,
    wants_media: Cell<bool>,
    /// The names of folders of which a page wants any file.
    questions: RefCell<Vec<String>>,
    /// Which window has the keyboard, if the page must not take it.
    keyboard: Cell<Option<HWND>>,
    problems: RefCell<Vec<String>>,
    error: RefCell<Option<String>>,
}

fn failed(error: windows::core::Error) -> String {
    format!("the page cannot be shown: {error}")
}

impl Player {
    pub fn open(order: &Order, size: [u32; 2], builtin: &Builtin, stage: &Stage) -> Result<Self> {
        let project = &order.project;
        let file = project.file.as_ref().ok_or("the wallpaper has no page")?;
        if !file.is_file() && !file.to_str().is_some_and(is_page) {
            return Err(format!("the page {} does not exist", file.display()));
        }
        let description = std::fs::read(project.folder.join("project.json")).ok();
        let mut description = description.and_then(|data| parse_json(&data).ok()).unwrap_or_default();
        let properties = match description["general"]["properties"].take() {
            Json::Object(properties) => properties,
            _ => Map::new(),
        };
        let state = Rc::new(State::default());
        state.allowed.borrow_mut().extend(project.folder.canonicalize());
        let folder = match &order.folders.storage {
            Some(folder) => folder.join("web"),
            None => std::env::temp_dir().join("livewallpaper-rs"),
        };
        let environment = open_browser(&folder, limit(order.options.fps, order.refresh))?;
        let mut player = Self {
            views: Vec::new(),
            state,
            size,
            properties,
            albums: Vec::new(),
            pointer: Pointer::default(),
            on_desktop: order.spots.iter().any(|spot| spot.kind == SpotKind::Desktop),
            speed: order.options.fps,
            listens: builtin.listens,
            listener: None,
            media: None,
            no_cover: order.folders.assets.join(NO_COVER),
            unheard: 0.0,
            opened: Instant::now(),
        };
        for (window, visual) in stage.places() {
            let view = View::open(&environment, window, visual, size, &player.state)?;
            // One of them is enough to hear.
            if !player.views.is_empty() {
                unsafe { view.page.SetIsMuted(true) }.map_err(failed)?;
            }
            player.views.push(view);
        }
        stage.commit()?;
        player.tell("filter", filter(builtin));
        player.change(&order.values);
        let address = address(file);
        for view in &player.views {
            unsafe { view.page.Navigate(&HSTRING::from(&address)) }.map_err(failed)?;
        }
        Ok(player)
    }

    /// Tells all pages something.
    fn tell(&self, name: &str, value: Json) {
        let mut message = Map::new();
        message.insert(name.to_owned(), value);
        let mut known = self.state.known.borrow_mut();
        for (name, value) in &message {
            // Settings come in parts.
            match (name.as_str(), known.get_mut(name), value) {
                ("set" | "files", Some(Json::Object(known)), Json::Object(new)) => known.extend(new.clone()),
                ("random", ..) => {}
                _ => _ = known.insert(name.clone(), value.clone()),
            }
        }
        let message = HSTRING::from(Json::Object(message).to_string());
        for view in &self.views {
            _ = unsafe { view.page.PostWebMessageAsJson(&message) };
        }
    }

    /// Tells the pages about new settings.
    fn change(&mut self, values: &BTreeMap<String, Value>) {
        let mut news = Map::new();
        let mut files = Map::new();
        for (name, value) in values {
            let Some(property) = self.properties.get_mut(name) else { continue };
            let kind = property["type"].as_str().unwrap_or_default().to_ascii_lowercase();
            let path = Some(PathBuf::from(value.as_text())).filter(|path| path.is_absolute());
            let value = match (kind.as_str(), &property["value"]) {
                ("bool", _) => value.as_bool().into(),
                ("slider", _) => value.as_number().into(),
                ("file" | "directory", _) if path.is_some() => link(&path.clone().unwrap_or_default()).into(),
                (_, Json::Number(_)) if value.number().is_some() => value.as_number().into(),
                _ => value.as_text().into(),
            };
            property["value"] = value;
            news.insert(name.clone(), property.clone());
            if !matches!(kind.as_str(), "file" | "directory") {
                continue;
            }
            self.albums.retain(|album| album.name != *name);
            if let Some(path) = path {
                self.state.allowed.borrow_mut().extend(path.canonicalize());
                if kind == "directory" {
                    let album = Album::open(name, path, property);
                    if album.all {
                        files.insert(name.clone(), album.links().into());
                    }
                    self.albums.push(album);
                }
            } else if kind == "directory" {
                files.insert(name.clone(), Json::Array(Vec::new()));
            }
        }
        self.tell("set", Json::Object(news));
        if !files.is_empty() {
            self.tell("files", Json::Object(files));
        }
    }

    fn follow_mouse(&mut self, pointer: Pointer) {
        if pointer == self.pointer {
            return;
        }
        let place = [0, 1].map(|axis| (pointer.place[axis] * self.size[axis] as f32) as i32);
        let place = POINT { x: place[0], y: place[1] };
        let held = |pressed: bool| match pressed {
            true => COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON,
            false => COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
        };
        let send = |kind, keys| {
            for view in &self.views {
                _ = unsafe { view.controller.SendMouseInput(kind, keys, 0, place) };
            }
        };
        if pointer.place != self.pointer.place {
            send(COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, held(self.pointer.pressed));
        }
        match (self.pointer.pressed, pointer.pressed) {
            (false, true) => {
                if self.on_desktop {
                    self.state.keyboard.set(Some(unsafe { GetFocus() }));
                }
                send(COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN, held(true));
            }
            (true, false) => send(COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, held(false)),
            _ => {}
        }
        self.pointer = pointer;
    }

    /// Tells the pages about the music, about thirty times in a second.
    fn follow_music(&mut self, seconds: f32) {
        if !self.state.wants_audio.get() {
            self.listener = None;
            return;
        }
        self.unheard += seconds;
        if self.unheard < 0.03 {
            return;
        }
        let unheard = std::mem::take(&mut self.unheard);
        let bands = if self.listens {
            self.listener.get_or_insert_default().listen(unheard).bands64
        } else if self.listener.take().is_some() {
            [[0.0; 64]; 2]
        } else {
            return;
        };
        let mut message = String::with_capacity(1024);
        message.push_str("{\"audio\":[");
        for (index, loudness) in bands.iter().flatten().enumerate() {
            let sign = if index == 0 { "" } else { "," };
            // Most of the time there is no music, and then this has to be short.
            message.push_str(&if *loudness == 0.0 { format!("{sign}0") } else { format!("{sign}{loudness:.4}") });
        }
        message.push_str("]}");
        let message = HSTRING::from(message);
        for view in &self.views {
            _ = unsafe { view.page.PostWebMessageAsJson(&message) };
        }
    }

    /// Tells the pages what the user listens to.
    fn follow_media(&mut self) {
        if !self.state.wants_media.get() {
            self.media = None;
            return;
        }
        for news in self.media.get_or_insert_default().news() {
            match news {
                News::Enabled(enabled) => self.tell("status", json!({ "enabled": enabled })),
                News::Song(Song { title, subtitle, artist, album, album_artist, genres, kind }) => self.tell(
                    "properties",
                    json!({
                        "title": title, "subTitle": subtitle, "artist": artist, "albumTitle": album,
                        "albumArtist": album_artist, "genres": genres, "contentType": kind,
                    }),
                ),
                News::Cover(cover) => {
                    let instead = || Cover::new(std::fs::read(&self.no_cover).ok()?);
                    match cover.or_else(|| instead().map(Into::into)) {
                        Some(cover) => self.tell("thumbnail", describe(&cover)),
                        None => self.tell("thumbnail", json!({})),
                    }
                }
                News::Playback(playback) => self.tell("playback", json!({ "state": playback as u8 })),
                News::Timeline(Timeline { position, duration }) => {
                    self.tell("timeline", json!({ "position": position, "duration": duration }));
                }
            }
        }
    }

    /// Answers questions about the folders that the user has chosen, and looks for new files in them.
    fn follow_folders(&mut self) {
        for name in self.state.questions.take() {
            if let Some(album) = self.albums.iter_mut().find(|album| album.name == name)
                && let Some(file) = album.any()
            {
                self.tell("random", json!([name, file]));
            }
        }
        let changed = self.albums.iter().filter(|album| album.all && album.has_changed());
        let files: Map<_, _> = changed.map(|album| (album.name.clone(), album.links().into())).collect();
        if !files.is_empty() {
            self.tell("files", Json::Object(files));
        }
    }
}

/// What pages get to know about a picture.
fn describe(cover: &Cover) -> Json {
    let color = |color: [f32; 3]| {
        let [red, green, blue] = color.map(|value| (value * 255.0).round() as u8);
        format!("rgb({red}, {green}, {blue})")
    };
    json!({
        "thumbnail": cover.address(),
        "primaryColor": color(cover.colors.primary),
        "secondaryColor": color(cover.colors.secondary),
        "tertiaryColor": color(cover.colors.tertiary),
        "textColor": color(cover.colors.text),
        "highContrastColor": color(cover.colors.contrast),
    })
}

impl super::Player for Player {
    fn play(&mut self, stage: &Stage, seconds: f32) -> Result<()> {
        if let Some(error) = self.state.error.take() {
            return Err(error);
        }
        if self.state.begun.take() {
            // A new page does not know where the mouse is.
            self.pointer.place = [-1.0; 2];
        }
        self.follow_mouse(stage.pointer());
        self.follow_music(seconds);
        self.follow_media();
        self.follow_folders();
        Ok(())
    }

    fn set(&mut self, changed: &BTreeMap<String, Value>, builtin: &Builtin) -> Result<()> {
        self.change(changed);
        self.tell("filter", filter(builtin));
        self.listens = builtin.listens;
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) {
        self.tell("volume", volume.into());
        if let Some(view) = self.views.first() {
            _ = unsafe { view.page.SetIsMuted(volume == 0.0) };
        }
    }

    fn set_speed(&mut self, fps: f64) {
        self.tell("fps", fps.into());
        // The speed of the browser itself cannot be changed any more.
        self.tell("interval", if fps < self.speed { 1000.0 / fps } else { 0.0 }.into());
    }

    fn pause(&mut self, paused: bool) {
        self.tell("pause", paused.into());
        let level = match paused {
            true => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            false => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        for view in &self.views {
            _ = unsafe { view.page.SetMemoryUsageTargetLevel(level) };
        }
    }

    fn is_ready(&self) -> bool {
        self.state.ready.get() >= self.views.len() || self.opened.elapsed() > PATIENCE
    }

    fn picture(&mut self) -> Result<(Gpu, Surface)> {
        let page = &self.views.first().ok_or("there is no page")?.page;
        let stream = unsafe { SHCreateMemStream(None) }.ok_or("there is no memory for the picture")?;
        let result = Rc::new(Cell::new(None));
        let slot = result.clone();
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            slot.set(Some(result));
            Ok(())
        }));
        let format = COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG;
        unsafe { page.CapturePreview(format, &stream, &handler) }.map_err(failed)?;
        wait_for(&result)?.map_err(failed)?;
        let Picture { width, height, pixels } = Picture::decode(&content(&stream).map_err(failed)?)?;
        let gpu = Gpu::new().map_err(|error| format!("the graphics card cannot be used: {error}"))?;
        let surface = gpu.surface(width, height, FORMAT, false);
        let surface = surface.map_err(|error| format!("there is no memory for the picture: {error}"))?;
        gpu.write(&surface, &Pixels { data: &pixels, pitch: width as usize * 4, slice: 0 }).map_err(failed)?;
        Ok((gpu, surface))
    }

    fn problems(&mut self) -> Vec<String> {
        self.state.problems.take()
    }
}

impl View {
    fn open(
        environment: &ICoreWebView2Environment3,
        window: HWND,
        visual: &IDCompositionVisual,
        size: [u32; 2],
        state: &Rc<State>,
    ) -> Result<Self> {
        let start = Instant::now();
        let made = loop {
            let result = Rc::new(Cell::new(None));
            let slot = result.clone();
            let create =
                CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(move |result, made| {
                    slot.set(Some(result.map(|()| made)));
                    Ok(())
                }));
            unsafe { environment.CreateCoreWebView2CompositionController(window, &create) }.map_err(failed)?;
            match wait_for(&result)? {
                // A browser with another speed is still there, but the last page that needed it is gone.
                Err(error) if error.code() == ERROR_INVALID_STATE.to_hresult() && start.elapsed().as_secs() < 5 => {
                    super::wait_until(&[], 100);
                }
                made => break made.map_err(failed)?.ok_or("the browser gives no page")?,
            }
        };
        let open = || unsafe {
            let controller: ICoreWebView2Controller3 = made.cast()?;
            let view = Self { page: controller.CoreWebView2()?.cast()?, controller: made };
            // A point of the page is one of the screen, whatever size the user has chosen for the text of programs.
            controller.SetShouldDetectMonitorScaleChanges(false)?;
            controller.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
            controller.SetRasterizationScale(1.0)?;
            controller.SetBounds(RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 })?;
            controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 255, G: 255, B: 255 })?;
            view.controller.SetRootVisualTarget(visual)?;
            // Nobody sees the window yet, but the page has to draw all the same.
            controller.SetIsVisible(true)?;
            view.set_up()?;
            view.listen(environment, state)?;
            Ok(view)
        };
        open().map_err(failed)
    }

    /// Switches off everything that belongs to a browser and not to a wallpaper.
    fn set_up(&self) -> windows::core::Result<()> {
        unsafe {
            let settings: ICoreWebView2Settings6 = self.page.Settings()?.cast()?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetIsPinchZoomEnabled(false)?;
            settings.SetIsSwipeNavigationEnabled(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
            settings.SetIsPasswordAutosaveEnabled(false)
        }
    }

    fn listen(&self, environment: &ICoreWebView2Environment3, state: &Rc<State>) -> windows::core::Result<()> {
        let page = &self.page;
        let mut token = 0;
        let ears = state.clone();
        let message = WebMessageReceivedEventHandler::create(Box::new(move |page, message| {
            if let (Some(page), Some(message)) = (page, message) {
                let text = text(|text| unsafe { message.WebMessageAsJson(text) })?;
                ears.hear(&page, &serde_json::from_str(&text).unwrap_or_default());
            }
            Ok(())
        }));
        let guard = state.clone();
        let environment = environment.clone();
        let request = WebResourceRequestedEventHandler::create(Box::new(move |_, request| {
            let Some(request) = request else { return Ok(()) };
            let address = text(|text| unsafe { request.Request()?.Uri(text) })?;
            if !guard.allows(&address) {
                let problem = format!("the page may not read {address}");
                guard.problems.borrow_mut().push(problem);
                unsafe {
                    let answer = environment.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!(""))?;
                    request.SetResponse(&answer)?;
                }
            }
            Ok(())
        }));
        let result = state.clone();
        let completed = NavigationCompletedEventHandler::create(Box::new(move |_, navigation| {
            let Some(navigation) = navigation else { return Ok(()) };
            let (mut success, mut status) = (BOOL::default(), COREWEBVIEW2_WEB_ERROR_STATUS::default());
            unsafe {
                navigation.IsSuccess(&mut success)?;
                navigation.WebErrorStatus(&mut status)?;
            }
            // A page that sends the browser on to another one is given up before it is complete.
            if !success.as_bool() && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                let problem = format!("the page cannot be loaded (error {})", status.0);
                match result.ready.get() {
                    0 => *result.error.borrow_mut() = Some(problem),
                    _ => result.problems.borrow_mut().push(problem),
                }
            }
            Ok(())
        }));
        let opened = NewWindowRequestedEventHandler::create(Box::new(|_, request| {
            let Some(request) = request else { return Ok(()) };
            let address = text(|text| unsafe { request.Uri(text) })?;
            let mut by_user = BOOL::default();
            unsafe {
                request.SetHandled(true)?;
                request.IsUserInitiated(&mut by_user)?;
            }
            // Links that somebody clicks on belong into the usual browser.
            if by_user.as_bool() && ["http://", "https://"].iter().any(|scheme| address.starts_with(scheme)) {
                let address = HSTRING::from(address);
                unsafe { ShellExecuteW(None, w!("open"), &address, None, None, SW_SHOWNORMAL) };
            }
            Ok(())
        }));
        let permission = PermissionRequestedEventHandler::create(Box::new(|_, request| {
            let Some(request) = request else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            unsafe {
                request.PermissionKind(&mut kind)?;
                request.SetState(match kind {
                    COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    _ => COREWEBVIEW2_PERMISSION_STATE_DENY,
                })
            }
        }));
        let download = DownloadStartingEventHandler::create(Box::new(|_, download| match download {
            Some(download) => unsafe { download.SetCancel(true) },
            None => Ok(()),
        }));
        let program = LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, launch| match launch {
            Some(launch) => unsafe { launch.SetCancel(true) },
            None => Ok(()),
        }));
        let result = state.clone();
        let crash = ProcessFailedEventHandler::create(Box::new(move |page, failure| {
            let (Some(page), Some(failure)) = (page, failure) else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            unsafe { failure.ProcessFailedKind(&mut kind)? };
            match kind {
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                    *result.error.borrow_mut() = Some("the browser has crashed".to_owned());
                }
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                    result.problems.borrow_mut().push("the page has crashed and starts again".to_owned());
                    unsafe { page.Reload()? };
                }
                // The browser repairs everything else by itself.
                _ => {}
            }
            Ok(())
        }));
        let keyboard = state.clone();
        let focus = FocusChangedEventHandler::create(Box::new(move |_, _| {
            // Whoever clicks on the desktop still wants to delete or rename icons with the keyboard.
            if let Some(window) = keyboard.keyboard.take() {
                _ = unsafe { SetFocus(Some(window).filter(|window| !window.is_invalid())) };
            }
            Ok(())
        }));
        unsafe {
            self.controller.cast::<ICoreWebView2Controller>()?.add_GotFocus(&focus, &mut token)?;
            page.add_WebMessageReceived(&message, &mut token)?;
            page.AddWebResourceRequestedFilter(w!("file://*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            page.add_WebResourceRequested(&request, &mut token)?;
            page.add_NavigationCompleted(&completed, &mut token)?;
            page.add_NewWindowRequested(&opened, &mut token)?;
            page.add_PermissionRequested(&permission, &mut token)?;
            page.add_DownloadStarting(&download, &mut token)?;
            page.add_LaunchingExternalUriScheme(&program, &mut token)?;
            page.add_ProcessFailed(&crash, &mut token)?;
            page.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(SCRIPT), None)
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        if let Ok(controller) = self.controller.cast::<ICoreWebView2Controller>() {
            _ = unsafe { controller.Close() };
        }
    }
}

impl State {
    /// Takes in what a page has told. This can be anything, as pages can talk to the program themselves too.
    fn hear(&self, page: &ICoreWebView2, message: &Json) {
        if message["hello"] == true {
            // This page knows nothing yet.
            self.wants_audio.set(false);
            self.wants_media.set(false);
            let known = Json::Object(self.known.borrow().clone()).to_string();
            _ = unsafe { page.PostWebMessageAsJson(&HSTRING::from(known)) };
        }
        if message["ready"] == true {
            self.ready.set(self.ready.get() + 1);
            self.begun.set(true);
        }
        match message["wants"].as_str() {
            Some("audio") => self.wants_audio.set(true),
            Some("media") => self.wants_media.set(true),
            _ => {}
        }
        if let Some(name) = message["random"].as_str() {
            self.questions.borrow_mut().push(name.to_owned());
        }
    }

    /// Whether the page may read the file with this address.
    fn allows(&self, address: &str) -> bool {
        let Some(path) = path_of(address) else { return false };
        match path.canonicalize() {
            Ok(file) => self.allowed.borrow().iter().any(|allowed| file.starts_with(allowed)),
            // The browser says itself when there is no such file.
            Err(error) => error.kind() == ErrorKind::NotFound,
        }
    }
}

/// A folder of the user with pictures or videos.
struct Album {
    /// The name of the property.
    name: String,
    folder: PathBuf,
    videos: bool,
    /// Whether the page wants to know about all files, and not only about one of them from time to time.
    all: bool,
    /// The last one that it got, by its place in the list.
    last: usize,
    change: Option<HANDLE>,
}

impl Album {
    fn open(name: &str, folder: PathBuf, property: &Json) -> Self {
        let all = property["mode"] == "fetchall";
        let watch =
            || unsafe { FindFirstChangeNotificationW(&HSTRING::from(&*folder), false, FILE_NOTIFY_CHANGE_FILE_NAME) };
        Self {
            name: name.to_owned(),
            videos: property["fileType"] == "video",
            all,
            last: usize::MAX,
            change: if all { watch().ok() } else { None },
            folder,
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        let kinds: &[&str] = match self.videos {
            true => &["mp4", "webm", "ogv", "m4v", "mov"],
            false => &["jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "avif", "apng", "jfif"],
        };
        let is_wanted = |path: &PathBuf| {
            let kind = path.extension().and_then(|kind| kind.to_str()).unwrap_or_default().to_ascii_lowercase();
            kinds.contains(&kind.as_str())
        };
        let files = std::fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut files: Vec<_> = files.filter(is_wanted).collect();
        files.sort();
        files
    }

    fn links(&self) -> Vec<String> {
        self.files().iter().map(|file| link(file)).collect()
    }

    /// Any file, but not the same one as the last time.
    fn any(&mut self) -> Option<String> {
        let files = self.files();
        let others = files.len().saturating_sub(1).max(1);
        // Nobody can tell this from a real accident.
        let step = 1 + (unsafe { GetTickCount64() } as usize / 7) % others;
        self.last = self.last.wrapping_add(step).checked_rem(files.len())?;
        files.get(self.last).map(|file| link(file))
    }

    /// Whether files came or went since the last time.
    fn has_changed(&self) -> bool {
        let Some(change) = self.change else { return false };
        unsafe {
            let changed = WaitForSingleObject(change, 0) == WAIT_OBJECT_0;
            if changed {
                _ = FindNextChangeNotification(change);
            }
            changed
        }
    }
}

impl Drop for Album {
    fn drop(&mut self) {
        if let Some(change) = self.change {
            _ = unsafe { FindCloseChangeNotification(change) };
        }
    }
}

/// How often in a second the browser is told to draw, so that it does it about `fps` times. There is no limit if the
/// display does not show more pictures than that.
///
/// Without a limit, animations of CSS are drawn for every picture of the display, whatever the script of the page does.
fn limit(fps: f64, refresh: f64) -> Option<u32> {
    // The browser waits for a whole number of milliseconds, and then it takes some time until it draws.
    let pause = (1000.0 / fps - 1.6).round().max(1.0);
    (fps < refresh - 1.0).then_some((1000.0 / pause) as u32)
}

/// Starts the browser, or finds the one that is running already.
fn open_browser(folder: &Path, limit: Option<u32>) -> Result<ICoreWebView2Environment3> {
    let options = CoreWebView2EnvironmentOptions::default();
    let mut arguments = ARGUMENTS.to_owned();
    if let Some(limit) = limit {
        arguments.push_str(&format!(" --fake-vsync-rate={limit}"));
    }
    unsafe {
        options.set_additional_browser_arguments(arguments);
        options.set_enable_tracking_prevention(false);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let folder = HSTRING::from(folder);
    let result = Rc::new(Cell::new(None));
    let slot = result.clone();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, made| {
        slot.set(Some(result.map(|()| made)));
        Ok(())
    }));
    let failed = |error: windows::core::Error| match error.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
        true => "web pages need Microsoft Edge WebView2, which is not installed".to_owned(),
        false => format!("the browser cannot be started: {error}"),
    };
    unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &handler) }.map_err(failed)?;
    let environment = wait_for(&result)?.map_err(failed)?;
    environment.ok_or("the browser cannot be started")?.cast().map_err(failed)
}

/// Waits for an answer of the browser. It comes as a message for this thread.
fn wait_for<T>(slot: &Cell<Option<T>>) -> Result<T> {
    let start = Instant::now();
    loop {
        if let Some(result) = slot.take() {
            return Ok(result);
        }
        if start.elapsed() > Duration::from_secs(30) {
            return Err("the browser does not answer".to_owned());
        }
        super::wait_until(&[], 100);
    }
}

/// Gets a text from a function that makes memory for it.
fn text(get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> windows::core::Result<String> {
    let mut text = PWSTR::null();
    get(&mut text)?;
    Ok(take_pwstr(text))
}

/// Everything that was written to a stream.
fn content(stream: &IStream) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let mut status = Default::default();
        stream.Stat(&mut status, STATFLAG_NONAME)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut data = vec![0; status.cbSize as usize];
        let mut length = 0;
        stream.Read(data.as_mut_ptr().cast(), data.len() as u32, Some(&mut length)).ok()?;
        data.truncate(length as usize);
        Ok(data)
    }
}

/// The address of a file, such as `file:///C:/My%20pages/index.html`.
fn address(file: &Path) -> String {
    if let Some(page) = file.to_str().filter(|name| is_page(name)) {
        return page.to_owned();
    }
    let link = link(file);
    // Files on other computers begin with the name of that computer.
    match link.strip_prefix("//") {
        Some(rest) => format!("file://{rest}"),
        None => format!("file:///{link}"),
    }
}

/// The file that an address belongs to.
pub fn path_of(address: &str) -> Option<PathBuf> {
    // What comes after the name is for the page and not for the browser.
    let place = address.strip_prefix("file://")?.split(['?', '#']).next()?;
    let mut path = Vec::with_capacity(place.len());
    let mut bytes = place.bytes();
    while let Some(byte) = bytes.next() {
        path.push(match byte {
            b'%' => {
                let mut digit = || char::from(bytes.next()?).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            b'/' => b'\\',
            _ => byte,
        });
    }
    let path = String::from_utf8(path).ok()?;
    Some(match path.strip_prefix('\\') {
        Some(path) => path.into(),
        None => format!(r"\\{path}").into(),
    })
}

/// A file in the form in which pages get it. They put `file:///` in front of it themselves.
fn link(file: &Path) -> String {
    let mut link = String::new();
    for byte in file.to_string_lossy().bytes() {
        match byte {
            b'\\' => link.push('/'),
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' | b'.' | b'~' | b':' | b'/' => link.push(byte.into()),
            _ => link.push_str(&format!("%{byte:02X}")),
        }
    }
    link
}

/// How the page changes its colors.
fn filter(builtin: &Builtin) -> Json {
    let [brightness, contrast, saturation, hue] = builtin.colors.params;
    if builtin.colors.params == [1.0, 1.0, 1.0, 0.0] {
        return "".into();
    }
    let degrees = hue * 360.0;
    format!("contrast({contrast}) brightness({brightness}) saturate({saturation}) hue-rotate({degrees}deg)").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_addresses_of_files() {
        for (file, link) in [
            (r"C:\My pages\50% #1 é.html", "file:///C:/My%20pages/50%25%20%231%20%C3%A9.html"),
            (r"\\server\folder\a.html", "file://server/folder/a.html"),
        ] {
            assert_eq!(address(Path::new(file)), link);
            assert_eq!(path_of(link).as_deref(), Some(Path::new(file)));
            assert_eq!(path_of(&format!("{link}?a=b#c")).as_deref(), Some(Path::new(file)));
        }
        assert_eq!(address(Path::new("https://example.com/a?b=c")), "https://example.com/a?b=c");
        assert_eq!(path_of("file:///C%3A/a%2Fb").as_deref(), Some(Path::new("C:/a/b")));
        assert_eq!(
            [path_of("file:///C:/%zz"), path_of("file:///C:/%C3"), path_of("https://a.b/c")],
            [None, None, None]
        );
    }

    #[test]
    fn limits_the_speed() {
        assert_eq!([limit(24.0, 60.0), limit(30.0, 240.0), limit(60.0, 144.0)], [Some(25), Some(31), Some(66)]);
        assert_eq!([limit(120.0, 240.0), limit(60.0, 59.94), limit(30.0, 30.0)], [Some(142), None, None]);
    }

    #[test]
    fn keeps_pages_in_their_folder() -> Result<()> {
        let folder = std::env::temp_dir().join(format!("livewallpaper-rs web {}", std::process::id()));
        let write = |name: &str| {
            let file = folder.join(name);
            std::fs::create_dir_all(file.parent().unwrap_or(&folder)).map_err(|error| error.to_string())?;
            std::fs::write(&file, "").map_err(|error| error.to_string())?;
            Ok::<_, String>(address(&file))
        };
        let (page, other, near) = (write("page/a.html")?, write("other/b.txt")?, write("page 2/c.txt")?);
        let state = State::default();
        state.allowed.borrow_mut().extend(folder.join("page").canonicalize());
        assert!(state.allows(&page) && !state.allows(&other) && !state.allows(&near));
        assert!(!state.allows(&page.replace("a.html", "../other/b.txt")));
        assert!(!state.allows(&page.replace("a.html", "%2e%2e/other/b.txt")));
        assert!(!state.allows("file:///C:/Windows/win.ini") && !state.allows("file:///C:/%C3"));
        assert!(state.allows(&page.replace("a.html", "missing.png")));
        std::fs::remove_dir_all(&folder).map_err(|error| error.to_string())
    }

    #[test]
    fn gives_any_file_of_a_folder() -> Result<()> {
        let folder = std::env::temp_dir().join(format!("livewallpaper-rs album {}", std::process::id()));
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        for name in ["a.png", "b.JPG", "c.txt", "d.mp4", "e.webp"] {
            std::fs::write(folder.join(name), "").map_err(|error| error.to_string())?;
        }
        let mut album = Album::open("pictures", folder.clone(), &json!({ "mode": "fetchall" }));
        assert_eq!(album.links().len(), 3);
        let mut last = album.any();
        for _ in 0..20 {
            let next = album.any();
            assert!(next.is_some() && next != last);
            last = next;
        }
        assert!(!album.has_changed());
        std::fs::write(folder.join("f.png"), "").map_err(|error| error.to_string())?;
        let start = Instant::now();
        while !album.has_changed() {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(album.links().len(), 4);
        assert_eq!(Album::open("videos", folder.clone(), &json!({ "fileType": "video" })).links().len(), 1);
        drop(album);
        std::fs::remove_dir_all(&folder).map_err(|error| error.to_string())
    }
}
