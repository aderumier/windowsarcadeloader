//! Monster Eye 5D: the battle HUD and the stage select, drawn by the payload over the picture.
//!
//! Their pictures (NGUI atlases and fonts, sharedassets129-131) are in the encrypted files: the
//! game runs their code but nothing shows. Drawn here after the cabinet's screens (a video of the
//! game): each player's score at the top (a dark plate, `SCORE` on its outer end), the life bar at
//! the bottom (blue for player 1, pink for player 2) over the EP gauge (a segment per 100 EP, the
//! weapon's special shots), and the stage select: its title, `Shoot to select`, the countdown and
//! a card per stage (Ocean Park 1-2, Forest Train 3, Chinatown 1-1, Central Station 4-1, the
//! sealed letter of the last stage 5), dimmed when it cannot be chosen. A shot on a card enters
//! its stage (`UISelectStageLogic.Enter`), as the cabinet's buttons did.
//!
//! The game's values are read on Unity's main thread (each `AcquireCoinStates`, at most every
//! 50 ms): `StageManager`'s stage, `PlayerManager`'s players (HP out of 1000, EP, MaxEP),
//! `ScoreManager`'s scores and `UISelectStageLogic`'s choosable stages and countdown. The drawing
//! (Direct3D 9, before each `Present`) makes a picture of each part again when its values change.
//!
//! The big monsters' weak points (`WeaknessHitframe`, shot to break the monster's attack): the
//! game shows them with `WeaknessHitframeHUDTracker`s (NGUI `HunterUIHitFrame`s, whose atlas
//! the rebuild writes again: the game draws and animates them itself). With
//! `WAL_MONSTEREYE_WEAK_RINGS=1` (a copy rebuilt without that atlas) they are drawn here each
//! frame, at the hit frame's circle on the screen (`GetProjectCircle`, the same circle the shots
//! are tested against): an empty circle, green, yellow under 3 s left and red under 1 s.
//!
//! The continue screen and game over (lost too: the paused picture looked frozen): a band with
//! `CONTINUE?`, the seconds left (`GamePlayStage.m_continueTime`) and `PRESS START` or `INSERT
//! COIN`, over the dead player's half while the other plays; `GAME OVER`. A player's HP going down
//! flashes the picture's edges red (the claws and bites pictures are lost).
//!
//! The quick-time events (`QTEManager`, its `UIQte` lost: the door held shut in Stage 4-1 gave no
//! cue at all): the cabinet's BUTTON EVENT or MOTION EVENT warning as it starts, each player's countdown
//! ring, what to do (`MASH START!`, `PULL TRIGGER!`) and the mashing meter against its goal;
//! CLEAR! or MISSED.
//!
//! The stage's results (`GamePlayStage` in `RESULT`, its `UIInGameResult` lost: the last picture
//! stood still 3 s): STAGE CLEAR and each player's score.
//!
//! The boss's life (`CombatObjectTopHPDisplayer`, its `UIHpEnergyLv` bar lost): a long bar across
//! the top between the score plates, the life just lost red a moment.
//! `WAL_MONSTEREYE_HUD=0`: none of it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use wal_payload_common::d3d9_quads::{Image, draw_over, lost, quad, release, state_block, texture, update_texture};
use wal_payload_common::{crosshair, gun, log, screenshot};

type P = *mut c_void;

/// `GameStage`.
const SELECT_STAGE: i32 = 12;
const GAME_PLAY: i32 = 14;
const GAME_OVER: i32 = 16;
/// `PlayerState.DEAD`, `CoinMode.FREE_PLAY`.
const DEAD: i32 = 0x20;
const FREE_PLAY: i32 = 1;
/// `GameSubStage`: the cut scenes (no HUD) and the loading.
const SUB_CUTSCENE: i32 = 1;
const SUB_CUTSCENE_3RD: i32 = 2;
const SUB_LOAD: i32 = 6;
/// `PlayerController.PLAYER_MAX_HP`, `WeaponManager.MAX_PER_ENERGY_UNIT`.
const MAX_HP: f32 = 1000.0;
const EP_UNIT: f32 = 100.0;

#[derive(Clone, Copy, Default, PartialEq)]
struct Player {
    joined: bool,
    hp: f32,
    ep: f32,
    max_ep: f32,
    score: i32,
}

#[derive(Clone, Default, PartialEq)]
struct Select {
    /// The stages that can be chosen (`StageNumber`).
    open: Vec<i32>,
    /// The stages played (cleared: their boss's stamp on the card).
    played: Vec<i32>,
    /// The countdown.
    time: i32,
    /// The card under each player's gun.
    hover: [Option<usize>; 2],
}

#[derive(Clone, Default, PartialEq)]
struct Shown {
    battle: bool,
    players: [Player; 2],
    select: Option<Select>,
    /// Each dead player's continue countdown (seconds left).
    cont: [Option<i32>; 2],
    /// Free play: a continue is the start button's, not a coin's.
    free_play: bool,
    /// The game over screen (3 s after the countdown ran out).
    game_over: bool,
    /// A quick-time event (`QTEManager`): its pictures (`UIQte`) are lost.
    qte: Option<Qte>,
    /// The boss's life (`CombatObjectTopHPDisplayer`s shown: their HP over their max HP), of
    /// `BOSS_STEPS`.
    boss: Option<u16>,
    /// The stage's results (`GamePlayStage` in `RESULT`: its `UIInGameResult` lost, the last
    /// picture stood still 3 s): each joined player's score.
    result: Option<[Option<i32>; 2]>,
}

const BOSS_STEPS: f32 = 400.0;
/// The boss bar's red trail (the life just lost), falling to the life in this many seconds.
static BOSS_TRAIL: Mutex<Option<(f32, Instant)>> = Mutex::new(None);

/// A player's part of a quick-time event.
#[derive(Clone, Copy, Default, PartialEq)]
struct QtePlayer {
    on: bool,
    /// `QTEInputType`: 20 action button, 25 trigger, 26 either, 4 9 10 13 22 the dual camera's
    /// motions (the action button for the payload).
    input: i32,
    /// Seconds left and the time left's share of the event (of `QTE_STEPS`).
    left: i32,
    share: u8,
    /// 0 playing, 1 done, 2 failed.
    done: u8,
}

#[derive(Clone, Default, PartialEq)]
struct Qte {
    /// The event's first moments: the cabinet's warning, BUTTON EVENT or (the dual camera's
    /// motions) MOTION EVENT. (`QTE_TUTORIAL` is raised long before, the whole fight before it.)
    warning: Option<bool>,
    players: [QtePlayer; 2],
    /// A mashing event (`BATTER`): the meter's share of its goal (of `QTE_STEPS`).
    batter: Option<u8>,
}

const QTE_STEPS: f32 = 40.0;

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// A weak point open: its circle (a share of the picture's width and height, the radius of its
/// height) and colour (`HitFrameColor`: 0 green, 1 yellow, 2 red).
#[derive(Clone, Copy, PartialEq)]
struct Weak {
    x: f32,
    y: f32,
    r: f32,
    color: u8,
}
/// The weak points drawn at most.
const MAX_WEAK: usize = 8;

static WEAK: Mutex<Vec<Weak>> = Mutex::new(Vec::new());
/// The last hit taken (a player's HP down): the hurt flash's start.
static HURT: Mutex<Option<Instant>> = Mutex::new(None);
/// The hurt flash's length and its steps of fading.
const HURT_TIME: f32 = 0.6;
const HURT_STEPS: f32 = 8.0;
static ON: AtomicBool = AtomicBool::new(false);
static CROSSHAIR: AtomicBool = AtomicBool::new(false);
/// The payload's own weak point rings (`WAL_MONSTEREYE_WEAK_RINGS=1`): for a game copy rebuilt
/// before the weak point ring's atlas (tools/monster-eye's `Atlases()`), which the game draws
/// itself.
static WEAK_RINGS: AtomicBool = AtomicBool::new(false);
/// The payload's own score plates, life and energy gauges, boss life, continue banners and stage
/// results (`WAL_MONSTEREYE_SCORES=1`, `WAL_MONSTEREYE_BARS=1`,
/// `WAL_MONSTEREYE_BOSS_BAR=1`, `WAL_MONSTEREYE_CONTINUE=1`, `WAL_MONSTEREYE_RESULT=1`): for a
/// game copy rebuilt before the HUD's atlases and fonts (tools/monster-eye's MonsterEyeHud.cs),
/// which the game draws itself.
static SCORES: AtomicBool = AtomicBool::new(false);
static BARS: AtomicBool = AtomicBool::new(false);
static BOSS_BAR: AtomicBool = AtomicBool::new(false);
static CONTINUE: AtomicBool = AtomicBool::new(false);
static RESULT: AtomicBool = AtomicBool::new(false);

/// A stage's card on the select screen (1920x1080 design, centred on the picture).
struct Card {
    stage: i32,
    name: &'static str,
    /// The stage's boss, on its stamp once cleared.
    boss: &'static str,
    label: &'static str,
    rect: [f32; 4],
    /// The picture's colours (top, bottom): no picture of the place survived.
    tint: (u32, u32),
}

const CARDS: [Card; 5] = [
    Card { stage: 2, name: "OCEAN PARK", boss: "MYCTOPHIDAE", label: "STAGE 1-2", rect: [110.0, 230.0, 680.0, 590.0], tint: (0xFF3AA8D8, 0xFF0B2E52) },
    Card { stage: 4, name: "FOREST TRAIN", boss: "LUCANIDAE", label: "STAGE 3", rect: [710.0, 230.0, 1230.0, 570.0], tint: (0xFF7FA860, 0xFF1F2E16) },
    Card { stage: 1, name: "CHINATOWN", boss: "SCORPION", label: "STAGE 1-1", rect: [390.0, 615.0, 910.0, 935.0], tint: (0xFFD0584A, 0xFF3E120E) },
    Card { stage: 5, name: "CENTRAL STATION", boss: "RAFFLESIA", label: "STAGE 4-1", rect: [965.0, 615.0, 1510.0, 955.0], tint: (0xFFC8BCA8, 0xFF3A342C) },
    // the last stage: a sealed letter until the four others are cleared, then its card
    Card { stage: 6, name: "ADAM CITY", boss: "", label: "STAGE 5", rect: [1260.0, 210.0, 1810.0, 590.0], tint: (0xFF9AA4B0, 0xFF3A3228) },
];

