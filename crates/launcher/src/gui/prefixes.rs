//! The Wine prefixes window: the prefixes the games run in that have their own verbs (the shared
//! `wine-prefix/full`, `dotnet11`, `dotnet48`), set up from the frontend. Opened at start when
//! one is missing. Each one is unpacked from its archive (`<prefix>.tar.gz`, when the machine
//! has it) or fully installed: a new prefix and every verb of its `prefix_tricks`, downloaded
//! from the publishers (`wine/tricks.rs`), one progress bar per verb.
//!
//! A full install is built aside (`<prefix>.install`) and renamed at the end: an interrupted
//! install leaves no prefix that looks ready (the archive's unpack does the same, `.unpack`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use anyhow::{Context, Result};
use eframe::egui;

use crate::config::{Layers, Profile};
use crate::wine::{Progress, Wine, runner};

/// A prefix with its own verbs.
struct Entry {
    /// The prefix's directory name (`full`, `dotnet11`...).
    name: String,
    prefix: PathBuf,
    /// `<prefix>.tar.gz`, when there.
    archive: Option<PathBuf>,
    tricks: Vec<String>,
    /// A game of the prefix: its profile is the one set up.
    game: String,
    games: usize,
    error: Option<String>,
}

impl Entry {
    fn ready(&self) -> bool {
        self.prefix.join("system.reg").is_file()
    }

    /// Not set up and no archive: its games cannot start (an archive is unpacked by the game's
    /// first start, `Wine::prepare_prefix`).
    fn missing(&self) -> bool {
        !self.ready() && self.archive.is_none()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Unpack,
    Install,
}

#[derive(Clone, Copy, PartialEq)]
enum VerbState {
    Pending,
    Running,
    Done,
}

enum Msg {
    Progress(Progress),
    Done(Result<(), String>),
}

/// The setup running: its prefix, what it does, and how far.
struct Job {
    entry: usize,
    mode: Mode,
    rx: Receiver<Msg>,
    unpack: f32,
    /// The missing runner's install, before the prefix's setup.
    runner: Option<(&'static str, f32)>,
    verbs: Vec<(String, VerbState)>,
}

pub struct Prefixes {
    pub open: bool,
    root: PathBuf,
    entries: Vec<Entry>,
    job: Option<Job>,
    /// Setups waiting for the running one ("Set up all missing").
    queue: Vec<(usize, Mode)>,
}

impl Prefixes {
    /// The prefixes of the games' profiles that have their own verbs (and no other prefix's
    /// archive), opened when one is missing (neither set up nor archived: an archive alone is
    /// unpacked at its games' first start); none for the Linux loader's games.
    pub fn new(root: &Path, profiles: &[(String, &Profile)]) -> Prefixes {
        let mut found: BTreeMap<PathBuf, Entry> = BTreeMap::new();
        for (id, p) in profiles {
            // (a Linux loader game: no prefix)
            if p.prefix_tricks.is_empty() || !p.prefix_archive.as_os_str().is_empty() || p.system == crate::linuxloader::SYSTEM {
                continue;
            }
            let prefix = p.path(&p.prefix);
            let entry = found.entry(prefix.clone()).or_insert_with(|| {
                let name = prefix.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let archive = prefix.with_file_name(format!("{name}.tar.gz"));
                Entry {
                    name,
                    archive: archive.is_file().then_some(archive),
                    prefix,
                    tricks: p.prefix_tricks.clone(),
                    game: id.clone(),
                    games: 0,
                    error: None,
                }
            });
            entry.games += 1;
        }
        let entries: Vec<Entry> = found.into_values().collect();
        let open = entries.iter().any(Entry::missing);
        Prefixes { open, root: root.to_path_buf(), entries, job: None, queue: Vec::new() }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Reads the running setup's progress, starts the next queued one.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(job) = &mut self.job {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            while let Ok(msg) = job.rx.try_recv() {
                if matches!(msg, Msg::Progress(Progress::Unpack(_) | Progress::Verb { .. })) {
                    job.runner = None;
                }
                match msg {
                    Msg::Progress(Progress::Runner { what, fraction }) => job.runner = Some((what, fraction)),
                    Msg::Progress(Progress::Unpack(f)) => job.unpack = f,
                    Msg::Progress(Progress::Verb { index, total, verb, done }) => {
                        if job.verbs.len() != total {
                            job.verbs = vec![(String::new(), VerbState::Pending); total];
                        }
                        job.verbs[index] = (verb, if done { VerbState::Done } else { VerbState::Running });
                    }
                    Msg::Done(result) => {
                        let entry = job.entry;
                        self.entries[entry].error = result.err();
                        if self.entries[entry].error.is_some() {
                            self.queue.clear();
                        }
                        self.job = None;
                        break;
                    }
                }
            }
        }
        if self.job.is_none() && !self.queue.is_empty() {
            let (entry, mode) = self.queue.remove(0);
            self.start(entry, mode, ctx);
        }
    }

