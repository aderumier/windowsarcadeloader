//! The physics force feedback of The Fast and the Furious, its Drift and SuperCars
//! (`WAL_RAWTHRILLS_FFB_PHYSICS=1`), after njz3's windowsloader (`rawthrills_ffb.cpp`, GPL-3,
//! itself after linuxloader's Cruis'n Blast design).
//!
//! The games' own force is a centring of the wheel by its position, the same at any speed,
//! nothing of the road or of the knocks. It is kept (scaled with the speed, its own gain), and
//! these are added from the player's car, read 100 times a second:
//! - the steering's weight: a spring growing with the speed and the cornering, the tyres'
//!   resistance (a damper), heavy at a standstill, lighter on loose ground, gone in the air;
//! - a slide (the car's path away from where it points): the wheel drawn towards the
//!   counter-steer, the tyres' scrub;
//! - the engine: its revs shake the wheel (more on the throttle), the rev limiter buzzes, each
//!   gear change knocks, the boosts and the nitro;
//! - the ground: the asphalt's grain at speed, other hard ground coarser, the grass and the dirt
//!   rumbling (The Fast and the Furious: under each wheel, pulling to the side that is in them);
//! - the kerbs and the bumps: each wheel's jolt against the body, a front wheel's jerking the
//!   steering to its side;
//! - the knocks: walls and cars from their side, a scrape along a wall, the landings, the things
//!   of the track hit (hydrants, lamps, barriers).
//!
//! Only in the player's race (not the attract's), nothing added in the air. The effects go to
//! the launcher as `FFB_CONSTANT`, `FFB_SPRING` (+ centre, saturation), `FFB_DAMPER` and
//! `FFB_VIBRATION` (+ period); their strengths `WAL_RAWTHRILLS_FFB_PHYSICS_<PART>` 0..=200 %
//! (STEERING, DRIFT, ROAD, ENGINE, KERBS, IMPACTS, GAME: the game's own force).

use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use wal_payload_common::{log, send_output};
use wal_protocol::output;

use crate::common::{GAME_FORCE, PHYSICS, matches};

/// A game's fields: the player's car object and the globals around it (the three games' builds
/// measured by njz3 in a race; the same fields, moved).
struct CarFields {
    name: &'static str,
    /// The global holding the player's car.
    car_ptr: usize,
    /// Code reading it (the build checked).
    check: crate::common::Site,
    /// The game's mode, its value in a race, at the start's countdown, and the two modes of a
    /// player's choices before a race (the attract's demo race has none).
    mode: usize,
    race: i32,
    start: i32,
    select: [i32; 2],
    /// int: 0x20 touching a wall or a car, `air_bit` in the air (0: the air counter tells it).
    flags: usize,
    air_bit: u32,
    /// float, the contact's strength.
    contact: usize,
    /// 8 x 3 floats: the wheels (front left, front right, rear left, rear right), the body's.
    points: usize,
    /// 4 ints, bit 0 touching (0: none).
    wheel_ground: usize,
    /// 4 ints, the ground's material under each wheel (0: none).
    wheel_material: usize,
    /// ints, the materials the car touched last (0: none).
    touched: usize,
    touched_count: usize,
    /// 3 rows of 4 floats: its columns right, up, forward.
    matrix: usize,
    gear: usize,
    rpm: usize,
    rev_limit: usize,
    throttle: usize,
    velocity: usize,
    air_count: usize,
    steps: usize,
    /// 3 floats: a boost's (double gas, the start's) rise, its amount, the seconds left.
    boost: usize,
    /// float, the engine's power factor (1, more in a nitro); 0: none.
    power: usize,
    /// Degrees of slide for the full counter-steer.
    slide_full: f32,
    /// m/s, a wheel's jolt below which the suspension's own.
    jolt_floor: f32,
    /// m/s per step, a knock's least and full jerk.
    knock: f32,
    knock_full: f32,
    /// int, a global changed when the car hits a thing of the track.
    objects: usize,
    /// `objects` counts the damage (its rise the hit's weight).
    objects_damage: bool,
}

/// The car object's bytes read at once (every field above is inside).
const CAR_BYTES: usize = 0xa00;

const FIELDS: [CarFields; 3] = [
    // The Fast and the Furious: its car object at 0x971980
    CarFields {
        name: "fnf",
        car_ptr: 0x4c874c,
        check: (0x432335, &[0xa1, 0x4c, 0x87, 0x4c, 0x00]),
        mode: 0x5ab0ac,
        race: 13,
        start: 12,
        select: [4, 4],
        flags: 0x10,
        air_bit: 0x01,
        contact: 0x5c,
        points: 0x144,
        wheel_ground: 0x1c0,
        wheel_material: 0x760,
        touched: 0,
        touched_count: 0,
        matrix: 0x890,
        gear: 0x84c,
        rpm: 0x854,
        rev_limit: 0x8e4,
        throttle: 0x8e8,
        velocity: 0x838,
        air_count: 0x868,
        steps: 0x9d0,
        boost: 0x954,
        power: 0x938,
        slide_full: 12.0,
        jolt_floor: 1.0,
        knock: 2.5,
        knock_full: 10.0,
        objects: 0x5af080,
        objects_damage: true,
    },
    // Drift: a heap object
    CarFields {
        name: "drift",
        car_ptr: 0x536b9c,
        check: (0x44ec82, &[0xa1, 0x9c, 0x6b, 0x53, 0x00]),
        mode: 0x59a3d0,
        race: 12,
        start: 11,
        select: [3, 6],
        flags: 0x1c,
        air_bit: 0,
        contact: 0x7c0,
        points: 0x14c,
        wheel_ground: 0,
        wheel_material: 0,
        touched: 0x310,
        touched_count: 5,
        matrix: 0x90,
        gear: 0x7d8,
        rpm: 0x7e0,
        rev_limit: 0x7e4,
        throttle: 0x7e8,
        velocity: 0x7f0,
        air_count: 0x844,
        steps: 0x7b8,
        boost: 0x87c,
        power: 0x82c,
        slide_full: 25.0,
        jolt_floor: 0.4,
        knock: 5.0,
        knock_full: 22.0,
        objects: 0x59b24c,
        objects_damage: false,
    },
    // SuperCars: a heap object, Drift's fields 0x18 further
    CarFields {
        name: "supercars",
        car_ptr: 0x702804,
        check: (0x450b06, &[0x8b, 0x0d, 0x04, 0x28, 0x70, 0x00]),
        mode: 0x76f1b4,
        race: 13,
        start: 12,
        select: [3, 6],
        flags: 0x1c,
        air_bit: 0,
        contact: 0x7d8,
        points: 0x14c,
        wheel_ground: 0,
        wheel_material: 0,
        touched: 0x310,
        touched_count: 6,
        matrix: 0x90,
        gear: 0x7f0,
        rpm: 0x7f8,
        rev_limit: 0x7fc,
        throttle: 0x800,
        velocity: 0x808,
        air_count: 0x85c,
        steps: 0x7d0,
        boost: 0x894,
        power: 0x844,
        slide_full: 15.0,
        jolt_floor: 0.5,
        knock: 6.0,
        knock_full: 25.0,
        objects: 0x4797ba0,
        objects_damage: false,
    },
];