pub fn init() {
    if std::env::var("WAL_MONSTEREYE_HUD").is_ok_and(|v| v.trim() == "0") {
        crosshair::init();
        return;
    }
    ON.store(true, Ordering::Relaxed);
    let on = |name: &str| std::env::var(name).is_ok_and(|v| v.trim() == "1");
    WEAK_RINGS.store(on("WAL_MONSTEREYE_WEAK_RINGS"), Ordering::Relaxed);
    SCORES.store(on("WAL_MONSTEREYE_SCORES"), Ordering::Relaxed);
    BARS.store(on("WAL_MONSTEREYE_BARS"), Ordering::Relaxed);
    BOSS_BAR.store(on("WAL_MONSTEREYE_BOSS_BAR"), Ordering::Relaxed);
    CONTINUE.store(on("WAL_MONSTEREYE_CONTINUE"), Ordering::Relaxed);
    RESULT.store(on("WAL_MONSTEREYE_RESULT"), Ordering::Relaxed);
    CROSSHAIR.store(crosshair::init_chained(), Ordering::Relaxed);
    screenshot::set_overlay(draw, reset);
    log!("monstereye: HUD and stage select drawn by the payload");
}

// --- the game's values (Unity's main thread) ---

/// The stage select's `UISelectStageLogic` (found again on each select screen).
static LOGIC: AtomicUsize = AtomicUsize::new(0);

/// Unity's main thread, each frame: the values read (every 50 ms), a shot on a card entered.
pub fn update() {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    static TRIGGERS: Mutex<[bool; 2]> = Mutex::new([false; 2]);
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let pressed: [bool; 2] = {
        let mut was = TRIGGERS.lock().unwrap();
        let now = [crate::monstereye::trigger_held(0), crate::monstereye::trigger_held(1)];
        let pressed = [now[0] && !was[0], now[1] && !was[1]];
        *was = now;
        pressed
    };
    let due = {
        let mut last = LAST.lock().unwrap();
        let due = last.is_none_or(|t| t.elapsed() >= Duration::from_millis(50));
        if due {
            *last = Some(Instant::now());
        }
        due
    };
    let battle = SHOWN.lock().unwrap().as_ref().is_some_and(|s| s.battle);
    let Some(m) = wal_payload_common::mono::mono() else { return };
    // the weak points move with their monster: read every frame
    let (weak, _) = if battle { weak_points(m, false) } else { Default::default() };
    {
        let mut shown = WEAK.lock().unwrap();
        if shown.len() != weak.len() {
            let (_, anchors) = weak_points(m, true);
            let list: Vec<String> = weak.iter().zip(anchors.iter()).map(|(w, a)| format!("{a} ({:.3}, {:.3}) r {:.3}", w.x, w.y, w.r)).collect();
            log!("monstereye: {} weak point(s) open: {}", weak.len(), list.join(", "));
        }
        *shown = weak;
    }
    if !due && !pressed.iter().any(|&p| p) {
        return;
    }
    let mut shown = read(m);
    // a hit taken: the game's hurt picture (`GetHurtUI.ShowPlayerHurtEffect`: claws, bites) is lost
    if let Some(before) = SHOWN.lock().unwrap().as_ref() {
        if (0..2).any(|i| before.players[i].joined && shown.players[i].joined && shown.players[i].hp < before.players[i].hp - 0.5) {
            *HURT.lock().unwrap() = Some(Instant::now());
        }
    }
    if let Some(select) = shown.select.as_mut() {
        for (p, hover) in select.hover.iter_mut().enumerate() {
            *hover = gun::gun_of_player_in_picture(p).and_then(card_at);
        }
        for p in 0..2 {
            let Some(card) = select.hover[p].filter(|_| pressed[p]) else { continue };
            let stage = CARDS[card].stage;
            // the profile's stage (`WAL_MONSTEREYE_STAGE`) is only the countdown's: a card shot
            // first wins (a mouse click on a card did nothing with the profile's default 4-1)
            if select.open.contains(&stage) {
                enter(m, stage);
            }
        }
    }
    *SHOWN.lock().unwrap() = Some(shown);
}


fn read(m: &wal_payload_common::mono::Mono) -> Shown {
    let acs = m.image("Assembly-CSharp");
    let null = std::ptr::null_mut();
    let call = |class: P, name: &str, this: P| -> P { m.invoke(m.method(class, name, 0), this, &mut []).unwrap_or(null) };
    let unboxed = |o: P| unsafe { o.cast::<u8>().add(wal_payload_common::mono::BOXED) };
    let int = |o: P| if o.is_null() { None } else { Some(unsafe { *unboxed(o).cast::<i32>() }) };
    let float = |o: P| if o.is_null() { 0.0 } else { unsafe { *unboxed(o).cast::<f32>() } };
    let singleton = |name: &str| -> P {
        let class = m.class_of_type_name(acs, &format!("SingletonClass`1[[{name}, Assembly-CSharp]]"));
        let at = m.static_addr(class, m.field(class, "s_singleton"));
        if at.is_null() { null } else { unsafe { *at.cast::<P>() } }
    };
    let mut shown = Shown::default();
    let sm = m.class(acs, "", "StageManager");
    let stages = singleton("StageManager");
    if stages.is_null() {
        return shown;
    }
    let stage = int(call(sm, "get_CurrentGameStage", stages)).unwrap_or(-1);
    let sub = int(call(sm, "get_CurrentGameSubStage", stages)).unwrap_or(0);
    if stage == GAME_PLAY && !matches!(sub, SUB_CUTSCENE | SUB_CUTSCENE_3RD | SUB_LOAD) {
        let (pm, pc) = (m.class(acs, "", "PlayerManager"), m.class(acs, "", "PlayerController"));
        let scores = singleton("ScoreManager");
        let score_class = m.class(acs, "", "ScoreManager");
        for (i, player) in shown.players.iter_mut().enumerate() {
            let mut index = i as i32;
            let mut args = [(&mut index as *mut i32).cast()];
            let p = m.invoke(m.method(pm, "GetPlayer", 1), null, &mut args).unwrap_or(null);
            if p.is_null() || int(call(pc, "get_IsInGame", p)).unwrap_or(0) & 0xff == 0 {
                continue;
            }
            let mut score = 0;
            if !scores.is_null() {
                let mut args = [(&mut index as *mut i32).cast()];
                let ps = m.invoke(m.method(score_class, "GetPlayerScore", 1), scores, &mut args).unwrap_or(null);
                if !ps.is_null() {
                    score = int(call(m.class_of(ps), "GetAllStagesScoreSum", ps)).unwrap_or(0);
                }
            }
            *player = Player {
                joined: true,
                hp: float(call(pc, "get_HP", p)),
                ep: float(call(pc, "get_EP", p)),
                max_ep: float(call(pc, "get_MaxEP", p)),
                score,
            };
        }
        shown.battle = shown.players.iter().any(|p| p.joined);
        // the dead players' continue countdown (`GamePlayStage.m_continueTime`): the game pauses
        // on the last death and its continue screen is lost with the other NGUI pictures
        let state = |i: usize| -> i32 {
            let mut index = i as i32;
            let mut args = [(&mut index as *mut i32).cast()];
            let p = m.invoke(m.method(pm, "GetPlayer", 1), null, &mut args).unwrap_or(null);
            if p.is_null() { 0 } else { int(call(pc, "get_CurrentState", p)).unwrap_or(0) }
        };
        let dead: Vec<bool> = (0..2).map(|i| shown.players[i].joined && state(i) == DEAD).collect();
        if dead.iter().any(|&d| d) {
            let gps = m.class(acs, "", "GamePlayStage");
            let current = unsafe { *stages.cast::<u8>().add(m.offset(m.field(sm, "m_stage_Internal"))).cast::<P>() };
            if !current.is_null() && !gps.is_null() && m.class_of(current) == gps {
                let left = unsafe { *current.cast::<u8>().add(m.offset(m.field(gps, "m_continueTime"))).cast::<f32>() };
                for (i, d) in dead.iter().enumerate() {
                    if *d && left >= 0.0 {
                        shown.cont[i] = Some(left.ceil() as i32);
                    }
                }
            }
            let coins = singleton("CoinManager");
            if !coins.is_null() {
                shown.free_play = int(call(m.class(acs, "", "CoinManager"), "get_CoinModeType", coins)) == Some(FREE_PLAY);
            }
        }
    }
    shown.game_over = stage == GAME_OVER;
    if stage == GAME_PLAY {
        shown.qte = qte(m, &shown.players);
        shown.boss = boss_life(m);
        // `GamePlayStage.State`: INIT, LOAD, INGAME, NEXTCUT, PRECUT, RESULT
        const RESULT: i32 = 5;
        let gps = m.class(acs, "", "GamePlayStage");
        let current = unsafe { *stages.cast::<u8>().add(m.offset(m.field(sm, "m_stage_Internal"))).cast::<P>() };
        if !current.is_null() && !gps.is_null() && m.class_of(current) == gps
            && unsafe { *current.cast::<u8>().add(m.offset(m.field(gps, "m_gameState"))).cast::<i32>() } == RESULT
        {
            let (pm, pc) = (m.class(acs, "", "PlayerManager"), m.class(acs, "", "PlayerController"));
            let scores = singleton("ScoreManager");
            let score_class = m.class(acs, "", "ScoreManager");
            let mut result = [None; 2];
            for (i, r) in result.iter_mut().enumerate() {
                let mut index = i as i32;
                let mut args = [(&mut index as *mut i32).cast()];
                let p = m.invoke(m.method(pm, "GetPlayer", 1), null, &mut args).unwrap_or(null);
                if p.is_null() || int(call(pc, "get_IsInGame", p)).unwrap_or(0) & 0xff == 0 || scores.is_null() {
                    continue;
                }
                let mut args = [(&mut index as *mut i32).cast()];
                let ps = m.invoke(m.method(score_class, "GetPlayerScore", 1), scores, &mut args).unwrap_or(null);
                *r = Some(if ps.is_null() { 0 } else { int(call(m.class_of(ps), "GetAllStagesScoreSum", ps)).unwrap_or(0) });
            }
            shown.result = Some(result);
        }
    }
    if stage != SELECT_STAGE {
        LOGIC.store(0, Ordering::Relaxed);
        return shown;
    }
    let lc = m.class(acs, "", "UISelectStageLogic");
    let mut logic = LOGIC.load(Ordering::Relaxed) as P;
    if logic.is_null() {
        let obj = m.class(m.image("UnityEngine"), "UnityEngine", "Object");
        let mut args = [m.type_object(lc)];
        let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), null, &mut args).unwrap_or(null);
        if all.is_null() || unsafe { *all.cast::<u8>().add(12).cast::<u32>() } == 0 {
            return shown;
        }
        logic = unsafe { *all.cast::<u8>().add(wal_payload_common::mono::ARRAY_DATA).cast::<P>() };
        LOGIC.store(logic as usize, Ordering::Relaxed);
    }
    let field = |name: &str| m.offset(m.field(lc, name));
    let base = logic.cast::<u8>();
    // a stage chosen: the screen leaves
    if unsafe { *base.add(field("m_chooseStage")).cast::<i32>() } != 0 {
        return shown;
    }
    let mut select = Select::default();
    // List<StageNumber>: items, size after the object's header
    let list = unsafe { *base.add(field("m_chooseStages")).cast::<*const u8>() };
    if !list.is_null() {
        let word = size_of::<usize>();
        let items = unsafe { *list.add(2 * word).cast::<*const u8>() };
        let size = unsafe { *list.add(3 * word).cast::<i32>() };
        if !items.is_null() {
            for i in 0..size.max(0) as usize {
                select.open.push(unsafe { *items.add(wal_payload_common::mono::ARRAY_DATA).cast::<i32>().add(i) });
            }
        }
    }
    let timer = unsafe { *base.add(field("m_timer")).cast::<P>() };
    if !timer.is_null() {
        let num = m.class_of(timer);
        let t = unsafe { *timer.cast::<u8>().add(m.offset(m.field(num, "m_num"))).cast::<i32>() };
        select.time = if t == i32::MAX { -1 } else { t };
    }
    let ss = m.class(acs, "", "SelectStage");
    for card in &CARDS {
        let mut stage = card.stage;
        let mut args = [(&mut stage as *mut i32).cast()];
        if int(m.invoke(m.method(ss, "HasPlayedStage", 1), null, &mut args).unwrap_or(null)).unwrap_or(0) & 0xff != 0 {
            select.played.push(card.stage);
        }
    }
    shown.select = Some(select);
    shown
}

