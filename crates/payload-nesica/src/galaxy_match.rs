//! Hoshi to Tsubasa no Paradox's matching server (`matching/server`, the certificate's `tcphost=`):
//! TCP, each message a u32 length (little endian) then a `PbMessage` (the game's `message.proto`:
//! 1 packet id, 2 type, 3 session id, then the field numbered as the type with the message).
//!
//! * `Ping` (102): `Pong` (103), the game is online only with it (`UOnlineObserverWork`'s
//!   WebServer bit).
//! * `RequestEntryMatching` (200): `ResponseEntryMatching` (201), then a match against the
//!   computer at once: `NotifyMatchMade` (302, the packet id + 1: the match, its one team with the
//!   player, `VsCPU`, and the "dedicated server" whose address is the stage's map the cabinet
//!   travels to, `/Game/Stage/<folder>/<map>` of `StageTable`) and `NotifyMatchBegin` (304). The
//!   stage follows a rotation saved in `galaxy_rotation.json` (a stage played to its end moves it
//!   to the next one): the national battle's (the `StageTable` stages 1xxxx), the boss battle's
//!   (Kizana, play mode 102: the scheduled bosses 30000x of `StageRotation` map type 256 rule 24,
//!   difficulty 10, the boss as the coop mode index) and the 2 on 2's (game mode 1: the
//!   `StageTable` stages of mode 1).
//! * `RequestJoinMatching` (206): `ResponseJoinMatching` (207), joined when the match is the
//!   connection's last one and the player in it. `NotifyMatchFailure` (204) forgets the match.
//! * `RequestCancelMatching` (202): `ResponseCancelMatching` (203).
//! * The store "burst" groups (208-217, cabinets of one shop together): not available, each
//!   request answered at once (a short timeout, the group refused) so that its menus do not wait.
//! * Anything else: `Response` (100) Ok.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

use wal_payload_common::json::Json;
use wal_payload_common::log;

use crate::galaxy_server::{now, player_record, verbose};
use crate::galaxy_tables::table;

pub(crate) const PORT: u16 = 37706;

mod pb {
    pub const RESPONSE: u64 = 100;
    pub const PING: u64 = 102;
    pub const PONG: u64 = 103;
    pub const REQUEST_ENTRY_MATCHING: u64 = 200;
    pub const RESPONSE_ENTRY_MATCHING: u64 = 201;
    pub const REQUEST_CANCEL_MATCHING: u64 = 202;
    pub const RESPONSE_CANCEL_MATCHING: u64 = 203;
    pub const NOTIFY_MATCH_FAILURE: u64 = 204;
    pub const REQUEST_JOIN_MATCHING: u64 = 206;
    pub const RESPONSE_JOIN_MATCHING: u64 = 207;
    pub const REQUEST_ENTRY_BURST_GROUP: u64 = 208;
    pub const REQUEST_CHANGE_BURST_GROUP_MODE: u64 = 210;
    pub const REQUEST_CANCEL_BURST_GROUP: u64 = 212;
    pub const REQUEST_UPDATE_BURST_GROUP: u64 = 214;
    pub const REQUEST_BURST_GROUP_SELECT: u64 = 216;
    pub const NOTIFY_MATCH_MADE: u64 = 302;
    pub const NOTIFY_MATCH_BEGIN: u64 = 304;
}

/// The game's play modes (`EMatchPlayMode`): the boss battle (Kizana).
const PLAY_MODE_BOSS: u64 = 102;
/// The game mode of the 2 on 2.
const GAME_MODE_DUO: u64 = 1;

/// Starts the server (once).
pub(crate) fn start() {
    match TcpListener::bind(("127.0.0.1", PORT)) {
        Ok(listener) => {
            log!("galaxy: matching server on 127.0.0.1:{PORT}");
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    std::thread::spawn(move || {
                        // (the game closing its connection: the end of a session)
                        if let Err(e) = matching(stream)
                            && e.kind() != std::io::ErrorKind::UnexpectedEof
                        {
                            log!("galaxy: matching server: {e}");
                        }
                    });
                }
            });
        }
        Err(e) => log!("galaxy: matching server: 127.0.0.1:{PORT}: {e}"),
    }
}

