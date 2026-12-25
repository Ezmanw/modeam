//! What every button does. All state lives here; the .slint file only shows it.

use crate::art::{self, CHOICES, Pixels};
use crate::{Hint, Island, Main, Row, Screen, icons, pad};
use anyhow::{Context, Result, bail};
use modeam_core::auth::{self, Account, Expired, SignIn};
use modeam_core::content::{self, Kind};
use modeam_core::download::write_atomic;
use modeam_core::modrinth::{self, Project};
use modeam_core::version::Manifest;
use modeam_core::{Downloader, Loader, Pack, Paths, Progress, fabric, install, islands, launch, mrpack, prism::{self, Prism}};
use serde::{Deserialize, Serialize};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak, platform::Key};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TABS: [&str; 4] = ["Mods", "Resource packs", "Shaders", "Worlds"];
const KINDS: [Kind; 3] = [Kind::Mod, Kind::ResourcePack, Kind::Shader];

#[derive(Default, Deserialize, Serialize)]
struct Settings {
    /// Texture packs used for every pack's looks in Modeam.
    #[serde(default)]
    texture_packs: Vec<PathBuf>,
}

/// What the rows on a list screen stand for.
enum List {
    Content(Vec<content::Entry>),
    Worlds(Vec<String>),
    Store(Vec<Project>),
}

struct New {
    name: String,
    versions: Vec<String>,
    version: usize,
    fabric: bool,
}

struct App {
    ui: Weak<Main>,
    paths: Paths,
    settings: Settings,
    jar: Option<PathBuf>,
    packs: Vec<Pack>,
    islands: Rc<VecModel<Island>>,
    selected: usize,
    screen: Screen,
    face: i32,
    tab: usize,
    row: usize,
    list: List,
    query: String,
    typing: bool,
    /// Pressing a button that would break other mods asks once more.
    confirm: Option<String>,
    new: New,
    choice: usize,
    looks: Vec<(String, Vec<PathBuf>)>,
    look: usize,
    /// Set while something is running that must not be interrupted by stray input.
    busy: bool,
    job: Option<Arc<Downloader>>,
    /// Counts requests, so a slow answer to an old one is ignored.
    ticket: u64,
    unit: f32,
    cube_revision: i32,
    toast: Timer,
    account: Option<Account>,
    /// Signs in and starts the game when Modeam has no app ID of its own.
    prism: Option<Prism>,
    /// The page to open for signing in, and how to stop waiting for it.
    signing_in: Option<(String, Arc<AtomicBool>)>,
    /// What went wrong last time, shown on the sign-in screen.
    sign_in_problem: Option<String>,
    /// Go straight into the game after signing in.
    then_play: bool,
    /// The store is showing whole modpacks rather than things for one pack.
    modpacks: bool,
    rows: Rc<VecModel<Row>>,
    icons: HashMap<String, Pixels>,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

fn with(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Some(a) = a.borrow_mut().as_mut() {
            f(a)
        }
    });
}

/// Runs `work` off the UI thread, then hands the result back to it.
fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
    std::thread::spawn(move || {
        let r = work();
        let _ = slint::invoke_from_event_loop(move || with(|a| done(a, r)));
    });
}

/// True while Minecraft is open: the controller belongs to the game then.
static PLAYING: AtomicBool = AtomicBool::new(false);

pub fn start(ui: &Main) -> Result<()> {
    let paths = Paths::from_env()?;
    std::fs::create_dir_all(paths.packs())?;
    let settings = std::fs::read(paths.root.join("settings.json"))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default();
    let (mut packs, problems) = Pack::list(&paths)?;
    packs.sort_by_key(|p| std::cmp::Reverse(p.last_played));
    let islands = Rc::new(VecModel::default());
    ui.set_islands(ModelRc::from(islands.clone()));
    let rows = Rc::new(VecModel::default());
    ui.set_rows(ModelRc::from(rows.clone()));
    let app = App {
        ui: ui.as_weak(),
        paths: paths.clone(),
        settings,
        jar: None,
        packs,
        islands,
        selected: 0,
        screen: Screen::Home,
        face: 0,
        tab: 0,
        row: 0,
        list: List::Worlds(vec![]),
        query: String::new(),
        typing: false,
        confirm: None,
        new: New { name: String::new(), versions: vec![], version: 0, fabric: true },
        choice: 0,
        looks: vec![],
        look: 0,
        busy: false,
        job: None,
        ticket: 0,
        unit: 1.0,
        cube_revision: 0,
        toast: Timer::default(),
        account: Account::load(&paths),
        prism: Prism::find(),
        signing_in: None,
        sign_in_problem: None,
        then_play: false,
        modpacks: false,
        rows: rows.clone(),
        icons: HashMap::new(),
    };
    APP.set(Some(app));

    ui.on_draw_cube({
        let w = ui.as_weak();
        move |t, l, r, edge, _| art::draw_cube(t, l, r, edge * w.upgrade().map_or(1.0, |u| u.window().scale_factor()))
    });
    ui.on_act(|a| with(|app| app.act(&a)));
    ui.on_key(|k| {
        let mut used = false;
        with(|app| used = app.key(&k));
        used
    });
    ui.on_pick_row(|i| with(|a| if a.row == i as usize { a.act("a") } else { a.row = i as usize; a.confirm = None; a.show() }));
    ui.on_pick_block(|i| with(|a| if a.choice == i as usize { a.act("a") } else { a.choice = i as usize; a.show() }));
    ui.on_pick_face(|i| with(|a| if a.face == i { a.act("a") } else { a.face = i; a.show() }));
    ui.on_pick_tab(|i| with(|a| a.set_tab(i as usize)));
    // The window's real size arrives late, and can change when docking; draw once it settles.
    let settle = Timer::default();
    ui.on_resized(move || settle.start(TimerMode::SingleShot, Duration::from_millis(120), || with(|a| a.resize())));

    pad::start(|a| {
        if !PLAYING.load(Ordering::Relaxed) {
            let _ = slint::invoke_from_event_loop(move || with(|app| app.act(a)));
        }
    });

    with(|a| {
        a.draw_islands();
        a.show();
        if let Some(p) = problems.first() {
            a.say(&format!("Skipped a pack: {p}"));
        }
    });
    let p = paths.clone();
    background(move || art::find_jar(&p, &Downloader::new(|_| {})), |a, jar| match jar {
        Ok(j) => {
            a.jar = Some(j);
            a.draw_islands();
        }
        Err(e) => a.say(&format!("Couldn't get block textures: {}", plain(&e))),
    });
    Ok(())
}

