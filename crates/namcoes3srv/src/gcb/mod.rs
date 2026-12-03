//! Mobile Suit Gundam U.C. Card Builder's game server ("nue", `nue.protocol.gcb.r55`), run in the
//! game process by its payload: plain HTTP, `POST /` with a `Request` (protocol buffers, proto2,
//! `X-Nue-Protobuf-Revision: 55`), answered by a `Response` of the same type and request id,
//! `error` 0 and the answer in the field of the request's (`register_pcb` 100, ...).
//!
//! The game is built with protobuf-lite: no descriptor in the executable. Its schema
//! (`gcb_r55.proto`, compiled to `gcb_r55.desc`) was recovered from the generated code
//! (`tools/`: field numbers, types, required fields and enum ranges; names where known). A
//! message the game reads must hold all its required fields (else the whole answer is refused):
//! [`Schema::encode`] gives the missing ones their defaults (an enum: its first value).

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use crate::graphene::{Obj, Schema, V, get, leak, string, uint};
use crate::log;
use crate::pb::Message;

/// The schema (`protoc --descriptor_set_out`: a `FileDescriptorSet`, its file 1).
const DESCRIPTOR_SET: &[u8] = include_bytes!("gcb_r55.desc");

/// The request types, `Request`'s fields from 100 (113: none).
const METHODS: [&str; 36] = [
    "register_pcb",
    "pre_load_card",
    "load_card",
    "register_card",
    "save_player_battle",
    "load_access_code",
    "ping",
    "check_time",
    "save_charge",
    "bnpc_lock",
    "save_wave_battle",
    "save_peer_network_info",
    "check_information",
    "",
    "load_ranking",
    "save_local_battle",
    "use_buy_mode_s",
    "use_buy_mode_t",
    "load_card_t",
    "register_pcb_ack",
    "save_card_pay_s",
    "save_card_pay_t",
    "save_starter_pay",
    "save_tutorial",
    "verify_banacoin",
    "execute_banacoin",
    "load_banacoin",
    "alert_banacoin",
    "alert_player_battle_init",
    "save_user_play_research_data",
    "save_inside_data_s",
    "save_inside_data_t",
    "load_emergency_mission",
    "load_season_battle_data",
    "load_ghost",
    "save_season_battle",
];

struct Server {
    schema: Schema,
    dir: PathBuf,
    /// A new player's name (`WAL_NAMCOES3_PROFILE_NAME`).
    name: String,
    /// The server's `host:port`.
    addr: String,
    lock: Mutex<()>,
}

static SERVER: OnceLock<Server> = OnceLock::new();

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

const SUCCESS: u64 = 0;

/// The answer to one request: (error, the answer's fields; `None`: no answer message).
fn answer(server: &Server, method: &str, _req: &Obj, body: &Obj) -> (u64, Option<Obj>) {
    match method {
        "register_pcb" => {
            // the STUN / TURN / matching servers: the matching one this server's `/match` (one
            // cabinet: nobody to match), maintenance far away; charge data storage initialized
            // (its job waits for it)
            let port: u64 = server.addr.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(9002);
            let uri = format!("{}/match", server.addr);
            let servers = (0..3).map(|t| vec![("server_type", V::U(t)), ("uri", V::S(uri.clone())), ("port", V::U(port))]).collect();
            (
                SUCCESS,
                Some(vec![
                    ("server_info", V::List(servers)),
                    ("game_parameter", V::M(game_parameter())),
                    ("server_maintenance_info", V::M(vec![("maintenance_start_at", V::U(2005364002)), ("maintenance_end_at", V::U(2005364004))])),
                    ("charge_data_init_flg", V::U(1)),
                    ("banacoin_available_loc", V::U(0)),
                    ("banacoin_state", V::U(1)),
                ]),
            )
        }
        "pre_load_card" => pre_load_card(server, body),
        "register_card" => register_card(server, body),
        "load_card" => load_card(server, body),
        "save_tutorial" => save_tutorial(server, body),
        "save_wave_battle" => save_wave_battle(server, body),
        // the charges (the plays paid) recorded: one result per charge, no error
        "save_charge" => {
            let n = match get(body, "charge_data") {
                Some(V::List(l)) => l.len(),
                Some(V::M(_)) => 1,
                _ => 0,
            };
            (SUCCESS, Some(vec![("save_charge_result", V::List(vec![vec![("hc2_error", V::U(0))]; n]))]))
        }
        "ping" => (SUCCESS, Some(vec![("response_at", V::U(now())), ("game_server", V::U(1)), ("bnid_server", V::U(1)), ("acid_server", V::U(1)), ("matchmaking_server", V::U(1))])),
        "check_time" => (SUCCESS, Some(vec![("at", V::U(now()))])),
        // the other answers: their required fields' defaults
        _ => (SUCCESS, Some(Vec::new())),
    }
}