// ---- protobuf ----

/// A protobuf message being written.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn varint(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.0.push(b);
                return;
            }
            self.0.push(b | 0x80);
        }
    }
    /// A varint field (zero: omitted, as proto3 does for a field without presence).
    fn u(self, field: u64, v: u64) -> Out {
        if v == 0 {
            return self;
        }
        self.opt(field, v)
    }
    /// An optional varint field: written, zero too.
    fn opt(mut self, field: u64, v: u64) -> Out {
        self.varint(field << 3);
        self.varint(v);
        self
    }
    /// An optional varint field copied when the request had it.
    fn some(self, field: u64, v: Option<u64>) -> Out {
        match v {
            Some(v) => self.opt(field, v),
            None => self,
        }
    }
    fn bytes(mut self, field: u64, b: &[u8]) -> Out {
        self.varint(field << 3 | 2);
        self.varint(b.len() as u64);
        self.0.extend_from_slice(b);
        self
    }
    fn msg(self, field: u64, m: Out) -> Out {
        self.bytes(field, &m.0)
    }
}

/// A message's fields: varints and the bytes of length delimited ones, in order.
struct Fields<'a>(Vec<(u64, u64, &'a [u8])>);

impl<'a> Fields<'a> {
    fn parse(mut d: &'a [u8]) -> Fields<'a> {
        fn varint(d: &mut &[u8]) -> Option<u64> {
            let mut v = 0u64;
            for shift in (0..64).step_by(7) {
                let (&b, rest) = d.split_first()?;
                *d = rest;
                v |= u64::from(b & 0x7f) << shift;
                if b < 0x80 {
                    return Some(v);
                }
            }
            None
        }
        let mut out = Vec::new();
        while let Some(tag) = varint(&mut d) {
            let field = tag >> 3;
            match tag & 7 {
                0 => match varint(&mut d) {
                    Some(v) => out.push((field, v, &[][..])),
                    None => break,
                },
                2 => {
                    let Some(len) = varint(&mut d) else { break };
                    let len = (len as usize).min(d.len());
                    out.push((field, 0, &d[..len]));
                    d = &d[len..];
                }
                5 if d.len() >= 4 => d = &d[4..],
                1 if d.len() >= 8 => d = &d[8..],
                _ => break,
            }
        }
        Fields(out)
    }
    /// A varint field (none: absent).
    fn v(&self, n: u64) -> Option<u64> {
        self.0.iter().find(|(k, _, _)| *k == n).map(|x| x.1)
    }
    fn n(&self, n: u64) -> u64 {
        self.v(n).unwrap_or(0)
    }
    fn b(&self, n: u64) -> &'a [u8] {
        self.0.iter().find(|(k, _, _)| *k == n).map_or(&[][..], |x| x.2)
    }
}

// ---- stages ----

pub(crate) struct Stage {
    pub(crate) id: u64,
    /// A boss's mode index (300000 + it).
    index: u64,
    url: String,
}

/// The `StageTable` stages kept by `keep` (its id, mode), in the table's order.
fn stages(keep: impl Fn(u64, i64) -> bool) -> Vec<Stage> {
    let t = table("StageTable");
    let mut out: Vec<Stage> = Vec::new();
    for row in &t.rows {
        let id = t.num(row, "StageID").max(0) as u64;
        let (folder, map) = (t.cell(row, "FolderName"), t.cell(row, "StageMapName"));
        let ok = |s: &str| !s.is_empty() && s.split('/').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        if keep(id, t.num(row, "ModeID")) && ok(folder) && ok(map) && !out.iter().any(|s| s.id == id) {
            out.push(Stage { id, index: id.saturating_sub(300_000), url: format!("/Game/Stage/{folder}/{map}") });
        }
    }
    out
}