/// The boss's life as the lost `UIHpEnergyLv` bar showed it (`CombatObjectTopHPDisplayer
/// .UpdateOnce`): the displayers whose `HPVisible`, their HP summed over their max HP summed.
fn boss_life(m: &wal_payload_common::mono::Mono) -> Option<u16> {
    use wal_payload_common::mono::{ARRAY_DATA, BOXED, read};
    let acs = m.image("Assembly-CSharp");
    let null = std::ptr::null_mut();
    let class = m.class(acs, "", "CombatObjectTopHPDisplayer");
    let co = m.class(acs, "", "CombatObject");
    if class.is_null() || co.is_null() {
        return None;
    }
    let at = m.static_addr(class, m.field(class, "s_displayers"));
    let list = if at.is_null() { null } else { unsafe { *at.cast::<P>() } };
    if list.is_null() {
        return None;
    }
    // List<T>: items, size after the object's header
    let word = size_of::<usize>();
    let items = unsafe { read::<*const u8>(list.cast(), 2 * word) };
    let size = unsafe { read::<i32>(list.cast(), 3 * word) }.clamp(0, 16) as usize;
    if items.is_null() || size == 0 {
        return None;
    }
    let call = |class: P, name: &str, this: P| -> P { m.invoke(m.method(class, name, 0), this, &mut []).unwrap_or(null) };
    let object_at = m.offset(m.field(class, "m_combatObject"));
    let (mut hp, mut max) = (0.0f32, 0.0f32);
    for i in 0..size {
        let d = unsafe { read::<P>(items, ARRAY_DATA + i * word) };
        if d.is_null() {
            continue;
        }
        let visible = call(class, "get_HPVisible", d);
        if visible.is_null() || unsafe { read::<u8>(visible.cast(), BOXED) } == 0 {
            continue;
        }
        let o = unsafe { read::<P>(d.cast(), object_at) };
        if o.is_null() {
            continue;
        }
        let (h, mx) = (call(co, "get_HP", o), call(co, "get_MaxHP", o));
        if h.is_null() || mx.is_null() {
            continue;
        }
        // HPParam: value, factor
        hp += unsafe { read::<f32>(h.cast(), BOXED) };
        max += unsafe { read::<f32>(mx.cast(), BOXED) * read::<f32>(mx.cast(), BOXED + 4) };
    }
    (max > 0.0).then(|| (hp / max * BOSS_STEPS).ceil().clamp(0.0, BOSS_STEPS) as u16)
}

/// The quick-time event under way (`QTEManager`'s fields: its UI calls go to the lost `UIQte`).
fn qte(m: &wal_payload_common::mono::Mono, players: &[Player; 2]) -> Option<Qte> {
    use wal_payload_common::mono::{ARRAY_DATA, BOXED, array_items, read};
    let (acs, ue) = (m.image("Assembly-CSharp"), m.image("UnityEngine"));
    let null = std::ptr::null_mut();
    let class = m.class(acs, "", "QTEManager");
    let holder = m.class_of_type_name(acs, "SingletonClass`1[[QTEManager, Assembly-CSharp]]");
    if class.is_null() || holder.is_null() {
        return None;
    }
    let at = m.static_addr(holder, m.field(holder, "s_singleton"));
    let qm = if at.is_null() { null } else { unsafe { *at.cast::<P>() } };
    if qm.is_null() {
        return None;
    }
    let base = qm.cast::<u8>().cast_const();
    let off = |name: &str| m.offset(m.field(class, name));
    // `QTEManagerState`: NONE, QTE_TUTORIAL, QTE
    if unsafe { read::<i32>(base, off("m_QTEState")) } != 2 {
        return None;
    }
    let pc = m.class(acs, "", "QTEParam");
    let params = unsafe { array_items(read::<*const u8>(base, off("m_QTEParams"))) };
    let array = |name: &str| unsafe { read::<*const u8>(base, off(name)) };
    let (finished, succeeded, ending, total) = (array("m_QTEIsFinished"), array("m_QTESuccessed"), array("m_QTEEndingTimeStamp"), array("m_QTETotalTime"));
    if finished.is_null() || succeeded.is_null() || ending.is_null() || total.is_null() {
        return None;
    }
    let now = m.invoke(m.method(m.class(ue, "UnityEngine", "Time"), "get_realtimeSinceStartup", 0), null, &mut []).unwrap_or(null);
    if now.is_null() {
        return None;
    }
    let now = unsafe { read::<f32>(now.cast(), BOXED) };
    let anyone = players.iter().any(|p| p.joined);
    let mut q = Qte::default();
    let fresh = now - unsafe { read::<f32>(base, off("m_QTEStartTimeStamp")) } < WARNING_TIME;
    // `QTEType`: NONE, IN_TIME, BATTER, ...
    const BATTER: i32 = 2;
    let mut batter = false;
    for (i, &param) in params.iter().enumerate().take(2) {
        if param.is_null() || (anyone && !players[i].joined) {
            continue;
        }
        let kind = unsafe { read::<i32>(param, m.offset(m.field(pc, "m_qteType"))) };
        batter |= kind == BATTER;
        let (end, all) = unsafe { (read::<f32>(ending, ARRAY_DATA + 4 * i), read::<f32>(total, ARRAY_DATA + 4 * i)) };
        let left = (end - now).max(0.0);
        let done = unsafe { read::<u8>(finished, ARRAY_DATA + i) } != 0;
        let won = unsafe { read::<u8>(succeeded, ARRAY_DATA + i) } != 0;
        q.players[i] = QtePlayer {
            on: true,
            input: unsafe { read::<i32>(param, m.offset(m.field(pc, "m_inputType"))) },
            left: left.ceil() as i32,
            share: if all > 0.0 { (left / all * QTE_STEPS).ceil().clamp(0.0, QTE_STEPS) as u8 } else { 0 },
            done: if !done { 0 } else if won { 1 } else { 2 },
        };
    }
    if batter {
        let (value, goal) = unsafe { (read::<f32>(base, off("m_QTEBatterCurrentValue")), read::<f32>(base, off("m_QTEBatterGoal"))) };
        q.batter = Some(if goal > 0.0 { (value / goal * QTE_STEPS).round().clamp(0.0, QTE_STEPS) as u8 } else { 0 });
    }
    if fresh {
        q.warning = Some(q.players.iter().any(|p| p.on && matches!(p.input, 4 | 9 | 10 | 13 | 22)));
    }
    q.players.iter().any(|p| p.on).then_some(q)
}

/// How long the event's warning shows from its start (s).
const WARNING_TIME: f32 = 1.5;

