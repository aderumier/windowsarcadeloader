//! TCP server the game payload connects to (127.0.0.1 only).

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use wal_protocol::{InputFrame, Message, Output, VERSION};

pub struct Server {
    clients: Arc<Mutex<Vec<TcpStream>>>,
    last: Arc<Mutex<InputFrame>>,
    outputs: Receiver<Output>,
    named: Receiver<(String, i32)>,
    relaunch: Arc<Mutex<Option<String>>>,
    /// The payload answered [`Message::Quit`].
    quit_done: Arc<AtomicBool>,
}

impl Server {
    pub fn start(port: u16) -> Result<Server> {
        let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("binding 127.0.0.1:{port}"))?;
        let clients: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let last: Arc<Mutex<InputFrame>> = Arc::default();
        let (c, l) = (clients.clone(), last.clone());
        let (tx, outputs) = channel();
        let (named_tx, named) = channel();
        let relaunch: Arc<Mutex<Option<String>>> = Arc::default();
        let r = relaunch.clone();
        let quit_done: Arc<AtomicBool> = Arc::default();
        let q = quit_done.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_nodelay(true);
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let hello = Message::Hello { version: VERSION, name: "wal-launcher".into() };
                let frame = Message::Input(*l.lock().unwrap());
                if writer.write_all(&[hello.encode(), frame.encode()].concat()).is_ok() {
                    c.lock().unwrap().push(writer);
                    let (tx, named_tx, r, q) = (tx.clone(), named_tx.clone(), r.clone(), q.clone());
                    std::thread::spawn(move || read_client(stream, tx, named_tx, r, q));
                }
            }
        });
        Ok(Server { clients, last, outputs, named, relaunch, quit_done })
    }

    /// Tells the payload the game is about to be ended ([`Message::Quit`]); false when no
    /// payload is connected (nothing to wait for).
    pub fn ask_quit(&self) -> bool {
        let bytes = Message::Quit.encode();
        let mut clients = self.clients.lock().unwrap();
        clients.retain_mut(|c| c.write_all(&bytes).is_ok());
        !clients.is_empty()
    }

    /// The payload answered [`Server::ask_quit`]: the game can be ended.
    pub fn quit_done(&self) -> bool {
        self.quit_done.load(Ordering::Relaxed)
    }

    pub fn broadcast(&self, frame: &InputFrame) {
        *self.last.lock().unwrap() = *frame;
        let bytes = Message::Input(*frame).encode();
        self.clients.lock().unwrap().retain_mut(|c| c.write_all(&bytes).is_ok());
    }

    /// The touch points to the game (`input.touch`).
    pub fn broadcast_touch(&self, points: &[(u16, u16)]) {
        let bytes = Message::Touch(points.to_vec()).encode();
        self.clients.lock().unwrap().retain_mut(|c| c.write_all(&bytes).is_ok());
    }

    /// Outputs received from the game since the last call.
    pub fn outputs(&self) -> Vec<Output> {
        self.outputs.try_iter().collect()
    }

    /// Named outputs (MAME's names) received from the game since the last call.
    pub fn named_outputs(&self) -> Vec<(String, i32)> {
        self.named.try_iter().collect()
    }

    /// The game's latest relaunch request (arguments added to the profile's), cleared.
    pub fn take_relaunch(&self) -> Option<String> {
        self.relaunch.lock().unwrap().take()
    }

    /// A relaunch is asked: the game ending is not a crash.
    pub fn relaunch_pending(&self) -> bool {
        self.relaunch.lock().unwrap().is_some()
    }
}

fn read_client(mut stream: TcpStream, outputs: Sender<Output>, named: Sender<(String, i32)>, relaunch: Arc<Mutex<Option<String>>>, quit_done: Arc<AtomicBool>) {
    while let Ok(msg) = Message::read_from(&mut stream) {
        match msg {
            Message::Hello { version, name } => eprintln!("server: payload '{name}' connected (protocol v{version})"),
            Message::Output(o) => {
                let _ = outputs.send(o);
            }
            Message::Relaunch { args } => {
                eprintln!("server: relaunch requested: {args}");
                *relaunch.lock().unwrap() = Some(args);
            }
            Message::Named { name, value } => {
                let _ = named.send((name, value));
            }
            Message::Quit => quit_done.store(true, Ordering::Relaxed),
            Message::Input(_) | Message::Touch(_) => {}
        }
    }
    eprintln!("server: payload disconnected");
}