/// The national battle's stages (1xxxx).
fn normal_stages() -> Vec<Stage> {
    stages(|id, _| (10_000..20_000).contains(&id))
}

/// The bosses the arcade scheduled (`StageRotation` map type 256, rule 24) at difficulty 10
/// (`BossDifficultyRotation`).
fn boss_stages() -> Vec<Stage> {
    let rotation = table("StageRotation");
    let difficulty = table("BossDifficultyRotation");
    stages(|id, _| {
        (300_001..300_100).contains(&id)
            && rotation.find("StageID", id as i64).any(|r| rotation.num(r, "MapType") == 256 && rotation.num(r, "RuleID") == 24)
            && difficulty.find("ModeIndex", id as i64 - 300_000).any(|r| difficulty.num(r, "DifficultyId") == 10)
    })
}

/// The 2 on 2's stages (mode 1).
fn duo_stages() -> Vec<Stage> {
    stages(|id, mode| mode == 1 && (20_000..30_000).contains(&id))
}

/// The stage ids the server offers (`version`'s `stage_ids`), each rotation's from its current
/// stage on.
pub(crate) fn stage_ids() -> Vec<u64> {
    let from_current = |r: Rotation| {
        let mut pool = r.pool();
        let at = current(r).and_then(|c| pool.iter().position(|s| s.id == c.id)).unwrap_or(0);
        pool.rotate_left(at);
        pool
    };
    let mut ids: Vec<u64> = [Rotation::Duo, Rotation::Boss, Rotation::Normal].into_iter().flat_map(from_current).map(|s| s.id).collect();
    ids.dedup();
    ids
}

// ---- rotations ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum Rotation {
    Normal,
    Boss,
    Duo,
}

impl Rotation {
    fn key(self) -> &'static str {
        match self {
            Rotation::Normal => "normal",
            Rotation::Boss => "boss",
            Rotation::Duo => "duo",
        }
    }
    fn pool(self) -> Vec<Stage> {
        match self {
            Rotation::Normal => normal_stages(),
            Rotation::Boss => boss_stages(),
            Rotation::Duo => duo_stages(),
        }
    }
}

static ROTATION: Mutex<()> = Mutex::new(());

fn rotation_path() -> String {
    format!("{}\\galaxy_rotation.json", crate::drive::data_dir())
}

/// The rotation's current stage (its first one when the saved one is not in it).
fn current(r: Rotation) -> Option<Stage> {
    let _guard = ROTATION.lock().unwrap();
    let saved = std::fs::read_to_string(rotation_path()).ok().and_then(|t| Json::parse(&t)).map_or(0, |j| j.u(r.key()));
    let mut pool = r.pool();
    let i = pool.iter().position(|s| s.id == saved).unwrap_or(0);
    (!pool.is_empty()).then(|| pool.swap_remove(i))
}

/// The stage after `id` in the rotation.
fn next(r: Rotation, id: u64) -> Option<Stage> {
    let mut pool = r.pool();
    let i = pool.iter().position(|s| s.id == id).map_or(0, |i| (i + 1) % pool.len().max(1));
    (!pool.is_empty()).then(|| pool.swap_remove(i))
}

/// The rotation moved past `id` (when it is still its current stage).
fn complete(r: Rotation, id: u64) {
    let Some(cur) = current(r) else { return };
    if cur.id != id {
        return;
    }
    let Some(n) = next(r, id) else { return };
    let _guard = ROTATION.lock().unwrap();
    let path = rotation_path();
    let mut state = std::fs::read_to_string(&path).ok().and_then(|t| Json::parse(&t)).unwrap_or_else(Json::obj);
    state.set(r.key(), Json::num(n.id));
    if let Some(dir) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, state.to_string()) {
        log!("galaxy: {path}: {e}");
    }
    log!("galaxy: {} rotation: stage {id} played, next {}", r.key(), n.id);
}

/// The matches made, by player: their rotation, stage and match id (the rotation moves on when
/// the battle's record comes).
static PENDING: Mutex<Vec<(u64, Rotation, u64, u64)>> = Mutex::new(Vec::new());