/// The top reason an error gives, without the technical chain below it.
fn plain(e: &anyhow::Error) -> String {
    let s = e.to_string();
    if s.contains("couldn't download") || s.contains("couldn't reach") {
        let why = format!("{e:#}").to_lowercase();
        let offline = ["dns", "resolve", "host", "lookup", "unreachable", "connect", "timeout"].iter().any(|w| why.contains(w));
        return if offline { "there's no internet connection".into() } else { "the download failed. Try again in a moment".into() };
    }
    s
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn ago(t: Option<u64>) -> String {
    let Some(t) = t else { return "Never played".into() };
    let s = now().saturating_sub(t);
    let n = |n: u64, w: &str| format!("Played {n} {w}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..=119 => "Played just now".into(),
        120..=7199 => n(s / 60, "minute"),
        7200..=172_799 => n(s / 3600, "hour"),
        _ => n(s / 86400, "day"),
    }
}

fn nice(id: &str) -> String {
    let s = id.replace('_', " ");
    s[..1].to_uppercase() + &s[1..]
}

fn strings(v: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(v.into_iter().map(SharedString::from)))
}

impl App {
    fn pack(&self) -> Option<&Pack> {
        self.packs.get(self.selected)
    }

    fn say(&mut self, s: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_toast(s.into());
        let w = self.ui.clone();
        let time = Duration::from_millis(2500 + s.len() as u64 * 45);
        self.toast.start(TimerMode::SingleShot, time, move || {
            if let Some(ui) = w.upgrade() {
                ui.set_toast("".into())
            }
        });
    }

    fn say_result(&mut self, r: Result<()>) {
        if let Err(e) = r {
            self.say(&plain(&e));
        }
    }

    fn resize(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let unit = (ui.get_u() * ui.window().scale_factor()).clamp(0.4, 4.0);
        if (unit - self.unit).abs() > 0.02 {
            self.unit = unit;
            self.draw_islands();
            if self.screen == Screen::Blocks {
                self.draw_choices();
            }
        }
    }

    // ---- Pictures

    fn island_row(&self, i: usize, art: Option<Pixels>) -> Island {
        let (name, sub, dark) = match self.packs.get(i) {
            Some(p) => {
                let loader = if p.loader == Loader::Vanilla { "Vanilla" } else { "Fabric" };
                let mods = content::list(&self.paths, p, Kind::Mod).map_or(0, |l| l.iter().filter(|m| m.enabled).count());
                let mods = match mods {
                    0 => String::new(),
                    1 => " · 1 mod".into(),
                    n => format!(" · {n} mods"),
                };
                (p.name.clone(), format!("{loader} {}{mods} · {}", p.minecraft, ago(p.last_played)), islands::look(p.scenery).dark)
            }
            None => ("New pack".into(), "Make your own, or download one".into(), true),
        };
        let title = art::title(&name, self.unit, dark);
        let stack = art::stacked(&name, self.unit, dark);
        Island {
            stack_width: stack.as_ref().map_or(0.0, |s| s.1),
            stack: stack.map(|s| art::to_image(s.0)).unwrap_or_default(),
            art: art.map(art::to_image).or(self.islands.row_data(i).map(|r| r.art)).unwrap_or_default(),
            has_title: title.is_some(),
            title: title.map(art::to_image).unwrap_or_default(),
            name: name.into(),
            sub: sub.into(),
        }
    }

    fn draw_islands(&mut self) {
        while self.islands.row_count() > self.packs.len() + 1 {
            self.islands.remove(self.islands.row_count() - 1);
        }
        for i in 0..=self.packs.len() {
            self.refresh_row(i);
            self.draw_island(i);
        }
        self.new_cube();
    }

    fn refresh_row(&mut self, i: usize) {
        let row = self.island_row(i, None);
        if i < self.islands.row_count() { self.islands.set_row_data(i, row) } else { self.islands.push(row) }
    }

    fn draw_island(&mut self, i: usize) {
        let (pack, jar, shared, unit) = (self.packs.get(i).cloned(), self.jar.clone(), self.settings.texture_packs.clone(), self.unit);
        let id = pack.as_ref().map(|p| p.id.clone());
        background(
            move || match &pack {
                Some(p) => art::island(p, jar.as_deref(), &shared, unit),
                None => art::empty_island(jar.as_deref(), &shared, unit),
            },
            move |a, px| {
                // The packs may have moved around while this was drawing.
                let i = match id {
                    Some(id) => a.packs.iter().position(|p| p.id == id),
                    None => Some(a.packs.len()),
                };
                if let Some(i) = i.filter(|i| *i < a.islands.row_count() && unit == a.unit) {
                    let row = a.island_row(i, Some(px));
                    a.islands.set_row_data(i, row);
                }
            },
        );
    }

    fn new_cube(&mut self) {
        if let Some(p) = self.pack() {
            art::set_cube(p, self.jar.as_deref(), &self.settings.texture_packs);
            self.cube_revision += 1;
            if let Some(ui) = self.ui.upgrade() {
                ui.set_cube_revision(self.cube_revision);
            }
        }
    }

    fn draw_choices(&mut self) {
        self.ticket += 1;
        let (jar, packs, px, ticket) = (self.jar.clone(), self.looks[self.look].1.clone(), 104.0 * self.unit, self.ticket);
        background(
            move || {
                let small = art::single_blocks(&CHOICES, jar.as_deref(), &packs, px);
                (small, art::single_blocks(&CHOICES, jar.as_deref(), &packs, px * 2.9))
            },
            move |a, (small, large)| {
                if a.ticket != ticket {
                    return;
                }
                let Some(ui) = a.ui.upgrade() else { return };
                ui.set_block_art(ModelRc::new(VecModel::from_iter(small.into_iter().map(art::to_image))));
                LARGE.set(large.into_iter().map(art::to_image).collect());
                a.show();
            },
        );
    }

    // ---- Showing the current state

