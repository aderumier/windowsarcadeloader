//! Physical input devices: SDL3 gamepads/joysticks/wheels, evdev keyboards, lightguns and
//! mice (`guns.rs`).
//!
//! Every device is a [`DeviceState`] bound to a player; the hub merges them into the
//! virtual arcade sticks. A wheel calibrated in the GUI (`wheels.rs`) is read as a gamepad:
//! its raw axes and buttons become gamepad ones, the game's gamepad mapping drives it. Force feedback outputs of the game go back to the player's devices:
//! wheels through evdev (`ffb.rs`), gamepads as SDL rumble.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use sdl3::event::Event;
use sdl3::gamepad::Gamepad;
use sdl3::joystick::{HatState, Joystick, JoystickId};
use sdl3::{GamepadSubsystem, JoystickSubsystem};
use wal_protocol::{Axis, InputFrame, MAX_PLAYERS, Output, StickState, output};

use crate::config::Profile;
use crate::ffb;
use crate::guns::{self, PointerEvent};
use crate::mapping::{self, DeviceState, Mapping, RawKey, Source, Target};
use crate::pad_layout;
use crate::players;
use crate::wheels::{self, Calibration, Wheels};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum DevKey {
    Sdl(u32),
    Keyboard(usize),
    Pointer(usize),
}

enum Handle {
    Pad(Gamepad),
    Joy(#[allow(dead_code)] Joystick),
    /// A calibrated wheel: its raw events read as a gamepad's.
    Wheel(#[allow(dead_code)] Joystick, Calibration),
}

/// A gamepad's force feedback state (constant force, vibration), played as rumble.
#[derive(Default, Clone, Copy, PartialEq)]
struct Rumble {
    constant: i32,
    vibration: i32,
}

pub struct Hub<'a> {
    config: &'a Profile,
    gamepad_map: Mapping,
    /// The gamepad table before the button layout, and the machine's layouts (per controller).
    gamepad_table: crate::config::MapTable,
    layouts: pad_layout::Settings,
    /// Calibrated wheels' mapping: `input.wheel` over `input.gamepad`.
    wheel_map: Mapping,
    /// Wheel calibrations (`userprofiles/wheels.yaml`).
    calibrations: Wheels,
    exit_sources: Vec<Source>,
    /// evdev key codes quitting the game.
    exit_keys: Vec<u16>,
    devices: HashMap<DevKey, DeviceState>,
    handles: HashMap<u32, Handle>,
    wheels: HashMap<u32, ffb::Wheel>,
    rumbles: HashMap<u32, Rumble>,
    /// The SDL devices read as wheels (always P1, with the first gamepad).
    wheel_ids: HashSet<u32>,
    _sdl: sdl3::Sdl,
    gamepads: GamepadSubsystem,
    joysticks: JoystickSubsystem,
    pump: sdl3::EventPump,
    keys: Option<Receiver<(u16, i32)>>,
    pointers: Option<Receiver<PointerEvent>>,
    pub exit_requested: bool,
    pub border: Option<(wal_protocol::border::Border, [u32; 2])>,
    border_aim: HashMap<usize, ([i32; 2], bool, Option<Instant>)>,
    /// Keyboards' ramped stick axes per player (`input.keyboard_ramp_ms`), and when they moved.
    ramped: [[i16; Axis::COUNT]; MAX_PLAYERS],
    /// The gamepad pointer (`input.pad_pointer`).
    pointer: Option<PadPointer>,
    last_frame: Instant,
    /// Print device events (input test mode).
    pub verbose: bool,
}

impl<'a> Hub<'a> {
    /// The game's profile.
    pub fn profile(&self) -> &'a Profile {
        self.config
    }