/// A match id the game asked for (`matching/match_id/generate`: a battle against the computer it
/// sets up itself) on `stage`: a rotation's when the stage is in one.
pub(crate) fn generated(player: u64, stage: u64, match_id: u64) {
    let Some(rotation) = [Rotation::Normal, Rotation::Duo, Rotation::Boss].into_iter().find(|r| r.pool().iter().any(|s| s.id == stage)) else {
        return;
    };
    let mut pending = PENDING.lock().unwrap();
    pending.retain(|p| p.0 != player);
    pending.push((player, rotation, stage, match_id));
}

/// A battle's record (`battle/record`, `battle/record_2on2`): its rotation moved on when it is the
/// player's match, played to its end.
pub(crate) fn battle_recorded(player: u64, match_id: u64, stage: u64, result: &str, duo: bool) {
    let mut pending = PENDING.lock().unwrap();
    let Some(i) = pending.iter().position(|p| p.0 == player) else { return };
    let (_, rotation, id, made) = pending[i];
    if (rotation == Rotation::Duo) != duo || id != stage || (match_id != 0 && made != match_id) {
        return;
    }
    if ["abort", "cancel", "disconnect"].contains(&result.to_ascii_lowercase().as_str()) {
        return;
    }
    pending.remove(i);
    drop(pending);
    complete(rotation, id);
}

/// The boss battles open now and next (`player/login`'s `open_boss_matches`,
/// `next_boss_matches`): the boss rotation's current boss, a week around now, then the next one.
pub(crate) fn boss_matches() -> (Json, Json) {
    let Some(boss) = current(Rotation::Boss) else { return (Json::Arr(Vec::new()), Json::Arr(Vec::new())) };
    let next = next(Rotation::Boss, boss.id).map_or(boss.index, |s| s.index);
    let (t, week) = (now(), 7 * 86400);
    // `LoginBossRotation` reads the times as text, `YYYY-MM-DD HH:MM:SS`.
    let row = |index: u64, begin: u64, end: u64| {
        Json::obj()
            .with("difficulty_id", Json::num(10))
            .with("mode_index", Json::num(index))
            .with("begin", crate::galaxy_server::datetime(begin))
            .with("end", crate::galaxy_server::datetime(end))
    };
    (vec![row(boss.index, t - week, t + week)].into(), vec![row(next, t + week, t + 2 * week)].into())
}

// ---- the connection ----