    fn show(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let look = self.pack().map(|p| islands::look(p.scenery));
        let (bg, dark) = look.map_or(([44, 47, 58], true), |l| (l.background, l.dark));
        ui.set_bg_color(Color::from_rgb_u8(bg[0], bg[1], bg[2]));
        let ink = if dark { [255, 244, 230] } else { [22, 32, 43] };
        ui.set_ink(Color::from_rgb_u8(ink[0], ink[1], ink[2]));
        ui.set_selected(self.selected as i32);
        ui.set_screen(self.screen);
        ui.set_face(self.face);
        ui.set_searching(self.typing);
        ui.set_search("".into());

        let hints: Vec<(&str, String)> = match self.screen {
            Screen::Home => {
                let who = match &self.account {
                    Some(a) => a.name.clone(),
                    None if self.via_prism() => "Account".into(),
                    None => "Sign in".into(),
                };
                match self.pack() {
                    None => vec![("A", "Make your own".into()), ("X", "Download a modpack".into()), ("Y", who)],
                    Some(_) => vec![("A", "Play".into()), ("X", "Open pack".into()), ("Y", who)],
                }
            }
            Screen::Cube => vec![
                ("A", ["Play", "Mods", "Worlds"][self.face as usize].into()),
                ("X", "Change block".into()),
                ("Y", "Remove pack".into()),
                ("B", "Back".into()),
            ],
            Screen::Account => match (&self.signing_in, &self.account) {
                _ if auth::client_id().is_none() => vec![("A", if self.prism.is_some() { "Open Prism" } else { "Install Prism" }.into()), ("B", "Back".into())],
                (Some(_), _) => vec![("A", "Open browser".into()), ("B", "Cancel".into())],
                (None, Some(_)) => vec![("X", "Sign out".into()), ("B", "Back".into())],
                (None, None) if self.sign_in_problem.is_some() => vec![("A", "Try again".into()), ("B", "Back".into())],
                (None, None) => vec![("B", "Back".into())],
            },
            Screen::Blocks => vec![("A", "Use for this pack".into()), ("X", "Use these textures everywhere".into()), ("B", "Back".into())],
            Screen::Create if self.typing => vec![("A", "Done".into())],
            Screen::Create => vec![("A", if self.row == 3 { "Create" } else { "Change" }.into()), ("B", "Back".into())],
            Screen::Content => self.content_hints(),
        };
        ui.set_hints(ModelRc::new(VecModel::from_iter(
            hints.into_iter().map(|(k, l)| Hint { key: k.into(), label: l.into() }),
        )));

        match self.screen {
            Screen::Blocks => {
                ui.set_heading(format!("Pick a block for {}", self.pack().map_or("", |p| &p.name)).into());
                ui.set_tabs(strings(self.looks.iter().map(|l| l.0.clone())));
                ui.set_tab(self.look as i32);
                ui.set_block(self.choice as i32);
                ui.set_block_name(nice(CHOICES[self.choice]).into());
                ui.set_block_large(LARGE.with_borrow(|l| l.get(self.choice).cloned().unwrap_or_default()));
            }
            Screen::Content => self.show_content(&ui),
            Screen::Account => self.show_account(&ui),
            Screen::Create => {
                let n = &self.new;
                let row = |t: &str, sub: &str, s: String| Row { title: t.into(), sub: sub.into(), state: s.into(), ..Row::default() };
                let version = n.versions.get(n.version).cloned().unwrap_or("Loading".into());
                ui.set_heading("New pack".into());
                ui.set_tabs(strings([]));
                ui.set_note("".into());
                ui.set_line(self.row as i32);
                let cursor = if self.typing { "_" } else { "" };
                ui.set_icons(false);
                self.rows.set_vec(vec![
                    row("Name", "", format!("{}{cursor}", n.name)),
                    row("Minecraft version", "", format!("‹  {version}  ›")),
                    row("Type", if n.fabric { "Can use mods and shaders. Controller support is added for you" } else { "Plain Minecraft, no mods" },
                        format!("‹  {}  ›", if n.fabric { "Fabric" } else { "Vanilla" })),
                    row("Create pack", "", String::new()),
                ]);
            }
            _ => {}
        }
    }

    fn content_hints(&self) -> Vec<(&'static str, String)> {
        let mut h = Vec::new();
        match &self.list {
            _ if self.typing => return vec![("A", "Search".into()), ("B", "Cancel".into())],
            List::Store(l) => {
                if l.get(self.row).is_some_and(|p| !self.installed(&p.id)) {
                    h.push(("A", "Install".into()));
                }
                h.push(("Y", "Search".into()));
            }
            List::Content(l) => {
                match l.get(self.row.wrapping_sub(1)) {
                    None => h.push(("A", "Find more".into())),
                    Some(e) => {
                        if self.tab == 0 {
                            h.push(("A", if e.enabled { "Turn off" } else { "Turn on" }.into()));
                        }
                        h.push(("X", "Remove".into()));
                    }
                }
            }
            List::Worlds(l) if !l.is_empty() => h.push(("A", "Play this world".into())),
            List::Worlds(_) => {}
        }
        h.push(("B", "Back".into()));
        h
    }

    fn show_content(&mut self, ui: &Main) {
        let name = self.pack().map_or(String::new(), |p| p.name.clone());
        let plain_row = |t: &str, s: &str| Row { title: t.into(), sub: s.into(), state: "".into(), ..Row::default() };
        let (heading, rows, note) = match &self.list {
            List::Store(l) => {
                let installed: Vec<String> = match self.pack() {
                    Some(p) => content::record(&self.paths, p).unwrap_or_default().into_iter().map(|r| r.project).collect(),
                    None => vec![],
                };
                let rows = l
                    .iter()
                    .map(|p| Row {
                        title: p.title.clone().into(),
                        sub: p.description.clone().into(),
                        state: if installed.contains(&p.id) { "Installed".into() } else { downloads(p.downloads).into() },
                        ..self.icon_row(p.icon_url.as_deref(), &p.title)
                    })
                    .collect::<Vec<_>>();
                ui.set_search(self.query.as_str().into());
                let heading = if self.modpacks { "Download a modpack".into() } else { format!("Get {} for {name}", TABS[self.tab].to_lowercase()) };
                (heading, rows, String::new())
            }
            List::Content(l) => {
                let what = TABS[self.tab].to_lowercase();
                let mut rows = vec![Row { letter: "+".into(), ..plain_row(&format!("Find more {what}"), "") }];
                rows.extend(l.iter().map(|e| Row {
                    title: e.name.clone().into(),
                    sub: e.version.clone().into(),
                    state: if self.tab > 0 { "" } else if e.enabled { "On" } else { "Off" }.into(),
                    dim: !e.enabled,
                    ..self.icon_row(e.icon.as_deref(), &e.name)
                }));
                let note = if l.is_empty() { format!("No {what} in this pack yet.") } else { String::new() };
                (name, rows, note)
            }
            List::Worlds(l) => {
                let rows = l.iter().map(|w| plain_row(w, "")).collect();
                (name, rows, if l.is_empty() { "No worlds yet. Press Play on the Cube to make one.".into() } else { String::new() })
            }
        };
        ui.set_heading(heading.into());
        ui.set_tabs(if self.modpacks { strings([]) } else { strings(TABS.map(String::from)) });
        ui.set_tab(self.tab as i32);
        ui.set_icons(!matches!(self.list, List::Worlds(_)));
        ui.set_line(self.row as i32);
        ui.set_note(note.into());
        // Changing rows in place keeps the highlight animation smooth.
        if self.rows.row_count() == rows.len() {
            for (i, r) in rows.into_iter().enumerate() {
                if self.rows.row_data(i).as_ref() != Some(&r) {
                    self.rows.set_row_data(i, r);
                }
            }
        } else {
            self.rows.set_vec(rows);
        }
    }