/// `register_pcb`'s game parameters: the deck cost limits, the player classes (the game's 14,
/// `param/classparam.bin`: experience ranges), the auto pilot levels (15, `aiextendexptable.bin`;
/// the game stops on an empty table), the battle maps (a ground one, a space one,
/// `battlemapinfo.bin`).
fn game_parameter() -> Obj {
    let classes = (1..=14u64)
        .map(|c| {
            let (min, max) = ((c - 1) * 1000, c * 1000 - 1);
            vec![
                ("class_id", V::U(c)),
                ("max_exp", V::I(max as i64)),
                ("min_exp", V::I(min as i64)),
                ("promotion_exp", V::I((max + 1) as i64)),
                ("demotion_exp", V::I(min as i64 - 1)),
                ("win_exp_rate", V::F(1.0)),
                ("lose_exp_rate", V::F(1.0)),
            ]
        })
        .collect();
    let auto_pilot = (1..=15u64).map(|lv| vec![("auto_pilot_lv", V::U(lv)), ("max_exp", V::U(lv * 1000))]).collect();
    let maps = vec![vec![("map_change_at", V::U(now() - 86400)), ("ground_map_id", V::U(100)), ("universe_map_id", V::U(600))]];
    vec![
        ("main_unit_cost_limit", V::U(9000)),
        ("assist_team_cost_limit", V::U(9000)),
        ("class_table", V::List(classes)),
        ("battle_map_info", V::List(maps)),
        ("auto_pilot_lv_table", V::List(auto_pilot)),
    ]
}

// --- players ---

/// A card's player, `<data>/players/<id>` (protocol buffers of this server): 1 access code, 2 player
/// id, 3 its record (the game's `Response.PreLoadCard.LoadPlayer`), 4 its card data (the game's
/// `Response.LoadCard`, without its session), 5 the current session.
#[derive(Clone, Default)]
struct Player {
    access_code: String,
    id: u32,
    record: Obj,
    card: Obj,
    session: String,
}

fn players_dir(server: &Server) -> PathBuf {
    server.dir.join("players")
}

impl Player {
    fn encode(&self, schema: &Schema) -> Vec<u8> {
        crate::pb::Writer::new()
            .string(1, &self.access_code)
            .uint(2, self.id as u64)
            .bytes(3, &schema.encode("Response_PreLoadCard_LoadPlayer", &self.record))
            .bytes(4, &schema.encode("Response_LoadCard", &self.card))
            .string(5, &self.session)
            .0
    }

    fn decode(schema: &Schema, data: &[u8]) -> Option<Player> {
        let m = Message::parse(data)?;
        Some(Player {
            access_code: m.string(1).unwrap_or_default(),
            id: m.uint(2).unwrap_or(0) as u32,
            record: schema.decode("Response_PreLoadCard_LoadPlayer", m.bytes(3).unwrap_or_default()),
            card: schema.decode("Response_LoadCard", m.bytes(4).unwrap_or_default()),
            session: m.string(5).unwrap_or_default(),
        })
    }
}

