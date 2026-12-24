//! A running game's session: the virtual sticks sent to the game, its outputs played back, its
//! exit, relaunch and crash handled, until it ends. Shared by the Wine launch (`run`) and the
//! Linux loader's (`linuxloader::run`): only how the game's processes are stopped, killed and
//! started again differs (a [`Host`]).

use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use wal_protocol::InputFrame;

use crate::{RunOptions, focus, input, main_thread_dead, net_outputs, script, server, split, touch};

/// How the game's processes are ended and started again.
pub struct Host<'a> {
    /// The exit asked: end the game (Wine: `wineserver -k`). Also called after the game ended,
    /// for its leftovers.
    pub stop: Box<dyn Fn(&Child) + 'a>,
    /// Its processes killed (its process group, Windows: its job).
    pub kill: Box<dyn Fn(&Child) + 'a>,
    /// A new game process (Windows: into the launcher's job).
    pub adopt: Box<dyn Fn(&Child) + 'a>,
    /// The game started again at its request ([`wal_protocol::Message::Relaunch`]) with these
    /// words; `None`: the request is not followed (the game's end is its end).
    pub relaunch: Option<Box<dyn Fn(&str) -> Result<Child> + 'a>>,
    /// The payload told before the game is ended ([`wal_protocol::Message::Quit`], answered
    /// within [`QUIT_WAIT`]): its DirectPlay sessions closed.
    pub quit_first: bool,
}

/// How long the payload's answer to [`wal_protocol::Message::Quit`] is waited for.
const QUIT_WAIT: Duration = Duration::from_millis(2500);

/// What the session drives the game with.
pub struct Session<'a, 'p> {
    pub opts: &'a RunOptions,
    pub server: &'a server::Server,
    pub hub: &'a mut input::Hub<'p>,
    pub net_outputs: Option<&'a net_outputs::NetOutputs>,
    pub script: Option<&'a script::Script>,
    pub stop: &'a AtomicBool,
    /// The players' touch surface (`input.touch`).
    pub touch: bool,
}

/// Runs the session of the started `child` until the game ends, its leftovers killed.
pub fn drive(s: Session, host: &Host, mut child: Child) -> Result<ExitStatus> {
    let Session { opts, server, hub, net_outputs, script, stop, touch } = s;
    (host.adopt)(&child);
    // its window to the front (a frontend keeping the focus hid it)
    let new_focus = |child: &Child| if opts.headless || opts.instance.is_some() { None } else { focus::Focus::new(child.id()) };
    let mut focus = new_focus(&child);

    let mut last = InputFrame::default();
    let mut last_sent = Instant::now();
    // the touch surface's fingers (`input.touch`)
    let touches = (touch && !opts.no_input).then(touch::start);
    let mut last_touches: Vec<(u16, u16)> = Vec::new();
    let mut killing = false;
    // when the exit was asked, until the game's process group is killed itself
    let mut kill_asked: Option<Instant> = None;
    // the payload told first, its answer waited for (`Host::quit_first`)
    let mut quit_asked: Option<Instant> = None;
    let mut last_check = Instant::now();
    let status = loop {
        hub.poll(Duration::from_millis(4));
        if let Some(f) = &mut focus {
            f.poll();
        }
        let mut frame = if opts.no_input { InputFrame::default() } else { hub.frame() };
        if opts.no_input {
            hub.exit_requested = false;
        }
        if let Some(script) = script {
            for (p, stick) in frame.players.iter_mut().enumerate() {
                script.apply(p, stick);
            }
        }
        // split screen: this instance's player
        let frame = split::player_frame(hub.profile(), frame, opts.instance);
        // force feedback outputs of the game, to the players' devices
        for o in server.outputs() {
            if let Some(n) = net_outputs {
                n.output(&o);
            }
            let o = split::player_output(hub.profile(), o, opts.instance);
            hub.output(o);
        }
        for (name, value) in server.named_outputs() {
            if let Some(n) = net_outputs {
                n.set(&name, value);
            }
        }
        // on change, plus a periodic refresh
        if frame != last || last_sent.elapsed() > Duration::from_millis(100) {
            server.broadcast(&frame);
            last = frame;
            last_sent = Instant::now();
            if touches.is_some() {
                server.broadcast_touch(&last_touches);
            }
        }
        if let Some(t) = &touches {
            let points = t.get();
            if points != last_touches {
                server.broadcast_touch(&points);
                last_touches = points;
            }
        }
        if (hub.exit_requested || stop.load(Ordering::SeqCst)) && !killing {
            eprintln!("launcher: stopping the game");
            killing = true;
            if let Some(n) = net_outputs {
                n.stopping();
            }
            if host.quit_first && server.ask_quit() {
                quit_asked = Some(Instant::now());
            } else {
                kill_asked = Some(Instant::now());
                (host.stop)(&child);
            }
        }
        if let Some(t) = quit_asked
            && (server.quit_done() || t.elapsed() > QUIT_WAIT)
        {
            if !server.quit_done() {
                eprintln!("launcher: the payload did not answer the quit in time");
            }
            quit_asked = None;
            kill_asked = Some(Instant::now());
            (host.stop)(&child);
        }
        // the game still there 5 s later (Wine: `wineserver -k` found another server, the
        // prefix extracted again while the game ran: the server folder is named after the
        // prefix directory's inode, the game's server stayed in the old one)
        if kill_asked.is_some_and(|t| t.elapsed() > Duration::from_secs(5)) {
            eprintln!("launcher: the game still runs 5 s after it was stopped: its processes killed");
            kill_asked = None;
            (host.kill)(&child);
        }
        if let Some(status) = child.try_wait()? {
            // a game ending to be started again with other arguments (The Swarm: each stage
            // is a run of the game)
            if let Some(relaunch) = host.relaunch.as_ref().filter(|_| !killing)
                && let Some(args) = server.take_relaunch()
            {
                eprintln!("launcher: game exited ({status}), started again: {args}");
                (host.kill)(&child);
                child = relaunch(&args).context("starting the game")?;
                (host.adopt)(&child);
                focus = new_focus(&child);
                continue;
            }
            break status;
        }
        // a crash (e.g. a stack overflow under WoW64) can end the game's main thread only:
        // the process stays a zombie leader with live threads, never reaped
        if !killing && last_check.elapsed() > Duration::from_millis(500) {
            last_check = Instant::now();
            if main_thread_dead(child.id()) && server.relaunch_pending() {
                // the game ending to start the next program (a Unity game's main thread ends
                // first: Goonya Fighter's test menu): its leftover threads killed, the relaunch
                // follows
                eprintln!("launcher: the game's main thread is gone (relaunch asked): ending it");
                (host.kill)(&child);
            } else if main_thread_dead(child.id()) {
                eprintln!("launcher: the game's main thread is gone (crash): stopping the game");
                killing = true;
                (host.stop)(&child);
                (host.kill)(&child);
            }
        }
    };
    eprintln!("launcher: game exited ({status})");
    if let Some(n) = net_outputs {
        n.stop();
    }
    // leftover processes of the game (helpers, services)
    (host.stop)(&child);
    (host.kill)(&child);
    Ok(status)
}
