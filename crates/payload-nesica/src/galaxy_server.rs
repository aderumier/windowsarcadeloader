//! Hoshi to Tsubasa no Paradox's game server (`galaxy.rs`): with a NESiCA, the game logs the
//! card's player in to the server the NESYS certificate names (`httphost=` of its server string,
//! `FNesysServerInfoParser`), loads and saves the player's data there.
//!
//! The server list (`httphost=`, `tcphost=` the matching server, `env=`) goes in the certificate
//! (`nesys::GAME_SERVER`) unless the profile sets `WAL_NESICA_NESYS_HOST`; with
//! `WAL_GALAXY_SERVER=0` there is none: the game plays offline (guest play only).
//!
//! HTTP, `POST /<api>` with a form body (`application/x-www-form-urlencoded`, lists as JSON
//! text), answered JSON with the request's `X-GALAXY-API-ID` echoed. The API as the arcade's
//! server answered it (protocol notes of ArcadeMachinist's StarwingParadox mock server): `version`
//! (the client and data versions, the stages offered), `resource` (the game data tables to
//! download: served from the cabinet's copies in `D:\Saved\ACRSaved\SaveData`),
//! `player/profile/load` (the card's player, created on first use), `player/register` (the
//! starting items), `player/login` (login days, the boss battle open), `player/login_bonus`,
//! `game_data/load`, `game_data/load/mission`, `game_data/save` (each list merged by its keys),
//! `battle/record*`, `battle/skip_rank`, `mission/normal`, `mission/reward/get`, `gacha/draw`,
//! `shop/buy`, `shop/mecha_parts/change_color` (`galaxy_items.rs`), `matching/server` (the
//! matching server, `galaxy_match.rs`: matches against the computer), `matching/match_id/generate`,
//! `ranking/*` (empty rankings); every other request `{"result": 1}`.
//!
//! Records: `galaxy\<card id>.json` in the D: data folder (the player's fields and lists).
//! `WAL_GALAXY_SERVER_LOG=1` logs each request's body and answer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use wal_payload_common::json::Json;
use wal_payload_common::log;

use crate::galaxy_items as items;

/// The HTTP API's port.
pub(crate) const PORT: u16 = 37705;

/// The client and data versions the game reports (its SVN revision).
pub(crate) const VERSION: &str = "70571";

/// The lists of the player's game data, and the fields that identify an entry of each (an entry
/// saved replaces the one with the same keys).
const LISTS: &[(&str, &[&str])] = &[
    ("progresses", &["progress_key"]),
    ("options", &["option_key"]),
    ("missions", &["mission_id"]),
    ("quests", &["quest_id"]),
    ("buddies", &["buddy_id"]),
    ("buddy_skills", &["buddy_id", "skill_id"]),
    ("buddy_win_poses", &["buddy_id", "win_pose_id"]),
    ("emblems", &["emblem_id"]),
    ("emblem_parts", &["part_id"]),
    ("titles", &["title_id"]),
    ("line_colors", &["line_color_id"]),
    ("mecha_sets", &["mecha_set_id"]),
    ("mecha_set_parts", &["mecha_set_id", "part_id"]),
    ("mecha_colors", &["mecha_color_id"]),
    ("mecha_parts", &["part_id", "mecha_id"]),
    ("mecha_presets", &["preset_id"]),
    ("mecha_preset_parts", &["preset_id", "part_id"]),
    ("weapons", &["weapon_id"]),
    ("weapon_roles", &["role_id"]),
    ("weapon_role_presets", &["role_id", "preset_id"]),
    ("weapon_role_preset_slots", &["role_id", "preset_id", "slot_id"]),
    ("weapon_set", &["weapon_set_id"]),
    ("weapon_set_slots", &["weapon_set_id", "slot_id"]),
    ("side_weapons", &["side_weapon_id"]),
    ("cockpit_items", &["cockpit_item_id"]),
    ("symbol_chats", &["symbol_chat_id"]),
    ("symbol_chat_slots", &["slot_id"]),
    ("greetings", &["greeting_id"]),
    ("buddy_greetings", &["buddy_id", "greeting_id"]),
    ("game_moneys", &["game_money_id"]),
    ("present_items", &["present_item_id"]),
];