    pub fn new(config: &'a Profile) -> Result<Self> {
        // the left stick on the d-pad's directions when it drives nothing else
        let mut gamepad = config.input.gamepad.clone();
        gamepad.extend(mapping::stick_dpad(&gamepad, |t| config.uses(t)));
        // the machine's button layout (modern, classic, custom) over the tables' reference one
        let layouts = if config.input.pad_layout {
            pad_layout::load(&config.root).unwrap_or_else(|e| {
                eprintln!("input: {e:#}");
                pad_layout::Settings::default()
            })
        } else {
            // the game's buttons are physical choices: the reference layout, as written
            eprintln!("input: gamepad button layout off for this game (input.pad_layout: false)");
            pad_layout::Settings::reference()
        };
        let gamepad_map = mapping::compile(&layouts.all.apply(&gamepad), mapping::parse_pad_source).context("input.gamepad")?;
        let gamepad_table = gamepad;
        let mut wheel = mapping::wheel_table(&config.input.gamepad, &config.input.wheel);
        wheel.extend(mapping::stick_dpad(&wheel, |t| config.uses(t)));
        let wheel_map = mapping::compile(&wheel, mapping::parse_pad_source).context("input.wheel")?;
        let exit_sources = config
            .input
            .exit_combo
            .iter()
            .map(|n| mapping::parse_pad_source(n).with_context(|| format!("exit_combo: unknown button '{n}'")))
            .collect::<Result<_>>()?;

        let exit_keys = config
            .input
            .exit_keys
            .iter()
            .map(|n| {
                crate::keys::code(&n.to_ascii_uppercase())
                    .ok_or_else(|| anyhow::anyhow!("exit_keys: unknown key '{n}'"))
            })
            .collect::<Result<Vec<_>>>()?;

        let calibrations = wheels::load(&config.root).unwrap_or_else(|e| {
            eprintln!("input: {e:#}");
            Wheels::new()
        });

        let mut devices = HashMap::new();
        // keyboards read for their mapping, and for the exit keys
        let keys = if config.input.keyboard_enabled || !exit_keys.is_empty() {
            let tables = if config.input.keyboard_enabled { config.input.keyboard.iter().collect() } else { Vec::new() };
            for (name, table) in tables {
                let player = name
                    .strip_prefix('p')
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| (1..=MAX_PLAYERS).contains(n))
                    .with_context(|| format!("input.keyboard.{name}: expected p1..p{MAX_PLAYERS}"))?;
                let m = mapping::compile(table, mapping::parse_key_source)
                    .with_context(|| format!("input.keyboard.{name}"))?;
                devices.insert(DevKey::Keyboard(player - 1), DeviceState::new(player - 1, m));
            }
            Some(start_keyboards().0)
        } else {
            None
        };

        let pointers = if config.input.guns_enabled {
            let m = mapping::compile(&config.input.gun, mapping::parse_gun_source).context("input.gun")?;
            let (tx, rx) = channel();
            let priority = players::load_pointers(&config.root).unwrap_or_else(|e| {
                eprintln!("input: {e:#}");
                players::Priority::new()
            });
            let found = guns::start(
                config.input.guns_mouse,
                config.input.guns_mice,
                config.input.mouse_screen,
                config.input.mouse_wrap,
                config.input.guns_grab,
                &priority,
                tx,
            );
            if found.is_empty() {
                eprintln!("input: no lightgun or mouse found");
            }
            for (i, p) in found.iter().enumerate() {
                let kind = if p.is_gun { "lightgun" } else { "mouse" };
                eprintln!("input: {kind} '{}' [{}] ({}) -> player {}", p.name, p.id, p.path.display(), p.player + 1);
                devices.insert(DevKey::Pointer(i), DeviceState::new(p.player, m.clone()));
            }
            Some(rx)
        } else {
            None
        };

        // gamepads/wheels are read in the background while the game window has the focus
        sdl3::hint::set("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
        // Logitech wheels (G29...) through the kernel's evdev driver, not SDL's own hidraw one:
        // the hidraw one read frozen axes and no buttons beside the kernel driver (hid-logitech,
        // new-lg4ff) and Steam, and force feedback is played through evdev (ffb.rs). The
        // environment variable still wins (a normal priority hint).
        sdl3::hint::set("SDL_JOYSTICK_HIDAPI_LG4FF", "0");
        let sdl = sdl3::init().map_err(|e| anyhow::anyhow!("SDL init: {e}"))?;
        let gamepads = sdl.gamepad().map_err(|e| anyhow::anyhow!("SDL gamepad: {e}"))?;
        let joysticks = sdl.joystick().map_err(|e| anyhow::anyhow!("SDL joystick: {e}"))?;
        let pump = sdl.event_pump().map_err(|e| anyhow::anyhow!("SDL events: {e}"))?;

        let pointer_axes = match config.input.pad_pointer.as_slice() {
            [] => None,
            [x, y] => {
                let axis = |name: &String| match mapping::parse_target(name) {
                    Some(Target::Axis { axis, invert: false }) => Ok(axis),
                    _ => Err(anyhow::anyhow!("input.pad_pointer: '{name}' is not an axis")),
                };
                Some([axis(x)?, axis(y)?])
            }
            _ => anyhow::bail!("input.pad_pointer: expected two axes ([rx, ry])"),
        };

        let mut hub = Hub {
            config,
            gamepad_map,
            gamepad_table,
            layouts,
            wheel_map,
            calibrations,
            exit_sources,
            exit_keys,
            devices,
            handles: HashMap::new(),
            wheels: HashMap::new(),
            rumbles: HashMap::new(),
            wheel_ids: HashSet::new(),
            _sdl: sdl,
            gamepads,
            joysticks,
            pump,
            keys,
            pointers,
            exit_requested: false,
            border: None,
            border_aim: HashMap::new(),
            ramped: [[0; Axis::COUNT]; MAX_PLAYERS],
            pointer: pointer_axes.map(|axes| PadPointer::new(axes, config.input.pad_pointer_ms)),
            last_frame: Instant::now(),
            verbose: false,
        };
        hub.add_connected();
        Ok(hub)
    }

