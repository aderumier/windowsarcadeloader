//! Synchronica's game server (`sync_v01r03`): HTTPS POSTs of protocol buffers (the game's
//! `sync.proto`, proto2) to `/sync_v01r03/chassis/<name>.php`, each answered by its
//! `<Name>Response`, `result` 1 the success (`gs_sender.xtal`: 2 "already registered", 1xx
//! protocol, 2xx database, 3xx common id server errors).
//!
//! The shop: every song released (`songbit`), no event, telop, ranking or friend. The players
//! (a Banapassport card each, its BAID the server's player id): `<data dir>/<baid>`, a record of
//! this server whose fields 2..136 are `PlayerInfoResponse`'s (answered as they are) and:
//!
//! - 200 BAID, 201 access code, 202 earphone volume, 203 marker volume (`body_sonic`), 204 / 205
//!   the single / multi tutorial status, 206 the login bonuses (`LoginBonusData`), 207 the
//!   generic counters (`GenericCounterData`), 210 the single best scores
//!   (`PlayerSingleScoreData`), 211 the multi ones (`PlayerMultiScoreData`).
//!
//! A card the server does not know: `baidcheck` answers no BAID, the game asks for a name and
//! sends `playerentry`, then `baidcheck` again. The game sends what a play changed
//! (`playresult`): the sync points gained, the settings, the items got as id lists (kept as bits
//! of the item's flags, bit `id % 8` of byte `id / 8`), the stages (best scores per song and
//! level).
//!
//! Every song and level is unlocked for the players too (`get_song_level_*_flg`, visible songs),
//! with `WAL_SYNCHRONICA_UNLOCK_ALL` off: the game's own unlocks.

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use crate::log;
use crate::pb::{Message, Value, Writer};

/// The song bit fields' size (`playinfo.xtal`: `SONG_BYTE_SIZE`).
const SONG_BYTES: usize = 128;
/// The generic counter of a song's stocked clear rate: this + the song id
/// (`common.xtal`: `generic_counter_assign::STOCKED_CLEAR_RATE_BASE`).
const STOCKED_CLEAR_RATE: u64 = 2000;

// the record's own fields
const BAID: u32 = 200;
const ACCESS_CODE: u32 = 201;
const EARPHONE_VOLUME: u32 = 202;
const MARKER_VOLUME: u32 = 203;
const SINGLE_TUTORIAL: u32 = 204;
const MULTI_TUTORIAL: u32 = 205;
const LOGIN_BONUS: u32 = 206;
const COUNTERS: u32 = 207;
const SINGLE_SCORES: u32 = 210;
const MULTI_SCORES: u32 = 211;

// PlayerInfoResponse's fields kept in the record
const NAME: u32 = 2;
const SYNC_POINT: u32 = 3;
const RECENT_SONG: u32 = 17;
const PLAY_COUNT: u32 = 46;
const STAGE_COUNT: u32 = 47;
const ENTRY_DATETIME: u32 = 129;
const FIRST_PLAY_DATETIME: u32 = 130;
const LAST_PLAY_DATETIME: u32 = 131;

struct Server {
    dir: PathBuf,
    name: String,
    unlock_all: bool,
    lock: Mutex<()>,
}

static SERVER: OnceLock<Server> = OnceLock::new();

fn server() -> &'static Server {
    SERVER.get().expect("synchronica server started")
}