fn players(server: &Server) -> Vec<Player> {
    let Ok(entries) = std::fs::read_dir(players_dir(server)) else { return Vec::new() };
    entries.flatten().filter_map(|e| std::fs::read(e.path()).ok()).filter_map(|d| Player::decode(&server.schema, &d)).collect()
}

fn store(server: &Server, player: &Player) {
    let path = players_dir(server).join(player.id.to_string());
    if let Err(e) = std::fs::write(&path, player.encode(&server.schema)) {
        log(&format!("gcb: {}: {e}", path.display()));
    }
}

fn by_code(server: &Server, code: &str) -> Option<Player> {
    players(server).into_iter().find(|p| p.access_code == code)
}

fn by_session(server: &Server, session: &str) -> Option<Player> {
    players(server).into_iter().find(|p| !session.is_empty() && p.session == session)
}

fn acid_success() -> V {
    V::M(vec![("acid_error", V::U(0)), ("acid_result", V::U(0))])
}

/// A new player's record and card data: its id and name, the rest the game's defaults.
fn new_player(server: &Server, code: &str) -> Player {
    let id = players(server).iter().map(|p| p.id).max().unwrap_or(0) + 1;
    let record: Obj = vec![("player_id", V::U(id as u64)), ("player_name", V::S(server.name.clone())), ("last_played_at", V::U(now()))];
    Player { access_code: code.to_string(), id, record, card: Vec::new(), session: String::new() }
}

/// `pre_load_card`: the card's player (`load_player`) and a new session; an unknown card: no
/// player (AcidResponse: no use), the game offers to register it (`register_card`).
fn pre_load_card(server: &Server, body: &Obj) -> (u64, Option<Obj>) {
    let code = string(body, "access_code");
    let session = format!("{code}{}", now());
    match by_code(server, &code) {
        Some(mut player) => {
            player.session = session.clone();
            store(server, &player);
            log(&format!("gcb: card {code}: player {} ({})", player.id, string(&player.record, "player_name")));
            (SUCCESS, Some(vec![("session_id", V::S(session)), ("acid_response", acid_success()), ("load_player", V::M(player.record))]))
        }
        None => {
            log(&format!("gcb: card {code}: new"));
            (SUCCESS, Some(vec![("session_id", V::S(session)), ("acid_response", V::M(vec![("acid_error", V::U(1)), ("acid_result", V::U(0))]))]))
        }
    }
}

/// `register_card`: the card's new player, a session.
fn register_card(server: &Server, body: &Obj) -> (u64, Option<Obj>) {
    let code = string(body, "access_code");
    let mut player = by_code(server, &code).unwrap_or_else(|| new_player(server, &code));
    player.session = format!("{code}{}", now());
    store(server, &player);
    log(&format!("gcb: card {code} registered: player {}", player.id));
    (SUCCESS, Some(vec![("session_id", V::S(player.session.clone())), ("acid_response", acid_success()), ("player_id", V::U(player.id as u64))]))
}

/// `load_card`: the player's card data (decks, settings, tutorial), its session.
fn load_card(server: &Server, body: &Obj) -> (u64, Option<Obj>) {
    let session = string(body, "session_id");
    let mut out = by_session(server, &session).map(|p| p.card).unwrap_or_default();
    crate::exvs2::set(&mut out, "session_id", V::S(session));
    (SUCCESS, Some(out))
}

/// `save_tutorial`: the player's tutorial progress (the help pages seen), given back by
/// `load_card`.
fn save_tutorial(server: &Server, body: &Obj) -> (u64, Option<Obj>) {
    let id = uint(body, "player_id") as u32;
    if let Some(mut player) = players(server).into_iter().find(|p| p.id == id) {
        if let Some(data) = get(body, "tutorial_data") {
            crate::exvs2::set(&mut player.card, "tutorial_data", data.clone());
        }
        store(server, &player);
    }
    (SUCCESS, Some(Vec::new()))
}