    /// The devices connected at start, added in player order (`players.rs`); their
    /// added events then do nothing, a device plugged later gets its player the same way.
    fn add_connected(&mut self) {
        let ids = match self.joysticks.joysticks() {
            Ok(ids) => ids,
            Err(e) => return eprintln!("input: SDL joysticks: {e}"),
        };
        let priority = players::load(&self.config.root).unwrap_or_else(|e| {
            eprintln!("input: {e:#}");
            players::Priority::new()
        });
        let devices: Vec<_> = ids
            .iter()
            .map(|id| players::Device { key: *id, guid: players::sdl_guid(id.raw()), path: players::sdl_path(id.raw()) })
            .collect();
        for id in players::order(&devices, &priority, &players::frontend_order()) {
            self.add(id);
        }
    }

    /// Processes pending events, waiting at most `timeout`.
    pub fn poll(&mut self, timeout: Duration) {
        if let Some(ev) = self.pump.wait_event_timeout(timeout) {
            self.handle(ev);
            while let Some(ev) = self.pump.poll_event() {
                self.handle(ev);
            }
        }
        if let Some(rx) = &self.keys {
            let pending: Vec<_> = rx.try_iter().collect();
            for (code, value) in pending {
                if value == 1 && self.exit_keys.contains(&code) {
                    if !self.exit_requested {
                        eprintln!("input: exit key pressed");
                    }
                    self.exit_requested = true;
                }
                for (key, dev) in self.devices.iter_mut() {
                    if matches!(key, DevKey::Keyboard(_)) {
                        dev.raw.insert(RawKey::Key(code), value);
                    }
                }
            }
        }
        if let Some(rx) = &self.pointers {
            let pending: Vec<_> = rx.try_iter().collect();
            for (index, key, mut value) in pending {
                if let Some((border,screen)) = self.border {
                    let (position,offscreen,_)=self.border_aim.entry(index).or_insert(([0,0],false,None));
                    match key {
                        RawKey::GunAxis(axis @ 0..=1) => {
                            position[axis as usize]=value;
                            value=border.axis(value,axis as usize,screen);
                        }
                        RawKey::GunOffscreen => *offscreen=value!=0,
                        _ => {}
                    }
                }
                if let Some(dev) = self.devices.get_mut(&DevKey::Pointer(index)) {
                    dev.raw.insert(key, value);
                }
            }
            if let Some((border,screen))=self.border {
                for (index,(position,offscreen,since)) in &mut self.border_aim {
                    if border.contains(*position,screen) { *since=None; }
                    else { since.get_or_insert_with(Instant::now); }
                    // As the gun reader's debounce: one bad Sinden camera sample must not
                    // become an off-screen reload. Three 60 Hz samples outside the picture.
                    let outside=*offscreen || since.is_some_and(|t|t.elapsed()>=Duration::from_millis(50));
                    if let Some(dev)=self.devices.get_mut(&DevKey::Pointer(*index)) {
                        dev.raw.insert(RawKey::GunOffscreen,outside as i32);
                    }
                }
            }
        }
        // the launcher's centering spring (win/ffb.rs) follows the calibrated wheels
        #[cfg(windows)]
        for (id, wheel) in &mut self.wheels {
            let steering = RawKey::PadAxis(sdl3::gamepad::Axis::LeftX as i32);
            if let (Some(Handle::Wheel(..)), Some(dev)) = (self.handles.get(id), self.devices.get(&DevKey::Sdl(*id))) {
                if let Some(pos) = dev.raw.get(&steering) {
                    wheel.steer(*pos);
                }
            }
        }
    }