/// The weak points open: the `WeaknessHitframeEnabler`s showing (`IsShowing`: their hit frame
/// enabled; the game gives a HUD ring only to those of groups with `ShowHitframeHUD`, but every
/// one is shot the same), with HP left, each at its hit frame's circle on the screen (Unity's:
/// from the bottom). With `names`, each one's anchor (the hit frame transform's name).
fn weak_points(m: &wal_payload_common::mono::Mono, names: bool) -> (Vec<Weak>, Vec<String>) {
    use wal_payload_common::mono::{BOXED, array_items, read};
    let (acs, ue) = (m.image("Assembly-CSharp"), m.image("UnityEngine"));
    let null = std::ptr::null_mut();
    let enabler_class = m.class(acs, "", "WeaknessHitframeEnabler");
    if enabler_class.is_null() {
        return Default::default();
    }
    let obj = m.class(ue, "UnityEngine", "Object");
    let mut args = [m.type_object(enabler_class)];
    let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), null, &mut args).unwrap_or(null);
    let enablers = unsafe { array_items(all.cast()) };
    if enablers.is_empty() {
        return Default::default();
    }
    let call = |class: P, name: &str, this: P| -> P { m.invoke(m.method(class, name, 0), this, &mut []).unwrap_or(null) };
    let unboxed = |o: P| unsafe { o.cast::<u8>().add(BOXED) };
    let float = |o: P| if o.is_null() { 0.0 } else { unsafe { *unboxed(o).cast::<f32>() } };
    let int = |o: P| if o.is_null() { 0 } else { unsafe { *unboxed(o).cast::<i32>() } };
    let camera = call(m.class(ue, "UnityEngine", "Camera"), "get_main", null);
    let screen = m.class(ue, "UnityEngine", "Screen");
    let (sw, sh) = (int(call(screen, "get_width", null)) as f32, int(call(screen, "get_height", null)) as f32);
    if camera.is_null() || sw <= 0.0 || sh <= 0.0 {
        return Default::default();
    }
    let frame_class = m.class(acs, "", "WeaknessHitframe");
    let text = |o: P| -> String {
        if o.is_null() {
            return String::new();
        }
        let s = o.cast::<u8>();
        let len = unsafe { read::<i32>(s, 2 * size_of::<usize>()) }.clamp(0, 256) as usize;
        let chars: Vec<u16> = (0..len).map(|i| unsafe { read::<u16>(s, 2 * size_of::<usize>() + 4 + 2 * i) }).collect();
        String::from_utf16_lossy(&chars)
    };
    let (mut weak, mut anchors) = (Vec::new(), Vec::new());
    for e in enablers {
        let e = e as P;
        if weak.len() >= MAX_WEAK || int(call(enabler_class, "get_IsShowing", e)) & 0xff == 0 {
            continue;
        }
        let frame = call(enabler_class, "get_Hitframe", e);
        if frame.is_null() {
            continue;
        }
        let hp = float(call(frame_class, "get_HP", frame));
        if hp <= 0.0 {
            continue;
        }
        let mut args = [camera];
        // Circle: centre (x, y), radius
        let circle = m.invoke(m.method(frame_class, "GetProjectCircle", 1), frame, &mut args).unwrap_or(null);
        if circle.is_null() {
            continue;
        }
        let c = unboxed(circle).cast::<f32>();
        let (x, y, r) = unsafe { (*c, *c.add(1), *c.add(2)) };
        let left = float(call(enabler_class, "get_RemainSeconds", e));
        weak.push(Weak { x: x / sw, y: 1.0 - y / sh, r: r / sh, color: if left <= 1.0 { 2 } else if left <= 3.0 { 1 } else { 0 } });
        if names {
            let anchor = call(enabler_class, "get_HitframeTransform", e);
            anchors.push(text(if anchor.is_null() { null } else { call(obj, "get_name", anchor) }));
        }
    }
    (weak, anchors)
}


fn enter(m: &wal_payload_common::mono::Mono, stage: i32) {
    let logic = LOGIC.load(Ordering::Relaxed) as P;
    if logic.is_null() {
        return;
    }
    let lc = m.class(m.image("Assembly-CSharp"), "", "UISelectStageLogic");
    let mut stage = stage;
    let mut args = [(&mut stage as *mut i32).cast()];
    let ok = m.invoke(m.method(lc, "Enter", 1), logic, &mut args).is_some();
    log!("monstereye: stage {stage} shot on the stage select ({ok})");
}

/// The design layout of the select screen on a `w` x `h` picture: scale, left, top.
fn select_layout(w: f32, h: f32) -> (f32, f32, f32) {
    let s = (w / 1920.0).min(h / 1080.0);
    (s, (w - 1920.0 * s) / 2.0, (h - 1080.0 * s) / 2.0)
}

/// The card at a place of the picture (fractions from its top left).
fn card_at((fx, fy): (f32, f32)) -> Option<usize> {
    // the layout is the same at any size: a 16:9 picture's 1920x1080 at scale 1
    let (w, h) = screenshot_size();
    let (s, ox, oy) = select_layout(w, h);
    let (x, y) = ((fx * w - ox) / s, (fy * h - oy) / s);
    CARDS.iter().position(|c| x >= c.rect[0] && x < c.rect[2] && y >= c.rect[1] && y < c.rect[3])
}

/// The back buffer's size seen last (1920x1080 before the first frame).
static SIZE: Mutex<(f32, f32)> = Mutex::new((1920.0, 1080.0));

fn screenshot_size() -> (f32, f32) {
    *SIZE.lock().unwrap()
}

// --- drawing ---

/// A straight alpha BGRA picture being drawn.
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

/// `0xAARRGGBB` with its alpha multiplied.
fn fade(c: u32, share: f32) -> u32 {
    let a = ((c >> 24) as f32 * share).round().clamp(0.0, 255.0) as u32;
    (c & 0x00FF_FFFF) | (a << 24)
}

/// Between two colours (`t` 0..1).
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

impl Canvas {
    fn new(w: i32, h: i32) -> Self {
        Canvas { w, h, px: vec![0; (w.max(1) * h.max(1)) as usize] }
    }

    fn blend(&mut self, x: i32, y: i32, c: u32, coverage: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || coverage <= 0.0 {
            return;
        }
        let sa = (c >> 24) as f32 / 255.0 * coverage.min(1.0);
        if sa <= 0.0 {
            return;
        }
        let i = (y * self.w + x) as usize;
        let d = self.px[i];
        let da = (d >> 24) as f32 / 255.0;
        let oa = sa + da * (1.0 - sa);
        let ch = |s: u32| {
            let (sc, dc) = (((c >> s) & 0xFF) as f32, ((d >> s) & 0xFF) as f32);
            (((sc * sa + dc * da * (1.0 - sa)) / oa).round() as u32).min(255) << s
        };
        self.px[i] = ((oa * 255.0).round() as u32) << 24 | ch(16) | ch(8) | ch(0);
    }

    /// A convex polygon (clockwise or not), anti-aliased, its colour at each pixel.
    fn poly(&mut self, pts: &[(f32, f32)], color: impl Fn(f32, f32) -> u32) {
        let n = pts.len();
        if n < 3 {
            return;
        }
        // the edges' inward normals (the polygon's winding)
        let area: f32 = (0..n).map(|i| pts[i].0 * pts[(i + 1) % n].1 - pts[(i + 1) % n].0 * pts[i].1).sum();
        let sign = if area >= 0.0 { 1.0 } else { -1.0 };
        let edges: Vec<(f32, f32, f32)> = (0..n)
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                let (nx, ny) = (-dy / len * sign, dx / len * sign);
                (nx, ny, -(nx * a.0 + ny * a.1))
            })
            .collect();
        let x0 = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
        let x1 = pts.iter().map(|p| p.0).fold(f32::MIN, f32::max).ceil().min(self.w as f32) as i32;
        let y0 = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
        let y1 = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil().min(self.h as f32) as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = edges.iter().map(|&(nx, ny, c)| nx * cx + ny * cy + c).fold(f32::MAX, f32::min);
                let coverage = (d + 0.5).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color(cx, cy), coverage);
                }
            }
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: impl Fn(f32, f32) -> u32) {
        self.poly(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)], color);
    }

    fn disc(&mut self, cx: f32, cy: f32, r: f32, color: impl Fn(f32, f32) -> u32) {
        let (x0, x1) = ((cx - r).floor().max(0.0) as i32, (cx + r).ceil().min(self.w as f32) as i32);
        let (y0, y1) = ((cy - r).floor().max(0.0) as i32, (cy + r).ceil().min(self.h as f32) as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = r - ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                self.blend(x, y, color(px, py), (d + 0.5).clamp(0.0, 1.0));
            }
        }
    }

    /// A circle `t` thick inside the radius `r`.
    fn ring(&mut self, cx: f32, cy: f32, r: f32, t: f32, c: u32) {
        let (x0, x1) = ((cx - r).floor().max(0.0) as i32, (cx + r).ceil().min(self.w as f32) as i32);
        let (y0, y1) = ((cy - r).floor().max(0.0) as i32, (cy + r).ceil().min(self.h as f32) as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let coverage = (r - d + 0.5).clamp(0.0, 1.0) * (d - (r - t) + 0.5).clamp(0.0, 1.0);
                self.blend(x, y, c, coverage);
            }
        }
    }

    /// The part of a ring `t` thick (inside the radius `r`) from the top, clockwise, `share` of it.
    fn arc(&mut self, cx: f32, cy: f32, r: f32, t: f32, share: f32, c: u32) {
        let (x0, x1) = ((cx - r).floor().max(0.0) as i32, (cx + r).ceil().min(self.w as f32) as i32);
        let (y0, y1) = ((cy - r).floor().max(0.0) as i32, (cy + r).ceil().min(self.h as f32) as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                // the angle from the top, clockwise, as a share of the turn
                let a = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
                if a > share {
                    continue;
                }
                let coverage = (r - d + 0.5).clamp(0.0, 1.0) * (d - (r - t) + 0.5).clamp(0.0, 1.0);
                self.blend(x, y, c, coverage);
            }
        }
    }

    /// A line `t` thick.
    fn line(&mut self, a: (f32, f32), b: (f32, f32), t: f32, c: u32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt().max(1e-6);
        let (nx, ny) = (-dy / len * t / 2.0, dx / len * t / 2.0);
        self.poly(&[(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)], |_, _| c);
    }

    fn measure(font: &FontArc, text: &str, size: f32) -> f32 {
        let f = font.as_scaled(PxScale::from(size));
        text.chars().map(|ch| f.h_advance(f.glyph_id(ch))).sum()
    }

    /// `text` with its baseline at `y` from `x`, an `outline` px dark outline first.
    fn text(&mut self, font: &FontArc, x: f32, y: f32, size: f32, text: &str, color: impl Fn(f32, f32) -> u32, outline: Option<(u32, f32)>) {
        let f = font.as_scaled(PxScale::from(size));
        let mut glyphs = Vec::new();
        let mut pen = x;
        for ch in text.chars() {
            let id = f.glyph_id(ch);
            glyphs.push(id.with_scale_and_position(size, ab_glyph::point(pen, y)));
            pen += f.h_advance(id);
        }
        let passes: Vec<(f32, f32, Option<u32>)> = match outline {
            Some((c, t)) => {
                let mut v: Vec<(f32, f32, Option<u32>)> = (0..12)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::TAU / 12.0;
                        (a.cos() * t, a.sin() * t, Some(c))
                    })
                    .collect();
                v.push((0.0, 0.0, None));
                v
            }
            None => vec![(0.0, 0.0, None)],
        };
        for (ox, oy, fixed) in passes {
            for g in &glyphs {
                let mut g = g.clone();
                g.position = ab_glyph::point(g.position.x + ox, g.position.y + oy);
                if let Some(outlined) = font.outline_glyph(g) {
                    let b = outlined.px_bounds();
                    outlined.draw(|gx, gy, v| {
                        let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                        let c = fixed.unwrap_or_else(|| color(px as f32, py as f32));
                        self.blend(px, py, c, v);
                    });
                }
            }
        }
    }

    fn image(&self) -> Image {
        let mut bgra = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            bgra.extend_from_slice(&p.to_le_bytes());
        }
        Image { w: self.w as u32, h: self.h as u32, bgra }
    }
}