    fn icon_row(&self, url: Option<&str>, name: &str) -> Row {
        let letter = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        let icon = url.and_then(|u| self.icons.get(u));
        Row { letter: letter.into(), has_icon: icon.is_some(), icon: icon.cloned().map(art::to_image).unwrap_or_default(), ..Row::default() }
    }

    /// Fetches the icons a list needs, a few at a time, showing each as it arrives.
    fn load_icons(&mut self) {
        let urls: Vec<String> = match &self.list {
            List::Content(l) => l.iter().filter_map(|e| e.icon.clone()).collect(),
            List::Store(l) => l.iter().filter_map(|p| p.icon_url.clone()).collect(),
            List::Worlds(_) => vec![],
        };
        let todo: Vec<String> = urls.into_iter().filter(|u| !self.icons.contains_key(u)).collect();
        if todo.is_empty() {
            return;
        }
        let (cache, px) = (self.paths.root.join("cache/icons"), (56.0 * self.unit).ceil() as u32);
        std::thread::spawn(move || {
            let dl = Downloader::new(|_| {});
            let next = std::sync::atomic::AtomicUsize::new(0);
            std::thread::scope(|s| {
                for _ in 0..6 {
                    s.spawn(|| {
                        while let Some(u) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let Some(p) = icons::load(&dl, &cache, u, px) else { continue };
                            let u = u.clone();
                            let _ = slint::invoke_from_event_loop(move || with(|a| a.got_icon(u, p)));
                        }
                    });
                }
            });
        });
    }

    fn got_icon(&mut self, url: String, p: Pixels) {
        let at = match &self.list {
            List::Content(l) => l.iter().position(|e| e.icon.as_ref() == Some(&url)).map(|i| i + 1),
            List::Store(l) => l.iter().position(|e| e.icon_url.as_ref() == Some(&url)),
            List::Worlds(_) => None,
        };
        self.icons.insert(url, p.clone());
        if let (Screen::Content, Some((i, mut row))) = (self.screen, at.and_then(|i| Some((i, self.rows.row_data(i)?)))) {
            row.icon = art::to_image(p);
            row.has_icon = true;
            self.rows.set_row_data(i, row);
        }
    }

    fn show_account(&mut self, ui: &Main) {
        ui.set_has_code(self.signing_in.is_some());
        let (title, text) = match (&self.signing_in, &self.account, &self.sign_in_problem) {
            _ if self.via_prism() => ("Prism signs you in".into(), "Open Prism and add your Microsoft account there. You only need to do it once. After that, Play starts the full game with your account.".into()),
            _ if auth::client_id().is_none() => ("Get the full game".into(), "Modeam uses Prism Launcher, a free app, to sign you in. Install it here, then add your Microsoft account. Until then you can play the demo.".into()),
            (Some(_), ..) => ("Sign in with Microsoft".into(), "Finish in your browser, or scan this with your phone. If it asks for a code, use this one:".into()),
            (None, Some(a), _) => (format!("Signed in as {}", a.name), "Signing out keeps your packs and worlds.".into()),
            (None, None, Some(p)) => ("That didn't work".into(), capital(p)),
            (None, None, None) => ("One moment".into(), "Getting a sign-in code from Microsoft".into()),
        };
        ui.set_account_title(SharedString::from(title));
        ui.set_account_text(SharedString::from(text));
    }

    // ---- Signing in

    fn open_account(&mut self) {
        self.screen = Screen::Account;
        self.sign_in_problem = None;
        if self.account.is_some() {
            return;
        }
        let Some(id) = auth::client_id() else {
            self.prism = Prism::find(); // it may have been installed since
            return;
        };
        self.ticket += 1;
        let ticket = self.ticket;
        let stop = Arc::new(AtomicBool::new(false));
        std::thread::spawn(move || {
            let s = SignIn::new(&id);
            let end = |r: Result<Option<Account>>| {
                let _ = slint::invoke_from_event_loop(move || with(|a| a.signed_in(ticket, r)));
            };
            let ready = s.begin().and_then(|c| Ok((c, s.browser()?)));
            let (code, browser) = match ready {
                Ok(v) => v,
                Err(e) => return end(Err(e)),
            };
            let (qr, short, url, st) = (art::qr(&code.link()), code.user_code.clone(), browser.url.clone(), stop.clone());
            let _ = slint::invoke_from_event_loop(move || with(|a| a.show_code(ticket, qr, &short, url, st)));
            end(s.wait(&code, &browser, &stop));
        });
    }

    fn show_code(&mut self, ticket: u64, qr: Option<Pixels>, code: &str, url: String, stop: Arc<AtomicBool>) {
        let Some(ui) = self.ui.upgrade() else { return };
        if ticket != self.ticket || self.screen != Screen::Account {
            return stop.store(true, Ordering::Relaxed);
        }
        ui.set_qr(qr.map(art::to_image).unwrap_or_default());
        ui.set_code_art(art::title(code, self.unit, true).map(art::to_image).unwrap_or_default());
        self.signing_in = Some((url, stop));
        if !in_game_mode() {
            self.open_browser();
        }
        self.show();
    }

    fn open_browser(&mut self) {
        let Some((url, _)) = &self.signing_in else { return };
        // Game Mode has no normal browser, but Steam brings its own.
        let r = if in_game_mode() {
            std::process::Command::new("steam").args(["-ifrunning", &format!("steam://openurl/{url}")]).spawn()
        } else {
            std::process::Command::new("xdg-open").arg(url).spawn()
        };
        if r.is_err() {
            self.say("Couldn't open a browser. Use your phone instead");
        }
    }

    fn signed_in(&mut self, ticket: u64, r: Result<Option<Account>>) {
        if ticket != self.ticket {
            return;
        }
        self.signing_in = None;
        match r {
            Ok(Some(a)) => {
                if let Err(e) = a.save(&self.paths) {
                    self.say(&format!("You're signed in, but that couldn't be saved: {}", plain(&e)));
                } else if !self.then_play {
                    self.say(&format!("Welcome, {}", a.name));
                }
                self.account = Some(a);
                self.screen = Screen::Home;
                if std::mem::take(&mut self.then_play) {
                    self.play(None);
                }
            }
            Ok(None) => {}
            Err(e) => self.sign_in_problem = Some(plain(&e)),
        }
        self.show();
    }

    /// Whether Prism does the signing in and launching.
    fn via_prism(&self) -> bool {
        self.prism.is_some() && auth::client_id().is_none()
    }

    fn open_prism(&mut self) {
        if let Some(p) = &self.prism {
            match p.open(&self.paths) {
                // Tidies up the process once Prism closes.
                Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
                Err(e) => self.say(&plain(&e)),
            }
            return;
        }
        self.run("Installing Prism", |_, step| {
            step("This can take a few minutes");
            Prism::install()
        }, |a, r| match r {
            Ok(p) => {
                a.prism = Some(p);
                a.say("Prism is installed. Open it to add your account");
            }
            Err(e) => a.say(&plain(&e)),
        });
        if let Some(ui) = self.ui.upgrade() {
            ui.set_busy_stoppable(false);
        }
    }

    fn act_account(&mut self, a: &str) {
        match a {
            "a" if auth::client_id().is_none() => self.open_prism(),
            "a" if self.signing_in.is_some() => self.open_browser(),
            "a" if self.account.is_none() && self.sign_in_problem.is_some() => self.open_account(),
            "x" if self.account.is_some() => match Account::forget(&self.paths) {
                Ok(()) => {
                    self.account = None;
                    self.screen = Screen::Home;
                    self.say("Signed out");
                }
                Err(e) => self.say(&plain(&e)),
            },
            "b" => {
                if let Some((_, stop)) = self.signing_in.take() {
                    stop.store(true, Ordering::Relaxed);
                }
                self.ticket += 1;
                self.then_play = false;
                self.screen = Screen::Home;
            }
            _ => {}
        }
    }

    fn installed(&self, project: &str) -> bool {
        self.pack().is_some_and(|p| content::record(&self.paths, p).unwrap_or_default().iter().any(|r| r.project == project))
    }

    // ---- Input

    fn key(&mut self, k: &str) -> bool {
        if PLAYING.load(Ordering::Relaxed) {
            return false;
        }
        let is = |key: Key| k == SharedString::from(key).as_str();
        if self.typing && !self.busy {
            if is(Key::Return) {
                self.act("a");
            } else if is(Key::Escape) {
                self.act("b");
            } else if let Some(t) = self.text() {
                if is(Key::Backspace) {
                    t.pop();
                } else if k.chars().all(|c| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c)) && t.chars().count() < 40 {
                    t.push_str(k);
                } else {
                    return false;
                }
                self.show();
            }
            return true;
        }
        let a = match k {
            _ if is(Key::UpArrow) => "up",
            _ if is(Key::DownArrow) => "down",
            _ if is(Key::LeftArrow) => "left",
            _ if is(Key::RightArrow) => "right",
            _ if is(Key::Return) => "a",
            _ if is(Key::Escape) || is(Key::Backspace) => "b",
            "x" | "X" => "x",
            "y" | "Y" => "y",
            "q" | "Q" => "lb",
            "e" | "E" => "rb",
            _ => return false,
        };
        self.act(a);
        true
    }

    /// The text being typed right now.
    fn text(&mut self) -> Option<&mut String> {
        match self.screen {
            Screen::Create => Some(&mut self.new.name),
            Screen::Content => Some(&mut self.query),
            _ => None,
        }
    }

    fn type_text(&mut self) {
        self.typing = true;
        // In Game Mode there's no physical keyboard, so ask Steam for its own.
        if in_game_mode() {
            let _ = std::process::Command::new("steam").args(["-ifrunning", "steam://open/keyboard"]).spawn();
        }
    }

    fn act(&mut self, a: &str) {
        if self.busy {
            if let ("b", Some(j)) = (a, &self.job) {
                j.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        if a != "x" && a != "y" {
            self.confirm = None;
        }
        match self.screen {
            Screen::Home => self.act_home(a),
            Screen::Cube => self.act_cube(a),
            Screen::Blocks => self.act_blocks(a),
            Screen::Content => self.act_content(a),
            Screen::Create => self.act_create(a),
            Screen::Account => self.act_account(a),
        }
        self.show();
    }

    fn select(&mut self, by: i32, max: usize) {
        self.selected = (self.selected as i32 + by).clamp(0, max as i32) as usize;
        self.new_cube();
    }

    fn act_home(&mut self, a: &str) {
        match a {
            "left" | "lb" => self.select(-1, self.packs.len()),
            "right" | "rb" => self.select(1, self.packs.len()),
            "y" => self.open_account(),
            "a" if self.pack().is_none() => self.open_create(),
            "x" | "down" if self.pack().is_none() => {
                self.modpacks = true;
                self.list = List::Store(vec![]);
                self.query.clear();
                self.row = 0;
                self.screen = Screen::Content;
                self.open_store();
            }
            "a" => self.play(None),
            "x" | "down" => {
                self.face = 0;
                self.screen = Screen::Cube;
            }
            _ => {}
        }
    }

    fn act_cube(&mut self, a: &str) {
        match a {
            "up" => self.face = 0,
            "left" => self.face = 1,
            "right" => self.face = 2,
            "lb" => self.select(-1, self.packs.len() - 1),
            "rb" => self.select(1, self.packs.len() - 1),
            "b" => self.screen = Screen::Home,
            "x" => self.open_blocks(),
            "y" => self.remove_pack(),
            "a" if self.face == 0 => self.play(None),
            "a" => {
                self.screen = Screen::Content;
                self.set_tab(if self.face == 1 { 0 } else { 3 });
            }
            _ => {}
        }
    }

    fn remove_pack(&mut self) {
        let p = self.packs[self.selected].clone();
        if self.confirm.as_ref() != Some(&p.id) {
            self.confirm = Some(p.id);
            return self.say(&format!("Remove {} and its worlds? Press Y again to confirm", p.name));
        }
        self.confirm = None;
        match p.remove(&self.paths) {
            Ok(()) => {
                if let Some(prism) = &self.prism {
                    prism.forget(&p);
                }
                self.packs.remove(self.selected);
                // Give each island its own picture back, now they've all shifted along.
                self.islands.remove(self.selected);
                self.selected = self.selected.min(self.packs.len().saturating_sub(1));
                self.screen = Screen::Home;
                self.new_cube();
                self.say(&format!("Removed {}. It's kept in the removed-packs folder", p.name));
            }
            Err(e) => self.say(&plain(&e)),
        }
    }

    fn open_blocks(&mut self) {
        let Some(p) = self.pack().cloned() else { return };
        self.choice = CHOICES.iter().position(|c| *c == p.block).unwrap_or(0);
        // Any resource pack installed in any pack can dress up the launcher.
        self.looks = vec![("Minecraft".into(), vec![])];
        for q in &self.packs {
            for e in content::list(&self.paths, q, Kind::ResourcePack).unwrap_or_default() {
                if !self.looks.iter().any(|l| l.0 == e.name) {
                    let file = q.game_dir(&self.paths).join("resourcepacks").join(&e.file);
                    self.looks.push((e.name, vec![file]));
                }
            }
        }
        let current = art::layers(&p, &self.settings.texture_packs);
        self.look = self.looks.iter().position(|l| l.1.first() == current.first()).unwrap_or(0);
        self.screen = Screen::Blocks;
        self.draw_choices();
    }

    fn act_blocks(&mut self, a: &str) {
        let (col, n) = (self.choice % 7, CHOICES.len());
        match a {
            "left" if col > 0 => self.choice -= 1,
            "right" if col < 6 => self.choice += 1,
            "up" if self.choice >= 7 => self.choice -= 7,
            "down" if self.choice + 7 < n => self.choice += 7,
            "lb" | "rb" => {
                let to = if a == "lb" { self.look.saturating_sub(1) } else { (self.look + 1).min(self.looks.len() - 1) };
                self.set_tab(to);
            }
            "b" => self.screen = Screen::Cube,
            "a" => {
                let (block, look) = (CHOICES[self.choice].to_string(), self.looks[self.look].1.clone());
                let p = &mut self.packs[self.selected];
                p.block = block;
                p.texture_packs = look;
                let r = p.save(&self.paths);
                self.say_result(r);
                self.draw_island(self.selected);
                self.new_cube();
                self.screen = Screen::Cube;
            }
            "x" => {
                self.settings.texture_packs = self.looks[self.look].1.clone();
                let r = self.save_everywhere();
                let name = self.looks[self.look].0.clone();
                self.draw_islands();
                match r {
                    Ok(()) => self.say(&format!("Every pack now uses {name} textures")),
                    Err(e) => self.say(&plain(&e)),
                }
            }
            _ => {}
        }
    }

    fn save_everywhere(&mut self) -> Result<()> {
        for p in self.packs.iter_mut().filter(|p| !p.texture_packs.is_empty()) {
            p.texture_packs.clear();
            p.save(&self.paths)?;
        }
        write_atomic(&self.paths.root.join("settings.json"), &serde_json::to_vec_pretty(&self.settings)?)
    }

    // ---- Mods, resource packs, shaders and worlds

    fn set_tab(&mut self, tab: usize) {
        if self.busy {
            return;
        }
        if self.screen == Screen::Blocks {
            if tab != self.look {
                self.look = tab;
                self.draw_choices();
            }
        } else {
            self.tab = tab.min(TABS.len() - 1);
            self.row = 0;
            self.query.clear();
            self.typing = false;
            self.ticket += 1;
            self.load_list();
        }
        self.show();
    }

    fn load_list(&mut self) {
        let Some(p) = self.pack() else { return };
        self.list = match KINDS.get(self.tab) {
            Some(k) => List::Content(content::list(&self.paths, p, *k).unwrap_or_default()),
            None => List::Worlds(content::worlds(&self.paths, p)),
        };
        let rows = match &self.list {
            List::Content(l) => l.len() + 1,
            List::Worlds(l) => l.len(),
            List::Store(l) => l.len(),
        };
        self.row = self.row.min(rows.saturating_sub(1));
        self.load_icons();
    }

    fn act_content(&mut self, a: &str) {
        if self.typing {
            match a {
                "a" => {
                    self.typing = false;
                    self.open_store();
                }
                "b" => self.typing = false,
                _ => {}
            }
            return;
        }
        let rows = match &self.list {
            List::Content(l) => l.len() + 1,
            List::Worlds(l) => l.len(),
            List::Store(l) => l.len(),
        };
        match a {
            "up" => self.row = self.row.saturating_sub(1),
            "down" if self.row + 1 < rows => self.row += 1,
            "b" if self.modpacks => {
                self.modpacks = false;
                self.screen = Screen::Home;
            }
            "lb" | "rb" if self.modpacks => {}
            "lb" => self.set_tab(self.tab.saturating_sub(1)),
            "rb" => self.set_tab(self.tab + 1),
            "b" if matches!(self.list, List::Store(_)) => self.set_tab(self.tab),
            "b" => {
                self.screen = Screen::Cube;
                self.refresh_row(self.selected);
            }
            "a" => match &self.list {
                List::Content(_) if self.row == 0 => self.open_store(),
                List::Content(l) if self.tab == 0 => {
                    let e = l[self.row - 1].clone();
                    let r = content::set_enabled(&self.paths, &self.packs[self.selected], Kind::Mod, &e.file, !e.enabled);
                    self.say_result(r);
                    self.load_list();
                }
                List::Store(l) => {
                    if let Some(p) = l.get(self.row).cloned() {
                        if self.modpacks { self.install_modpack(p) } else { self.install(p) }
                    }
                }
                List::Worlds(l) => {
                    if let Some(w) = l.get(self.row).cloned() {
                        self.play(Some(w));
                    }
                }
                _ => {}
            },
            "x" => self.remove(),
            "y" if matches!(self.list, List::Store(_)) => {
                self.query.clear();
                self.type_text();
            }
            _ => {}
        }
    }

    fn remove(&mut self) {
        let List::Content(l) = &self.list else { return };
        let Some(e) = self.row.checked_sub(1).and_then(|i| l.get(i)).cloned() else { return };
        let pack = &self.packs[self.selected];
        let needed = content::needed_by(&self.paths, pack, &e.file);
        if !needed.is_empty() && self.confirm.as_ref() != Some(&e.file) {
            self.confirm = Some(e.file);
            return self.say(&format!("{} {} this. Press X again to remove it anyway", needed.join(" and "), if needed.len() == 1 { "needs" } else { "need" }));
        }
        self.confirm = None;
        match content::remove(&self.paths, pack, KINDS[self.tab], &e.file) {
            Ok(()) => self.say(&format!("Removed {}", e.name)),
            Err(e) => self.say(&plain(&e)),
        }
        self.load_list();
    }

    fn open_store(&mut self) {
        let query = self.query.trim().to_string();
        let q = query.clone();
        let target = if self.modpacks { None } else { self.pack().cloned().zip(KINDS.get(self.tab).copied()) };
        self.run("Searching", move |dl, _| match target {
            Some((pack, kind)) => modrinth::search(dl, &pack, kind, &q, 50),
            None => modrinth::search_modpacks(dl, &q, 50),
        }, move |a, r| match r {
            Ok(l) => {
                if l.is_empty() {
                    a.say(&if query.is_empty() { "Nothing here for this version yet".to_string() } else { format!("Nothing found for \"{query}\"") });
                }
                a.row = 0;
                a.list = List::Store(l);
                a.load_icons();
            }
            Err(e) => a.say(&plain(&e)),
        });
    }

    fn install_modpack(&mut self, p: Project) {
        let paths = self.paths.clone();
        self.run(&format!("Getting {}", p.title), move |dl, _| mrpack::install(dl, &paths, &p.id), |a, r| match r {
            Ok(pack) => {
                a.modpacks = false;
                a.say(&format!("{} is ready", pack.name));
                a.add_pack(pack);
            }
            Err(e) => a.say(&plain(&e)),
        });
    }

    fn add_pack(&mut self, pack: Pack) {
        self.packs.push(pack);
        self.selected = self.packs.len() - 1;
        self.screen = Screen::Home;
        self.draw_islands();
    }

    fn install(&mut self, p: Project) {
        if self.installed(&p.id) {
            return self.say(&format!("{} is already in this pack", p.title));
        }
        let (pack, kind, paths) = (self.packs[self.selected].clone(), KINDS[self.tab], self.paths.clone());
        let title = p.title.clone();
        self.run(&format!("Installing {}", p.title), move |dl, _| modrinth::install(dl, &paths, &pack, kind, &p.id), move |a, r| match r {
            Ok(names) => {
                let others: Vec<_> = names.into_iter().filter(|n| *n != title).collect();
                a.say(&match others.is_empty() {
                    true => format!("Added {title}"),
                    false => format!("Added {title}, plus {} which it needs", others.join(" and ")),
                });
            }
            Err(e) => a.say(&plain(&e)),
        });
    }

    // ---- New packs

    fn open_create(&mut self) {
        self.screen = Screen::Create;
        self.row = 0;
        self.typing = false;
        self.new.name = format!("Pack {}", self.packs.len() + 1);
        self.new.fabric = true;
        self.new.version = 0;
        if self.new.versions.is_empty() {
            background(|| Manifest::fetch(&Downloader::new(|_| {})), |a, r| {
                match r {
                    Ok(m) => a.new.versions = m.versions.into_iter().filter(|v| v.kind == "release").map(|v| v.id).collect(),
                    Err(e) => a.say(&format!("Couldn't get the list of versions: {}", plain(&e))),
                }
                a.show();
            });
        }
    }

    fn act_create(&mut self, a: &str) {
        if self.typing {
            self.typing = !matches!(a, "a" | "b");
            return;
        }
        let last = self.new.versions.len().saturating_sub(1);
        match (a, self.row) {
            ("up", _) => self.row = self.row.saturating_sub(1),
            ("down", _) => self.row = (self.row + 1).min(3),
            ("b", _) => self.screen = Screen::Home,
            ("a", 0) => {
                self.new.name.clear();
                self.type_text();
            }
            // Newest first, so right goes to older versions.
            ("right" | "a", 1) => self.new.version = (self.new.version + 1).min(last),
            ("left", 1) => self.new.version = self.new.version.saturating_sub(1),
            ("left" | "right" | "a", 2) => self.new.fabric = !self.new.fabric,
            ("a", 3) => self.create(),
            _ => {}
        }
    }

    fn create(&mut self) {
        let Some(mc) = self.new.versions.get(self.new.version).cloned() else {
            return self.say("Still loading the list of versions");
        };
        if self.new.name.trim().is_empty() {
            return self.say("Give your pack a name first");
        }
        let (name, fab, paths) = (self.new.name.clone(), self.new.fabric, self.paths.clone());
        self.run(&format!("Creating {name}"), move |dl, step| {
            let loader = if fab { Loader::Fabric { version: fabric::latest(dl, &mc)? } } else { Loader::Vanilla };
            let pack = Pack::create(&paths, &name, &mc, loader)?;
            // A pack without it still works, so this isn't worth failing over.
            step("Adding controller support");
            let pad = if fab { modrinth::install(dl, &paths, &pack, Kind::Mod, "controlify").err() } else { None };
            Ok((pack, pad))
        }, |a, r| match r {
            Ok((pack, pad)) => {
                a.say(&match pad {
                    Some(e) => format!("{} is ready, but without controller support: {}", pack.name, plain(&e)),
                    None => format!("{} is ready", pack.name),
                });
                a.add_pack(pack);
            }
            Err(e) => a.say(&plain(&e)),
        });
    }

    // ---- Work that takes a while

    /// Shows progress while `work` runs. B cancels it.
    fn run<T: Send + 'static>(
        &mut self,
        title: &str,
        work: impl FnOnce(&Downloader, &dyn Fn(&str)) -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut App, Result<T>) + Send + 'static,
    ) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.busy = true;
        ui.set_busy(title.into());
        ui.set_busy_detail("".into());
        ui.set_busy_part(-1.0);
        ui.set_busy_stoppable(true);
        let dl = Arc::new(Downloader::new(progress(self.ui.clone())));
        self.job = Some(dl.clone());
        let w = self.ui.clone();
        background(
            move || {
                let step = |s: &str| {
                    let s = SharedString::from(s);
                    let _ = w.upgrade_in_event_loop(move |ui| {
                        ui.set_busy_detail(s);
                        ui.set_busy_part(-1.0);
                    });
                };
                let r = work(&dl, &step);
                (r, dl.cancel.load(Ordering::Relaxed))
            },
            move |a, (r, cancelled)| {
                a.busy = false;
                a.job = None;
                if let Some(ui) = a.ui.upgrade() {
                    ui.set_busy("".into());
                }
                match r {
                    Err(_) if cancelled => a.say("Cancelled"),
                    r => done(a, r),
                }
                a.show();
            },
        );
    }

    fn played(&mut self, pack: Pack, problem: Option<String>) {
        if let Some(i) = self.packs.iter().position(|p| p.id == pack.id) {
            self.packs[i] = pack;
            self.refresh_row(i);
        }
        if let Some(p) = problem {
            self.say(&p);
        }
    }

    fn play_with_prism(&mut self, prism: Prism, pack: Pack, world: Option<String>) {
        let (paths, w) = (self.paths.clone(), self.ui.clone());
        self.run(&format!("Starting {}", pack.name), move |dl, step| {
            if prism::running(&paths, &pack).is_some() {
                bail!("{} is already open", pack.name);
            }
            step("Prism is getting the game ready. The first time takes longer");
            let mut child = prism.play(&paths, &pack, world.as_deref())?;
            let mut closed = None;
            let game = loop {
                if let Some(pid) = prism::running(&paths, &pack) {
                    break pid;
                }
                if dl.cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("cancelled");
                }
                if closed.is_none() && child.try_wait()?.is_some() {
                    closed = Some(Instant::now());
                }
                // It closes at once when handing over to a Prism that's already open, so give that one
                // time. If there's no Prism left at all, nothing more is coming.
                if let Some(t) = closed {
                    if t.elapsed() > Duration::from_secs(2) && !prism::is_open() {
                        bail!("Prism closed without starting the game");
                    }
                    if t.elapsed() > Duration::from_secs(180) {
                        bail!("Prism didn't start the game. Open it from Account to see why");
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            };
            PLAYING.store(true, Ordering::Relaxed);
            let title = SharedString::from(format!("{} is running", pack.name));
            let _ = w.upgrade_in_event_loop(move |ui| {
                ui.set_busy(title);
                ui.set_busy_detail("".into());
                ui.set_busy_stoppable(false);
            });
            let started = Instant::now();
            while prism::running(&paths, &pack) == Some(game) {
                std::thread::sleep(Duration::from_millis(500));
            }
            PLAYING.store(false, Ordering::Relaxed);
            std::thread::spawn(move || child.wait());
            let mut played = Pack::load(&paths, &pack.id)?;
            played.last_played = Some(now());
            played.save(&paths)?;
            let problem = (started.elapsed().as_secs() < 20).then(|| "Minecraft closed while starting. Open Prism from Account to see its log".to_string());
            Ok((played, problem))
        }, |a, r| match r {
            Ok((pack, problem)) => a.played(pack, problem),
            Err(e) => a.say(&plain(&e)),
        });
    }

    fn play(&mut self, world: Option<String>) {
        let Some(pack) = self.pack().cloned() else { return };
        // Minecraft's rules: check that someone owns the game before letting them play.
        // Only copies without an app ID, which can't sign anyone in, fall back to the demo.
        if self.account.is_none() && auth::client_id().is_some() {
            self.then_play = world.is_none();
            return self.open_account();
        }
        if let (true, Some(prism)) = (self.via_prism(), self.prism.clone()) {
            return self.play_with_prism(prism, pack, world);
        }
        let account = self.account.clone();
        let paths = self.paths.clone();
        let w = self.ui.clone();
        let name = pack.name.clone();
        self.run(&format!("Starting {}", pack.name), move |dl, step| {
            step("Checking files");
            let inst = install::install(dl, &paths, &pack)?;
            if dl.cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let (player, account) = match account {
                None => (launch::Player::Demo, None),
                Some(a) => {
                    step("Checking your account");
                    let a = freshen(&paths, a)?;
                    (launch::Player::Account(a.clone()), Some(a))
                }
            };
            step(if account.is_some() { "" } else { "This is Minecraft's demo, because nobody is signed in" });
            let mut game = launch::launch(&paths, &pack, &inst, &player, world.as_deref())?;
            PLAYING.store(true, Ordering::Relaxed);
            let title = SharedString::from(format!("{name} is running"));
            let _ = w.upgrade_in_event_loop(move |ui| {
                ui.set_busy(title);
                ui.set_busy_stoppable(false);
            });
            let started = Instant::now();
            let status = game.child.wait();
            PLAYING.store(false, Ordering::Relaxed);
            let mut played = Pack::load(&paths, &pack.id)?;
            played.last_played = Some(now());
            played.save(&paths)?;
            if !status.context("lost track of the game")?.success() {
                let when = if started.elapsed().as_secs() < 60 { "while starting" } else { "unexpectedly" };
                return Ok((played, account, Some(format!("Minecraft closed {when}. The log is in {}", game.log.display()))));
            }
            Ok((played, account, None))
        }, |a, r| match r {
            Ok((pack, account, problem)) => {
                a.account = account.or(a.account.take());
                a.played(pack, problem);
            }
            Err(e) if e.is::<Expired>() => {
                let _ = Account::forget(&a.paths);
                a.account = None;
                a.open_account();
                a.say(&capital(&plain(&e)));
            }
            Err(e) => a.say(&plain(&e)),
        });
    }
}