    /// The virtual sticks. Keyboards' axes (sticks, pedals) move to a held key's full
    /// deflection in `input.keyboard_ramp_ms` (0: at once), as an analog stick or pedal pushed
    /// progressively.
    pub fn frame(&mut self) -> InputFrame {
        let deadzone = self.config.input.deadzone;
        let ramp_ms = self.config.input.keyboard_ramp_ms;
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame).as_micros() as i64;
        self.last_frame = now;
        // each device's contribution, the keyboards of each player merged then ramped
        let mut sticks = Vec::new();
        let mut keyboards = [None::<StickState>; MAX_PLAYERS];
        for (key, dev) in &self.devices {
            let c = dev.contribution(deadzone);
            match (key, keyboards.get_mut(dev.player)) {
                (DevKey::Keyboard(_), Some(slot)) if ramp_ms > 0 => {
                    let k = slot.get_or_insert_with(StickState::default);
                    k.buttons |= c.buttons;
                    for (a, v) in k.axes.iter_mut().zip(c.axes) {
                        if v.unsigned_abs() > a.unsigned_abs() {
                            *a = v;
                        }
                    }
                }
                _ => sticks.push((dev.player, c, matches!(key, DevKey::Pointer(_)))),
            }
        }
        if ramp_ms > 0 {
            let step = (32768 * elapsed / (ramp_ms as i64 * 1000)).clamp(1, 65536) as i32;
            for (player, k) in keyboards.iter_mut().enumerate() {
                let Some(k) = k else { continue };
                for (current, target) in self.ramped[player].iter_mut().zip(k.axes.iter_mut()) {
                    *current = mapping::ramp(*current, *target, step);
                    *target = *current;
                }
                sticks.push((player, *k, false));
            }
        }
        if let Some(pointer) = &mut self.pointer {
            pointer.apply(&mut sticks, elapsed, deadzone);
        }
        mapping::merge_sticks(sticks.into_iter().map(|(p, c, _)| (p, c)), deadzone, self.config.input.stick_as_dpad)
    }


    /// A force feedback output of the game, played on the player's devices: wheels (evdev
    /// effects), else gamepads (rumble: the strong motor as hard as the vibration, the weak one
    /// as the constant force pushes).
    pub fn output(&mut self, o: Output) {
        if !self.config.input.ffb.enabled
            || !matches!(
                o.id,
                output::FFB_CONSTANT
                    | output::FFB_SPRING
                    | output::FFB_VIBRATION
                    | output::FFB_DAMPER
                    | output::FFB_SPRING_CENTER
                    | output::FFB_SPRING_SATURATION
                    | output::FFB_VIBRATION_PERIOD
            )
        {
            return;
        }
        let ids: Vec<u32> = self
            .devices
            .iter()
            .filter_map(|(k, d)| match k {
                DevKey::Sdl(id) if d.player == o.player as usize => Some(*id),
                _ => None,
            })
            .collect();
        let ffb = self.config.input.ffb;
        let gain = ffb.gain.min(100) as i64;
        for id in ids {
            if let Some(wheel) = self.wheels.get_mut(&id) {
                wheel.set(o.id, o.value);
                continue;
            }
            let Some(Handle::Pad(pad)) = self.handles.get_mut(&id) else { continue };
            let r = self.rumbles.entry(id).or_default();
            let before = *r;
            match o.id {
                output::FFB_CONSTANT => r.constant = (o.value.abs() as i64 * ffb.gain_constant.min(200) as i64 / 100) as i32,
                output::FFB_VIBRATION => r.vibration = (o.value.max(0) as i64 * ffb.gain_vibration.min(200) as i64 / 100) as i32,
                _ => continue,
            }
            let scale = |v: i32| (v.min(output::FFB_MAX) as i64 * 0xFFFF / output::FFB_MAX as i64 * gain / 100) as u16;
            // refreshed by the game every second: the rumble lasts a bit longer
            if *r != before || r.constant != 0 || r.vibration != 0 {
                let _ = pad.set_rumble(scale(r.vibration), scale(r.constant), 1500);
            }
        }
    }

    /// The player of a new SDL device (`players::next_player`).
    fn free_player(&self, wheel: bool) -> usize {
        let taken: Vec<_> = self
            .devices
            .iter()
            .filter_map(|(k, d)| match k {
                DevKey::Sdl(id) => Some((d.player, self.wheel_ids.contains(id))),
                _ => None,
            })
            .collect();
        // split screen: each device a player of its own (player 2's gamepad plays the second
        // instance, it does not join player 1's wheel)
        if crate::split::mode(self.config).is_some() {
            return (0..MAX_PLAYERS).find(|p| !taken.iter().any(|(t, _)| t == p)).unwrap_or(MAX_PLAYERS);
        }
        players::next_player(wheel, &taken)
    }

    fn add(&mut self, id: JoystickId) {
        let raw_id = id.raw();
        if self.handles.contains_key(&raw_id) {
            return;
        }
        let is_pad = self.gamepads.is_gamepad(id);
        let pad_name = if is_pad { self.gamepads.name_for_id(id).ok() } else { None };
        let joy = if is_pad { None } else { self.joysticks.open(id).ok() };
        let name = pad_name.or_else(|| joy.as_ref().map(|j| j.name())).unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        let dev_cfg = self.config.input.devices.iter().find(|(m, _)| lower.contains(&m.to_ascii_lowercase()));
        let dev_name = dev_cfg.map(|(m, _)| m.clone()).unwrap_or_default();
        let dev_cfg = dev_cfg.map(|(_, d)| d);
        // a calibrated wheel (by its joystick name: SDL may know it as a gamepad under another),
        // unless the game maps the device itself
        let joy_name = {
            let n = unsafe { sdl3::sys::joystick::SDL_GetJoystickNameForID(sdl3::sys::joystick::SDL_JoystickID(raw_id)) };
            if n.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
        };
        let calibration = dev_cfg.is_none().then(|| wheels::find(&self.calibrations, &joy_name).cloned()).flatten();

        // a calibrated wheel's part of its travel the game's lock keeps (per mille)
        let mut lock_keep = 1000;
        let (handle, mapping) = if let Some(cal) = calibration {
            let joy = match joy.map(Ok).unwrap_or_else(|| self.joysticks.open(id)) {
                Ok(j) => j,
                Err(e) => return eprintln!("input: cannot open wheel {joy_name}: {e}"),
            };
            let lock = self.config.input.wheel_lock;
            let driver = wheels::driver_rotation(&players::sdl_path(raw_id).unwrap_or_default());
            let rotation = driver.or(cal.rotation);
            lock_keep = wheels::lock_keep(lock, rotation);
            match rotation {
                Some(r) => eprintln!(
                    "input: wheel lock {lock} of {r} degrees ({}){}",
                    if driver.is_some() { "its driver's range" } else { "calibration" },
                    if lock_keep < 1000 { "" } else { ": the whole turn" }
                ),
                None => eprintln!("input: wheel rotation unknown (calibrate it again): the whole turn steers"),
            }
            (Handle::Wheel(joy, cal.locked(lock, driver)), self.wheel_map.clone())
        } else if is_pad && !dev_cfg.is_some_and(|d| d.raw) {
            let pad = match self.gamepads.open(id) {
                Ok(p) => p,
                Err(e) => return eprintln!("input: cannot open gamepad {name}: {e}"),
            };
            let layout = self.layouts.for_device(&name);
            let mut mapping = if layout.applies(&self.gamepad_table) {
                let slots = layout.slots();
                let whose = self.layouts.device_entry(&name).map_or("every controller's".to_string(), |m| format!("'{m}'"));
                eprintln!("input: {name}: {whose} button layout {:?}: top {} / bottom {}", layout.layout, slots[..4].join(" "), slots[4..].join(" "));
                mapping::compile(&layout.apply(&self.gamepad_table), mapping::parse_pad_source).unwrap_or_else(|_| self.gamepad_map.clone())
            } else {
                mapping::compile(&self.gamepad_table, mapping::parse_pad_source).unwrap_or_else(|_| self.gamepad_map.clone())
            };
            if let Some(d) = dev_cfg {
                match mapping::compile(&d.map, mapping::parse_pad_source) {
                    Ok(extra) => mapping.extend(extra),
                    Err(e) => eprintln!("input: device '{dev_name}': {e:#}"),
                }
            }
            (Handle::Pad(pad), mapping)
        } else {
            let Some(d) = dev_cfg else {
                return eprintln!("input: ignoring joystick '{name}' (no input.devices entry matches it)");
            };
            let joy = match joy.map(Ok).unwrap_or_else(|| self.joysticks.open(id)) {
                Ok(j) => j,
                Err(e) => return eprintln!("input: cannot open joystick {name}: {e}"),
            };
            match mapping::compile(&d.map, mapping::parse_joy_source) {
                Ok(m) => (Handle::Joy(joy), m),
                Err(e) => return eprintln!("input: device '{dev_name}': {e:#}"),
            }
        };

        // a wheel is P1, the first gamepad (SDL does not know it as a wheel) joins it
        let wheel = !matches!(handle, Handle::Pad(_)) || players::sdl_is_wheel(raw_id);
        let player = dev_cfg.and_then(|d| d.player).map(|p| p.saturating_sub(1)).unwrap_or_else(|| self.free_player(wheel));
        let mut state = DeviceState::new(player, mapping);
        match &handle {
            // pedals rest at a non zero position: read the initial axes
            Handle::Joy(j) => {
                for i in 0..j.num_axes() {
                    if let Ok(v) = j.axis(i) {
                        state.raw.insert(RawKey::JoyAxis(i as u8), v as i32);
                    }
                }
            }
            Handle::Wheel(j, cal) => {
                for i in 0..j.num_axes() {
                    if let Ok(v) = j.axis(i) {
                        state.raw.extend(cal.axis(i as u8, v as i32));
                    }
                }
                // an H shifter already in gear (held buttons send no event until released)
                for i in 0..j.num_buttons().min(256) {
                    if j.button(i).unwrap_or(false) {
                        state.raw.extend(cal.buttons_of(RawKey::JoyButton(i as u8), 1));
                    }
                }
            }
            Handle::Pad(_) => {}
        }
        let kind = match handle {
            Handle::Pad(_) => "gamepad",
            Handle::Joy(_) => "joystick",
            Handle::Wheel(..) => "calibrated wheel (as a gamepad)",
        };
        let path = players::sdl_path(raw_id).unwrap_or_default();
        eprintln!("input: {kind} '{name}' ({path}, {}) -> player {}", players::sdl_guid(raw_id), player + 1);
        if self.config.input.ffb.enabled {
            // the device's evdev node: a wheel when it supports a constant force
            if let Some(mut wheel) = (!path.is_empty()).then(|| ffb::Wheel::open(&path, &self.config.input.ffb)).flatten() {
                wheel.set_travel(lock_keep);
                self.wheels.insert(raw_id, wheel);
            }
        }
        if wheel {
            self.wheel_ids.insert(raw_id);
        }
        self.devices.insert(DevKey::Sdl(raw_id), state);
        self.handles.insert(raw_id, handle);
    }

    fn remove(&mut self, id: JoystickId) {
        if self.handles.remove(&id.raw()).is_some() {
            self.devices.remove(&DevKey::Sdl(id.raw()));
            self.wheels.remove(&id.raw());
            self.rumbles.remove(&id.raw());
            self.wheel_ids.remove(&id.raw());
            eprintln!("input: device {} removed", id.raw());
        }
    }

    fn set(&mut self, id: JoystickId, key: RawKey, value: i32, from_pad: bool) {
        // SDL reports gamepads both as gamepad and joystick events: keep the right one; a
        // calibrated wheel's joystick events become gamepad ones
        let values = match self.handles.get(&id.raw()) {
            Some(Handle::Wheel(_, cal)) if !from_pad => match key {
                RawKey::JoyAxis(i) => cal.axis(i, value),
                _ => cal.buttons_of(key, value),
            },
            Some(Handle::Pad(_)) if from_pad => vec![(key, value)],
            Some(Handle::Joy(_)) if !from_pad => vec![(key, value)],
            _ => return,
        };
        let as_pad = from_pad || matches!(self.handles.get(&id.raw()), Some(Handle::Wheel(..)));
        if let Some(dev) = self.devices.get_mut(&DevKey::Sdl(id.raw())) {
            for (key, value) in values {
                if self.verbose {
                    eprintln!("input: device {} {key:?} = {value}", id.raw());
                }
                dev.raw.insert(key, value);
            }
            if as_pad && dev.all_pressed(&self.exit_sources) {
                self.exit_requested = true;
            }
        }
    }

    fn handle(&mut self, ev: Event) {
        match ev {
            Event::JoyDeviceAdded { which, .. } => self.add(which),
            Event::JoyDeviceRemoved { which, .. } => self.remove(which),
            Event::GamepadButtonDown { which, button, .. } => self.set(which, RawKey::PadButton(button as i32), 1, true),
            Event::GamepadButtonUp { which, button, .. } => self.set(which, RawKey::PadButton(button as i32), 0, true),
            Event::GamepadAxisMotion { which, axis, value, .. } => {
                self.set(which, RawKey::PadAxis(axis as i32), value as i32, true)
            }
            Event::JoyButtonDown { which, button_idx, .. } => self.set(which, RawKey::JoyButton(button_idx), 1, false),
            Event::JoyButtonUp { which, button_idx, .. } => self.set(which, RawKey::JoyButton(button_idx), 0, false),
            Event::JoyAxisMotion { which, axis_idx, value, .. } => {
                self.set(which, RawKey::JoyAxis(axis_idx), value as i32, false)
            }
            Event::JoyHatMotion { which, hat_idx, state, .. } => {
                self.set(which, RawKey::JoyHat(hat_idx), hat_bits(state), false)
            }
            _ => {}
        }
    }
}