/// The fonts: the prefix's Arial Bold and Times (Liberation's in Proton's prefixes), else the
/// payload's Cozette.
struct Fonts {
    bold: FontArc,
    serif: FontArc,
}

fn fonts() -> &'static Fonts {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    FONTS.get_or_init(|| {
        let windows = std::env::var("WINDIR").or_else(|_| std::env::var("SystemRoot")).unwrap_or_else(|_| "C:\\windows".into());
        let load = |file: &str| {
            let path = format!("{windows}\\Fonts\\{file}");
            match std::fs::read(&path).ok().and_then(|bytes| FontArc::try_from_vec(bytes).ok()) {
                Some(f) => f,
                None => {
                    log!("monstereye: HUD font {path} not found, the payload's font instead");
                    FontArc::new(wal_payload_common::card_ui::font().clone())
                }
            }
        };
        Fonts { bold: load("arialbd.ttf"), serif: load("times.ttf") }
    })
}

/// The scores' plates (the top of the picture, `h` px high at scale `s`).
fn draw_scores(players: &[Player; 2], w: f32, s: f32) -> Canvas {
    let mut c = Canvas::new(w as i32, (120.0 * s).ceil() as i32);
    let f = fonts();
    for (i, p) in players.iter().enumerate() {
        // a player who did not join has no HUD
        if !p.joined {
            continue;
        }
        // player 2's plate mirrored on the right
        let x = |v: f32| if i == 0 { v * s } else { w - v * s };
        let y = |v: f32| v * s;
        let (outer, inner) = (x(52.0), x(466.0));
        // the plate: dark navy, its inner end cut, a steel rim
        c.poly(&[(outer, y(64.0)), (x(448.0), y(64.0)), (inner, y(82.0)), (x(448.0), y(101.0)), (outer, y(101.0))], |_, py| {
            mix(0xF0303A5A, 0xF00C1224, (py / s - 64.0) / 37.0)
        });
        c.poly(&[(outer, y(66.0)), (x(446.0), y(66.0)), (x(462.0), y(82.0)), (x(446.0), y(99.0)), (outer, y(99.0))], |_, py| {
            mix(0xF01A2240, 0xF0060A16, (py / s - 66.0) / 33.0)
        });
        // `SCORE`'s tab on the outer end
        c.poly(&[(x(56.0), y(71.0)), (x(152.0), y(71.0)), (x(166.0), y(95.0)), (x(56.0), y(95.0))], |_, py| {
            mix(0xFFB8C6E8, 0xFF5A6C9C, (py / s - 71.0) / 24.0)
        });
        let label = 15.0 * s;
        let lw = Canvas::measure(&f.bold, "SCORE", label);
        c.text(&f.bold, (x(56.0) + x(152.0)) / 2.0 - lw / 2.0, y(89.0), label, "SCORE", |_, _| 0xFFFFFFFF, Some((0xC0202848, 1.2 * s)));
        let digits = format!("{}", p.score.max(0));
        let size = 54.0 * s;
        let dw = Canvas::measure(&f.bold, &digits, size);
        let centre = x(300.0);
        c.text(&f.bold, centre - dw / 2.0, y(92.0), size, &digits, |_, py| mix(0xFFFFFFFF, 0xFFC8D4F0, (py / s - 52.0) / 40.0), Some((0xFF0A1020, 3.0 * s)));
    }
    c
}

/// The life bars and EP gauges (the bottom of the picture, 150 px high at scale `s`).
fn draw_bars(players: &[Player; 2], w: f32, s: f32) -> Canvas {
    let top = 1080.0 - 150.0;
    let mut c = Canvas::new(w as i32, (150.0 * s).ceil() as i32);
    for (i, p) in players.iter().enumerate() {
        let x = |v: f32| if i == 0 { v * s } else { w - v * s };
        let y = |v: f32| (v - top) * s;
        let (light, dark) = if i == 0 { (0xFF7FE4FF, 0xFF0A6ED8) } else { (0xFFFF9AD6, 0xFFD02A86) };
        if !p.joined {
            continue;
        }
        // the frame: dark steel, an arrow cap on the outer end
        c.poly(&[(x(78.0), y(963.0)), (x(100.0), y(938.0)), (x(790.0), y(938.0)), (x(772.0), y(988.0)), (x(100.0), y(988.0))], |_, py| {
            mix(0xF0505A78, 0xF01A2034, (py / s - 938.0 + top) / 50.0)
        });
        // the empty bar, then the life
        let (bx0, bx1) = (x(112.0), x(772.0));
        c.poly(&[(bx0, y(946.0)), (x(778.0), y(946.0)), (x(766.0), y(980.0)), (bx0, y(980.0))], |_, _| 0xF0081020);
        let life = (p.hp / MAX_HP).clamp(0.0, 1.0);
        if life > 0.0 {
            let end = bx0 + (bx1 - bx0) * life;
            let slant = if i == 0 { -12.0 * s * life.min(1.0) } else { 12.0 * s * life.min(1.0) };
            c.poly(&[(bx0, y(947.0)), (end + if i == 0 { 6.0 * s } else { -6.0 * s }, y(947.0)), (end + slant + if i == 0 { 6.0 * s } else { -6.0 * s }, y(979.0)), (bx0, y(979.0))], |_, py| {
                let t = (py / s + top - 947.0) / 32.0;
                if t < 0.35 { mix(0xFFFFFFFF, light, t / 0.35 * 0.8 + 0.2) } else { mix(light, dark, (t - 0.35) / 0.65) }
            });
        }
        // the EP gauge under it: a segment per 100 EP, the units charged lit
        let (gx0, gx1) = (x(140.0), x(746.0));
        c.poly(&[(gx0, y(988.0)), (gx1, y(988.0)), (gx1, y(1008.0)), (gx0, y(1008.0))], |_, py| {
            mix(0xF0606878, 0xF0202630, (py / s + top - 988.0) / 20.0)
        });
        c.poly(&[(gx0 + if i == 0 { 4.0 * s } else { -4.0 * s }, y(992.0)), (gx1 - if i == 0 { 4.0 * s } else { -4.0 * s }, y(992.0)), (gx1 - if i == 0 { 4.0 * s } else { -4.0 * s }, y(1004.0)), (gx0 + if i == 0 { 4.0 * s } else { -4.0 * s }, y(1004.0))], |_, _| 0xF0101418);
        let units = (p.max_ep / EP_UNIT).round().clamp(1.0, 6.0);
        let charged = (p.ep / p.max_ep.max(1.0)).clamp(0.0, 1.0);
        if charged > 0.0 {
            let (a, b) = (gx0 + if i == 0 { 4.0 * s } else { -4.0 * s }, gx1 - if i == 0 { 4.0 * s } else { -4.0 * s });
            let end = a + (b - a) * charged;
            let full = p.ep >= p.max_ep - 0.5;
            c.poly(&[(a, y(993.0)), (end, y(993.0)), (end, y(1003.0)), (a, y(1003.0))], |_, py| {
                let t = (py / s + top - 993.0) / 10.0;
                if full { mix(0xFFFFFFF0, 0xFFF4E070, t) } else { mix(0xFFFFE070, 0xFFC86A08, t) }
            });
        }
        // the units' joints: steel caps
        for k in 0..=units as i32 {
            let cx = gx0 + (gx1 - gx0) * k as f32 / units;
            c.rect(cx - 5.0 * s, y(986.0), cx + 5.0 * s, y(1010.0), |_, py| mix(0xFFD0D6E0, 0xFF485060, (py / s + top - 986.0) / 24.0));
        }
    }
    c
}