/// The player's fields at creation (the arcade server's defaults).
const PLAYER_DEFAULTS: &[(&str, &str)] = &[
    ("player_name", "\"ＮｏＮａｍｅ\""),
    ("rank_id", "0"),
    ("rank_id_2on2", "0"),
    ("title_id", "0"),
    ("title_id_2on2", "0"),
    ("buddy_id", "0"),
    ("buddy_intimacy", "0"),
    ("line_color_id", "0"),
    ("ranking_pref_name", "\"東京\""),
    ("last_ranking_pref_name", "\"東京\""),
    ("match_mode_id", "0"),
    ("violation_point", "0"),
    ("emblem_id", "0"),
    ("line_color_id_2on2", "0"),
    ("emblem_id_2on2", "0"),
    ("birth_day", "1"),
    ("birth_month", "1"),
    ("mecha_set_id", "0"),
    ("side_weapon_id", "0"),
    ("mecha_preset_id", "0"),
    ("rank_point", "0"),
    ("max_rank_id", "0"),
    ("rank_point_2on2", "0"),
    ("max_rank_id_2on2", "0"),
];

pub(crate) fn verbose() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| std::env::var("WAL_GALAXY_SERVER_LOG").is_ok_and(|v| v.trim() == "1"))
}

/// Starts the server (once).
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| match TcpListener::bind(("127.0.0.1", PORT)) {
        Ok(listener) => {
            log!("galaxy: game server on 127.0.0.1:{PORT}");
            let _ = crate::nesys::GAME_SERVER.set(format!("httphost=127.0.0.1:{PORT},tcphost=127.0.0.1:{},env=production", crate::galaxy_match::PORT));
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    std::thread::spawn(move || {
                        if let Err(e) = serve(stream) {
                            log!("galaxy: game server: {e}");
                        }
                    });
                }
            });
        }
        Err(e) => log!("galaxy: game server: 127.0.0.1:{PORT}: {e}"),
    });
    static MATCHING: std::sync::Once = std::sync::Once::new();
    MATCHING.call_once(crate::galaxy_match::start);
}