    fn start(&mut self, entry: usize, mode: Mode, ctx: &egui::Context) {
        let e = &mut self.entries[entry];
        e.error = None;
        let (tx, rx) = channel();
        let (root, game, prefix, name) = (self.root.clone(), e.game.clone(), e.prefix.clone(), e.name.clone());
        let archive = e.archive.clone();
        let verbs = e.tricks.iter().map(|v| (v.clone(), VerbState::Pending)).collect();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let progress = tx.clone();
            let result = setup(&root, &game, &prefix, &name, archive.as_deref(), mode, progress).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Done(result));
            wake.request_repaint();
        });
        self.job = Some(Job { entry, mode, rx, unpack: 0.0, runner: None, verbs });
    }

    pub fn window(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        let mut start: Vec<(usize, Mode)> = Vec::new();
        egui::Window::new("🍷 Wine prefixes").open(&mut open).default_width(620.0).show(ctx, |ui| {
            ui.label("The games run in these Wine prefixes. A missing one is set up here: unpacked from its archive, or fully installed (Windows runtimes downloaded from Microsoft, NVIDIA... a few minutes). A missing Wine runner (GE-Proton, about 600 MB) is downloaded first.");
            ui.add_space(6.0);
            let busy = self.job.is_some() || !self.queue.is_empty();
            egui::Grid::new("prefixes").num_columns(4).striped(true).spacing([12.0, 6.0]).show(ui, |ui| {
                for (i, e) in self.entries.iter().enumerate() {
                    ui.strong(&e.name).on_hover_text(e.prefix.display().to_string());
                    ui.label(format!("{} game{}, {} trick{}", e.games, plural(e.games), e.tricks.len(), plural(e.tricks.len()))).on_hover_text(e.tricks.join(", "));
                    let running = self.job.as_ref().is_some_and(|j| j.entry == i);
                    if running {
                        ui.label("⏳ setting up…");
                    } else if let Some(err) = &e.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, "❌ failed").on_hover_text(err);
                    } else if e.ready() {
                        ui.colored_label(egui::Color32::LIGHT_GREEN, "✔ ready");
                    } else if e.archive.is_some() {
                        ui.colored_label(egui::Color32::LIGHT_GREEN, "📦 archive")
                            .on_hover_text("unpacked at its games' first start (or now: Unpack archive)");
                    } else {
                        ui.colored_label(egui::Color32::YELLOW, "missing");
                    }
                    ui.horizontal(|ui| {
                        let ready = e.ready();
                        if let Some(archive) = &e.archive {
                            let size = fs::metadata(archive).map(|m| m.len() / 1_000_000).unwrap_or(0);
                            let b = ui.add_enabled(!busy && !ready, egui::Button::new("📦 Unpack archive"));
                            if b.on_hover_text(format!("{} ({size} MB)", archive.display())).clicked() {
                                start.push((i, Mode::Unpack));
                            }
                        }
                        let b = ui.add_enabled(!busy && !ready, egui::Button::new("⬇ Full install"));
                        if b.on_hover_text("a new prefix, every trick downloaded and installed").clicked() {
                            start.push((i, Mode::Install));
                        }
                    });
                    ui.end_row();
                }
            });
            let missing: Vec<usize> = (0..self.entries.len()).filter(|&i| !self.entries[i].ready()).collect();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy && !missing.is_empty(), egui::Button::new("Set up all missing")).on_hover_text("each from its archive when there, else fully installed").clicked() {
                    for &i in &missing {
                        start.push((i, if self.entries[i].archive.is_some() { Mode::Unpack } else { Mode::Install }));
                    }
                }
                if missing.is_empty() && !busy {
                    ui.label("All the prefixes are ready.");
                } else if !busy && !self.entries.iter().any(Entry::missing) {
                    ui.label("Every prefix is ready or archived: an archive is unpacked at its games' first start.");
                }
            });
            for e in self.entries.iter().filter(|e| e.error.is_some()) {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("{}: {}", e.name, e.error.as_deref().unwrap_or_default()));
            }
            if let Some(job) = &self.job {
                ui.separator();
                let name = &self.entries[job.entry].name;
                let done = job.verbs.iter().filter(|(_, s)| *s == VerbState::Done).count();
                let running = job.verbs.iter().any(|(_, s)| *s == VerbState::Running);
                if let Some((what, fraction)) = job.runner.filter(|(_, f)| *f < 1.0) {
                    ui.label(format!("{what}…"));
                    ui.add(egui::ProgressBar::new(fraction).show_percentage());
                } else if job.mode == Mode::Unpack {
                    ui.label(format!("Unpacking {name}"));
                    ui.add(egui::ProgressBar::new(job.unpack).show_percentage());
                    if running {
                        ui.label("the tricks added since the archive:");
                    } else if job.unpack >= 1.0 {
                        ui.label("⏳ updating the prefix for the runner…");
                    }
                } else {
                    if !running && done == 0 {
                        ui.label("⏳ creating the prefix…");
                    }
                    ui.label(format!("Installing {name}: {done} / {} tricks", job.verbs.len()));
                    ui.add(egui::ProgressBar::new(if job.verbs.is_empty() { 0.0 } else { done as f32 / job.verbs.len() as f32 }).show_percentage());
                }
                let shown: Vec<&(String, VerbState)> =
                    job.verbs.iter().filter(|(_, s)| job.mode == Mode::Install || *s == VerbState::Running).collect();
                if !shown.is_empty() {
                    egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                        egui::Grid::new("verbs").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                            for (verb, state) in shown {
                                ui.monospace(verb);
                                let bar = match state {
                                    VerbState::Done => egui::ProgressBar::new(1.0).text("done"),
                                    VerbState::Running => egui::ProgressBar::new(0.5).animate(true).text("installing…"),
                                    VerbState::Pending => egui::ProgressBar::new(0.0).text("waiting"),
                                };
                                ui.add(bar.desired_width(260.0));
                                ui.end_row();
                            }
                        });
                    });
                }
            }
        });
        // closing the window does not stop a setup: it goes on, the window back with the toolbar
        self.open = open;
        if !start.is_empty() {
            self.queue.extend(start);
            self.poll(ctx);
        }
    }
}