/// The stage select over the whole picture.
fn draw_select(select: &Select, w: f32, h: f32) -> Canvas {
    let mut c = Canvas::new(w as i32, h as i32);
    let f = fonts();
    let (s, ox, oy) = select_layout(w, h);
    let x = |v: f32| ox + v * s;
    let y = |v: f32| oy + v * s;
    c.rect(0.0, 0.0, w, h, |_, py| mix(0xF2201A1C, 0xF20A0808, py / h));
    // the title, gold, and its instruction
    let title = "SELECT STAGE";
    let size = 96.0 * s;
    let tw = Canvas::measure(&f.serif, title, size);
    c.text(&f.serif, x(955.0) - tw / 2.0, y(102.0), size, title, |_, py| {
        let t = (py - y(32.0)) / (70.0 * s);
        if t < 0.5 { mix(0xFFFFF2D0, 0xFFD8A860, t * 2.0) } else { mix(0xFFD8A860, 0xFF8A5A28, (t - 0.5) * 2.0) }
    }, Some((0xFF2A1408, 3.0 * s)));
    let sub = "Shoot to select";
    let size = 54.0 * s;
    let sw = Canvas::measure(&f.bold, sub, size);
    c.text(&f.bold, x(955.0) - sw / 2.0, y(182.0), size, sub, |_, _| 0xFFF4F4F8, Some((0xFF101018, 3.0 * s)));
    if select.time >= 0 {
        let t = format!("{}", select.time);
        let size = 170.0 * s;
        let tw = Canvas::measure(&f.bold, &t, size);
        c.text(&f.bold, x(1575.0) - tw / 2.0, y(175.0), size, &t, |_, py| {
            mix(0xFFFFE890, 0xFFE07810, (py - y(55.0)) / (120.0 * s))
        }, Some((0xFF3A1A04, 4.0 * s)));
    }
    for (k, card) in CARDS.iter().enumerate() {
        let open = select.open.contains(&card.stage);
        let hovered = open && select.hover.iter().any(|h| *h == Some(k));
        let [x0, y0, x1, y1] = card.rect.map(|v| v * s);
        let (x0, y0, x1, y1) = (ox + x0, oy + y0, ox + x1, oy + y1);
        if hovered {
            for g in 1..=6 {
                let e = g as f32 * 4.0 * s;
                c.rect(x0 - e, y0 - e, x1 + e, y1 + e, |_, _| fade(0xFF60C8FF, 0.16));
            }
        }
        let played = select.played.contains(&card.stage);
        let letter = card.stage == 6 && !open && !played;
        if letter {
            // the sealed letter
            c.rect(x0, y0, x1, y1, |_, py| mix(card.tint.0, card.tint.1, (py - y0) / (y1 - y0)));
            let (cx, cy) = ((x0 + x1) / 2.0, y0 + (y1 - y0) * 0.55);
            c.line((x0, y0), (cx, cy), 2.0 * s, 0x60807870);
            c.line((x1, y0), (cx, cy), 2.0 * s, 0x60807870);
            c.line((x0, y1), (x0 + (x1 - x0) * 0.38, cy - 10.0 * s), 2.0 * s, 0x40807870);
            c.line((x1, y1), (x1 - (x1 - x0) * 0.38, cy - 10.0 * s), 2.0 * s, 0x40807870);
            c.disc(cx, cy, 62.0 * s, |px, py| mix(0xFFD03030, 0xFF6A0C0C, ((px - cx + py - cy) / (124.0 * s) + 0.5).clamp(0.0, 1.0)));
            c.disc(cx, cy, 44.0 * s, |px, py| mix(0xFFB02020, 0xFF801010, ((px - cx + py - cy) / (88.0 * s) + 0.5).clamp(0.0, 1.0)));
            let size = 60.0 * s;
            let hw = Canvas::measure(&f.serif, "H", size);
            c.text(&f.serif, cx - hw / 2.0, cy + 20.0 * s, size, "H", |_, _| 0xFFE05050, None);
        } else {
            // a photo card: white border, the place's colours, its name on the margin
            c.rect(x0, y0, x1, y1, |_, py| mix(0xFFF4F6F8, 0xFFD8DCE2, (py - y0) / (y1 - y0)));
            let (ix0, iy0, ix1, iy1) = (x0 + 20.0 * s, y0 + 16.0 * s, x1 - 20.0 * s, y1 - 58.0 * s);
            c.rect(ix0 - 2.0 * s, iy0 - 2.0 * s, ix1 + 2.0 * s, iy1 + 2.0 * s, |_, _| 0xFF9098A0);
            c.rect(ix0, iy0, ix1, iy1, |px, py| {
                let t = (py - iy0) / (iy1 - iy0);
                let v = ((px - ix0) / (ix1 - ix0) - 0.5).abs() * 0.5;
                mix(mix(card.tint.0, card.tint.1, t), 0xFF000000, v)
            });
            let size = 46.0 * s;
            let lw = Canvas::measure(&f.serif, card.label, size);
            c.text(&f.serif, (ix0 + ix1) / 2.0 - lw / 2.0, (iy0 + iy1) / 2.0 + 16.0 * s, size, card.label, |_, _| 0xFFFFFFFF, Some((0xC0000000, 2.5 * s)));
            let size = 40.0 * s;
            let nw = Canvas::measure(&f.serif, card.name, size);
            c.text(&f.serif, x1 - nw - 18.0 * s, y1 - 14.0 * s, size, card.name, |_, _| 0xFF181820, None);
        }
        if card.stage == 2 && open {
            c.text(&f.bold, x0 - 50.0 * s, y0 + 40.0 * s, 50.0 * s, "RECOMMENDED", |_, py| mix(0xFFFFF27A, 0xFFF0A020, (py - y0 + 5.0 * s) / (45.0 * s)), Some((0xFF801A10, 3.0 * s)));
        }
        if played && !card.boss.is_empty() {
            // cleared: the boss's red stamp over the picture
            let (cx, cy, r) = ((x0 + x1) / 2.0, y0 + (y1 - y0 - 58.0 * s) / 2.0 + 8.0 * s, 118.0 * s);
            let red = 0xE0B41818;
            c.ring(cx, cy, r, 8.0 * s, red);
            c.ring(cx, cy, r - 14.0 * s, 4.0 * s, red);
            c.disc(cx, cy, r - 18.0 * s, |_, _| 0x28B41818);
            let size = 40.0 * s;
            let bw = Canvas::measure(&f.serif, card.boss, size) + 30.0 * s;
            c.rect(cx - bw / 2.0, cy + 34.0 * s, cx + bw / 2.0, cy + 82.0 * s, |_, _| 0xF0F0E6DC);
            c.rect(cx - bw / 2.0 + 4.0 * s, cy + 38.0 * s, cx + bw / 2.0 - 4.0 * s, cy + 78.0 * s, |_, _| red);
            c.rect(cx - bw / 2.0 + 7.0 * s, cy + 41.0 * s, cx + bw / 2.0 - 7.0 * s, cy + 75.0 * s, |_, _| 0xF0F0E6DC);
            c.text(&f.serif, cx - bw / 2.0 + 15.0 * s, cy + 71.0 * s, size, card.boss, |_, _| red, None);
            let size = 30.0 * s;
            let nw = Canvas::measure(&f.serif, card.name, size);
            c.text(&f.serif, cx - nw / 2.0, cy - r + 50.0 * s, size, card.name, |_, _| red, None);
        }
        if !open && !played && !letter {
            c.rect(x0, y0, x1, y1, |_, _| 0xB0000000);
        }
    }
    c
}

/// The side of a weak point's ring picture (scaled to its circle on the screen).
/// The hurt flash: red at the picture's edges, `level` of `HURT_STEPS` (a small picture stretched
/// over the screen).
fn draw_hurt(level: u8) -> Canvas {
    let (w, h) = (240, 136);
    let mut c = Canvas::new(w, h);
    let share = level as f32 / HURT_STEPS;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = ((x as f32 + 0.5 - cx) / cx, (y as f32 + 0.5 - cy) / cy);
            let d = (dx * dx + dy * dy).sqrt();
            let edge = ((d - 0.55) / 0.6).clamp(0.0, 1.0).powf(1.4);
            c.px[(y * w + x) as usize] = fade(0xE0C00000, edge * share);
        }
    }
    c
}

/// A banner's key: its title, countdown, line under it and size (px of 1080).
type BannerKey = (&'static str, Option<i32>, &'static str, u32);

/// A banner across the picture (the lost continue and game over screens): a dark band, the
/// title, the countdown (red from 3 s) and a line under it; `size` its height in px.
fn draw_banner(&(title, number, sub, size): &BannerKey, w: f32) -> Canvas {
    let s = size as f32 / 360.0;
    let (cw, ch) = (w.min(1400.0 * s).ceil(), size as f32);
    let mut c = Canvas::new(cw as i32, ch as i32);
    let f = fonts();
    // the band: darkest in its middle, its ends faded out
    c.rect(0.0, 0.0, cw, ch, |x, _| {
        let edge = (x.min(cw - x) / (160.0 * s)).clamp(0.0, 1.0);
        fade(0xC8000000, edge)
    });
    c.rect(0.0, 0.0, cw, 4.0 * s, |x, _| fade(0xFFE8B84A, (x.min(cw - x) / (160.0 * s)).clamp(0.0, 1.0)));
    c.rect(0.0, ch - 4.0 * s, cw, ch, |x, _| fade(0xFFE8B84A, (x.min(cw - x) / (160.0 * s)).clamp(0.0, 1.0)));
    let centred = |c: &mut Canvas, y: f32, size: f32, text: &str, color: u32| {
        let tw = Canvas::measure(&f.bold, text, size);
        c.text(&f.bold, (cw - tw) / 2.0, y, size, text, |_, _| color, Some((0xFF000000, 4.0 * s)));
    };
    match number {
        Some(n) => {
            centred(&mut c, 105.0 * s, 84.0 * s, title, 0xFFFFFFFF);
            centred(&mut c, 250.0 * s, 150.0 * s, &n.to_string(), if n <= 3 { 0xFFFF3A2E } else { 0xFFFFD21E });
            centred(&mut c, 325.0 * s, 48.0 * s, sub, 0xFFFFFFFF);
        }
        None => centred(&mut c, 225.0 * s, 130.0 * s, title, 0xFFFF3A2E),
    }
    c
}