/// One cabinet's connection: requests answered until it closes.
fn matching(mut stream: TcpStream) -> std::io::Result<()> {
    // the connection's match: its id and players
    let mut joined: Option<(u64, Vec<u64>)> = None;
    loop {
        let mut len = [0u8; 4];
        stream.read_exact(&mut len)?;
        let n = u32::from_le_bytes(len) as usize;
        if n == 0 || n > 4 << 20 {
            return Err(std::io::Error::other(format!("message length {n}")));
        }
        let mut message = vec![0u8; n];
        stream.read_exact(&mut message)?;
        let f = Fields::parse(&message);
        let (id, typ, session) = (f.n(1), f.n(2), f.v(3));
        let body = Fields::parse(f.b(typ));
        let mut replies: Vec<(u64, u64, Out)> = Vec::new();
        match typ {
            pb::PING => replies.push((id, pb::PONG, Out::default().u(1, id).u(2, now() * 1000))),
            pb::REQUEST_ENTRY_MATCHING => {
                replies.push((id, pb::RESPONSE_ENTRY_MATCHING, Out::default().u(1, 1).u(2, 45)));
                let (match_id, player, made) = match_made(&body);
                joined = Some((match_id, vec![player]));
                replies.push((id + 1, pb::NOTIFY_MATCH_MADE, made));
                replies.push((id, pb::NOTIFY_MATCH_BEGIN, Out::default().u(1, match_id)));
            }
            pb::REQUEST_JOIN_MATCHING => {
                let (player, match_id) = (body.n(1), body.n(2));
                let result = match &joined {
                    Some((m, players)) if *m == match_id => {
                        if players.contains(&player) {
                            0
                        } else {
                            2
                        }
                    }
                    _ => 1,
                };
                log!("galaxy: matching join: player {player} match {match_id}: {result}");
                replies.push((id, pb::RESPONSE_JOIN_MATCHING, Out::default().u(1, id).u(2, result)));
            }
            pb::NOTIFY_MATCH_FAILURE => {
                let failed = body.n(1);
                log!("galaxy: matching failure: match {failed} player {}", body.n(2));
                if joined.as_ref().is_some_and(|(m, _)| *m == failed) {
                    joined = None;
                }
            }
            pb::REQUEST_CANCEL_MATCHING => replies.push((id, pb::RESPONSE_CANCEL_MATCHING, Out::default().u(1, id))),
            pb::REQUEST_ENTRY_BURST_GROUP => replies.push((id, typ + 1, Out::default().opt(1, id).opt(2, 1).opt(3, 2))),
            pb::REQUEST_CHANGE_BURST_GROUP_MODE => replies.push((id, typ + 1, Out::default().opt(1, id).opt(2, 2))),
            pb::REQUEST_CANCEL_BURST_GROUP => replies.push((id, typ + 1, Out::default().u(1, id).opt(2, 0))),
            pb::REQUEST_UPDATE_BURST_GROUP => replies.push((id, typ + 1, Out::default())),
            pb::REQUEST_BURST_GROUP_SELECT => replies.push((id, typ + 1, Out::default().opt(1, id).opt(2, 1).opt(3, 1))),
            _ => {
                log!("galaxy: matching request type {typ} answered Ok");
                replies.push((id, pb::RESPONSE, Out::default().u(1, id)));
            }
        }
        for (packet, reply_type, reply) in replies {
            if typ != pb::PING || verbose() {
                log!("galaxy: matching {typ} -> {reply_type}");
            }
            let mut out = Out::default().u(1, packet).u(2, reply_type);
            if typ == pb::REQUEST_JOIN_MATCHING {
                out = out.some(3, session);
            }
            let out = out.msg(reply_type, reply);
            let mut frame = (out.0.len() as u32).to_le_bytes().to_vec();
            frame.extend_from_slice(&out.0);
            stream.write_all(&frame)?;
        }
    }
}