fn now() -> String {
    // UTC as JST, the shop's time zone: the format the game sends (`2026-12-02 18:00:00`)
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 9 * 3600;
    let (days, rem) = (secs / 86400, secs % 86400);
    // civil from days (Howard Hinnant)
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

// --- the players ---

fn path(baid: u64) -> PathBuf {
    server().dir.join(baid.to_string())
}

fn load(baid: u64) -> Option<Message> {
    Message::parse(&std::fs::read(path(baid)).ok()?)
}

fn save(baid: u64, player: &Message) {
    if let Err(e) = std::fs::write(path(baid), player.encode()) {
        log(&format!("synchronica: {}: {e}", path(baid).display()));
    }
}

fn baids() -> Vec<u64> {
    let mut ids: Vec<u64> = std::fs::read_dir(&server().dir)
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
        .unwrap_or_default();
    ids.sort();
    ids
}

fn find(access_code: &str) -> Option<(u64, Message)> {
    baids().into_iter().find_map(|id| {
        let p = load(id)?;
        (p.string(ACCESS_CODE).as_deref() == Some(access_code)).then_some((id, p))
    })
}

/// Sets the scalar `field` of `m` (its earlier values removed).
fn set(m: &mut Message, field: u32, value: Value) {
    m.0.retain(|(f, _)| *f != field);
    m.0.push((field, value));
}

fn set_uint(m: &mut Message, field: u32, v: u64) {
    set(m, field, Value::Varint(v));
}

fn set_bytes(m: &mut Message, field: u32, v: &[u8]) {
    set(m, field, Value::Bytes(v.to_vec()));
}

/// Replaces the repeated `field` of `m` by `values` (messages or strings).
fn set_all(m: &mut Message, field: u32, values: Vec<Value>) {
    m.0.retain(|(f, _)| *f != field);
    m.0.extend(values.into_iter().map(|v| (field, v)));
}

/// The bit field `field` of `m` with the bits of `ids` set (bit `id % 8` of byte `id / 8`).
fn add_bits(m: &mut Message, field: u32, ids: &[u64]) {
    if ids.is_empty() {
        return;
    }
    let mut bits = m.bytes(field).map(<[u8]>::to_vec).unwrap_or_default();
    for &id in ids {
        let byte = id as usize / 8;
        if byte >= 4096 {
            continue;
        }
        if bits.len() <= byte {
            bits.resize(byte + 1, 0);
        }
        bits[byte] |= 1 << (id % 8);
    }
    set_bytes(m, field, &bits);
}

/// The bit field `field` of `m` ORed with `bits`.
fn or_bits(m: &mut Message, field: u32, bits: &[u8]) {
    let mut have = m.bytes(field).map(<[u8]>::to_vec).unwrap_or_default();
    if have.len() < bits.len() {
        have.resize(bits.len(), 0);
    }
    for (h, b) in have.iter_mut().zip(bits) {
        *h |= b;
    }
    set_bytes(m, field, &have);
}

fn messages(m: &Message, field: u32) -> Vec<Message> {
    m.all(field)
        .filter_map(|v| match v {
            Value::Bytes(b) => Message::parse(b),
            _ => None,
        })
        .collect()
}

/// A new player: the name, its card, the dates; the settings the game makes itself at its
/// first play (emblems, concierge).
fn new_player(baid: u64, access_code: &str, name: &str) -> Message {
    let mut p = Message::default();
    set_uint(&mut p, BAID, baid);
    set_bytes(&mut p, ACCESS_CODE, access_code.as_bytes());
    set_bytes(&mut p, NAME, name.as_bytes());
    set_uint(&mut p, SYNC_POINT, 0);
    set_uint(&mut p, 4, 1); // sync level
    set_uint(&mut p, EARPHONE_VOLUME, 100);
    set_uint(&mut p, MARKER_VOLUME, 100);
    set_bytes(&mut p, ENTRY_DATETIME, now().as_bytes());
    p
}

// --- the requests ---

fn ok() -> Writer {
    Writer::new().uint(1, 1)
}

/// `BaidCheckRequest` (2 access code): `BaidCheckResponse`, the player's summary; no BAID for a
/// card the server does not know (a new player: the game's registration).
fn baid_check(req: &Message) -> Writer {
    let code = req.string(2).unwrap_or_default();
    let _guard = server().lock.lock().unwrap();
    let Some((baid, p)) = find(&code) else {
        log(&format!("synchronica: card {code}: new, registration"));
        return ok().string(6, &code);
    };
    log(&format!("synchronica: card {code}: player {baid} {:?}", p.string(NAME).unwrap_or_default()));
    let mut w = ok()
        .uint(2, 0) // player type: a Synchronica player
        .uint(4, baid) // mbid
        .uint(5, baid)
        .string(6, &code)
        .uint(7, 1) // published
        .uint(8, 1)
        .string(9, "JPN")
        .string(12, &p.string(NAME).unwrap_or_default());
    for (to, from) in [(13, SYNC_POINT), (14, 4), (15, 5), (17, 7), (18, 8), (19, 11), (20, 12), (21, EARPHONE_VOLUME), (22, MARKER_VOLUME), (23, SINGLE_TUTORIAL), (24, MULTI_TUTORIAL), (25, 43), (26, 44)] {
        if let Some(v) = p.uint(from) {
            w = w.uint(to, v);
        }
    }
    if let Some(title) = p.string(6) {
        w = w.string(16, &title);
    }
    for v in p.all(LOGIN_BONUS) {
        if let Value::Bytes(b) = v {
            w = w.bytes(27, b);
        }
    }
    for (to, from) in [(28, 84), (29, 85)] {
        if let Some(b) = p.bytes(from) {
            w = w.bytes(to, b);
        }
    }
    // the generic counters, with one for each song's stocked clear rate (2000 + song id, the
    // game's check throws without it): 0 when the player has none
    let counters = messages(&p, COUNTERS);
    let have: Vec<u64> = counters.iter().filter_map(|c| c.uint(1)).collect();
    for c in &counters {
        w = w.bytes(30, &c.encode());
    }
    for id in STOCKED_CLEAR_RATE..STOCKED_CLEAR_RATE + SONG_BYTES as u64 * 8 {
        if !have.contains(&id) {
            w = w.message(30, Writer::new().uint(1, id).sint(2, 0));
        }
    }
    w.string(31, &format!("{baid:016}"))
}

/// `PlayerEntryRequest` (2 access code, 7 name): the new player, its BAID.
fn player_entry(req: &Message) -> Writer {
    let code = req.string(2).unwrap_or_default();
    let name = req.string(7).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| server().name.clone());
    let _guard = server().lock.lock().unwrap();
    let (result, baid, p) = match find(&code) {
        Some((baid, p)) => (2, baid, p),
        None => {
            let baid = baids().last().map_or(1, |b| b + 1);
            let p = new_player(baid, &code, &name);
            save(baid, &p);
            log(&format!("synchronica: card {code}: player {baid} {name:?} registered"));
            (1, baid, p)
        }
    };
    Writer::new()
        .uint(1, result)
        .uint(3, baid)
        .uint(4, baid)
        .string(5, &code)
        .uint(6, 1)
        .uint(7, 1)
        .string(8, "JPN")
        .string(11, &p.string(NAME).unwrap_or_default())
        .string(12, &format!("{baid:016}"))
}