/// The materials (their low 4 bits; 0xB110 the asphalt, 0xB116 the grass, the dirt).
const MAT_ASPHALT: i32 = 0;
const MAT_LOOSE: i32 = 6;

#[derive(Clone, Copy)]
enum Gain {
    Steering,
    Drift,
    Road,
    Engine,
    Kerbs,
    Impacts,
    Game,
}

const GAIN_KEYS: [&str; 7] = ["STEERING", "DRIFT", "ROAD", "ENGINE", "KERBS", "IMPACTS", "GAME"];

static GAINS: OnceLock<[f32; 7]> = OnceLock::new();

fn gain(g: Gain) -> f32 {
    GAINS.get().map_or(1.0, |gains| gains[g as usize])
}

/// Reads `T` at `address` in this process, `None` where nothing is mapped.
fn peek<T: Copy + Default>(address: usize) -> Option<T> {
    let mut value = T::default();
    read_into(address, std::slice::from_mut(&mut value)).then_some(value)
}

fn read_into<T>(address: usize, out: &mut [T]) -> bool {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let size = size_of_val(out);
    let mut done = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const _, out.as_mut_ptr().cast(), size, &mut done) };
    ok != 0 && done == size
}

/// What one reading of the car gives.
#[derive(Clone, Copy, Default)]
struct Reading {
    steps: u32,
    velocity: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    points: [[f32; 3]; 8],
    contact: f32,
    touching: bool,
    air: bool,
    gear: i32,
    rpm: f32,
    rev_limit: f32,
    throttle: f32,
    wheel_ground: [bool; 4],
    wheel_material: [i32; 4],
    material: [i32; 8],
    materials: usize,
    objects: i32,
    /// A double gas or start boost: its rise, 0 none.
    boost: f32,
    /// The engine's power raised without such a boost: the nitro.
    nitro: bool,
}