/// The match made for an entry (`RequestEntryMatching`): its id, the player, `NotifyMatchMade`.
fn match_made(r: &Fields) -> (u64, u64, Out) {
    static SERIAL: Mutex<u64> = Mutex::new(0);
    let match_id = {
        let mut serial = SERIAL.lock().unwrap();
        if *serial == 0 {
            *serial = 100_000 + now() % 900_000_000;
        }
        *serial += 1;
        *serial
    };
    let (player, game_mode, play_mode) = (r.n(1), r.n(25), r.n(7));
    let special = r.n(13) != 0 || r.n(14) != 0 || r.n(22) != 0;
    // the rotation: the 2 on 2, the boss battle or the national one (events, tournaments and
    // other modes: the stage they ask for)
    let rotation = match game_mode {
        GAME_MODE_DUO => Some(Rotation::Duo),
        0 if !special && play_mode == PLAY_MODE_BOSS => Some(Rotation::Boss),
        0 if !special => Some(Rotation::Normal),
        _ => None,
    };
    let stage = rotation.and_then(current).or_else(|| {
        let asked = r.n(18);
        let all = stages(|_, _| true);
        all.into_iter().find(|s| s.id == asked).or_else(|| current(Rotation::Normal))
    });
    let (stage_id, url, index) = stage.as_ref().map_or((r.n(18), String::new(), 0), |s| (s.id, s.url.clone(), s.index));
    if let Some(rotation) = rotation {
        let mut pending = PENDING.lock().unwrap();
        pending.retain(|p| p.0 != player);
        pending.push((player, rotation, stage_id, match_id));
    }
    let record = player_record(player);
    let p = |k: &str| record.as_ref().and_then(|r| r.get("player")).map_or(0, |p| crate::galaxy_server::number(p, k));
    let name = record.as_ref().and_then(|r| r.get("player")).map(|p| p.s("player_name").to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Pilot".into());
    let version = Some(String::from_utf8_lossy(r.b(4)).into_owned()).filter(|v| !v.is_empty()).unwrap_or_else(|| crate::galaxy_server::VERSION.into());
    log!(
        "galaxy: matching entry: player {player} play mode {play_mode} game mode {game_mode}: match {match_id} against the computer, stage {stage_id} ({url})"
    );
    let member = Out::default()
        .opt(1, player)
        .some(2, r.v(2))
        .some(3, r.v(3))
        .bytes(4, name.as_bytes())
        .opt(5, p("rank_id").max(1))
        .opt(6, p("buddy_id").max(1))
        .some(7, r.v(5))
        .bytes(8, r.b(6))
        .opt(9, 0)
        .some(10, r.v(10))
        .some(11, r.v(21))
        .some(12, r.v(22))
        .opt(13, p("rank_id_2on2").max(1));
    let team = Out::default().opt(1, 1).msg(2, member);
    let (mut difficulty, mut coop, mut rule) = (r.v(8), r.v(9), r.v(24));
    match rotation {
        Some(Rotation::Boss) => (difficulty, coop, rule) = (Some(10), Some(index), Some(24)),
        Some(Rotation::Normal) if r.n(9) != 0 => (difficulty, coop, rule) = (Some(0), Some(0), Some(0)),
        _ => {}
    }
    let m = Out::default()
        .opt(1, match_id)
        .opt(2, 1)
        .some(3, r.v(7))
        .some(4, difficulty)
        .some(5, coop)
        .opt(6, 0)
        .msg(7, team)
        .opt(8, stage_id)
        .bytes(9, version.as_bytes())
        .some(10, r.v(11))
        .some(11, r.v(13))
        .some(12, r.v(14))
        .opt(13, 1)
        .some(15, r.v(23))
        .some(17, rule)
        .opt(18, game_mode);
    let ds = Out::default().opt(1, 6789).opt(2, 1).bytes(3, url.as_bytes()).bytes(4, version.as_bytes()).bytes(6, b"0");
    (match_id, player, Out::default().msg(1, m).msg(2, ds).opt(3, 0).opt(4, game_mode).opt(5, stage_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::galaxy_server::{api, form};

    fn call(path: &str, body: &str) -> Json {
        let reply = api(path, &form(body));
        println!("{path}: {reply}");
        reply
    }

    fn money(reply: &Json) -> u64 {
        reply.a("game_moneys").iter().find(|m| crate::galaxy_server::number(m, "game_money_id") == 1).map_or(0, |m| crate::galaxy_server::number(m, "count"))
    }

    /// The made match's stage and map.
    fn entry(player: u64, play_mode: u64, game_mode: u64) -> (u64, u64, String) {
        let request = Out::default().u(1, player).u(3, 7020392000000001).bytes(4, b"70571").opt(7, play_mode).opt(25, game_mode);
        let (match_id, _, made) = match_made(&Fields::parse(&request.0));
        let made = Fields::parse(&made.0);
        let m = Fields::parse(made.b(1));
        let ds = Fields::parse(made.b(2));
        assert_eq!(m.v(13), Some(1), "VsCPU");
        (match_id, m.n(8), String::from_utf8_lossy(ds.b(3)).into_owned())
    }

    /// A player's whole session against the cabinet's tables: `WAL_DDRIVE` a folder with
    /// `Saved\ACRSaved\SaveData` (its `galaxy` records and `galaxy_rotation.json` written).
    #[test]
    #[ignore = "needs WAL_DDRIVE, a folder with the cabinet's Saved\\ACRSaved\\SaveData"]
    fn session() {
        let card = "7020392000000001";
        // a new player each time
        let _ = std::fs::remove_file(format!("{}\\galaxy\\{card}.json", crate::drive::data_dir()));
        let profile = call("player/profile/load", &format!("nesys_id={card}"));
        let id = profile.u("player_id");
        assert!(id > 0);
        let p = format!("player_id={id}");
        call("player/register", &format!("{p}&player_name=Test&buddy_id=1&progresses=%5B%7B%22progress_key%22%3A%22tutorial%22%2C%22status%22%3A2%7D%5D"));
        let login = call("player/login", &p);
        assert_eq!(login.a("open_boss_matches").len(), 1);
        assert!(login.a("progresses").iter().any(|x| x.s("progress_key") == "shop"));
        let data = call("game_data/load", &p);
        assert_eq!(data.a("weapons").len(), 12);
        let start = money(&data);
        assert!(start >= 5000);

        let before = current(Rotation::Normal).unwrap().id;
        let (match_id, stage, url) = entry(id, 101, 0);
        assert_eq!(stage, before);
        assert!(url.starts_with("/Game/Stage/"), "{url}");
        let battle = format!("{p}&match_id={match_id}&stage_id={stage}&battle_result=win&mode_id=1&score=%7B%22total%22%3A2500%7D");
        let reply = call("battle/record", &battle);
        assert_eq!(money(reply.get("update_items").unwrap()), start + 1600);
        assert_ne!(current(Rotation::Normal).unwrap().id, before, "rotation moved");
        let again = call("battle/record", &battle);
        assert_eq!(money(again.get("update_items").unwrap()), start + 1600, "one payment a match");

        let draw = call("gacha/draw", &format!("{p}&gacha_id=100&count=1"));
        assert_eq!(draw.u("result"), 1);
        assert_eq!(call("gacha/draw", &format!("{p}&gacha_id=100&count=1")).get("get_reward_ids"), draw.get("get_reward_ids"), "a retry draws the same");

        let shop = call("shop/buy", &format!("{p}&shop_id=1&reward_id=3000004&game_moneys=%5B%7B%22game_money_id%22%3A1%2C%22count%22%3A2000%7D%5D"));
        assert_eq!(shop.u("result"), 1);
        let items = shop.get("update_items").unwrap();
        assert!(items.a("weapons").iter().any(|w| crate::galaxy_server::number(w, "weapon_id") == 4));
        let broke = call("shop/buy", &format!("{p}&shop_id=1&reward_id=3000035&game_moneys=%5B%7B%22game_money_id%22%3A1%2C%22count%22%3A99999999%7D%5D"));
        assert_eq!(broke.u("result"), 0);

        let paint = call(
            "shop/mecha_parts/change_color",
            &format!("{p}&details=%5B%7B%22reward_id%22%3A5000001%2C%22mecha_part%22%3A%7B%22part_id%22%3A1%2C%22mecha_id%22%3A1%2C%22color_id%22%3A0%7D%2C%22game_moneys%22%3A%5B%5D%7D%5D"),
        );
        assert_eq!(paint.u("result"), 1);
        call("game_data/save", &format!("{p}&mecha_parts=%5B%7B%22part_id%22%3A1%2C%22mecha_id%22%3A1%2C%22design_id%22%3A1%2C%22color_id%22%3A0%7D%5D"));
        let data = call("game_data/load", &p);
        assert!(data.a("mecha_parts").iter().any(|m| crate::galaxy_server::number(m, "part_id") == 1 && crate::galaxy_server::number(m, "color_id") == 1), "paint kept");

        assert_eq!(call("mission/normal", &p).u("result"), 1);

        let boss = current(Rotation::Boss).unwrap();
        let (_, stage, url) = entry(id, PLAY_MODE_BOSS, 0);
        assert_eq!(stage, boss.id);
        assert!(url.contains("boss"), "{url}");
        let (_, stage, _) = entry(id, 101, GAME_MODE_DUO);
        assert!((20_000..30_000).contains(&stage));
        assert!(stage_ids().len() > 10);
    }
}