/// One request, answered; the connection closed.
fn serve(stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let (mut length, mut expect, mut api_id) = (0usize, false, String::from("1"));
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').unwrap_or((&header, ""));
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap_or(0),
            "expect" => expect = value.trim().eq_ignore_ascii_case("100-continue"),
            "x-galaxy-api-id" => api_id = value.trim().to_string(),
            _ => {}
        }
    }
    let mut out = stream;
    if expect {
        out.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let path = target.split('?').next().unwrap_or("").trim_matches('/').to_string();
    let form = form(&String::from_utf8_lossy(&body));
    let (kind, reply) = if method == "GET" && path.starts_with("sw-data/") {
        ("text/csv", data_table(&path["sw-data/".len()..]))
    } else {
        let reply = api(&path, &form);
        if verbose() {
            log!("galaxy: {method} /{path} {} -> {reply}", String::from_utf8_lossy(&body));
        } else {
            log!("galaxy: {method} /{path}");
        }
        ("application/json", reply.to_string().into_bytes())
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nX-GALAXY-API: */*\r\nX-GALAXY-API-ID: {api_id}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    out.write_all(head.as_bytes())?;
    out.write_all(&reply)?;
    out.flush()
}

/// A form body's fields (JSON text values parsed).
pub(crate) fn form(body: &str) -> Json {
    let mut fields = Json::obj();
    for pair in body.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (decode(k), decode(v));
        let value = match v.trim_start().as_bytes().first() {
            Some(b'[' | b'{') => Json::parse(&v).unwrap_or(Json::Str(v)),
            _ => Json::Str(v),
        };
        fields.set(&k, value);
    }
    fields
}

/// A form field's percent and `+` decoding.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(v) => {
                    out.push(v);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A game data table, as the cabinet saved it from the arcade server.
fn data_table(name: &str) -> Vec<u8> {
    let name = name.replace(['/', '\\'], "");
    let path = format!("{}\\Saved\\ACRSaved\\SaveData\\{name}", crate::drive::data_dir());
    std::fs::read(&path).unwrap_or_else(|e| {
        log!("galaxy: {path}: {e}");
        Vec::new()
    })
}

/// The data tables (`resource`): the cabinet's saved copies, served by this server.
fn resource() -> Json {
    let dir = format!("{}\\Saved\\ACRSaved\\SaveData", crate::drive::data_dir());
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.to_ascii_lowercase().ends_with(".csv")).collect())
        .unwrap_or_default();
    names.sort();
    let urls = names.iter().map(|n| Json::str(format!("http://127.0.0.1:{PORT}/sw-data/{n}"))).collect::<Vec<_>>();
    Json::obj().with("version", VERSION).with("data", urls)
}

fn ok() -> Json {
    Json::obj().with("result", Json::num(1))
}

/// A field's number, written as text or not (0 when none).
pub(crate) fn number(j: &Json, key: &str) -> u64 {
    j.get(key).map_or(0, value)
}

/// A value's number, written as text or not (0 when none).
pub(crate) fn value(v: &Json) -> u64 {
    match v {
        Json::Str(s) => s.trim().parse().ok().or_else(|| s.trim().parse::<f64>().ok().filter(|f| *f >= 0.0).map(|f| f as u64)).unwrap_or(0),
        Json::Bool(b) => u64::from(*b),
        v => v.as_u64().unwrap_or(0),
    }
}

pub(crate) fn api(path: &str, f: &Json) -> Json {
    match path {
        "version" => Json::obj()
            .with("client_version", VERSION)
            .with("data_version", VERSION)
            .with("stage_ids", crate::galaxy_match::stage_ids().into_iter().map(Json::num).collect::<Vec<_>>()),
        "resource" => resource(),
        "player/profile/load" => {
            let card = f.s("nesys_id").to_string();
            let record = with_record(&card, items::open_menus);
            let id = player_id(&card);
            let mut cards = CARDS.lock().unwrap();
            if !cards.iter().any(|(i, _)| *i == id) {
                cards.push((id, card));
            }
            profile(&record)
        }
        "player/register" => {
            let record = with_player(f, |r| {
                for (k, v) in fields(f) {
                    if k == "player_id" {
                        continue;
                    }
                    if k == "progresses" {
                        merge(r, "progresses", v);
                    } else if let Some(p) = r.get_mut("player") {
                        p.set(&k, v);
                    }
                }
                items::starting_items(r);
                items::open_menus(r);
            });
            log!("galaxy: player {} registered ({})", record.get("player").map_or(0, |p| p.u("player_id")), player_field(&record, "player_name"));
            ok()
        }
        "player/login" => {
            let record = with_player(f, |r| {
                let today = today();
                let logins = r.get("logins").cloned().unwrap_or_else(Json::obj);
                let last = logins.s("day").to_string();
                let same_day = if last == today { logins.u("same_day") + 1 } else { 1 };
                let days = logins.u("days") + u64::from(last != today);
                // consecutive days: one more after yesterday's login, one after a gap
                let consecutive = if last == today {
                    logins.u("consecutive").max(1)
                } else if last == day(now().saturating_sub(86400)) {
                    logins.u("consecutive") + 1
                } else {
                    1
                };
                r.set(
                    "logins",
                    Json::obj().with("day", today).with("same_day", Json::num(same_day)).with("days", Json::num(days)).with("consecutive", Json::num(consecutive)),
                );
                items::open_menus(r);
            });
            log!("galaxy: player {} logged in", player_field(&record, "player_id"));
            let (open, next) = crate::galaxy_match::boss_matches();
            let mut login = profile(&record);
            login.set("greeting_ids", vec![Json::num(1)]);
            login.set("battle_count", Json::num(record.u("battle_count")));
            login.set("burst_match", false);
            login.set("next_burst_begin", "");
            login.set("next_burst_end", "");
            login.set("open_boss_matches", open);
            login.set("next_boss_matches", next);
            login
        }
        "player/login_bonus" => {
            let record = with_player(f, |_| {});
            ok().with("login_bonuses", Vec::<Json>::new()).with("update_items", Json::obj().with("game_moneys", items::wallet(&record)))
        }
        "game_data/load" => game_data(&with_player(f, items::open_menus)),
        "game_data/load/mission" => Json::obj().with("missions", items::list(&with_player(f, |_| {}), "missions")),
        "game_data/save" => {
            let record = with_player(f, |r| {
                for (k, v) in fields(f) {
                    if k == "player_id" {
                        continue;
                    }
                    if matches!(v, Json::Arr(_)) {
                        merge(r, &k, v);
                    } else if let Some(p) = r.get_mut("player") {
                        p.set(&k, v);
                    }
                }
                items::open_menus(r);
            });
            ok().with("missions", items::list(&record, "missions"))
        }
        "battle/record" | "battle/record_2on2" => {
            let duo = path.ends_with("2on2");
            let mut reply = ok();
            let record = with_player(f, |r| {
                let n = r.u("battle_count") + 1;
                r.set("battle_count", Json::num(n));
                reply = items::battle(r, f, duo);
            });
            log!("galaxy: player {} battle {}: {} on stage {}", player_field(&record, "player_id"), f.s("match_id"), f.s("battle_result"), f.s("stage_id"));
            crate::galaxy_match::battle_recorded(number(f, "player_id"), number(f, "match_id"), number(f, "stage_id"), f.s("battle_result"), duo);
            reply
        }
        "battle/skip_rank" => with_player_reply(f, skip_rank),
        "mission/normal" => with_player_reply(f, |r, _| items::mission_normal(r)),
        "mission/reward/get" => with_player_reply(f, items::mission_reward),
        "gacha/draw" => with_player_reply(f, items::gacha),
        "shop/buy" => with_player_reply(f, items::shop_buy),
        "shop/mecha_parts/change_color" => with_player_reply(f, items::change_color),
        "matching/server" => Json::obj().with("ip_addr", format!("127.0.0.1:{}", crate::galaxy_match::PORT)),
        "matching/match_id/generate" => {
            // the battles the game sets up without the matching server (the computer's): the
            // stage it asks for, a rotation's when it is one
            let match_id = 10000 + now() % 90000;
            crate::galaxy_match::generated(number(f, "player_id"), number(f, "stage_id"), match_id);
            Json::obj().with("match_id", Json::num(match_id))
        }
        p if p.starts_with("ranking/") => {
            let ranking = Json::obj()
                .with("updated_at", "")
                .with("fixed_term", Json::obj().with("from_at", "").with("to_at", ""))
                .with("records", Vec::<Json>::new());
            match f.get("role_id") {
                Some(role) => ranking.with("role_id", role.clone()),
                None => ranking,
            }
        }
        _ => {
            if !verbose() {
                log!("galaxy: /{path} answered {{\"result\": 1}}");
            }
            ok()
        }
    }
}

/// The request's player's record changed by `f`, which answers (`result` 0 without the player).
fn with_player_reply(form: &Json, f: impl FnOnce(&mut Json, &Json) -> Json) -> Json {
    let mut reply = Json::obj().with("result", Json::num(0));
    let found = with_player_found(form, |r| reply = f(r, form));
    if !found {
        log!("galaxy: no card for player {}", form.s("player_id"));
    }
    reply
}

/// `battle/skip_rank`: the player promoted to `rank_id` (`is_2on2`: the 2 on 2's) with
/// `rank_point` inside that rank's range (`Rank`); never lowered.
fn skip_rank(r: &mut Json, f: &Json) -> Json {
    let duo = f.s("is_2on2") == "1";
    let (rank, points) = (number(f, "rank_id"), number(f, "rank_point"));
    let t = crate::galaxy_tables::table("Rank");
    let Some(row) = t.find("Id", rank as i64).next() else { return Json::obj().with("result", Json::num(0)) };
    let (low, high) = if duo { ("InitialPoint_2on2", "RequiredPoint_2on2") } else { ("InitialPoint", "RequiredPoint") };
    if (points as i64) < t.num(row, low) || (points as i64) > t.num(row, high) {
        return Json::obj().with("result", Json::num(0));
    }
    let s = if duo { "_2on2" } else { "" };
    if let Some(p) = r.get_mut("player") {
        for (key, v) in [(format!("rank_id{s}"), rank), (format!("max_rank_id{s}"), rank), (format!("rank_point{s}"), points)] {
            let old = number(p, &key);
            p.set(&key, Json::num(old.max(v)));
        }
    }
    log!("galaxy: player {} skipped to rank {rank}{s} ({points} points)", player_field(r, "player_id"));
    ok()
}

/// An object's fields, in order.
fn fields(j: &Json) -> Vec<(String, Json)> {
    match j {
        Json::Obj(f) => f.clone(),
        _ => Vec::new(),
    }
}

/// The player's data (`player/profile/load`): its fields, login counts, equipped emblem and
/// progress.
fn profile(record: &Json) -> Json {
    let mut p = record.get("player").cloned().unwrap_or_else(Json::obj);
    let logins = record.get("logins").cloned().unwrap_or_else(Json::obj);
    let same_day = if logins.s("day") == today() { logins.u("same_day") } else { 0 };
    p.set("same_day_login_count", Json::num(same_day));
    p.set("total_login_days", Json::num(logins.u("days")));
    p.set("consecutive_login_days", Json::num(logins.u("consecutive").max(u64::from(same_day > 0))));
    p.set("emblem", emblem(record));
    p.set("progresses", items::shown_progresses(items::list(record, "progresses")));
    p.set("last_pref_ranking_order_id", Json::num(0));
    p.set("pref_ranking_top_player_count", Json::num(0));
    p.set("official_player_type_id", Json::num(0));
    p
}

/// The equipped emblem's design (`emblem_id` of the player's emblems), else an empty one.
fn emblem(record: &Json) -> Json {
    let id = record.get("player").map_or(0, |p| number(p, "emblem_id"));
    let part = || {
        Json::obj()
            .with("part_id", Json::num(0))
            .with("offset", vec![Json::num(0), Json::num(0)])
            .with("scale", vec![Json::num(1), Json::num(1)])
            .with("angle", Json::num(0))
    };
    let saved = items::list(record, "emblems").items().iter().find(|e| number(e, "emblem_id") == id).cloned();
    let layer = |k: &str| saved.as_ref().and_then(|e| e.get(k)).filter(|l| matches!(l, Json::Obj(_))).cloned().unwrap_or_else(part);
    Json::obj().with("outline", layer("outline")).with("main_design", layer("main_design")).with("sub_design", layer("sub_design"))
}

/// The player's game data (`game_data/load`).
fn game_data(record: &Json) -> Json {
    let mut d = Json::obj().with("player", profile(record));
    for (name, _) in LISTS {
        let l = items::list(record, name);
        d.set(name, if *name == "progresses" { items::shown_progresses(l) } else { l });
    }
    d.set("violation_point", Json::num(number(record.get("player").unwrap_or(&Json::Null), "violation_point")));
    d.set("winning_streaks_2on2", Json::num(items::duo_streak(record)));
    d
}

/// A list's saved entries merged into the record: an entry replaces the one with the same keys
/// (its fields over the saved ones), else is added. A progress is never lowered, a mission whose
/// rewards were taken (status 400) is kept, a mech part's paint is kept when the game sends none.
fn merge(record: &mut Json, name: &str, saved: Json) {
    let keys: &[&str] = LISTS.iter().find(|(n, _)| *n == name).map_or(&[], |(_, k)| k);
    let mut items = items::list(record, name).items().to_vec();
    if keys.is_empty() {
        log!("galaxy: game data list {name} (no known keys) replaced");
        items = saved.items().to_vec();
    } else {
        let id = |e: &Json| keys.iter().map(|k| e.get(k).map(key_text).unwrap_or_default()).collect::<Vec<_>>();
        for entry in saved.items() {
            let mut entry = entry.clone();
            if matches!(name, "mecha_parts" | "mecha_set_parts") {
                items::keep_paint(record, name, &mut entry);
            }
            match items.iter_mut().find(|e| id(e) == id(&entry)) {
                Some(old) => {
                    if name == "missions" && number(old, "mission_status") == 400 {
                        continue;
                    }
                    let status = number(old, "status");
                    for (k, v) in fields(&entry) {
                        old.set(&k, v);
                    }
                    if name == "progresses" && number(old, "status") < status {
                        old.set("status", Json::num(status));
                    }
                }
                None => items.push(entry),
            }
        }
    }
    items::list_mut(record, name).clone_from(&items);
}

/// A key field's text (a number written as text or not: the same).
fn key_text(v: &Json) -> String {
    match v {
        Json::Str(s) => s.clone(),
        v => v.to_string(),
    }
}

fn player_field(record: &Json, key: &str) -> String {
    match record.get("player").and_then(|p| p.get(key)) {
        Some(Json::Str(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    }
}

// ---- records ----

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Today (UTC), `YYYY-MM-DD`.
fn today() -> String {
    day(now())
}

/// A time's day (UTC), `YYYY-MM-DD`.
fn day(t: u64) -> String {
    datetime(t)[..10].to_string()
}

/// A time (UTC), `YYYY-MM-DD HH:MM:SS`.
pub(crate) fn datetime(t: u64) -> String {
    let days = (t / 86400) as i64;
    // civil from days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let s = t % 86400;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

static LOCK: Mutex<()> = Mutex::new(());

fn record_path(card: &str) -> String {
    let card: String = card.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("{}\\galaxy\\{card}.json", crate::drive::data_dir())
}

/// The player id of a card.
fn player_id(card: &str) -> u64 {
    let digits: String = card.chars().filter(char::is_ascii_digit).collect();
    digits.parse::<u64>().map_or(10000, |n| n % 100_000_000 + 10000)
}

/// The card's record, changed by `f` and saved (created with the defaults on first use).
fn with_record(card: &str, f: impl FnOnce(&mut Json)) -> Json {
    let _guard = LOCK.lock().unwrap();
    let path = record_path(card);
    let mut record = std::fs::read_to_string(&path).ok().and_then(|t| Json::parse(&t)).unwrap_or_else(|| {
        let mut player = Json::obj().with("player_id", Json::num(player_id(card))).with("nesys_id", card);
        for (k, v) in PLAYER_DEFAULTS {
            player.set(k, Json::parse(v).unwrap_or(Json::Null));
        }
        log!("galaxy: new player {} for card {card}", player_id(card));
        Json::obj().with("player", player).with("lists", Json::obj())
    });
    f(&mut record);
    if let Some(dir) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, record.to_string()) {
        log!("galaxy: {path}: {e}");
    }
    record
}

/// The card of a player id (the cards' records searched for it).
fn card_of(id: u64) -> Option<String> {
    let known = CARDS.lock().unwrap().iter().find(|(i, _)| *i == id).map(|(_, c)| c.clone());
    known.or_else(|| find_card(id))
}

/// The record of the request's `player_id`, changed by `f` and saved.
fn with_player(form: &Json, f: impl FnOnce(&mut Json)) -> Json {
    let id = number(form, "player_id");
    match card_of(id) {
        Some(card) => with_record(&card, f),
        None => {
            log!("galaxy: no card for player {id}");
            Json::obj().with("player", Json::obj().with("player_id", Json::num(id)))
        }
    }
}

/// The record of the request's `player_id` changed by `f` and saved; false without one.
fn with_player_found(form: &Json, f: impl FnOnce(&mut Json)) -> bool {
    match card_of(number(form, "player_id")) {
        Some(card) => {
            with_record(&card, f);
            true
        }
        None => false,
    }
}

/// A player's record (unchanged), when there is one.
pub(crate) fn player_record(id: u64) -> Option<Json> {
    let card = card_of(id)?;
    let _guard = LOCK.lock().unwrap();
    std::fs::read_to_string(record_path(&card)).ok().and_then(|t| Json::parse(&t))
}

/// Player ids and their cards (seen this session).
static CARDS: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

fn find_card(id: u64) -> Option<String> {
    let dir = format!("{}\\galaxy", crate::drive::data_dir());
    let card = std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().into_string().ok()?;
        let card = name.strip_suffix(".json")?.to_string();
        (player_id(&card) == id).then_some(card)
    })?;
    CARDS.lock().unwrap().push((id, card.clone()));
    Some(card)
}