/// `PlayerInfoRequest` (1 BAID): the record's `PlayerInfoResponse` fields, every song and level
/// unlocked.
fn player_info(req: &Message) -> Writer {
    let baid = req.uint(1).unwrap_or(0);
    let _guard = server().lock.lock().unwrap();
    let Some(mut p) = load(baid) else {
        return Writer::new().uint(1, 202);
    };
    if server().unlock_all {
        // the three levels and the visible songs
        for field in [35, 36, 37, 38] {
            set_bytes(&mut p, field, &[0xFF; SONG_BYTES]);
        }
    }
    let info = Message(p.0.into_iter().filter(|(f, _)| (2..=136).contains(f)).collect());
    Writer::new().uint(1, 1).raw(&info.encode())
}

/// `PlayerScoreRequest` (1 BAID, 3 level): the best scores of the level.
fn player_score(req: &Message) -> Writer {
    let (baid, level) = (req.uint(1).unwrap_or(0), req.uint(3).unwrap_or(0));
    let _guard = server().lock.lock().unwrap();
    let Some(p) = load(baid) else {
        return Writer::new().uint(1, 202);
    };
    let mut w = ok();
    for s in messages(&p, SINGLE_SCORES).into_iter().filter(|s| s.uint(2) == Some(level)) {
        w = w.bytes(2, &s.encode());
    }
    for s in messages(&p, MULTI_SCORES) {
        w = w.bytes(3, &s.encode());
    }
    w
}

/// A stage's result kept as the song's best at its level: the best of each value.
fn add_single_score(p: &mut Message, stage: &Message) {
    let (song, level) = (stage.uint(2).unwrap_or(0), stage.uint(3).unwrap_or(0));
    let mut scores = messages(p, SINGLE_SCORES);
    let at = scores.iter().position(|s| s.uint(1) == Some(song) && s.uint(2) == Some(level));
    let old = at.map(|i| scores.remove(i));
    let best = |old_field: u32, new_field: u32| {
        let new = stage.uint(new_field).unwrap_or(0);
        old.as_ref().and_then(|o| o.uint(old_field)).map_or(new, |o| o.max(new))
    };
    let mut s = Message::default();
    set_uint(&mut s, 1, song);
    set_uint(&mut s, 2, level);
    set_uint(&mut s, 3, best(3, 14)); // play result
    set_uint(&mut s, 4, best(4, 26)); // combo
    set_uint(&mut s, 5, best(5, 15)); // clear rank
    set_uint(&mut s, 6, best(6, 16)); // score
    set_uint(&mut s, 7, best(7, 17)); // clear rate
    scores.push(s);
    set_all(p, SINGLE_SCORES, scores.iter().map(|s| Value::Bytes(s.encode())).collect());
}