/// Sets up a prefix (in a thread): unpacked (`Wine::prepare_prefix` unpacks `<prefix>.tar.gz`),
/// or created aside with its verbs then renamed; then the verbs it lacks.
fn setup(
    root: &Path,
    game: &str,
    prefix: &Path,
    name: &str,
    archive: Option<&Path>,
    mode: Mode,
    tx: std::sync::mpsc::Sender<Msg>,
) -> Result<()> {
    let mut profile = Layers::load(game, root).and_then(|l| l.profile(root))?;
    let (progress, forward) = channel::<Progress>();
    let relay = std::thread::spawn(move || {
        for p in forward {
            if tx.send(Msg::Progress(p)).is_err() {
                break;
            }
        }
    });
    let build = prefix.with_file_name(format!("{name}.install"));
    if mode == Mode::Install {
        if build.exists() {
            fs::remove_dir_all(&build).with_context(|| format!("removing {}", build.display()))?;
        }
        // built aside, no archive unpacked there
        profile.prefix = build.clone();
        profile.prefix_archive = build.clone();
    }
    let result = (|| -> Result<()> {
        runner::ensure(&profile, false, &|p| {
            let _ = progress.send(p);
        })?;
        let mut wine = Wine::new(&profile, false)?;
        wine.progress = Some(progress);
        wine.prepare_prefix()?;
        wine.apply_tricks(&profile.prefix_tricks)?;
        wine.wineserver("-w")?;
        Ok(())
    })();
    let _ = relay.join();
    result?;
    if mode == Mode::Install {
        // the archive's version: the launcher would otherwise replace the prefix by the archive
        if let Some(archive) = archive {
            let version = archive.with_file_name(format!("{name}.version"));
            if let Ok(v) = fs::read_to_string(&version) {
                fs::write(build.join(".wal-prefix-version"), v.trim())?;
            }
        }
        if prefix.exists() {
            anyhow::bail!("{} appeared during the install", prefix.display());
        }
        fs::rename(&build, prefix).with_context(|| format!("moving {} to {}", build.display(), prefix.display()))?;
    }
    Ok(())
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