fn dot3(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The player's car read; `None` out of the race or when its object cannot be read (made,
/// freed).
fn read_car(f: &CarFields) -> Option<Reading> {
    let car = peek::<u32>(f.car_ptr)? as usize;
    if car == 0 {
        return None;
    }
    let mut bytes = [0u8; CAR_BYTES];
    if !read_into(car, &mut bytes) {
        return None;
    }
    let int = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let float = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let vec3 = |at: usize| [float(at), float(at + 4), float(at + 8)];
    let mut r = Reading { steps: int(f.steps) as u32, objects: peek::<i32>(f.objects).unwrap_or(0), velocity: vec3(f.velocity), ..Default::default() };
    for i in 0..3 {
        r.right[i] = float(f.matrix + i * 16);
        r.up[i] = float(f.matrix + i * 16 + 4);
        r.forward[i] = float(f.matrix + i * 16 + 8);
    }
    for (k, p) in r.points.iter_mut().enumerate() {
        *p = vec3(f.points + k * 12);
    }
    let flags = int(f.flags) as u32;
    r.touching = flags & 0x20 != 0;
    r.contact = float(f.contact);
    if !(r.contact >= 0.0 && r.contact < 10.0) {
        r.contact = 0.0;
    }
    r.air = int(f.air_count) > 0 || (f.air_bit != 0 && flags & f.air_bit != 0);
    r.gear = int(f.gear);
    r.rpm = float(f.rpm);
    r.rev_limit = float(f.rev_limit);
    r.throttle = float(f.throttle);
    for w in 0..4 {
        r.wheel_ground[w] = if f.wheel_ground != 0 { int(f.wheel_ground + w * 4) & 1 != 0 } else { !r.air };
        r.wheel_material[w] = if f.wheel_material != 0 { int(f.wheel_material + w * 4) } else { -1 };
    }
    let boost = vec3(f.boost);
    let boosting = boost[2] > 0.0 && boost[2] < 10.0;
    r.boost = if boosting && boost[1] > 0.0 && boost[1] < 2.0 && boost[0] > 0.0 { boost[0].min(1.0) } else { 0.0 };
    let power = if f.power != 0 { float(f.power) } else { 1.0 };
    // (Drift's and SuperCars' start boost sets 1.2 with its timer: not a nitro)
    r.nitro = power > 1.01 && power < 3.0 && !(power > 1.195 && boosting);
    for i in 0..f.touched_count.min(8) {
        let m = int(f.touched + i * 4);
        if m & 0xfff0 == 0xb110 {
            r.material[r.materials] = m;
            r.materials += 1;
        }
    }
    // A car being made or torn down: its axes not yet set
    let n = dot3(&r.forward, &r.forward);
    if !(n > 0.9 && n < 1.1) || !r.velocity.iter().all(|v| v.abs() < 500.0) {
        return None;
    }
    if !(r.rpm >= 0.0 && r.rpm < 30000.0) {
        r.rpm = 0.0;
    }
    if !(r.rev_limit > 1000.0 && r.rev_limit < 30000.0) {
        r.rev_limit = 8000.0;
    }
    if !(r.throttle >= 0.0 && r.throttle <= 1.0) {
        r.throttle = 0.0;
    }
    Some(r)
}

/// What the readings tell, kept between them.
#[derive(Default)]
struct CarState {
    valid: bool,
    last: Reading,
    /// m/s, degrees (+ the path to the right of where the car points), g.
    speed: f32,
    slide: f32,
    lat_g: f32,
    /// Each wheel's speed along the car's up against the body's.
    hv: [f32; 4],
    hv_valid: bool,
    last_height: [f32; 4],
    air_frames: i32,
    v_up_min: f32,
    scrape_readings: i32,
    /// The speed's change per step along the ground, smoothed.
    accel: [f32; 3],
    /// m/s/s, while touching: the side push beyond the cornering (+ to the right).
    push: f32,
    since_hit: i32,
    since_bump: i32,
    gear: i32,
    new_gear: i32,
    new_gear_steps: i32,
    drive_gear: i32,
    shifts: i32,
    shift_sign: f32,
    hits: i32,
    hit_strength: f32,
    hit_side: f32,
    landings: i32,
    landing_strength: f32,
    bumps: i32,
    bump_side: f32,
    object_hits: i32,
    object_strength: f32,
    object_side: f32,
    recent_jerk: f32,
    recent_side: f32,
    nitros: i32,
    was_nitro: bool,
    kick_total: f64,
    jolt_total: f64,
    /// The ground under each side, shares 0..1: [0] left, [1] right.
    loose: [f32; 2],
    hard: [f32; 2],
    asphalt: [f32; 2],
    ground: bool,
}

impl CarState {
    fn new() -> Self {
        CarState { since_hit: 100, since_bump: 100, ..Default::default() }
    }

    fn reset(&mut self) {
        self.valid = false;
        self.hv_valid = false;
        self.air_frames = 0;
        self.scrape_readings = 0;
        self.gear = 0;
        self.drive_gear = 0;
        self.new_gear_steps = 0;
        self.since_hit = 100;
        self.since_bump = 100;
        self.recent_jerk = 0.0;
        self.accel = [0.0; 3];
        self.ground = false;
        self.was_nitro = false;
    }

    /// A new reading (the physics stepped): what changed since the last.
    fn take(&mut self, f: &CarFields, r: &Reading) {
        let mut p = self.valid.then_some(self.last);
        let dt = p.map_or(0.0, |p| r.steps.wrapping_sub(p.steps) as f32 / 60.0);
        if p.is_some() && !(dt > 0.0 && dt < 0.25) {
            p = None; // the counter set again: a new start
        }
        let v = r.velocity;
        self.speed = dot3(&v, &v).sqrt();
        let (lat, lon) = (dot3(&v, &r.right), dot3(&v, &r.forward));
        self.slide = if self.speed > 4.0 { lat.atan2(lon.abs()).to_degrees() } else { 0.0 };

        // The cornering: the speed times the turn's rate (the forward axis turning about up)
        if let Some(p) = &p {
            let yaw = dot3(&cross(&p.forward, &r.forward), &r.up) / dt;
            self.lat_g = (yaw.abs() * self.speed / 9.81).clamp(0.0, 4.0);
        }

        // The air: the landing after some time in it, its strength by the fall's speed
        if r.air {
            if self.air_frames == 0 {
                self.v_up_min = 0.0;
            }
            self.air_frames += 1;
            self.v_up_min = self.v_up_min.min(v[1]);
        } else {
            if self.air_frames >= 6 && p.is_some() {
                self.landings += 1;
                self.landing_strength = ((-self.v_up_min - 2.0) / 12.0).clamp(0.15, 1.0);
            }
            self.air_frames = 0;
        }

        // A gear change while driving, once the new gear held 150 ms (the automatic gearbox
        // hunting between two gears when the wheels spin: not played)
        let steps = p.map_or(0, |p| r.steps.wrapping_sub(p.steps) as i32);
        if r.gear == self.gear {
            self.new_gear_steps = 0;
        } else {
            self.new_gear_steps = if r.gear == self.new_gear { self.new_gear_steps + steps } else { 0 };
            self.new_gear = r.gear;
            if self.gear == 0 || self.new_gear_steps >= 9 {
                let driving = |g: i32| (1..=7).contains(&g);
                if driving(self.drive_gear) && driving(r.gear) && r.gear != self.drive_gear && self.speed > 5.0 {
                    self.shifts += 1;
                    self.shift_sign = if r.gear > self.drive_gear { 1.0 } else { -1.0 };
                }
                if driving(r.gear) {
                    self.drive_gear = r.gear;
                }
                self.gear = r.gear;
                self.new_gear_steps = 0;
            }
        }

        // The knocks: the jerk, the speed's change along the ground in one step against its
        // change before; from the side the car is pushed away from
        self.since_hit += steps;
        self.since_bump += steps;
        match &p {
            Some(p) if !r.air && !p.air => {
                let dv = [v[0] - p.velocity[0], v[1] - p.velocity[1], v[2] - p.velocity[2]];
                let up = dot3(&dv, &r.up);
                let k = 1.0 / steps.max(1) as f32;
                let h: [f32; 3] = std::array::from_fn(|i| (dv[i] - up * r.up[i]) * k);
                let j: [f32; 3] = std::array::from_fn(|i| h[i] - self.accel[i]);
                let jerk = dot3(&j, &j).sqrt();
                let side = (dot3(&j, &r.right) / (jerk + 1e-6) * 1.5).clamp(-1.0, 1.0);
                let rising = r.touching && !p.touching && jerk > 0.5;
                self.recent_jerk *= 0.6f32.powi(steps);
                if jerk > self.recent_jerk {
                    self.recent_jerk = jerk;
                    self.recent_side = side;
                }
                // touching a car or a wall: a jerk from a third of a knock's is a body's blow
                // (at the touch's start only: along a wall the push and the scrape play)
                let contact = (r.touching || p.touching) && self.scrape_readings < 3 && jerk > f.knock * 0.3;
                // a light knock (something run over): its own event
                if jerk > f.knock * 0.3 && jerk <= f.knock && !contact && !rising && self.since_hit > 9 && self.since_bump > 9 && self.speed > 5.0 {
                    self.bumps += 1;
                    self.since_bump = 0;
                    self.bump_side = side;
                }
                if (jerk > f.knock || rising || contact) && (self.since_hit > 9 || jerk > self.hit_strength * f.knock_full * 1.5) {
                    self.hits += 1;
                    self.since_hit = 0;
                    self.hit_strength = if jerk > f.knock { (jerk / f.knock_full).clamp(0.15, 1.0) } else { 0.1 };
                    if contact || rising {
                        // a car's or a wall's blow: at least a firm one
                        self.hit_strength = (0.35 + 0.65 * jerk / f.knock_full).clamp(0.35, 1.0);
                    }
                    self.hit_side = side;
                }
                for i in 0..3 {
                    self.accel[i] += (h[i] - self.accel[i]) * 0.5;
                }
            }
            _ => self.accel = [0.0; 3],
        }
        self.scrape_readings = if r.touching { self.scrape_readings + 1 } else { 0 };

        // A side push (a car coming from the left, a wall leaned on): the acceleration across
        // the car beyond the cornering's, while it touches something
        self.push = 0.0;
        if let Some(p) = &p
            && r.touching
            && !r.air
        {
            let w = cross(&p.forward, &r.forward).map(|c| c / dt);
            let centripetal = cross(&w, &v);
            let a: [f32; 3] = std::array::from_fn(|i| self.accel[i] * 60.0 - centripetal[i]);
            self.push = dot3(&a, &r.right).clamp(-60.0, 60.0);
        }

        // The wheels' jolts: each wheel's speed along the car's up against the body's, changed
        // since the last step, what the four share taken off. Not in the air nor at the landing
        let mut body = [0.0f32; 3];
        for k in 4..8 {
            for i in 0..3 {
                body[i] += r.points[k][i] * 0.25;
            }
        }
        let mut hv = [0.0f32; 4];
        let mut jolt = [0.0f32; 4];
        let mut shared = 0.0;
        for w in 0..4 {
            let d: [f32; 3] = std::array::from_fn(|i| r.points[w][i] - body[i]);
            let height = dot3(&d, &r.up);
            hv[w] = if p.is_some() { (height - self.last_height[w]) / dt } else { 0.0 };
            self.last_height[w] = height;
            jolt[w] = if self.hv_valid { hv[w] - self.hv[w] } else { 0.0 };
            shared += jolt[w] * 0.25;
        }
        let settled = p.is_some_and(|p| !p.air) && self.hv_valid && !r.air && self.air_frames == 0;
        self.hv = hv;
        self.hv_valid = p.is_some() && !r.air;
        if settled {
            for w in 0..4 {
                let j = jolt[w] - shared;
                if !(j > -20.0 && j < 20.0) || !r.wheel_ground[w] {
                    continue;
                }
                let floor = f.jolt_floor;
                let mut impulse = if j > floor {
                    j - floor
                } else if j < -floor {
                    (j + floor) * 0.4
                } else {
                    continue;
                };
                impulse *= 0.06;
                if w < 2 {
                    // a front wheel: the steering to its side (a kerb under the left one turns it left)
                    let side = if w == 0 { 1.0 } else { -1.0 };
                    self.kick_total += (side * impulse.abs() * if impulse > 0.0 { 1.0 } else { 0.4 }) as f64;
                }
                self.jolt_total += (impulse.abs() * if w < 2 { 1.0 } else { 0.6 }) as f64;
            }
        }

        // The ground: under each wheel (the front ones the most), else the materials touched
        let (mut weight, mut loose, mut hard, mut asphalt) = ([0.0f32; 2], [0.0f32; 2], [0.0f32; 2], [0.0f32; 2]);
        self.ground = false;
        for w in 0..4 {
            if !r.wheel_ground[w] {
                continue;
            }
            self.ground = true;
            let m = r.wheel_material[w];
            if m < 0 {
                continue;
            }
            let share = if w < 2 { 1.0 } else { 0.4 };
            let side = if w == 0 || w == 2 { 0 } else { 1 };
            let kind = m & 0xf;
            weight[side] += share;
            loose[side] += share * (kind == MAT_LOOSE) as i32 as f32;
            asphalt[side] += share * (kind == MAT_ASPHALT) as i32 as f32;
            hard[side] += share * (kind != MAT_LOOSE && kind != MAT_ASPHALT) as i32 as f32;
        }
        if f.wheel_material == 0 && r.materials > 0 && self.ground {
            for &m in &r.material[..r.materials] {
                let kind = m & 0xf;
                for side in 0..2 {
                    weight[side] += 1.0;
                    loose[side] += (kind == MAT_LOOSE) as i32 as f32;
                    asphalt[side] += (kind == MAT_ASPHALT) as i32 as f32;
                    hard[side] += (kind != MAT_LOOSE && kind != MAT_ASPHALT) as i32 as f32;
                }
            }
        }
        for side in 0..2 {
            let k = if weight[side] > 0.0 { 1.0 / weight[side] } else { 0.0 };
            self.loose[side] = loose[side] * k;
            self.hard[side] = hard[side] * k;
            self.asphalt[side] = if weight[side] > 0.0 { asphalt[side] * k } else if self.ground { 1.0 } else { 0.0 };
        }

        // A thing of the track hit (the game's count changed): its weight by The Fast and the
        // Furious' damage, a firm one in the others; its side the jerk's of these steps
        if let Some(p) = &p
            && r.objects != p.objects
            && (!f.objects_damage || r.objects > p.objects)
            && self.speed > 2.0
        {
            self.object_hits += 1;
            let amount = r.objects.wrapping_sub(p.objects);
            self.object_strength = if f.objects_damage { (0.35 + 0.1 * (amount as f32 / 50.0).log2()).clamp(0.35, 1.0) } else { 0.6 };
            self.object_side = self.recent_side * (self.recent_jerk / (f.knock * 0.3)).clamp(0.0, 1.0);
            if self.since_bump == 0 {
                self.bumps -= 1; // its jerk counted as a light knock above: the thing's thud instead
            }
            self.since_bump = 0;
        }

        // The nitro fired
        if r.nitro && !self.was_nitro {
            self.nitros += 1;
        }
        self.was_nitro = r.nitro;

        self.last = *r;
        self.valid = true;
    }
}

/// The effects of one tick (+ to the left for the constant and the spring's centre).
#[derive(Clone, Copy, Default, PartialEq)]
struct Out {
    constant: f32,
    spring: f32,
    spring_centre: f32,
    spring_saturation: f32,
    damper: f32,
    sine: f32,
    period_ms: i32,
}

impl Out {
    /// A vibration offered: the strongest of a tick is the one the wheel's sine plays.
    fn offer_sine(&mut self, strength: f32, period_ms: f32) {
        if strength <= self.sine || strength <= 0.0 {
            return;
        }
        self.sine = strength;
        self.period_ms = period_ms.clamp(4.0, 1000.0) as i32;
    }
}

/// The effects' own state, the events since the last ticks.
#[derive(Default)]
struct Fx {
    last: Option<Instant>,
    seed: u32,
    noise: f32,
    slide_smooth: f32,
    lat_smooth: f32,
    weight_smooth: f32,
    air_smooth: f32,
    rpm_smooth: f32,
    still_smooth: f32,
    shifts: i32,
    hits: i32,
    landings: i32,
    bumps: i32,
    nitros: i32,
    object_hits: i32,
    shift_at: Option<Instant>,
    hit_at: Option<Instant>,
    land_at: Option<Instant>,
    bump_at: Option<Instant>,
    nitro_at: Option<Instant>,
    object_at: Option<Instant>,
    object_strength: f32,
    object_side: f32,
    bump_side: f32,
    boost_smooth: f32,
    nitro_smooth: f32,
    shift_sign: f32,
    hit_strength: f32,
    hit_side: f32,
    land_strength: f32,
    kick_total: f64,
    jolt_total: f64,
    kick: f32,
    jolt: f32,
    push_smooth: f32,
    rpm_last: f32,
    rev_kick: f32,
    /// The game's own centring by the speed (1 out of the race).
    game_scale: f32,
    sliding: bool,
    boosting: bool,
    events_logged: u32,
}

/// Milliseconds since `at`, `None` when never.
fn since(now: Instant, at: Option<Instant>) -> Option<f32> {
    at.map(|at| now.saturating_duration_since(at).as_secs_f32() * 1000.0)
}

impl Fx {
    fn event(&mut self, text: std::fmt::Arguments) {
        if self.events_logged < 100 {
            self.events_logged += 1;
            log!("rawthrills: ffb: {text}");
        }
    }

    fn noise_step(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }

    /// The effects at `now` (about 100 times a second).
    fn effects(&mut self, f: &CarFields, s: &CarState, now: Instant) -> Out {
        let mut out = Out::default();
        let dt = self.last.map_or(0.01, |at| now.saturating_duration_since(at).as_secs_f32().clamp(0.0, 0.1));
        self.last = Some(now);
        if self.seed == 0 {
            self.seed = 0x9e3779b9;
        }
        if !s.valid {
            // Out of a race: nothing added, the events since then not played at the next one
            (self.shifts, self.hits, self.landings, self.bumps, self.nitros, self.object_hits) =
                (s.shifts, s.hits, s.landings, s.bumps, s.nitros, s.object_hits);
            (self.kick_total, self.jolt_total) = (s.kick_total, s.jolt_total);
            (self.shift_at, self.hit_at, self.land_at, self.bump_at, self.nitro_at, self.object_at) = (None, None, None, None, None, None);
            (self.boost_smooth, self.nitro_smooth) = (0.0, 0.0);
            (self.slide_smooth, self.lat_smooth, self.weight_smooth, self.air_smooth, self.rpm_smooth, self.still_smooth) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            (self.kick, self.jolt, self.push_smooth, self.rev_kick, self.rpm_last) = (0.0, 0.0, 0.0, 0.0, 0.0);
            self.game_scale = 1.0;
            return out;
        }
        let r = &s.last;
        let (steering, drift, road, engine) = (gain(Gain::Steering), gain(Gain::Drift), gain(Gain::Road), gain(Gain::Engine));
        let (kerbs, impacts) = (gain(Gain::Kerbs), gain(Gain::Impacts));
        let pace = (s.speed / 60.0).clamp(0.0, 1.0); // 60 m/s, 216 km/h: full
        let mut left = 0.0f32;
        // In the air nothing of these: faded out within 30 ms
        self.air_smooth += (if r.air { 1.0 } else { 0.0 } - self.air_smooth) * (dt / 0.03).min(1.0);
        let grounded = 1.0 - self.air_smooth;

        // The steering's weight: light when slow, heavier with the speed and in a fast corner,
        // lighter on loose ground; at a standstill the tyres' friction on the ground
        let loose_front = (s.loose[0] + s.loose[1]) * 0.5;
        self.lat_smooth += (s.lat_g - self.lat_smooth) * (dt / 0.15).min(1.0);
        let grip = 1.0 - 0.3 * loose_front;
        let weight = (0.04 + 0.36 * pace.powf(0.7) + 0.10 * (self.lat_smooth / 2.0).clamp(0.0, 1.0)) * grip;
        self.weight_smooth += (weight - self.weight_smooth) * (dt / 0.15).min(1.0);
        out.spring = steering * self.weight_smooth * grounded;
        let still = (1.0 - s.speed / 4.0).clamp(0.0, 1.0);
        self.still_smooth += (still * still - self.still_smooth) * (dt / 0.3).min(1.0);
        // standing (the start's countdown) the tyres scrub on the ground: a heavy damper
        out.damper = steering * (0.04 + 0.08 * pace + 0.30 * self.still_smooth) * grounded;
        // The game's own centring, the same at any speed: lighter when slow, heavier fast
        self.game_scale = 1.0 + steering.min(1.0) * (0.5 * pace.powf(0.7) - 0.4) * grounded;

        // A slide: the wheel drawn towards the counter-steer, from 2 degrees, full at
        // slide_full; a spin (past 70 degrees) let go. The spring's centre moved there
        self.slide_smooth += (if r.air { 0.0 } else { s.slide } - self.slide_smooth) * (dt / 0.06).min(1.0);
        let angle = self.slide_smooth.abs();
        let slide = ((angle - 2.0) / (f.slide_full - 2.0)).clamp(0.0, 1.0) * ((80.0 - angle) / 10.0).clamp(0.0, 1.0);
        if !self.sliding && slide > 0.5 && s.speed > 6.0 {
            let (degrees, kmh) = (self.slide_smooth, s.speed * 3.6);
            self.event(format_args!("slide {degrees:.0} degrees at {kmh:.0} km/h"));
        }
        self.sliding = if slide > 0.5 { true } else if slide < 0.1 { false } else { self.sliding };
        if slide > 0.0 && drift > 0.0 && s.speed > 6.0 {
            let counter = if self.slide_smooth > 0.0 { -1.0 } else { 1.0 }; // the path to the right: steer right (-)
            out.spring += drift * 0.12 * slide * grounded;
            out.spring_centre = counter * drift.min(2.0) * 0.35 * slide;
            left += counter * drift * 0.12 * slide * grounded;
            out.offer_sine(drift * 0.05 * slide * pace * grounded, 30.0); // the tyres' scrub
            out.spring -= steering * 0.25 * slide * self.weight_smooth; // the front lighter in a slide
        }
        out.spring_saturation = (out.spring * 1.6).clamp(0.0, 1.0);

        // The ground, at the speed it is crossed
        let roll = (s.speed / 25.0).min(1.0);
        if s.ground && !r.air {
            let loose = s.loose[0].max(s.loose[1]);
            let hard = s.hard[0].max(s.hard[1]);
            let asphalt = s.asphalt[0].max(s.asphalt[1]);
            out.offer_sine(road * roll * loose * 0.12, 45.0);
            out.offer_sine(road * roll * hard * 0.035, 30.0); // some other hard ground, coarser
            out.offer_sine(road * 0.014 * pace * asphalt, 22.0); // the asphalt's grain
            // The loose ground's bumps, filtered noise; the pull to the side that is in it
            let n = self.noise_step();
            self.noise += (n - self.noise) * (dt / 0.05).min(1.0);
            left += road * roll * loose * 0.10 * self.noise;
            left += road * roll * (s.loose[0] - s.loose[1]) * 0.08;
            out.damper += road * roll * loose * 0.04;
        }

        // The kerbs and the bumps: each wheel's knocks, fading within some 60 ms; their shake 100 ms
        let kick = (s.kick_total - self.kick_total) as f32;
        let jolt = (s.jolt_total - self.jolt_total) as f32;
        (self.kick_total, self.jolt_total) = (s.kick_total, s.jolt_total);
        self.kick = (self.kick * (-dt / 0.06).exp() + kick).clamp(-0.6, 0.6);
        self.jolt = (self.jolt * (-dt / 0.10).exp() + jolt * 1.2).clamp(0.0, 0.6);
        left += kerbs * self.kick;
        out.offer_sine(kerbs * self.jolt, 25.0);

        // The engine: its revs shake the wheel at 12 Hz idling to 50 Hz at the top, more on the
        // throttle and standing. Revved standing or slow (the start's countdown), the engine's
        // torque rocks the car: the wheel jerked to the left. The rev limiter buzzes
        self.rpm_smooth += (r.rpm - self.rpm_smooth) * (dt / 0.1).min(1.0);
        let rise = if self.rpm_last > 0.0 && dt > 0.0 { (r.rpm - self.rpm_last) / dt } else { 0.0 };
        if dt > 0.0 {
            self.rpm_last = r.rpm;
        }
        let slow = 1.0 - (s.speed / 6.0).min(1.0);
        if rise > 3000.0 {
            self.rev_kick += ((rise - 3000.0) / 30000.0).min(0.05) * (0.3 + 0.7 * slow);
        }
        self.rev_kick = (self.rev_kick * (-dt / 0.12).exp()).clamp(0.0, 0.28);
        left += engine * self.rev_kick * grounded;
        if self.rpm_smooth > 400.0 && grounded > 0.0 {
            let revs = ((self.rpm_smooth - 500.0) / 7000.0).clamp(0.0, 1.0);
            let shake = engine * ((0.04 + 0.06 * revs + 0.06 * r.throttle) * (1.0 - 0.5 * pace) + 0.06 * revs * self.still_smooth) * grounded;
            out.offer_sine(shake, 1000.0 / (12.0 + 38.0 * revs));
            let limiter = r.rev_limit * 0.96;
            if r.rpm > limiter && r.throttle > 0.5 {
                out.offer_sine(engine * 0.04 * ((r.rpm - limiter) / (r.rev_limit * 0.04)).min(1.0) * grounded, 16.0);
            }
        }
        // A gear change: the drivetrain's jolt, a swing there and back (90 ms) and a knock (120 ms)
        if s.shifts != self.shifts {
            self.shifts = s.shifts;
            self.shift_at = Some(now);
            self.shift_sign = s.shift_sign;
            self.event(format_args!("gear {}", r.gear));
        }
        if let Some(t) = since(now, self.shift_at).filter(|t| *t < 120.0) {
            if t < 90.0 {
                left += engine * 0.28 * self.shift_sign * (t * 2.0 * std::f32::consts::PI / 90.0).sin();
            }
            out.offer_sine(engine * 0.30 * (-t / 50.0).exp(), 25.0);
        }

        // A boost (double gas, the start's): the car shaking as it surges, by its rise
        let boosting = r.boost > 0.0;
        if !self.boosting && boosting {
            self.event(format_args!("boost (double gas or the start's)"));
        }
        self.boosting = boosting;
        let target = if boosting { 0.5 + r.boost.clamp(0.0, 0.5) } else { 0.0 };
        self.boost_smooth += (target - self.boost_smooth) * (dt / 0.08).min(1.0);
        if self.boost_smooth > 0.01 {
            out.offer_sine(engine * 0.16 * self.boost_smooth * grounded, 28.0);
        }
        // The nitro: a hard kick as it fires (200 ms), then a strong shake while it burns
        if s.nitros != self.nitros {
            self.nitros = s.nitros;
            self.nitro_at = Some(now);
            let kmh = s.speed * 3.6;
            self.event(format_args!("nitro at {kmh:.0} km/h"));
        }
        self.nitro_smooth += (if r.nitro { 1.0 } else { 0.0 } - self.nitro_smooth) * (dt / 0.1).min(1.0);
        if self.nitro_smooth > 0.01 {
            out.offer_sine(engine * 0.30 * self.nitro_smooth * grounded, 20.0);
        }
        if let Some(t) = since(now, self.nitro_at).filter(|t| *t < 200.0) {
            out.offer_sine(engine * 0.55 * (-t / 90.0).exp(), 40.0);
        }

        // The knocks (a car's, a wall's): the wheel shoved hard from the obstacle's side, in
        // within 20 ms, out over some 200 ms, and a low thud
        if s.hits != self.hits {
            self.hits = s.hits;
            self.hit_at = Some(now);
            (self.hit_strength, self.hit_side) = (s.hit_strength, s.hit_side);
            let (strength, side, kmh) = (s.hit_strength, s.hit_side, s.speed * 3.6);
            self.event(format_args!("knock {strength:.2} from the {} ({side:.2}) at {kmh:.0} km/h", if side > 0.0 { "left" } else { "right" }));
        }
        if let Some(t) = since(now, self.hit_at).filter(|t| *t < 600.0) {
            // pushed to the right (side > 0): the obstacle on the left, the wheel knocked left
            left += impacts * (0.5 + 0.5 * self.hit_strength) * self.hit_side * (1.0 - (-t / 20.0).exp()) * (-t / 200.0).exp();
            out.offer_sine(impacts * 0.5 * self.hit_strength * (-t / 140.0).exp(), 50.0);
        }
        // A light knock (something run over): a short thud from its side, 120 ms
        if s.bumps != self.bumps {
            self.bumps = s.bumps;
            self.bump_at = Some(now);
            self.bump_side = s.bump_side;
            let kmh = s.speed * 3.6;
            self.event(format_args!("light knock from the {} at {kmh:.0} km/h", if s.bump_side > 0.0 { "left" } else { "right" }));
        }
        if let Some(t) = since(now, self.bump_at).filter(|t| *t < 150.0) {
            left += impacts * 0.30 * self.bump_side * (-t / 50.0).exp();
            out.offer_sine(impacts * 0.30 * (-t / 60.0).exp(), 25.0);
        }
        // A thing of the track hit: a thud from its side, out in some 120 ms, its clatter 350 ms
        if s.object_hits != self.object_hits {
            self.object_hits = s.object_hits;
            self.object_at = Some(now);
            self.object_strength = s.object_strength;
            // nearly head on: the wheel knocked to either side, as a real one is
            self.object_side = if s.object_side.abs() >= 0.3 {
                s.object_side
            } else if self.noise_step() > 0.0 {
                0.3
            } else {
                -0.3
            };
            let (strength, side, kmh) = (s.object_strength, s.object_side, s.speed * 3.6);
            let from = if side.abs() < 0.3 { "front" } else if side > 0.0 { "left" } else { "right" };
            self.event(format_args!("a thing hit, {strength:.2}, from the {from} ({side:.2}) at {kmh:.0} km/h"));
        }
        if let Some(t) = since(now, self.object_at).filter(|t| *t < 350.0) {
            left += impacts * (0.25 + 0.45 * self.object_strength) * self.object_side * (1.0 - (-t / 15.0).exp()) * (-t / 120.0).exp();
            out.offer_sine(impacts * 0.45 * self.object_strength * (-t / 100.0).exp(), 30.0);
        }
        // Pushed from the side while touching: the wheel pushed towards the obstacle, in 50 ms
        self.push_smooth += (s.push - self.push_smooth) * (dt / 0.05).min(1.0);
        left += impacts * (self.push_smooth / 25.0).clamp(-0.7, 0.7);
        if s.scrape_readings >= 3 && s.speed > 3.0 {
            out.offer_sine(impacts * (0.04 + 0.06 * pace) * (r.contact / 0.2).clamp(0.5, 1.5), 18.0);
        }
        // A landing: a thud (150 ms), the wheel's weight back
        if s.landings != self.landings {
            self.landings = s.landings;
            self.land_at = Some(now);
            self.land_strength = s.landing_strength;
            let strength = s.landing_strength;
            self.event(format_args!("landing {strength:.2}"));
        }
        if let Some(t) = since(now, self.land_at).filter(|t| *t < 300.0) {
            out.offer_sine(kerbs * 0.4 * self.land_strength * (-t / 90.0).exp(), 40.0);
            out.damper += kerbs * 0.2 * self.land_strength * (-t / 150.0).exp();
        }

        out.constant = left.clamp(-1.0, 1.0);
        out.spring = out.spring.clamp(0.0, 1.0);
        out.spring_centre = out.spring_centre.clamp(-1.0, 1.0);
        out.damper = out.damper.clamp(0.0, 1.0);
        out.sine = out.sine.clamp(0.0, 1.0);
        out
    }
}

/// The player's race: the race mode (and its start's countdown's) after a choice of the
/// player's (track, upgrades), not the attract's demo race (entered from mode 0, no choice).
struct RaceWatch {
    chosen: bool,
}

impl RaceWatch {
    fn player_race(&mut self, f: &CarFields) -> bool {
        let mode = unsafe { std::ptr::read_volatile(f.mode as *const i32) };
        if f.select.contains(&mode) {
            self.chosen = true;
        } else if mode == 0 {
            self.chosen = false;
        }
        self.chosen && (mode == f.race || mode == f.start)
    }
}

fn scaled(v: f32) -> i32 {
    (v.clamp(-1.0, 1.0) * output::FFB_MAX as f32).round() as i32
}

/// The values last sent to the launcher, and when (sent again every second, a launcher
/// connecting late).
struct Sent {
    values: [Option<i32>; 7],
    at: [Instant; 7],
}

impl Sent {
    fn send(&mut self, slot: usize, id: u16, value: i32, now: Instant) {
        if self.values[slot] != Some(value) || now.saturating_duration_since(self.at[slot]) > Duration::from_secs(1) {
            send_output(0, id, value);
            self.values[slot] = Some(value);
            self.at[slot] = now;
        }
    }
}

/// The thread: the car read, the effects played with the game's own force.
fn run(f: &'static CarFields) {
    let mut state = CarState::new();
    let mut fx = Fx { game_scale: 1.0, ..Default::default() };
    let mut race = RaceWatch { chosen: false };
    let mut step_at = Instant::now();
    let mut frozen: Option<u32> = None; // the steps of a car whose physics stopped
    let mut sent = Sent { values: [None; 7], at: [Instant::now(); 7] };
    let mut last = Out::default();
    loop {
        let now = Instant::now();
        let in_race = race.player_race(f);
        match in_race.then(|| read_car(f)).flatten() {
            Some(r) => {
                if Some(r.steps) != frozen && (!state.valid || r.steps != state.last.steps) {
                    state.take(f, &r);
                    step_at = now;
                    frozen = None;
                } else if state.valid && now.saturating_duration_since(step_at) > Duration::from_millis(200) {
                    // the physics stopped (a pause, the loading's last car): nothing played from it
                    frozen = Some(r.steps);
                    state.reset();
                }
            }
            None => {
                frozen = None;
                state.reset();
            }
        }
        let o = fx.effects(f, &state, now);
        let game = f32::from_bits(GAME_FORCE.load(Ordering::Relaxed));
        let force = (game * gain(Gain::Game) * fx.game_scale + o.constant).clamp(-1.0, 1.0);
        // + to the left here, + to the right for the launcher
        sent.send(0, output::FFB_CONSTANT, -scaled(force), now);
        // The conditions sent when changed enough to be felt
        let moved = |a: f32, b: f32| (a - b).abs() >= 0.005 || (a == 0.0) != (b == 0.0);
        if moved(o.spring, last.spring) || moved(o.spring_centre, last.spring_centre) || moved(o.damper, last.damper) {
            (last.spring, last.spring_centre, last.spring_saturation, last.damper) = (o.spring, o.spring_centre, o.spring_saturation, o.damper);
        }
        sent.send(1, output::FFB_SPRING, scaled(last.spring), now);
        sent.send(2, output::FFB_SPRING_CENTER, -scaled(last.spring_centre), now);
        sent.send(3, output::FFB_SPRING_SATURATION, if last.spring > 0.0 { scaled(last.spring_saturation) } else { output::FFB_MAX }, now);
        sent.send(4, output::FFB_DAMPER, scaled(last.damper), now);
        if (o.sine - last.sine).abs() >= 0.003
            || (o.sine == 0.0) != (last.sine == 0.0)
            || (o.sine > 0.0 && (o.period_ms - last.period_ms).abs() * 10 > last.period_ms)
        {
            (last.sine, last.period_ms) = (o.sine, o.period_ms);
        }
        if last.sine > 0.0 {
            sent.send(5, output::FFB_VIBRATION_PERIOD, last.period_ms, now);
        }
        sent.send(6, output::FFB_VIBRATION, scaled(last.sine), now);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"))
}

/// Starts the physics force feedback of `game` (`fnf`, `drift`, `supercars`) when
/// `WAL_RAWTHRILLS_FFB_PHYSICS` is on and the build is the one measured.
pub(crate) fn init(game: &str) {
    let Some(f) = FIELDS.iter().find(|f| f.name.eq_ignore_ascii_case(game)) else { return };
    if !on("WAL_RAWTHRILLS_FFB_PHYSICS") {
        return;
    }
    if !matches(f.check) {
        log!("{}: unexpected code reading its player's car: no physics force feedback", f.name);
        return;
    }
    let gains = GAINS.get_or_init(|| {
        GAIN_KEYS.map(|k| {
            std::env::var(format!("WAL_RAWTHRILLS_FFB_PHYSICS_{k}"))
                .ok()
                .and_then(|v| v.trim().parse::<i32>().ok())
                .map_or(1.0, |g| g.clamp(0, 200) as f32 / 100.0)
        })
    });
    PHYSICS.store(true, Ordering::Relaxed);
    let list = GAIN_KEYS.iter().zip(gains).map(|(k, g)| format!("{} {:.0}%", k.to_ascii_lowercase(), g * 100.0)).collect::<Vec<_>>().join(", ");
    log!("{}: physics force feedback on ({list})", f.name);
    // its 10 ms ticks: Windows' timer at 1 ms (15.6 ms by default)
    unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };
    std::thread::spawn(move || run(f));
}