fn add_multi_score(p: &mut Message, stage: &Message) {
    let song = stage.uint(2).unwrap_or(0);
    let mut scores = messages(p, MULTI_SCORES);
    let at = scores.iter().position(|s| s.uint(1) == Some(song));
    let old = at.map(|i| scores.remove(i));
    let best = |old_field: u32, new: u64| old.as_ref().and_then(|o| o.uint(old_field)).map_or(new, |o| o.max(new));
    let mut s = Message::default();
    set_uint(&mut s, 1, song);
    set_uint(&mut s, 2, best(2, stage.uint(33).unwrap_or(0))); // mission level
    set_uint(&mut s, 3, best(3, stage.uint(35).unwrap_or(0))); // multi combo
    scores.push(s);
    set_all(p, MULTI_SCORES, scores.iter().map(|s| Value::Bytes(s.encode())).collect());
}

/// `PlayResultRequest` (1 BAID): the play's changes in the record.
fn play_result(req: &Message) -> Writer {
    let baid = req.uint(1).unwrap_or(0);
    let _guard = server().lock.lock().unwrap();
    let Some(mut p) = load(baid) else {
        return Writer::new().uint(1, 202);
    };
    // the sync points gained
    if let Some(gain) = req.uint(10) {
        let points = p.uint(SYNC_POINT).unwrap_or(0) + gain;
        set_uint(&mut p, SYNC_POINT, points);
    }
    // settings: request field -> record field
    for (from, to) in [
        (11, 4), (12, 5), (13, 7), (14, 8), (15, 9), (16, 10), (17, 11), (18, 12), (20, EARPHONE_VOLUME), (21, MARKER_VOLUME),
        (22, 27), (23, 28), (37, SINGLE_TUTORIAL), (38, MULTI_TUTORIAL), (39, 49),
    ] {
        if let Some(v) = req.uint(from) {
            set_uint(&mut p, to, v);
        }
    }
    if let Some(b) = req.bytes(19) {
        set_bytes(&mut p, 16, b); // favorite songs
    }
    // the items got: get_title.. get_crown, read_tips (24..36) -> their flags (29..41)
    for from in 24..=36 {
        add_bits(&mut p, from + 5, &req.uints(from));
    }
    add_bits(&mut p, 85, &req.uints(42)); // generic items
    if let Some(b) = req.bytes(41) {
        or_bits(&mut p, 84, b); // generic player info
    }
    // multi results, song bits, texts, ints (43..84 -> 87..128)
    for from in 43..=84 {
        match req.get(from) {
            Some(Value::Bytes(b)) if from <= 64 => or_bits(&mut p, from + 44, b),
            Some(v) => set(&mut p, from + 44, v.clone()),
            None => {}
        }
    }
    let bonuses: Vec<Value> = req.all(40).cloned().collect();
    if !bonuses.is_empty() {
        set_all(&mut p, LOGIN_BONUS, bonuses);
    }
    let counters: Vec<Value> = req.all(85).cloned().collect();
    if !counters.is_empty() {
        set_all(&mut p, COUNTERS, counters.clone());
        set_all(&mut p, 86, counters);
    }
    // the stages
    let stages = messages(req, 87);
    let mut recent = p.uints(RECENT_SONG);
    for stage in &stages {
        let (song, level) = (stage.uint(2).unwrap_or(0), stage.uint(3).unwrap_or(0));
        let multi = stage.uint(1).unwrap_or(0) != 0;
        if multi {
            add_multi_score(&mut p, stage);
            set_uint(&mut p, 24, song);
            set_uint(&mut p, 25, level);
        } else {
            add_single_score(&mut p, stage);
            set_uint(&mut p, 22, song);
            set_uint(&mut p, 23, level);
        }
        for (from, to) in [(8, 18), (10, 20), (11, 21)] {
            if let Some(v) = stage.uint(from) {
                set_uint(&mut p, to, v);
            }
        }
        if let Some(b) = stage.bytes(9) {
            set_bytes(&mut p, 19, b); // last extract (filter)
        }
        if let Some(b) = stage.bytes(27) {
            set_bytes(&mut p, 26, b); // last options
        }
        recent.retain(|s| *s != song);
        recent.insert(0, song);
        log(&format!(
            "synchronica: player {baid}: song {song} level {level}: score {}, rate {}, combo {}",
            stage.uint(16).unwrap_or(0),
            stage.uint(17).unwrap_or(0),
            stage.uint(26).unwrap_or(0)
        ));
    }
    recent.truncate(10);
    set_all(&mut p, RECENT_SONG, recent.into_iter().map(Value::Varint).collect());
    let plays = p.uint(PLAY_COUNT).unwrap_or(0) + 1;
    set_uint(&mut p, PLAY_COUNT, plays);
    let stage_count = p.uint(STAGE_COUNT).unwrap_or(0) + stages.len() as u64;
    set_uint(&mut p, STAGE_COUNT, stage_count);
    let date = req.string(3).unwrap_or_else(now);
    if p.get(FIRST_PLAY_DATETIME).is_none() {
        set_bytes(&mut p, FIRST_PLAY_DATETIME, date.as_bytes());
    }
    set_bytes(&mut p, LAST_PLAY_DATETIME, date.as_bytes());
    p.0.sort_by_key(|(f, _)| *f);
    save(baid, &p);
    log(&format!("synchronica: player {baid}: play saved ({} stages, {} sync points)", stages.len(), p.uint(SYNC_POINT).unwrap_or(0)));
    ok()
}