thread_local!(static LARGE: RefCell<Vec<slint::Image>> = const { RefCell::new(Vec::new()) });

/// Big Picture's Game Mode, where Steam provides the keyboard and browser.
fn in_game_mode() -> bool {
    std::env::var_os("SteamGamepadUI").is_some()
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    let end = if s.ends_with(['.', '!', '?']) { "" } else { "." };
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str() + end)
}

fn downloads(n: u64) -> String {
    match n {
        0..=999 => format!("{n}"),
        1000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// Renews a game token that's about to run out. Without internet the old one is still fine for
/// playing alone, since this player has already shown they own the game.
fn freshen(paths: &Paths, a: Account) -> Result<Account> {
    let Some(id) = auth::client_id().filter(|_| !a.is_fresh()) else { return Ok(a) };
    match SignIn::new(&id).renew(&a) {
        Ok(new) => {
            new.save(paths)?;
            Ok(new)
        }
        Err(e) if e.is::<Expired>() => Err(e),
        Err(_) => Ok(a),
    }
}

/// Passes download progress to the screen, at most 20 times a second.
fn progress(ui: Weak<Main>) -> impl Fn(&Progress) + Send + Sync {
    let last = Mutex::new(Instant::now() - Duration::from_secs(1));
    move |p| {
        let mut l = last.lock().unwrap();
        if l.elapsed() < Duration::from_millis(50) && p.files_done < p.files_total {
            return;
        }
        *l = Instant::now();
        let part = if p.bytes_total > 0 { p.bytes_done as f32 / p.bytes_total as f32 } else { p.files_done as f32 / p.files_total as f32 };
        let text = SharedString::from(format!("{}: {:.0} of {:.0} MB", p.label, p.bytes_done as f64 / 1e6, p.bytes_total as f64 / 1e6));
        let _ = ui.upgrade_in_event_loop(move |ui| {
            ui.set_busy_part(part.min(1.0));
            ui.set_busy_detail(text);
        });
    }
}