/// The boss's life bar (the lost `UIHpEnergyLv` one): a long bar across the top between the score
/// plates, white for the life left, red for the life just lost; `life` and `trail` of
/// `BOSS_STEPS`, `w` and `h` the bar's size.
fn draw_boss(&(life, trail, w, h): &(u16, u16, u32, u32)) -> Canvas {
    let (wf, hf) = (w as f32, h as f32);
    let mut c = Canvas::new(w as i32, h as i32);
    let r = hf / 2.0;
    let pill = |c: &mut Canvas, x0: f32, x1: f32, inset: f32, color: &dyn Fn(f32, f32) -> u32| {
        let (y0, y1) = (inset, hf - inset);
        let rr = (y1 - y0) / 2.0;
        if x1 - x0 < 2.0 * rr {
            return;
        }
        c.rect(x0 + rr, y0, x1 - rr, y1, |x, y| color(x, y));
        c.disc(x0 + rr, y0 + rr, rr, |x, y| color(x, y));
        c.disc(x1 - rr, y0 + rr, rr, |x, y| color(x, y));
    };
    // the frame: white edge, dark inside
    pill(&mut c, 0.0, wf, 0.0, &|_, _| 0xF0E8F0FF);
    pill(&mut c, 0.0, wf, r * 0.22, &|_, _| 0xE0101828);
    let inner = r * 0.34;
    let span = wf - 2.0 * inner;
    let at = |v: u16| inner + span * v as f32 / BOSS_STEPS;
    if trail > life {
        pill(&mut c, inner, at(trail).max(inner + 2.0 * (r - inner)), inner, &|_, _| 0xFFE8283C);
    }
    if life > 0 {
        let top = inner;
        pill(&mut c, inner, at(life).max(inner + 2.0 * (r - inner)), inner, &|_, y| mix(0xFFFFFFFF, 0xFFC8D8F0, ((y - top) / (hf - 2.0 * top)).clamp(0.0, 1.0)));
    }
    c
}

/// The stage's results (the lost `UIInGameResult`): a band across the picture, STAGE CLEAR and
/// each joined player's score; `size` the band's height in px.
fn draw_result(&(scores, size, w): &([Option<i32>; 2], u32, u32)) -> Canvas {
    let s = size as f32 / 360.0;
    let (cw, ch) = ((w as f32).min(1400.0 * s).ceil(), size as f32);
    let mut c = Canvas::new(cw as i32, ch as i32);
    let f = fonts();
    let edge = |x: f32| (x.min(cw - x) / (160.0 * s)).clamp(0.0, 1.0);
    c.rect(0.0, 0.0, cw, ch, |x, _| fade(0xC8000000, edge(x)));
    c.rect(0.0, 0.0, cw, 4.0 * s, |x, _| fade(0xFFE8B84A, edge(x)));
    c.rect(0.0, ch - 4.0 * s, cw, ch, |x, _| fade(0xFFE8B84A, edge(x)));
    let centred = |c: &mut Canvas, cx: f32, y: f32, size: f32, text: &str, color: u32| {
        let tw = Canvas::measure(&f.bold, text, size);
        c.text(&f.bold, cx - tw / 2.0, y, size, text, |_, _| color, Some((0xFF000000, 4.0 * s)));
    };
    centred(&mut c, cw / 2.0, 140.0 * s, 110.0 * s, "STAGE CLEAR", 0xFFFFD21E);
    let joined: Vec<usize> = (0..2).filter(|&i| scores[i].is_some()).collect();
    for (k, &i) in joined.iter().enumerate() {
        let cx = if joined.len() == 1 { cw / 2.0 } else { cw * (0.3 + 0.4 * k as f32) };
        let color = if i == 0 { 0xFF6AB8FF } else { 0xFFFF6AC0 };
        centred(&mut c, cx, 230.0 * s, 44.0 * s, if i == 0 { "1P SCORE" } else { "2P SCORE" }, color);
        centred(&mut c, cx, 310.0 * s, 70.0 * s, &scores[i].unwrap_or(0).to_string(), 0xFFFFFFFF);
    }
    c
}

/// A quick-time event's panel key: the player's part, the mashing meter, the panel's side (px).
type QteKey = (QtePlayer, Option<u8>, u32);

/// A player's quick-time event (the lost `UIQte`): a countdown ring with the seconds left, what
/// to do, and the mashing meter; then CLEAR! or MISSED.
fn draw_qte(&(p, batter, size): &QteKey) -> Canvas {
    let side = size as f32;
    let s = side / 360.0;
    let mut c = Canvas::new(size as i32, size as i32);
    let f = fonts();
    let centred = |c: &mut Canvas, y: f32, px: f32, text: &str, color: u32| {
        let tw = Canvas::measure(&f.bold, text, px);
        c.text(&f.bold, (side - tw) / 2.0, y, px, text, |_, _| color, Some((0xFF000000, 4.0 * s)));
    };
    if p.done != 0 {
        let (text, color) = if p.done == 1 { ("CLEAR!", 0xFF48FF6C) } else { ("MISSED", 0xFFFF3A2E) };
        centred(&mut c, 200.0 * s, 80.0 * s, text, color);
        return c;
    }
    let (cx, cy, r) = (side / 2.0, 120.0 * s, 100.0 * s);
    let share = p.share as f32 / QTE_STEPS;
    let color = if share > 0.5 { 0xFF9CFF3A } else if share > 0.25 { 0xFFFFD21E } else { 0xFFFF3A2E };
    c.disc(cx, cy, r, |_, _| 0xB0000000);
    c.ring(cx, cy, r, 26.0 * s, 0x60FFFFFF);
    c.arc(cx, cy, r, 26.0 * s, share, color);
    centred(&mut c, cy + 30.0 * s, 86.0 * s, &format!("{:02}", p.left), 0xFFFFFFFF);
    let prompt = match (p.input, batter.is_some()) {
        (20, true) => "MASH START!",
        (20, false) => "PRESS START!",
        (25, true) => "MASH TRIGGER!",
        (25, false) => "PULL TRIGGER!",
        (26, _) => "START OR TRIGGER!",
        // the dual camera's motions (hands up, heads, swimming, slaps): the payload's
        // `DetectAction` answers with the action button held
        (13, _) => "MASH START TO SWIM!",
        (4 | 9 | 10 | 22, true) => "MASH START!",
        (4 | 9 | 10 | 22, false) => "PRESS START!",
        _ => "HOLD ON!",
    };
    centred(&mut c, 278.0 * s, 46.0 * s, prompt, 0xFFFFD21E);
    if let Some(v) = batter {
        let (x0, x1, y0, y1) = (40.0 * s, side - 40.0 * s, 300.0 * s, 330.0 * s);
        c.rect(x0 - 3.0 * s, y0 - 3.0 * s, x1 + 3.0 * s, y1 + 3.0 * s, |_, _| 0xC0000000);
        let fill = x0 + (x1 - x0) * v as f32 / QTE_STEPS;
        if fill > x0 {
            c.rect(x0, y0, fill, y1, |_, y| mix(0xFF3AA8FF, 0xFF9CFF3A, (y - y0) / (y1 - y0)));
        }
    }
    c
}

/// The cabinet's warning as an event starts: a gold triangle and BUTTON EVENT, a red one and
/// MOTION EVENT for the dual camera's motions.
fn draw_qte_warning(&(motion, size): &(bool, u32)) -> Canvas {
    let side = size as f32;
    let s = side / 360.0;
    let mut c = Canvas::new(size as i32, size as i32);
    let f = fonts();
    let (cx, top, bottom, half) = (side / 2.0, 20.0 * s, 230.0 * s, 125.0 * s);
    let (edge, text_color, text) = if motion { (0xFFE8484A, 0xFFFF6A5A, "MOTION EVENT") } else { (0xFFE8B84A, 0xFFFFE07A, "BUTTON EVENT") };
    c.poly(&[(cx, top), (cx + half, bottom), (cx - half, bottom)], |_, _| edge);
    c.poly(&[(cx, top + 34.0 * s), (cx + half - 30.0 * s, bottom - 16.0 * s), (cx - half + 30.0 * s, bottom - 16.0 * s)], |_, _| 0xE0402A10);
    c.rect(cx - 10.0 * s, 85.0 * s, cx + 10.0 * s, 170.0 * s, |_, _| 0xFFFFE9B0);
    c.disc(cx, 192.0 * s, 12.0 * s, |_, _| 0xFFFFE9B0);
    let tw = Canvas::measure(&f.bold, text, 54.0 * s);
    c.text(&f.bold, (side - tw) / 2.0, 300.0 * s, 54.0 * s, text, |_, _| text_color, Some((0xFF000000, 4.0 * s)));
    c
}

const WEAK_SIZE: i32 = 256;

/// A weak point's ring: an empty circle in its colour, a dark edge each side so it shows on any
/// monster.
fn draw_weak(color: u8) -> Canvas {
    let mut c = Canvas::new(WEAK_SIZE, WEAK_SIZE);
    let main = [0xFF48FF6C, 0xFFFFD21E, 0xFFFF3A2E][color.min(2) as usize];
    let o = WEAK_SIZE as f32 / 2.0;
    c.ring(o, o, o - 1.0, 14.0, 0x80000000);
    c.ring(o, o, o - 4.0, 8.0, main);
    c
}

// --- the Direct3D 9 overlay ---

/// A part drawn: its texture and what it shows.
struct Part<K> {
    tex: P,
    size: (u32, u32),
    key: Option<K>,
    made: Option<Instant>,
}

impl<K> Default for Part<K> {
    fn default() -> Self {
        Part { tex: std::ptr::null_mut(), size: (0, 0), key: None, made: None }
    }
}

struct Res {
    device: usize,
    states: P,
    scores: Part<([Player; 2], u32)>,
    bars: Part<([Player; 2], u32)>,
    select: Part<(Select, u32, u32)>,
    weak: Vec<Part<u8>>,
    banners: [Part<BannerKey>; 2],
    hurt: Part<u8>,
    qte: [Part<QteKey>; 2],
    qte_warning: Part<(bool, u32)>,
    boss: Part<(u16, u16, u32, u32)>,
    result: Part<([Option<i32>; 2], u32, u32)>,
}

