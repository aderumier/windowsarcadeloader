//! Wheel calibration wizard: the steering axis' ends, the pedals' rest and pressed positions,
//! then the wheel buttons that act as each gamepad button and the H shifter's gears (`wheels.rs`). The axes are found by
//! what moves: per axis, the lowest and highest values seen during a step.
//!
//! An axis counts only when it moved in the step itself, over several events: on Windows a
//! wheel's unused axes (the Logitech PRO's 4 to 7) read 0 until their first event, a single
//! jump to -32768, which looked like a full turn or a pressed pedal (a steering of axis 7
//! with both ends at -32768, the pedals on its neighbours). Its pedals do the same: they read 0
//! until touched, then their released end. An axis' first event, from 0 to an end, is where it
//! rests, not a move (else the pedal was calibrated released at 0 and pressed at its released end:
//! held down in the games).

use crate::wheels::{self, BUTTONS, Calibration, GEARS, Pedal, Steering};

/// Smallest move from rest that counts as the axis being turned or pressed.
const MOVED: i32 = 8000;

/// Fewest events of an axis in a step for it to count: a turned wheel or a pressed pedal sends a
/// stream, an unused axis one jump.
const EVENTS: u32 = 3;

/// An axis that read 0 and whose first event is at least this far: 0 was not its position.
const END: i32 = 30000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Wheel centered, pedals released: the rest positions.
    Start,
    Left,
    Right,
    Gas,
    Brake,
    Clutch,
    /// `BUTTONS[i]`.
    Button(usize),
    Done,
}

pub struct Wizard {
    /// SDL device id and joystick name.
    pub id: u32,
    pub name: String,
    pub step: Step,
    pub cal: Calibration,
    /// Last problem (shown under the instruction).
    pub note: String,
    current: Vec<i32>,
    rest: Vec<i32>,
    low: Vec<i32>,
    high: Vec<i32>,
    /// The axes' events in this step.
    events: Vec<u32>,
    /// The axes that sent an event since the wizard's start: their values are real.
    seen: Vec<bool>,
}

/// A hat direction's raw source name (`hat0up`), the first direction of `bits`.
pub fn hat_source(index: u8, bits: u8) -> String {
    let dir = match 1 << bits.trailing_zeros() {
        1 => "up",
        2 => "right",
        4 => "down",
        _ => "left",
    };
    format!("hat{index}{dir}")
}

impl Wizard {
    pub fn new(id: u32, name: String, axes: &[i32]) -> Wizard {
        // the rotation between the stops: the model's, else a common one (the GUI edits it)
        let rotation = Some(wheels::model_rotation(&name).unwrap_or(900));
        Wizard {
            id,
            name,
            step: Step::Start,
            cal: Calibration { rotation, ..Default::default() },
            note: String::new(),
            current: axes.to_vec(),
            rest: axes.to_vec(),
            low: axes.to_vec(),
            high: axes.to_vec(),
            events: vec![0; axes.len()],
            seen: vec![false; axes.len()],
        }
    }

    /// An H shifter's gears only, the rest of the wheel's calibration kept (its gears set again).
    pub fn shifter(id: u32, name: String, axes: &[i32], mut cal: Calibration) -> Wizard {
        cal.buttons.retain(|n, _| !BUTTONS[GEARS..].iter().any(|(g, _)| g == n));
        let mut w = Wizard::new(id, name, axes);
        w.cal = cal;
        w.step = Step::Button(GEARS);
        w
    }

    pub fn instruction(&self) -> String {
        match self.step {
            Step::Start => "Center the wheel and release every pedal, then Next.".into(),
            Step::Left => "Turn the wheel fully left, to its stop, then Next or any wheel button.".into(),
            Step::Right => "Turn the wheel fully right, to its stop, then Next or any wheel button.".into(),
            Step::Gas => "Press the gas pedal fully, then Next or any wheel button (Skip: no gas pedal).".into(),
            Step::Brake => "Press the brake pedal fully, then Next or any wheel button (Skip: no brake pedal).".into(),
            Step::Clutch => "Press the clutch pedal fully, then Next or any wheel button (Skip: no clutch).".into(),
            Step::Button(GEARS) => "Put the H shifter in gear 1 (Skip: no shifter).".into(),
            Step::Button(i) if i > GEARS => format!("Put the H shifter in {} (Skip: none).", BUTTONS[i].1.to_ascii_lowercase()),
            Step::Button(i) => format!("Press the wheel button for the gamepad's {} (Skip: none).", BUTTONS[i].1),
            Step::Done => "Done: Save to use this wheel as a gamepad in every game.".into(),
        }
    }