/// The gamepad pointer (`input.pad_pointer`): two virtual axes kept as a position per player.
struct PadPointer {
    axes: [Axis; 2],
    /// Across the whole axis at full tilt, in milliseconds.
    ms: u32,
    position: [[f32; 2]; MAX_PLAYERS],
    /// The guns' last place on the axes (a gun moved: the pointer goes where it points).
    gun: [Option<[i16; 2]>; MAX_PLAYERS],
}

impl PadPointer {
    fn new(axes: [Axis; 2], ms: u32) -> PadPointer {
        PadPointer { axes, ms, position: [[0.0; 2]; MAX_PLAYERS], gun: [None; MAX_PLAYERS] }
    }

    /// The gamepad pointer (`input.pad_pointer`): on its two axes the sticks' deflection
    /// (gamepads, keyboards) moves each player's position, a gun or mouse that moved puts it
    /// where it points; the position replaces the devices' values. `sticks`: each device's
    /// player, contribution and whether it is a gun or mouse; `elapsed` microseconds.
    fn apply(&mut self, sticks: &mut Vec<(usize, StickState, bool)>, elapsed: i64, deadzone: i16) {
        let axes = self.axes;
        let per_us = 65535.0 / (self.ms.max(1) as f32 * 1000.0);
        let dz = deadzone.max(0) as f32;
        let mut players = [false; MAX_PLAYERS];
        let mut speed = [[0.0f32; 2]; MAX_PLAYERS];
        let mut gun = [None::<[i16; 2]>; MAX_PLAYERS];
        for (player, c, pointer) in sticks.iter_mut() {
            let Some(p) = players.get_mut(*player) else { continue };
            *p = true;
            let values = axes.map(|a| std::mem::take(&mut c.axes[a as usize]));
            if *pointer {
                gun[*player].get_or_insert(values);
                continue;
            }
            for (s, v) in speed[*player].iter_mut().zip(values) {
                // past the deadzone, squared: slow and precise when tilted a little
                let t = ((v.unsigned_abs() as f32 - dz) / (32768.0 - dz)).clamp(0.0, 1.0);
                let t = t * t * (v.signum() as f32);
                if t.abs() > s.abs() {
                    *s = t;
                }
            }
        }
        for player in 0..MAX_PLAYERS {
            if !players[player] {
                continue;
            }
            let position = &mut self.position[player];
            if let Some(g) = gun[player]
                && self.gun[player].replace(g) != Some(g)
            {
                *position = g.map(|v| v as f32);
            }
            for ((p, s), axis) in position.iter_mut().zip(speed[player]).zip(axes) {
                let low = if axis.is_pedal() { 0.0 } else { -32768.0 };
                *p = (*p + s * per_us * elapsed as f32).clamp(low, 32767.0);
            }
            let mut c = StickState::default();
            for (p, axis) in position.iter().zip(axes) {
                c.axes[axis as usize] = *p as i16;
            }
            sticks.push((player, c, false));
        }
    }
}