unsafe impl Send for Res {}

static RES: Mutex<Option<Res>> = Mutex::new(None);

unsafe fn release_part<K>(part: &mut Part<K>) {
    unsafe { release(part.tex) };
    *part = Part::default();
}

unsafe fn reset(dev: P) {
    if CROSSHAIR.load(Ordering::Relaxed) {
        unsafe { crosshair::reset_d3d9(dev) };
    }
    if let Some(mut res) = RES.lock().unwrap().take() {
        unsafe {
            release_part(&mut res.scores);
            release_part(&mut res.bars);
            release_part(&mut res.select);
            for part in &mut res.weak {
                release_part(part);
            }
            for part in &mut res.banners {
                release_part(part);
            }
            release_part(&mut res.hurt);
            for part in &mut res.qte {
                release_part(part);
            }
            release_part(&mut res.qte_warning);
            release_part(&mut res.boss);
            release_part(&mut res.result);
            release(res.states);
        }
    }
}

/// The part's texture made again from `make` when its key changed (at most every 50 ms).
unsafe fn refresh<K: PartialEq + Clone>(dev: P, part: &mut Part<K>, key: &K, make: impl FnOnce() -> Canvas) -> P {
    let stale = part.key.as_ref() != Some(key);
    if stale && part.made.is_none_or(|t| t.elapsed() >= Duration::from_millis(50)) {
        let image = make().image();
        unsafe {
            if part.tex.is_null() || part.size != (image.w, image.h) || !update_texture(part.tex, &image) {
                release(part.tex);
                part.tex = texture(dev, &image);
                part.size = (image.w, image.h);
            }
        }
        part.key = Some(key.clone());
        part.made = Some(Instant::now());
    }
    part.tex
}

unsafe fn draw(dev: P, window: P) -> Option<P> {
    let shown = SHOWN.lock().unwrap().clone();
    unsafe {
        if let Some(shown) = shown.filter(|s| s.battle || s.select.is_some() || s.game_over || s.qte.is_some() || s.result.is_some()) {
            paint(dev, &shown);
        }
        if CROSSHAIR.load(Ordering::Relaxed) {
            crosshair::draw_d3d9(dev, window);
        }
    }
    None
}

unsafe fn paint(dev: P, shown: &Shown) {
    unsafe {
        if lost(dev) {
            reset(dev);
            return;
        }
        if RES.lock().unwrap().as_ref().is_some_and(|r| r.device != dev as usize) {
            reset(dev);
        }
        let mut guard = RES.lock().unwrap();
        if guard.is_none() {
            let states = state_block(dev);
            if states.is_null() {
                return;
            }
            *guard = Some(Res { device: dev as usize, states, scores: Part::default(), bars: Part::default(), select: Part::default(), weak: Vec::new(), banners: Default::default(), hurt: Part::default(), qte: Default::default(), qte_warning: Part::default(), boss: Part::default(), result: Part::default() });
        }
        let res = guard.as_mut().unwrap();
        let states = res.states;
        draw_over(dev, states, |w, h| {
            *SIZE.lock().unwrap() = (w as f32, h as f32);
            let (wf, hf) = (w as f32, h as f32);
            let s = hf / 1080.0;
            if shown.battle {
                let hurt = HURT.lock().unwrap().map(|t| t.elapsed().as_secs_f32()).filter(|&t| t < HURT_TIME);
                if let Some(t) = hurt {
                    let level = ((1.0 - t / HURT_TIME) * HURT_STEPS).ceil() as u8;
                    let tex = refresh(dev, &mut res.hurt, &level, || draw_hurt(level));
                    if !tex.is_null() {
                        quad(dev, tex, (0.0, 0.0, wf, hf));
                    }
                }
                let weak = if WEAK_RINGS.load(Ordering::Relaxed) { WEAK.lock().unwrap().clone() } else { Vec::new() };
                for (i, p) in weak.iter().enumerate() {
                    if res.weak.len() <= i {
                        res.weak.push(Part::default());
                    }
                    let tex = refresh(dev, &mut res.weak[i], &p.color, || draw_weak(p.color));
                    if !tex.is_null() {
                        // the circle the shots are tested against
                        let r = p.r * hf;
                        quad(dev, tex, (p.x * wf - r, p.y * hf - r, 2.0 * r, 2.0 * r));
                    }
                }
                if let Some(life) = shown.boss.filter(|_| BOSS_BAR.load(Ordering::Relaxed)) {
                    // the trail falls to the life over a second
                    let now = life as f32;
                    let trail = {
                        let mut t = BOSS_TRAIL.lock().unwrap();
                        let (v, at) = t.unwrap_or((now, Instant::now()));
                        let fallen = (v - at.elapsed().as_secs_f32() * BOSS_STEPS * 0.25).max(now);
                        let v = if now > v { now } else { fallen };
                        *t = Some((v, Instant::now()));
                        v
                    };
                    let (bw, bh) = ((0.47 * wf) as u32, (34.0 * s).max(8.0) as u32);
                    let key = (life, trail.round() as u16, bw, bh);
                    let tex = refresh(dev, &mut res.boss, &key, || draw_boss(&key));
                    if !tex.is_null() {
                        quad(dev, tex, (0.245 * wf, 100.0 * s - bh as f32 / 2.0, bw as f32, bh as f32));
                    }
                } else {
                    *BOSS_TRAIL.lock().unwrap() = None;
                }
                if SCORES.load(Ordering::Relaxed) {
                    let tex = refresh(dev, &mut res.scores, &(shown.players, w), || draw_scores(&shown.players, wf, s));
                    if !tex.is_null() {
                        quad(dev, tex, (0.0, 0.0, res.scores.size.0 as f32, res.scores.size.1 as f32));
                    }
                }
                if BARS.load(Ordering::Relaxed) {
                    let tex = refresh(dev, &mut res.bars, &(shown.players, w), || draw_bars(&shown.players, wf, s));
                    if !tex.is_null() {
                        let bh = res.bars.size.1 as f32;
                        quad(dev, tex, (0.0, hf - bh, res.bars.size.0 as f32, bh));
                    }
                }
            }
            // the continue countdown: across the picture once every player is dead (the game
            // pauses), else over the dead player's half
            let sub = if shown.free_play { "PRESS START" } else { "INSERT COIN" };
            let joined = shown.players.iter().filter(|p| p.joined).count();
            let dead = shown.cont.iter().filter(|c| c.is_some()).count();
            let mut banners: Vec<(BannerKey, f32, f32)> = Vec::new();
            // the game over picture's atlas is still lost: the payload's banner stays
            if shown.game_over {
                banners.push((("GAME OVER", None, "", (360.0 * s) as u32), wf, hf / 2.0));
            } else if CONTINUE.load(Ordering::Relaxed) {
                if dead > 0 && dead == joined {
                    let n = shown.cont.iter().flatten().max().copied();
                    banners.push((("CONTINUE?", n, sub, (360.0 * s) as u32), wf, hf / 2.0));
                } else {
                    for (i, c) in shown.cont.iter().enumerate() {
                        if let Some(n) = c {
                            let title = if i == 0 { "1P CONTINUE?" } else { "2P CONTINUE?" };
                            banners.push(((title, Some(*n), sub, (230.0 * s) as u32), wf / 2.0, hf / 2.0));
                        }
                    }
                }
            }
            for (i, (key, bw, cy)) in banners.iter().enumerate().take(2) {
                let tex = refresh(dev, &mut res.banners[i], key, || draw_banner(key, *bw));
                if !tex.is_null() {
                    let (tw, th) = (res.banners[i].size.0 as f32, res.banners[i].size.1 as f32);
                    // a lone player's banner: centred on its half
                    let cx = if banners.len() == 1 && *bw == wf { wf / 2.0 } else {
                        let p = if key.0.starts_with('2') { 1 } else { 0 };
                        if *bw == wf { wf / 2.0 } else { wf / 4.0 + p as f32 * wf / 2.0 }
                    };
                    quad(dev, tex, (cx - tw / 2.0, cy - th / 2.0, tw, th));
                }
            }
            if let Some(scores) = shown.result.filter(|_| RESULT.load(Ordering::Relaxed)) {
                let key = (scores, (360.0 * s) as u32, w);
                let tex = refresh(dev, &mut res.result, &key, || draw_result(&key));
                if !tex.is_null() {
                    let (tw, th) = (res.result.size.0 as f32, res.result.size.1 as f32);
                    quad(dev, tex, (wf / 2.0 - tw / 2.0, hf / 2.0 - th / 2.0, tw, th));
                }
            }
            if let Some(q) = &shown.qte {
                // over each player's half (centred alone), in the picture's lower middle
                let side = (360.0 * s) as u32;
                let cy = hf * 0.66;
                if let Some(motion) = q.warning {
                    // above the players' panels, as the event starts
                    let key = (motion, side);
                    let tex = refresh(dev, &mut res.qte_warning, &key, || draw_qte_warning(&key));
                    if !tex.is_null() {
                        quad(dev, tex, (wf / 2.0 - side as f32 / 2.0, hf * 0.32 - side as f32 / 2.0, side as f32, side as f32));
                    }
                }
                let on: Vec<usize> = (0..2).filter(|&i| q.players[i].on).collect();
                for &i in &on {
                    let key = (q.players[i], q.batter, side);
                    let tex = refresh(dev, &mut res.qte[i], &key, || draw_qte(&key));
                    if !tex.is_null() {
                        let cx = if on.len() == 1 { wf / 2.0 } else { wf / 4.0 + i as f32 * wf / 2.0 };
                        quad(dev, tex, (cx - side as f32 / 2.0, cy - side as f32 / 2.0, side as f32, side as f32));
                    }
                }
            }
            if let Some(select) = &shown.select {
                let tex = refresh(dev, &mut res.select, &(select.clone(), w, h), || draw_select(select, wf, hf));
                if !tex.is_null() {
                    quad(dev, tex, (0.0, 0.0, wf, hf));
                }
            }
        });
    }
}