/// `save_wave_battle`: a mission's result. The player's totals (plays, clears, class), the
/// mission's record (`load_card`'s `wave_line_info`: clears, high score and its rank) and the
/// auto pilot's experience.
fn save_wave_battle(server: &Server, body: &Obj) -> (u64, Option<Obj>) {
    use crate::exvs2::{add, message, set};
    let Some(mut player) = by_session(server, &string(body, "session_id")) else { return (SUCCESS, Some(Vec::new())) };
    let result = message(body, "player_result");
    let wave = message(body, "save_wave_line_info");
    let cleared = uint(&wave, "wave_clear_flg") != 0;

    let record = &mut player.record;
    add(record, "total_wave_play_num", 1);
    add(record, "total_wave_clear_num", cleared as i64);
    set(record, "last_played_at", V::U(uint(&result, "last_played_at")));
    set(record, "last_battle_at", V::U(uint(&result, "last_played_at")));
    // the class: its id and experience (`class_info`, the game's class id / exp pair)
    let mut class = message(record, "class_info");
    let exp = match get(&class, "property_value") {
        Some(V::I(v)) => *v,
        Some(V::U(v)) => *v as i64,
        _ => 0,
    };
    let delta = match get(&result, "class_exp") {
        Some(V::I(v)) => *v,
        Some(V::U(v)) => *v as i64,
        _ => 0,
    };
    set(&mut class, "property_id", V::U(uint(&result, "class_id").max(1)));
    set(&mut class, "property_value", V::I((exp + delta).max(0)));
    set(record, "class_info", V::M(class));

    // the mission's record
    let id = uint(&wave, "wave_line_id");
    let score = uint(&wave, "wave_score");
    let mut lines = match get(&player.card, "wave_line_info") {
        Some(V::List(l)) => l.clone(),
        Some(V::M(m)) => vec![m.clone()],
        _ => Vec::new(),
    };
    let at = match lines.iter().position(|l| uint(l, "wave_line_id") == id) {
        Some(i) => i,
        None => {
            lines.push(vec![("wave_line_id", V::U(id))]);
            lines.len() - 1
        }
    };
    let line = &mut lines[at];
    add(line, "wave_clear_num", cleared as i64);
    if cleared && score >= uint(line, "wave_high_score") {
        set(line, "wave_high_score", V::U(score));
        set(line, "wave_clear_rank_id", V::U(uint(&wave, "wave_clear_rank_id")));
    }
    set(&mut player.card, "wave_line_info", V::List(lines));

    // the auto pilot: experience, level (1000 a level, the register_pcb table), types chosen
    let pilot = message(body, "auto_pilot_result");
    let mut info = message(&player.card, "auto_pilot_info");
    add(&mut info, "auto_pilot_exp", uint(&pilot, "auto_pilot_exp") as i64);
    let lv = (uint(&info, "auto_pilot_exp") / 1000 + 1).min(15);
    set(&mut info, "auto_pilot_lv", V::U(lv));
    for t in ["auto_pilot_type_1", "auto_pilot_type_2", "auto_pilot_type_3"] {
        set(&mut info, t, V::U(uint(&pilot, t)));
    }
    set(&mut player.card, "auto_pilot_info", V::M(info));

    log(&format!("gcb: player {}: mission {id} score {score}{}", player.id, if cleared { " cleared" } else { "" }));
    store(server, &player);
    (SUCCESS, Some(Vec::new()))
}

