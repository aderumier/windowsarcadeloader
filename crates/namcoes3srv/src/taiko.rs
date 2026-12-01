//! Taiko no Tatsujin Nijiro Version's game server (`v12r00`): HTTPS POSTs of protocol buffers
//! (the game's `taiko.proto` and `vsinterface.proto`, proto2) to `/v12r00/chassis/<name>.php`
//! (the startup authentication `/v01r00/chassis/startupauth.php`), each answered by its
//! `<Name>Response`, `result` 1 the success.
//!
//! The shop: every song, the server's events and the AI battles off. The players (a Banapassport
//! card each, its BAID the server's player id): `<data dir>/<baid>`, a record of this server:
//!
//! - 1 BAID, 2 access code, 3 name (MY DON), 4 title, 5 title plate, 6..8 MY DON's colors (face,
//!   body, limbs), 9 the costume (`CostumeData`), 10 favorite songs, 11 recent songs, 12 the
//!   last play's date, 13 the play count, 14 the options (`default_option_setting`), 15 the notes
//!   position, 16 voice, 17 skip, 18 the last play mode, 19 / 20 the difficulties last played
//!   (course, star), 21 tone (`default_tone_setting`), 22 the achievement panel shown, 23 its
//!   type, 24 dan on, 25 the generic info flags, 30 the best scores (a [`Best`] each).
//!
//! The players own every song, tone, title and costume (the flags all set).

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use crate::log;
use crate::pb::{Message, Value, Writer};

/// The largest song id (`datatable/musicinfo.bin`'s `uniqueId`).
const SONG_MAX: usize = 895;
/// The largest title id (`shougou.bin`), tone id (`neiro.bin`).
const TITLE_MAX: usize = 765;
const TONE_MAX: usize = 19;
/// The largest costume id of each part (`don_cos.bin`): kigurumi, head, body, face, puchi.
const COSTUME_MAX: [usize; 5] = [32, 136, 155, 55, 63];

/// The difficulties: easy, normal, hard, extreme (oni), ura (hidden extreme).
const LEVELS: u64 = 5;

struct Server {
    dir: PathBuf,
    name: String,
    lock: Mutex<()>,
}

static SERVER: OnceLock<Server> = OnceLock::new();

fn server() -> &'static Server {
    SERVER.get().expect("taiko server started")
}

/// A bit field of `max + 1` bits, all set.
fn all_flags(max: usize) -> Vec<u8> {
    vec![0xFF; max / 8 + 1]
}