pub fn hat_bits(state: HatState) -> i32 {
    match state {
        HatState::Centered => 0,
        HatState::Up => 0x01,
        HatState::Right => 0x02,
        HatState::Down => 0x04,
        HatState::Left => 0x08,
        HatState::RightUp => 0x03,
        HatState::RightDown => 0x06,
        HatState::LeftUp => 0x09,
        HatState::LeftDown => 0x0C,
    }
}

#[cfg(windows)]
pub use crate::keyboard::start_keyboards;

/// Reads every keyboard with evdev (no grab: the game window still gets its keys): (key code,
/// value) events, and the number of keyboards.
#[cfg(unix)]
pub fn start_keyboards() -> (Receiver<(u16, i32)>, usize) {
    let (tx, rx) = channel();
    let mut count = 0;
    for (path, dev) in evdev::enumerate() {
        let is_keyboard = dev
            .supported_keys()
            .is_some_and(|k| k.contains(evdev::KeyCode::KEY_A) && k.contains(evdev::KeyCode::KEY_ENTER));
        // lightguns with a keyboard interface (Sinden: its buttons as KEY_1/KEY_2..., made gun
        // buttons by Batocera, which tags the raw devices not keyboards): not player keys
        let udev = |key| guns::udev_property(&path, key);
        let not_keyboard = udev("ID_INPUT_KEYBOARD").as_deref() == Some("0")
            || udev("ID_INPUT_GUN").as_deref() == Some("1")
            || dev.name().is_some_and(|n| n.to_ascii_lowercase().contains("lightgun"));
        if is_keyboard && not_keyboard {
            eprintln!("input: '{}' ({}) is not read as a keyboard (lightgun)", dev.name().unwrap_or("?"), path.display());
        } else if is_keyboard {
            eprintln!("input: keyboard '{}' ({})", dev.name().unwrap_or("?"), path.display());
            let tx: Sender<(u16, i32)> = tx.clone();
            std::thread::spawn(move || read_keyboard(dev, tx));
            count += 1;
        }
    }
    (rx, count)
}