fn route(_method: &str, target: &str, body: &[u8]) -> Option<Vec<u8>> {
    let server = SERVER.get()?;
    if target.starts_with("/match") {
        return Some(matching(server, body));
    }
    if target != "/" {
        log(&format!("gcb: {target} ({} bytes)", body.len()));
        return Some(Vec::new());
    }
    let req = server.schema.decode("Request", body);
    let raw = Message::parse(body);
    let index = raw.as_ref().and_then(|m| m.0.iter().map(|(f, _)| *f).find(|f| (100..136).contains(f))).map(|f| f as usize - 100);
    let Some(method) = index.map(|i| METHODS[i]).filter(|m| !m.is_empty()) else {
        log(&format!("gcb: request without a known type: {}", raw.map(|m| m.dump()).unwrap_or_default()));
        return Some(Vec::new());
    };
    let fields = match get(&req, method) {
        Some(V::M(m)) => m.clone(),
        _ => Vec::new(),
    };
    let (error, out) = {
        let _guard = server.lock.lock().unwrap_or_else(|e| e.into_inner());
        answer(server, method, &req, &fields)
    };
    if crate::verbose() {
        log(&format!("gcb: {method} type {} {:?} {fields:?} -> {error} {out:?}", uint(&req, "type"), req.iter().filter(|(n, _)| n.starts_with('f')).collect::<Vec<_>>()));
    } else {
        log(&format!("gcb: {method}"));
    }
    let mut r: Obj = vec![("type", V::U(uint(&req, "type"))), ("request_id", V::S(string(&req, "request_id"))), ("error", V::U(error))];
    if let Some(out) = out {
        r.push((leak(method), V::M(out)));
    }
    Some(server.schema.encode("Response", &r))
}

/// The matching server (`server_info`'s uri `<addr>/match`, `nue.protocol.mms`): its request
/// in the field of its type (100 ping .. 104, 200 matching setting), the answer in the field of
/// the same number, error 0; the node id issued: 1. One cabinet: nobody is matched.
fn matching(server: &Server, body: &[u8]) -> Vec<u8> {
    let req = server.schema.decode("Mms_Request", body);
    let raw = Message::parse(body);
    let field = raw.as_ref().and_then(|m| m.0.iter().map(|(f, _)| *f).find(|f| *f >= 100)).unwrap_or(0);
    let name: &'static str = leak(&format!("f{field}"));
    let out: Obj = match field {
        101 => vec![("f1", V::Ints(vec![1]))],
        _ => Vec::new(),
    };
    if crate::verbose() {
        log(&format!("gcb: match f{field} {:?}", get(&req, name)));
    }
    let mut r: Obj = vec![("f1", V::U(uint(&req, "f1"))), ("f2", V::S(string(&req, "f2"))), ("f3", V::U(0))];
    if field != 0 {
        r.push((name, V::M(out)));
    }
    server.schema.encode("Mms_Response", &r)
}

/// Starts the server on `addr` (`host:port`, plain HTTP): the players in `data_dir`, a new player
/// named `name`.
pub fn start(addr: &str, data_dir: &str, name: &str, logger: fn(&str), verbose: bool) {
    let _ = crate::LOGGER.set(logger);
    let _ = crate::VERBOSE.set(verbose);
    let Some(file) = Message::parse(DESCRIPTOR_SET).and_then(|set| set.bytes(1).map(|b| b.to_vec())) else {
        log("gcb: no schema");
        return;
    };
    let schema = Schema::parse(&file).raw_bytes();
    let dir = PathBuf::from(data_dir);
    if let Err(e) = std::fs::create_dir_all(dir.join("players")) {
        log(&format!("gcb: {}: {e}", dir.display()));
    }
    let _ = SERVER.set(Server { schema, dir, name: name.chars().take(12).collect(), addr: addr.to_string(), lock: Mutex::new(()) });
    let config = match crate::tls_config() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            log(&format!("gcb: TLS: {e}"));
            return;
        }
    };
    let listener = match TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) => {
            log(&format!("gcb: {addr}: {e}"));
            return;
        }
    };
    log(&format!("gcb: listening on http://{addr}, data in {data_dir}"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let config = config.clone();
            std::thread::spawn(move || {
                if let Err(e) = crate::serve(stream, config, route, "application/x-protobuf") {
                    if crate::verbose() {
                        log(&format!("gcb: connection: {e}"));
                    }
                }
            });
        }
    });
}