fn now() -> String {
    // UTC as JST, the shop's time zone: the format the game sends (`2026-12-01 18:00:00`)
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
        log(&format!("taiko: {}: {e}", path(baid).display()));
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
        (p.string(2).as_deref() == Some(access_code)).then_some((id, p))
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

fn set_list(m: &mut Message, field: u32, values: &[u64]) {
    m.0.retain(|(f, _)| *f != field);
    m.0.extend(values.iter().map(|v| (field, Value::Varint(*v))));
}

/// A best score of a song at a difficulty: 1 song, 2 level, 3 score, 4 score rate, 5 crown (the
/// stage's `play_result`: 0 none, 1 clear, 2 full combo, 3 donderful combo), 6 score rank,
/// 7 good, 8 ok, 9 bad, 10 drum rolls, 11 combo, 12 the option flags.
struct Best {
    song: u64,
    level: u64,
    score: u64,
    rate: u64,
    crown: u64,
    rank: u64,
}

fn bests(player: &Message) -> Vec<Best> {
    player
        .all(30)
        .filter_map(|v| match v {
            Value::Bytes(b) => Message::parse(b),
            _ => None,
        })
        .map(|m| Best {
            song: m.uint(1).unwrap_or(0),
            level: m.uint(2).unwrap_or(0),
            score: m.uint(3).unwrap_or(0),
            rate: m.uint(4).unwrap_or(0),
            crown: m.uint(5).unwrap_or(0),
            rank: m.uint(6).unwrap_or(0),
        })
        .collect()
}

// --- the requests ---

fn costume(player: &Message) -> Writer {
    let saved = player.message(9).unwrap_or_default();
    let mut w = Writer::new();
    for i in 1..=5 {
        w = w.uint(i, saved.uint(i).unwrap_or(0));
    }
    w
}

/// `BAIDRequest`: a card. Known: its player; unknown: a new player (`player_type` 1), the game
/// asks for its MY DON's name (`MydonEntryRequest`).
fn baid_check(req: &Message) -> Writer {
    let code = req.string(2).unwrap_or_default();
    let Some((baid, p)) = find(&code) else {
        log(&format!("taiko: card {code}: new player"));
        return Writer::new().uint(1, 1).uint(2, 1).uint(3, 1);
    };
    log(&format!("taiko: card {code}: player {baid} {:?}", p.string(3).unwrap_or_default()));
    let bests = bests(&p);
    // clear, full combo, donderful combo at the extreme / ura difficulties
    let mut crowns = [0u64; 3];
    let mut ranks = [0u64; 7];
    for b in bests.iter().filter(|b| b.level >= 4) {
        if (1..=3).contains(&b.crown) {
            crowns[b.crown as usize - 1] += 1;
        }
        if (2..=8).contains(&b.rank) {
            ranks[b.rank as usize - 2] += 1;
        }
    }
    let mut w = Writer::new()
        .uint(1, 1)
        .uint(2, 0)
        .uint(3, 1)
        .uint(4, 1)
        .uint(5, baid)
        .string(6, &code)
        .uint(7, 1)
        .uint(8, 1)
        .string(9, "JPN")
        .uint(10, 1)
        .uint(11, 1)
        .string(12, &p.string(3).unwrap_or_else(|| server().name.clone()))
        .string(13, &p.string(4).unwrap_or_default())
        .uint(14, p.uint(5).unwrap_or(0))
        .uint(15, p.uint(6).unwrap_or(0))
        .uint(16, p.uint(7).unwrap_or(0))
        .uint(17, p.uint(8).unwrap_or(0))
        .message(18, costume(&p));
    for (i, max) in COSTUME_MAX.iter().enumerate() {
        w = w.bytes(19 + i as u32, &all_flags(*max));
    }
    w = w
        .string(24, &p.string(12).unwrap_or_else(now))
        .uint(25, p.uint(24).unwrap_or(1))
        .uint(26, 0)
        .uint(27, p.uint(21).unwrap_or(0))
        // read without a check (its first byte: the generic info's two flags)
        .bytes(28, p.bytes(25).unwrap_or(&[0; 4]));
    for c in crowns {
        w = w.uint(29, c);
    }
    for r in ranks {
        w = w.uint(30, r);
    }
    // the achievement panel's difficulty: 1 easy .. 5 ura (0: the player board's script fails)
    w.uint(31, p.uint(22).unwrap_or(1)).uint(32, p.uint(23).filter(|d| (1..=5).contains(d)).unwrap_or(4))
}

/// `MydonEntryRequest`: a new player, its card and MY DON's name.
fn mydon_entry(req: &Message) -> Writer {
    let code = req.string(2).unwrap_or_default();
    let name = req.string(7).filter(|n| !n.is_empty()).unwrap_or_else(|| server().name.clone());
    let _guard = server().lock.lock().unwrap_or_else(|e| e.into_inner());
    let baid = match find(&code) {
        Some((baid, _)) => baid,
        None => {
            let baid = baids().last().copied().unwrap_or(0) + 1;
            let mut p = Message::default();
            set_uint(&mut p, 1, baid);
            set_bytes(&mut p, 2, code.as_bytes());
            set_bytes(&mut p, 3, name.as_bytes());
            save(baid, &p);
            log(&format!("taiko: player {baid} {name:?} registered (card {code})"));
            baid
        }
    };
    Writer::new()
        .uint(1, 1)
        .uint(2, 1)
        .uint(3, 1)
        .uint(4, baid)
        .string(5, &code)
        .uint(6, 1)
        .uint(7, 1)
        .string(8, "JPN")
        .uint(9, 1)
        .uint(10, 1)
        .string(11, &name)
}

fn user_data(req: &Message) -> Writer {
    let p = load(req.uint(1).unwrap_or(0)).unwrap_or_default();
    let mut w = Writer::new()
        .uint(1, 1)
        .bytes(2, &all_flags(TONE_MAX))
        .bytes(3, &all_flags(TITLE_MAX))
        .bytes(4, &all_flags(SONG_MAX))
        .bytes(5, &all_flags(SONG_MAX));
    for s in p.uints(10) {
        w = w.uint(6, s);
    }
    for s in p.uints(11) {
        w = w.uint(7, s);
    }
    w = w.uint(8, 0).uint(9, 1).uint(10, 0).uint(11, 1);
    // the play options (read without a check: a new player's are zero)
    w = w.bytes(12, p.bytes(14).unwrap_or(&[0; 2]));
    let notes = p.uint(15).unwrap_or(0) as i64;
    w.sint(13, notes)
        .uint(14, p.uint(16).unwrap_or(1))
        .uint(15, p.uint(17).unwrap_or(0))
        .uint(16, p.uint(18).unwrap_or(0))
        .uint(17, p.uint(19).unwrap_or(0))
        .uint(18, p.uint(20).unwrap_or(0))
        .uint(19, p.uint(13).unwrap_or(0))
        .uint(20, p.uints(11).len() as u64)
        .uint(21, 0)
}

fn self_best(req: &Message) -> Writer {
    let p = load(req.uint(1).unwrap_or(0)).unwrap_or_default();
    let level = req.uint(4).unwrap_or(0);
    let mut songs = req.uints(5);
    let bests = bests(&p);
    if songs.is_empty() {
        songs = bests.iter().filter(|b| b.level == level).map(|b| b.song).collect();
    }
    let mut w = Writer::new().uint(1, 1).uint(2, level);
    // every song asked gets its entry, zero when never played: the game starts a song only once
    // the player's best of its difficulty has arrived
    for song in songs {
        let best = bests.iter().find(|b| b.song == song && b.level == level);
        // the ura difficulty's best of the song
        let ura = bests.iter().find(|u| u.song == song && u.level == LEVELS);
        let m = Writer::new()
            .uint(1, song)
            .uint(2, best.map_or(0, |b| b.score))
            .uint(3, best.map_or(0, |b| b.rate))
            .uint(4, ura.map_or(0, |u| u.score))
            .uint(5, ura.map_or(0, |u| u.rate));
        w = w.message(3, m);
    }
    w
}

/// `CrownsDataResponse` (both arrays gzip): per song a 16-bit word, two bits per difficulty (1 clear, 2 full
/// combo), and a byte of the donderful combos, a bit per difficulty.
fn crowns_data(req: &Message) -> Writer {
    let p = load(req.uint(1).unwrap_or(0)).unwrap_or_default();
    let mut crown = vec![0u8; (SONG_MAX + 1) * 2];
    let mut donderful = vec![0u8; SONG_MAX + 1];
    for b in bests(&p) {
        let (song, shift) = (b.song as usize, (b.level.saturating_sub(1) * 2) as u32);
        if song > SONG_MAX || b.level == 0 || b.level > LEVELS {
            continue;
        }
        let word = u16::from_le_bytes([crown[song * 2], crown[song * 2 + 1]]) | (b.crown.min(2) as u16) << shift;
        crown[song * 2..song * 2 + 2].copy_from_slice(&word.to_le_bytes());
        if b.crown >= 3 {
            donderful[song] |= 1 << (b.level - 1);
        }
    }
    Writer::new().uint(1, 1).bytes(2, &gzip(&crown)).bytes(3, &gzip(&donderful))
}

/// `PlayResultRequest`: the play's data (`PlayResultDataRequest`, gzip) saved to the player.
fn play_result(req: &Message) -> Writer {
    let Some(data) = req.bytes(5) else { return Writer::new().uint(1, 1) };
    let data = gunzip(data).unwrap_or_else(|| data.to_vec());
    let Some(play) = Message::parse(&data) else {
        log("taiko: play result unreadable");
        return Writer::new().uint(1, 1);
    };
    if crate::verbose() {
        log(&format!("taiko: play result {}", play.dump()));
    }
    let baid = play.uint(1).unwrap_or(0);
    let _guard = server().lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut p) = load(baid) else {
        log(&format!("taiko: play result of unknown player {baid} (a guest)"));
        return Writer::new().uint(1, 1);
    };
    let mut recent = p.uints(11);
    let mut favorites = p.uints(10);
    let mut stored: Vec<Message> = p.all(30).filter_map(|v| if let Value::Bytes(b) = v { Message::parse(b) } else { None }).collect();
    let mut last_options = None;
    for stage in play.all(8).filter_map(|v| if let Value::Bytes(b) = v { Message::parse(b) } else { None }) {
        let (song, level) = (stage.uint(1).unwrap_or(0), stage.uint(2).unwrap_or(0));
        let (score, rate, crown, rank) =
            (stage.uint(5).unwrap_or(0), stage.uint(6).unwrap_or(0), stage.uint(4).unwrap_or(0), stage.uint(7).unwrap_or(0));
        log(&format!("taiko: player {baid}: song {song} level {level}: score {score}, result {crown}, rank {rank}"));
        let at = stored.iter().position(|m| m.uint(1) == Some(song) && m.uint(2) == Some(level));
        let mut best = at.map(|i| stored[i].clone()).unwrap_or_default();
        set_uint(&mut best, 1, song);
        set_uint(&mut best, 2, level);
        if score >= best.uint(3).unwrap_or(0) {
            set_uint(&mut best, 3, score);
            set_uint(&mut best, 4, rate);
            for (field, from) in [(7, 8), (8, 9), (9, 10), (10, 11), (11, 12)] {
                set_uint(&mut best, field, stage.uint(from).unwrap_or(0));
            }
        }
        let (old_crown, old_rank) = (best.uint(5).unwrap_or(0), best.uint(6).unwrap_or(0));
        set_uint(&mut best, 5, old_crown.max(crown));
        set_uint(&mut best, 6, old_rank.max(rank));
        match at {
            Some(i) => stored[i] = best,
            None => stored.push(best),
        }
        if stage.uint(25) == Some(1) || !recent.contains(&song) {
            recent.retain(|s| *s != song);
            recent.insert(0, song);
            recent.truncate(10);
        }
        let favorite = stage.uint(24) == Some(1);
        if favorite && !favorites.contains(&song) {
            favorites.push(song);
        } else if !favorite {
            favorites.retain(|s| *s != song);
        }
        last_options = Some(stage);
    }
    p.0.retain(|(f, _)| *f != 30);
    p.0.extend(stored.iter().map(|m| (30, Value::Bytes(m.encode()))));
    set_list(&mut p, 11, &recent);
    set_list(&mut p, 10, &favorites);
    if let Some(stage) = last_options {
        if let Some(o) = stage.bytes(13) {
            set_bytes(&mut p, 14, o);
        }
        set_uint(&mut p, 15, stage.uint(15).unwrap_or(0));
        set_uint(&mut p, 16, stage.uint(16).unwrap_or(1));
        set_uint(&mut p, 17, stage.uint(17).unwrap_or(0));
        if let Some(t) = stage.bytes(14).and_then(|t| t.first()) {
            set_uint(&mut p, 21, *t as u64);
        }
    }
    if let Some(c) = play.bytes(20) {
        set_bytes(&mut p, 9, c);
    }
    if let Some(t) = play.string(21) {
        set_bytes(&mut p, 4, t.as_bytes());
    }
    if let Some(t) = play.uint(22) {
        set_uint(&mut p, 5, t);
    }
    set_uint(&mut p, 18, play.uint(23).unwrap_or(0));
    for (field, from) in [(19, 29), (20, 30)] {
        if let Some(v) = play.uint(from) {
            set_uint(&mut p, field, v);
        }
    }
    set_bytes(&mut p, 12, play.string(4).unwrap_or_else(now).as_bytes());
    let plays = p.uint(13).unwrap_or(0) + 1;
    set_uint(&mut p, 13, plays);
    p.0.sort_by_key(|(f, _)| *f);
    save(baid, &p);
    Writer::new().uint(1, 1)
}