/// `RewardSetRequest` (2 access code, 7..19 the items): the items in the player's flags.
fn reward_set(req: &Message) -> Writer {
    let code = req.string(2).unwrap_or_default();
    let _guard = server().lock.lock().unwrap();
    if let Some((baid, mut p)) = find(&code) {
        // get_title.. get_crown (7..18) -> their flags (29..40), generic items (19) -> 85
        for from in 7..=18 {
            add_bits(&mut p, from + 22, &req.uints(from));
        }
        add_bits(&mut p, 85, &req.uints(19));
        save(baid, &p);
    }
    ok()
}

/// The answer to `name`'s request (`None`: unknown).
fn answer(name: &str, req: &Message) -> Option<Writer> {
    Some(match name {
        // the game and card servers up
        "heartbeat" => ok().uint(2, 1).uint(3, 1),
        "songbit" => ok().bytes(2, &[0xFF; SONG_BYTES]).bytes(3, &[0xFF; SONG_BYTES]).bytes(4, &[0xFF; SONG_BYTES]),
        // the shop's operation flags (bit 0: a Namco shop), a bit field the game needs
        "chassisoperation" => ok().bytes(2, &[0; 16]),
        "eventinfo" | "recommendedsong" | "telopcheck" | "rankinginfo" | "bookkeeping" | "headclerk2" => ok(),
        "gettelop" => ok().string(2, "2015-01-01 00:00:00").string(3, "2099-12-31 23:59:59").string(4, ""),
        "baidcheck" => baid_check(req),
        "playerentry" => player_entry(req),
        "playerinfo" => player_info(req),
        "playerscore" => player_score(req),
        "playerranking" | "friendinfo" | "friendrequest" | "imageupload" | "playerunlock" | "bnidflgset" => ok(),
        "bnidflgget" => ok(),
        "playresult" => play_result(req),
        "rewardset" => reward_set(req),
        // no serial codes: "not found"
        "serialcheck" | "serialmodify" => Writer::new().uint(1, 362).uint(2, 1),
        _ => return None,
    })
}

fn route(method: &str, target: &str, body: &[u8]) -> Option<Vec<u8>> {
    let name = target.rsplit('/').next().unwrap_or("").trim_end_matches(".php").to_ascii_lowercase();
    let req = Message::parse(body).unwrap_or_default();
    if crate::verbose() {
        log(&format!("synchronica: {method} {target} {}", req.dump()));
    }
    let Some(answer) = answer(&name, &req) else {
        log(&format!("synchronica: {method} {target}: unknown request ({} bytes)", body.len()));
        return None;
    };
    Some(answer.0)
}

/// Starts the server on `addr` (`host:port`), its players in `data_dir`, a new player's name
/// `name` when the game sends none; `unlock_all`: every song and level the players'.
pub fn start(addr: &str, data_dir: &str, name: &str, unlock_all: bool, logger: fn(&str), verbose: bool) {
    let _ = crate::LOGGER.set(logger);
    let _ = crate::VERBOSE.set(verbose);
    let dir = PathBuf::from(data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log(&format!("synchronica: {}: {e}", dir.display()));
    }
    let _ = SERVER.set(Server { dir, name: name.chars().take(8).collect(), unlock_all, lock: Mutex::new(()) });
    let config = match crate::tls_config() {
        Ok(c) => Arc::new(c),
        Err(e) => return log(&format!("synchronica: TLS: {e}")),
    };
    let listener = match TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) => return log(&format!("synchronica: {addr}: {e}")),
    };
    log(&format!("synchronica: listening on https://{addr}, players in {data_dir}"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let config = config.clone();
            std::thread::spawn(move || {
                if let Err(e) = crate::serve(stream, config, route, "application/x-protobuf") {
                    if crate::verbose() {
                        log(&format!("synchronica: connection: {e}"));
                    }
                }
            });
        }
    });
}