    fn axis_step(&self) -> bool {
        matches!(self.step, Step::Start | Step::Left | Step::Right | Step::Gas | Step::Brake | Step::Clutch)
    }

    pub fn axis_moved(&mut self, index: u8, value: i32) {
        let i = index as usize;
        if i >= self.current.len() {
            for v in [&mut self.current, &mut self.rest, &mut self.low, &mut self.high] {
                v.resize(i + 1, 0);
            }
            self.events.resize(i + 1, 0);
            self.seen.resize(i + 1, false);
        }
        if !std::mem::replace(&mut self.seen[i], true) && self.current[i] == 0 && value.abs() >= END {
            for v in [&mut self.current, &mut self.rest, &mut self.low, &mut self.high] {
                v[i] = value;
            }
            return;
        }
        self.events[i] += 1;
        self.current[i] = value;
        self.low[i] = self.low[i].min(value);
        self.high[i] = self.high[i].max(value);
    }

    /// A wheel button or hat direction pressed: the next step (axis steps) or that gamepad
    /// button (button steps).
    pub fn pressed(&mut self, source: String) {
        match self.step {
            Step::Button(i) => {
                if let Some((name, _)) = self.cal.buttons.iter().find(|(_, s)| **s == source) {
                    self.note = format!("that button is already {name}: another one, or Skip");
                    return;
                }
                self.cal.buttons.insert(BUTTONS[i].0.to_string(), source);
                self.advance();
            }
            _ if self.axis_step() => self.next(),
            _ => {}
        }
    }

    /// Next (an axis step: what moved).
    pub fn next(&mut self) {
        // how far from rest an end of axis i is, if the axis moved in this step (else 0)
        let moved = |s: &Wizard, i: usize, end: i32| {
            if s.events[i] < EVENTS || s.high[i] - s.low[i] <= MOVED { 0 } else { (end - s.rest[i]).abs() }
        };
        match self.step {
            Step::Start => {
                self.rest = self.current.clone();
            }
            Step::Left => {
                // the axis that moved most, and the end it went to
                let best = (0..self.rest.len())
                    .flat_map(|i| [(i, self.low[i]), (i, self.high[i])])
                    .max_by_key(|&(i, end)| moved(self, i, end));
                match best.filter(|&(i, end)| moved(self, i, end) > MOVED) {
                    Some((i, end)) => {
                        let center = self.rest[i];
                        self.cal.steering = Some(Steering { axis: i as u8, left: end, center, right: center });
                    }
                    None => return self.note = "the wheel did not turn: turn it fully left".into(),
                }
            }
            Step::Right => {
                let Some(mut s) = self.cal.steering else { return };
                let i = s.axis as usize;
                // the other side of the center
                let end = if s.left < s.center { self.high[i] } else { self.low[i] };
                if moved(self, i, end) <= MOVED || (end - s.left).abs() <= MOVED {
                    return self.note = "the wheel did not turn right".into();
                }
                s.right = end;
                self.cal.steering = Some(s);
            }
            Step::Gas | Step::Brake | Step::Clutch => {
                let steering = self.cal.steering.map(|s| s.axis as usize);
                let used: Vec<(u8, bool)> = [self.cal.gas, self.cal.brake, self.cal.clutch]
                    .into_iter()
                    .flatten()
                    .map(|p| (p.axis, p.full > p.rest))
                    .collect();
                let best = (0..self.rest.len())
                    .filter(|i| Some(*i) != steering)
                    .flat_map(|i| [(i, self.low[i]), (i, self.high[i])])
                    .filter(|&(i, end)| !used.contains(&(i as u8, end > self.rest[i])))
                    .max_by_key(|&(i, end)| moved(self, i, end));
                let Some((i, end)) = best.filter(|&(i, end)| moved(self, i, end) > MOVED) else {
                    return self.note = "no pedal moved: press it fully (or Skip)".into();
                };
                let pedal = Some(Pedal { axis: i as u8, rest: self.rest[i], full: end });
                match self.step {
                    Step::Gas => self.cal.gas = pedal,
                    Step::Brake => self.cal.brake = pedal,
                    _ => self.cal.clutch = pedal,
                }
            }
            _ => return,
        }
        self.advance();
    }