/// `data` as a gzip member (the crown flags travel compressed).
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut crc = !0u32;
    for b in data {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 6));
    out.extend((!crc).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

/// A gzip member's data.
fn gunzip(gz: &[u8]) -> Option<Vec<u8>> {
    if gz.len() < 18 || gz[0] != 0x1f || gz[1] != 0x8b {
        return None;
    }
    let flags = gz[3];
    let mut at = 10;
    if flags & 4 != 0 {
        at += 2 + u16::from_le_bytes([gz[10], gz[11]]) as usize;
    }
    for bit in [8, 16] {
        if flags & bit != 0 {
            at += gz.get(at..)?.iter().position(|b| *b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    miniz_oxide::inflate::decompress_to_vec(gz.get(at..gz.len() - 8)?).ok()
}

/// The answer to `name`'s request (`None`: unknown).
fn answer(name: &str, req: &Message) -> Option<Writer> {
    let ok = || Writer::new().uint(1, 1);
    Some(match name {
        "startupauth" => {
            // the cabinet's operation settings answered as sent
            let mut w = ok();
            for v in req.all(8) {
                if let Value::Bytes(b) = v {
                    w = w.bytes(3, b);
                }
            }
            w
        }
        "heartbeat" => ok().uint(2, 1).uint(3, 1),
        "bookkeeping" => ok(),
        "initialdatacheck" => ok().bytes(2, &all_flags(SONG_MAX)).uint(9, 0).uint(10, 0).uint(11, 0),
        "gettelop" => ok().uint(2, 1).string(3, "2020-01-01 00:00:00").string(4, "2099-12-31 23:59:59").string(5, ""),
        "getfolder" => ok(),
        "getshopfolder" => ok().uint(2, 1).uint(3, 1),
        "getsongintroduction" => ok(),
        "tournamentcheck" => ok(),
        "baidcheck" => baid_check(req),
        "mydonentry" => mydon_entry(req),
        "userdata" => user_data(req),
        "selfbest" => self_best(req),
        "crownsdata" => crowns_data(req),
        "playresult" => play_result(req),
        "challengecompe" => ok(),
        "getaidata" => ok().uint(3, 0),
        "getaiscore" => ok(),
        // the game's tokens (datatable token.bin: 1, 1000): one entry each, else its lookup of the
        // shop folder's token finds none (a crash)
        "gettokencount" => ok().message(2, Writer::new().uint(1, 1).sint(2, 0)).message(2, Writer::new().uint(1, 1000).sint(2, 0)),
        "addtokencount" => ok(),
        "songpurchase" => ok().sint(2, 0),
        _ => return None,
    })
}

fn route(method: &str, target: &str, body: &[u8]) -> Option<Vec<u8>> {
    let name = target.rsplit('/').next().unwrap_or("").trim_end_matches(".php").to_ascii_lowercase();
    let req = Message::parse(body).unwrap_or_default();
    if crate::verbose() {
        log(&format!("taiko: {method} {target} {}", req.dump()));
    }
    let Some(answer) = answer(&name, &req) else {
        log(&format!("taiko: {method} {target}: unknown request ({} bytes)", body.len()));
        return None;
    };
    Some(answer.0)
}

/// One connection: TLS, one request and its answer, then the TLS close: the game closes its
/// side (close notify) and waits for ours (a connection closed without it is an error, "short
/// read"; closed before the game's, "connection reset by peer").
fn serve(mut tcp: std::net::TcpStream, config: Arc<rustls::ServerConfig>) -> Result<(), String> {
    let mut conn = rustls::ServerConnection::new(config).map_err(|e| e.to_string())?;
    let result = crate::http(rustls::Stream::new(&mut conn, &mut tcp), route, "application/protobuf", true);
    let _ = tcp.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    loop {
        match conn.read_tls(&mut tcp) {
            Ok(0) | Err(_) => break,
            Ok(_) => match conn.process_new_packets() {
                Ok(state) if state.peer_has_closed() => break,
                Ok(_) => {}
                Err(_) => break,
            },
        }
    }
    conn.send_close_notify();
    while conn.wants_write() {
        conn.write_tls(&mut tcp).map_err(|e| e.to_string())?;
    }
    result
}

/// Starts the server on `addr` (`host:port`), its players in `data_dir`, a new player's name
/// `name` when the game sends none.
pub fn start(addr: &str, data_dir: &str, name: &str, logger: fn(&str), verbose: bool) {
    let _ = crate::LOGGER.set(logger);
    let _ = crate::VERBOSE.set(verbose);
    let dir = PathBuf::from(data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log(&format!("taiko: {}: {e}", dir.display()));
    }
    let _ = SERVER.set(Server { dir, name: name.chars().take(12).collect(), lock: Mutex::new(()) });
    let config = match crate::tls_config() {
        Ok(c) => Arc::new(c),
        Err(e) => return log(&format!("taiko: TLS: {e}")),
    };
    let listener = match TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) => return log(&format!("taiko: {addr}: {e}")),
    };
    log(&format!("taiko: listening on https://{addr}, players in {data_dir}"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let config = config.clone();
            std::thread::spawn(move || {
                if let Err(e) = serve(stream, config) {
                    if crate::verbose() {
                        log(&format!("taiko: connection: {e}"));
                    }
                }
            });
        }
    });
}
