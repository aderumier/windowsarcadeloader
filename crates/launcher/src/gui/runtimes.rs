//! The runtimes window (Windows): the DLLs of the games' winetricks verbs that Windows lacks
//! (`win/runtimes.rs`), downloaded from Microsoft into the loader's `runtimes` folder when the
//! GUI starts and the user accepts, as the Linux GUI sets up its Wine prefixes: one progress bar
//! per verb and architecture. A game started before the end (or after a refusal) fetches what
//! it needs itself.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;

use crate::config::Profile;
use crate::wine::runtimes::{self, ARCHES, Runtimes};

#[derive(Clone, Copy, PartialEq)]
enum State {
    Pending,
    Running,
    Done,
    Failed,
}

enum Msg {
    Start(usize),
    Done(usize, Result<(), String>),
    Finished,
}

pub struct RuntimesWindow {
    pub open: bool,
    dir: PathBuf,
    /// (verb, arch) missing at start, and their state.
    items: Vec<(String, &'static str, State)>,
    errors: Vec<String>,
    rx: Option<Receiver<Msg>>,
    /// Missing runtimes listed, the download not accepted yet (or refused: "Not now").
    asking: bool,
}

impl RuntimesWindow {
    /// The verbs of every profile whose DLLs the folder lacks: opened, asking whether to download them.
    pub fn new(dir: PathBuf, profiles: &[&Profile]) -> RuntimesWindow {
        // XInput 1.1-1.3: many games import it (Wine has it built in), listed in no profile
        // and LAV Filters, the DirectShow videos of every game
        let always = ["xinput".to_string(), "xact".to_string(), runtimes::LAVFILTERS.to_string()];
        // (the Linux loader's games: no Wine, no runtime)
        let verbs: BTreeSet<&String> = profiles
            .iter()
            .filter(|p| p.system != crate::linuxloader::SYSTEM)
            .flat_map(|p| p.prefix_tricks.iter().chain(&p.tricks))
            .chain(always.iter())
            .filter(|v| runtimes::local(v))
            .collect();
        let installed = Runtimes::new(dir.clone());
        let items: Vec<(String, &'static str, State)> = verbs
            .iter()
            .flat_map(|v| ARCHES.iter().map(move |a| ((*v).clone(), *a)))
            .filter(|(v, a)| !installed.done(v, a))
            .map(|(v, a)| (v, a, State::Pending))
            .collect();
        RuntimesWindow { open: !items.is_empty(), asking: !items.is_empty(), dir, items, errors: Vec::new(), rx: None }
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let dir = self.dir.clone();
        let work: Vec<(String, &'static str)> = self.items.iter().map(|(v, a, _)| (v.clone(), *a)).collect();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let runtimes = Runtimes::new(dir);
            for (i, (verb, arch)) in work.iter().enumerate() {
                let _ = tx.send(Msg::Start(i));
                wake.request_repaint();
                // a game started meanwhile may have fetched it
                let result = if runtimes.done(verb, arch) { Ok(()) } else { runtimes.install(verb, arch).map_err(|e| format!("{e:#}")) };
                let _ = tx.send(Msg::Done(i, result));
                wake.request_repaint();
            }
            let _ = tx.send(Msg::Finished);
            wake.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        let mut finished = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Start(i) => self.items[i].2 = State::Running,
                Msg::Done(i, Ok(())) => self.items[i].2 = State::Done,
                Msg::Done(i, Err(e)) => {
                    self.items[i].2 = State::Failed;
                    self.errors.push(format!("{} ({}): {e}", self.items[i].0, self.items[i].1));
                }
                Msg::Finished => finished = true,
            }
        }
        if finished {
            self.rx = None;
            // all done: nothing left to look at
            if self.errors.is_empty() {
                self.open = false;
            }
        }
    }

    pub fn window(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        let mut close = false;
        egui::Window::new("Game runtimes").open(&mut open).default_width(460.0).show(ctx, |ui| {
            ui.label(format!(
                "DLLs the games use that Windows lacks (DirectX D3DX, Visual C++ 2010-2013, LAV Filters for videos...), downloaded from \
                 Microsoft into {} (nothing is installed in Windows).",
                self.dir.display()
            ));
            if self.items.is_empty() {
                ui.label("All the games' runtimes are there.");
                return;
            }
            if self.asking {
                ui.label(format!("{} runtimes are missing:", self.items.len()));
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for (verb, arch, _) in &self.items {
                        ui.label(format!("{verb} ({arch})"));
                    }
                });
                ui.label("Download them now? Otherwise a game downloads the ones it needs when it starts.");
                ui.horizontal(|ui| {
                    if ui.button("Download").clicked() {
                        self.asking = false;
                        self.start(ctx);
                    }
                    if ui.button("Not now").clicked() {
                        close = true;
                    }
                });
                return;
            }
            let done = self.items.iter().filter(|i| matches!(i.2, State::Done | State::Failed)).count();
            ui.add(egui::ProgressBar::new(done as f32 / self.items.len() as f32).show_percentage());
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                egui::Grid::new("runtimes").num_columns(2).show(ui, |ui| {
                    for (verb, arch, state) in &self.items {
                        ui.label(format!("{verb} ({arch})"));
                        ui.add(match state {
                            State::Done => egui::ProgressBar::new(1.0).text("done"),
                            State::Running => egui::ProgressBar::new(0.5).animate(true).text("downloading…"),
                            State::Pending => egui::ProgressBar::new(0.0).text("waiting"),
                            State::Failed => egui::ProgressBar::new(0.0).text("failed"),
                        });
                        ui.end_row();
                    }
                });
            });
            for e in &self.errors {
                ui.colored_label(egui::Color32::LIGHT_RED, e);
            }
            if !self.busy() && !self.errors.is_empty() && ui.button("Retry").clicked() {
                self.errors.clear();
                self.items.retain(|i| i.2 == State::Failed);
                for i in &mut self.items {
                    i.2 = State::Pending;
                }
                self.start(ctx);
            }
        });
        self.open = open && !close;
    }
}