    /// The step left without a value.
    pub fn skip(&mut self) {
        match self.step {
            Step::Start | Step::Done => return,
            // no steering: no right side either
            Step::Left => self.step = Step::Right,
            // no gear 1: no shifter
            Step::Button(GEARS) => self.step = Step::Button(BUTTONS.len() - 1),
            _ => {}
        }
        self.advance();
    }

    fn advance(&mut self) {
        self.note.clear();
        self.step = match self.step {
            Step::Start => Step::Left,
            Step::Left => Step::Right,
            Step::Right => Step::Gas,
            Step::Gas => Step::Brake,
            Step::Brake => Step::Clutch,
            Step::Clutch => Step::Button(0),
            Step::Button(i) if i + 1 < BUTTONS.len() => Step::Button(i + 1),
            _ => Step::Done,
        };
        // the next step's movements from where the axes are now
        self.low = self.current.clone();
        self.high = self.current.clone();
        self.events.iter_mut().for_each(|n| *n = 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_calibration() {
        // axis 0 wheel, 1 gas, 2 brake (released at +32767, pressed toward -32768)
        let mut w = Wizard::new(1, "Wheel".into(), &[100, 32767, 32767]);
        w.next();
        assert_eq!(w.step, Step::Left);
        w.next();
        assert_eq!(w.step, Step::Left, "nothing moved");
        for v in [-5000, -20000, -30000, -15000] {
            w.axis_moved(0, v);
        }
        w.pressed("button3".into());
        assert_eq!(w.step, Step::Right);
        for v in [-10000, 5000, 20000, 31000] {
            w.axis_moved(0, v);
        }
        w.next();
        assert_eq!(w.cal.steering, Some(Steering { axis: 0, left: -30000, center: 100, right: 31000 }));
        for v in [0, -32768, 0, 32767] {
            w.axis_moved(1, v);
        }
        w.next();
        assert_eq!(w.cal.gas, Some(Pedal { axis: 1, rest: 32767, full: -32768 }));
        for v in [10000, -10000, -32000] {
            w.axis_moved(2, v);
        }
        w.next();
        assert_eq!(w.cal.brake, Some(Pedal { axis: 2, rest: 32767, full: -32000 }));
        w.skip();
        assert_eq!(w.step, Step::Button(0));
        w.pressed("button4".into());
        w.pressed("button4".into());
        assert_eq!(w.step, Step::Button(1), "a button used twice");
        w.pressed(hat_source(0, 0x09));
        assert_eq!(w.cal.buttons.get("r1").map(String::as_str), Some("button4"));
        assert_eq!(w.cal.buttons.get("l1").map(String::as_str), Some("hat0up"));
        while w.step != Step::Done {
            w.skip();
        }
        assert_eq!(w.cal.buttons.len(), 2);
    }

    #[test]
    fn shifter_gears() {
        let mut w = Wizard::new(1, "Wheel".into(), &[0]);
        w.step = Step::Button(GEARS - 1);
        w.skip();
        assert_eq!(w.step, Step::Button(GEARS));
        // gears 1 to 6 and reverse on buttons 12..=18, no 7th gear
        for b in 12..18 {
            w.pressed(format!("button{b}"));
        }
        assert_eq!(w.step, Step::Button(GEARS + 6));
        w.skip();
        w.pressed("button18".into());
        assert_eq!(w.step, Step::Done);
        assert_eq!(w.cal.buttons.get("gear1").map(String::as_str), Some("button12"));
        assert_eq!(w.cal.buttons.get("gear6").map(String::as_str), Some("button17"));
        assert_eq!(w.cal.buttons.get("gearr").map(String::as_str), Some("button18"));
        assert!(!w.cal.buttons.contains_key("gear7"));

        // no shifter: one Skip
        let mut w = Wizard::new(1, "Wheel".into(), &[0]);
        w.step = Step::Button(GEARS);
        w.skip();
        assert_eq!(w.step, Step::Done);

        // the shifter again on a calibrated wheel: its other buttons kept
        let mut cal = Calibration::default();
        cal.buttons.insert("r1".into(), "button4".into());
        cal.buttons.insert("gear1".into(), "button2".into());
        let mut w = Wizard::shifter(1, "Wheel".into(), &[0], cal);
        assert_eq!(w.step, Step::Button(GEARS));
        w.pressed("button12".into());
        assert_eq!(w.cal.buttons.get("gear1").map(String::as_str), Some("button12"));
        assert_eq!(w.cal.buttons.get("r1").map(String::as_str), Some("button4"));
    }

    #[test]
    fn shared_pedal_axis() {
        // gas and brake on the two halves of axis 1
        let mut w = Wizard::new(1, "Wheel".into(), &[0, 0]);
        w.next();
        w.skip();
        assert_eq!(w.step, Step::Gas);
        for v in [-16000, -32768, -16000, 0] {
            w.axis_moved(1, v);
        }
        w.next();
        for v in [16000, 32767, 16000, 0] {
            w.axis_moved(1, v);
        }
        w.next();
        assert_eq!(w.cal.gas, Some(Pedal { axis: 1, rest: 0, full: -32768 }));
        assert_eq!(w.cal.brake, Some(Pedal { axis: 1, rest: 0, full: 32767 }));
        assert_eq!(w.cal.steering, None);
    }

    #[test]
    fn unused_axes_jumping_once() {
        // the Logitech PRO on Windows: steering axis 0, gas 2, brake 3; axes 4 to 7 read 0
        // until one event each, -32768
        let mut w = Wizard::new(1, "Logitech PRO Racing Wheel".into(), &[0; 8]);
        w.next();
        for a in 4..8 {
            w.axis_moved(a, -32768);
        }
        for v in [-3000, -12000, -25000, -32768] {
            w.axis_moved(0, v);
        }
        w.next();
        assert_eq!(w.step, Step::Right);
        for v in [-20000, 0, 15000, 32767] {
            w.axis_moved(0, v);
        }
        w.next();
        assert_eq!(w.cal.steering, Some(Steering { axis: 0, left: -32768, center: 0, right: 32767 }));
        w.next();
        assert_eq!(w.step, Step::Gas, "no pedal pressed: the jumped axes do not count");
        for v in [-8000, -20000, -32768] {
            w.axis_moved(2, v);
        }
        w.next();
        assert_eq!(w.cal.gas, Some(Pedal { axis: 2, rest: 0, full: -32768 }));
        for v in [-8000, -20000, -32768] {
            w.axis_moved(3, v);
        }
        w.next();
        assert_eq!(w.cal.brake, Some(Pedal { axis: 3, rest: 0, full: -32768 }));
    }

    #[test]
    fn pedals_reading_zero_until_touched() {
        // the Logitech PRO's pedals on Windows (axes 3 and 4): 0 until touched, then -32768
        // released, 32767 pressed
        let mut w = Wizard::new(1, "Logitech PRO Racing Wheel".into(), &[0; 6]);
        w.next();
        w.skip();
        assert_eq!(w.step, Step::Gas);
        for v in [-32768, -20000, 0, 20000, 32767, 0, -32768] {
            w.axis_moved(3, v);
        }
        w.next();
        assert_eq!(w.cal.gas, Some(Pedal { axis: 3, rest: -32768, full: 32767 }));
        // the brake touched before its step, pressed in it
        w.step = Step::Gas;
        w.axis_moved(4, -32768);
        w.skip();
        assert_eq!(w.step, Step::Brake);
        for v in [-15000, 10000, 32767] {
            w.axis_moved(4, v);
        }
        w.next();
        let brake = w.cal.brake.unwrap();
        assert_eq!(brake, Pedal { axis: 4, rest: -32768, full: 32767 });
        assert_eq!((brake.value(-32768), brake.value(32767)), (0, 32767));
    }

    #[test]
    fn right_not_left_again() {
        let mut w = Wizard::new(1, "Wheel".into(), &[0]);
        w.next();
        for v in [-10000, -20000, -32768] {
            w.axis_moved(0, v);
        }
        w.next();
        // back to the left end, never right of it
        for v in [-30000, -32000, -32768] {
            w.axis_moved(0, v);
        }
        w.next();
        assert_eq!(w.step, Step::Right);
    }
}