#[cfg(unix)]
fn read_keyboard(mut dev: evdev::Device, tx: Sender<(u16, i32)>) {
    while let Ok(events) = dev.fetch_events() {
        for ev in events {
            if let evdev::EventSummary::Key(_, code, value) = ev.destructure() {
                // 2 = autorepeat
                if value != 2 && tx.send((code.code(), value)).is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stick(x: i16, y: i16) -> StickState {
        let mut s = StickState::default();
        s.axes[Axis::RightX as usize] = x;
        s.axes[Axis::RightY as usize] = y;
        s
    }

    /// One frame of `elapsed` microseconds: player 1's pointer place.
    fn step(p: &mut PadPointer, devices: &[(StickState, bool)], elapsed: i64) -> (i16, i16) {
        let mut sticks: Vec<_> = devices.iter().map(|(s, gun)| (0, *s, *gun)).collect();
        p.apply(&mut sticks, elapsed, 12000);
        let frame = mapping::merge_sticks(sticks.into_iter().map(|(p, c, _)| (p, c)), 12000, false);
        (frame.players[0].axis(Axis::RightX), frame.players[0].axis(Axis::RightY))
    }

    #[test]
    fn pad_pointer_moves_and_stays() {
        let mut p = PadPointer::new([Axis::RightX, Axis::RightY], 1000);
        // full tilt right for half the time across: half the axis
        let (x, y) = step(&mut p, &[(stick(32767, 0), false)], 500_000);
        assert!((32000..=32767).contains(&x) && y == 0, "{x} {y}");
        // released: it stays
        assert_eq!(step(&mut p, &[(stick(0, 0), false)], 500_000).0, x);
        // within the deadzone: no motion
        assert_eq!(step(&mut p, &[(stick(-11000, 0), false)], 500_000).0, x);
        // clamped at the edge
        assert_eq!(step(&mut p, &[(stick(32767, 0), false)], 2_000_000).0, 32767);
    }

    #[test]
    fn gun_moved_sets_pad_pointer() {
        let mut p = PadPointer::new([Axis::RightX, Axis::RightY], 1000);
        let gun = stick(-20000, 10000);
        assert_eq!(step(&mut p, &[(gun, true), (stick(0, 0), false)], 10_000), (-20000, 10000));
        // the gun still: the pad moves the pointer from there
        let (x, _) = step(&mut p, &[(gun, true), (stick(32767, 0), false)], 100_000);
        assert!(x > -15000, "{x}");
        // the gun moved: back where it points
        assert_eq!(step(&mut p, &[(stick(5000, -5000), true), (stick(0, 0), false)], 10_000), (5000, -5000));
    }
}
