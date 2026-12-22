//! Hoshi to Tsubasa no Paradox's game server (`galaxy_server.rs`): what a player owns and earns,
//! on the card's record (its `lists`, the game data's, and `state`, the server's own).
//!
//! * A new player (`player/register`) gets the arcade server's starting items: the first mech's
//!   five parts and five presets of them, twelve weapons with the three roles' five presets of
//!   four, and 5000 CP.
//! * The menus a player unlocks with time on the arcade (the shops, the customizations, the
//!   missions, the boss battle...) open once the tutorial is done with a partner; the store
//!   "burst" battles (several cabinets of one shop, `coop`, `coop_2on2`) stay closed.
//! * A battle's record (`battle/record`, `battle/record_2on2`) pays CP (a national battle 1500
//!   won, 1000 lost, the 2 on 2 900 / 600, a boss 2500 / 1500, plus the score / 25 up to 500;
//!   the training modes nothing), counts the winning streaks and the normal missions' figures
//!   (`NormalMission`, `BuddyNormalMission`: play time, battles, wins, scores, kills, damage, the
//!   roles' time, items owned, login days), their rewards (titles) given by `mission/normal`.
//!   One payment a match. The answer's average score comes from `AvgMinuteScore`.
//! * `mission/reward/get`: a cleared mission's rewards (`Mission`, `MissionClear`, reward sets
//!   expanded), once.
//! * `gacha/draw`: the battle's reward draw (`GachaReward`, by rate, an item not owned yet while
//!   there is one, else its CP exchange), one a battle and gacha (a retry gets the same).
//! * `shop/buy` (the item for its CP price), `shop/mecha_parts/change_color` (a mech part's
//!   paint, bought: the colour owned, the part and the current mech set's one painted).
//!
//! Rewards (`Reward`): 1 CP, 3 weapon, 4 mech part design (`RobotPartDesign`), 5 paint colour, 6
//! emblem part, 7 title, 11 line colour, 12 partner win pose, 99 a reward set
//! (`RewardSetDetail`).

use wal_payload_common::json::Json;
use wal_payload_common::log;

use crate::galaxy_server::{number, value};
use crate::galaxy_tables::table;

/// The record's list `name`, created empty when missing.
pub(crate) fn list_mut<'a>(record: &'a mut Json, name: &str) -> &'a mut Vec<Json> {
    if !matches!(record.get("lists"), Some(Json::Obj(_))) {
        record.set("lists", Json::obj());
    }
    let lists = record.get_mut("lists").expect("lists");
    if !matches!(lists.get(name), Some(Json::Arr(_))) {
        lists.set(name, Json::Arr(Vec::new()));
    }
    match lists.get_mut(name) {
        Some(Json::Arr(items)) => items,
        _ => unreachable!(),
    }
}

/// The record's list `name` (empty when missing).
pub(crate) fn list(record: &Json, name: &str) -> Json {
    record.get("lists").and_then(|l| l.get(name)).cloned().unwrap_or(Json::Arr(Vec::new()))
}

/// A value that may be JSON text (a form field, a field of one): parsed.
pub(crate) fn parsed(v: Option<&Json>) -> Json {
    match v {
        Some(Json::Str(s)) if s.trim_start().starts_with(['[', '{']) => Json::parse(s).unwrap_or(Json::Null),
        Some(v) => v.clone(),
        None => Json::Null,
    }
}

/// A number (text or not), as a float (0 when none).
fn float(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Num(n)) | Some(Json::Str(n)) => n.trim().parse().unwrap_or(0.0),
        Some(Json::Bool(b)) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

/// A count: a positive number's whole part, or 0.
fn count(v: Option<&Json>) -> i64 {
    let f = float(v);
    if f.is_finite() && f > 0.0 {
        f.floor() as i64
    } else {
        0
    }
}

/// An object's `total` (or the value itself), as a count.
fn total(v: Option<&Json>) -> i64 {
    match v {
        Some(j @ Json::Obj(_)) => count(j.get("total")),
        v => count(v),
    }
}

/// The entry of a list whose fields `keys` have these values.
fn find<'a>(items: &'a mut [Json], keys: &[(&str, u64)]) -> Option<&'a mut Json> {
    items.iter_mut().find(|e| keys.iter().all(|(k, v)| number(e, k) == *v))
}

/// An entry added to a list unless one with the same keys is there; true when added.
fn add(record: &mut Json, name: &str, keys: &[(&str, u64)], rest: &[(&str, Json)]) -> bool {
    let items = list_mut(record, name);
    if find(items, keys).is_some() {
        return false;
    }
    let mut e = Json::obj();
    for (k, v) in keys {
        e.set(k, Json::num(v));
    }
    for (k, v) in rest {
        e.set(k, v.clone());
    }
    items.push(e);
    true
}

// ---- a new player ----

const STARTING_WEAPONS: [u64; 12] = [1, 2, 6, 9, 15, 26, 27, 28, 58, 71, 77, 91];
/// The three roles' preset weapons (attacker, defender, support).
const ROLE_WEAPONS: [[u64; 4]; 3] = [[1, 2, 15, 28], [27, 91, 58, 9], [6, 71, 26, 77]];

/// The arcade server's starting items (those the player lacks).
pub(crate) fn starting_items(r: &mut Json) {
    let zero = || Json::num(0);
    for n in 1..=5u64 {
        let preset = Json::str(format!("プリセット{n}"));
        add(r, "mecha_parts", &[("part_id", n), ("mecha_id", 1)], &[
            ("design_id", Json::num(1)),
            ("color_id", zero()),
            ("use_count", zero()),
            ("use_time", zero()),
            ("favorite", false.into()),
            ("status", Json::num(4)),
        ]);
        add(r, "mecha_presets", &[("preset_id", n)], &[("name", preset.clone()), ("is_decal", false.into()), ("mecha_setbonus_id", Json::num(1))]);
        for part in 1..=5u64 {
            add(r, "mecha_preset_parts", &[("preset_id", n), ("part_id", part)], &[("mecha_id", Json::num(1)), ("design_id", Json::num(1))]);
        }
        for (role, weapons) in (1u64..).zip(ROLE_WEAPONS) {
            add(r, "weapon_role_presets", &[("role_id", role), ("preset_id", n)], &[("name", preset.clone())]);
            for (slot, weapon) in (1u64..).zip(weapons) {
                add(r, "weapon_role_preset_slots", &[("role_id", role), ("preset_id", n), ("slot_id", slot)], &[("weapon_id", Json::num(weapon))]);
            }
        }
    }
    for w in STARTING_WEAPONS {
        add(r, "weapons", &[("weapon_id", w)], &[("color_id", zero()), ("use_count", zero()), ("use_time", zero()), ("favorite", false.into()), ("status", Json::num(4))]);
    }
    for role in 1..=3u64 {
        add(r, "weapon_roles", &[("role_id", role)], &[("preset_id", Json::num(1)), ("use_count", zero()), ("use_time", zero())]);
    }
    add(r, "game_moneys", &[("game_money_id", 1)], &[("count", Json::num(5000))]);
}

// ---- progress ----

/// The menus the arcade opened with time (`progress_key`s).
const MENUS: &[&str] = &[
    "buddy_present", "customize", "player_customize", "buddy_customize", "mecha_customize", "role_customize", "shop", "quest",
    "buddy_skill", "present", "mecha_shop", "weapon_shop", "emblem_shop", "win_pose_shop", "line_color_shop", "symbol_chat_shop",
    "parts_color_shop", "player_emblem_customize", "player_title_customize", "preset_customize", "win_pose", "line_color", "boss",
    "mission", "player_customize_2on2", "buddy_customize_2on2", "mecha_customize_2on2", "player_emblem_customize_2on2",
    "player_title_customize_2on2", "mission_2on2",
];

fn progress<'a>(r: &'a mut Json, key: &str) -> Option<&'a mut Json> {
    list_mut(r, "progresses").iter_mut().find(|p| p.s("progress_key") == key)
}

/// A progress raised to `status` (never lowered).
pub(crate) fn raise_progress(r: &mut Json, key: &str, status: u64) {
    match progress(r, key) {
        Some(p) => {
            if number(p, "status") < status {
                p.set("status", Json::num(status));
            }
        }
        None => list_mut(r, "progresses").push(Json::obj().with("progress_key", key).with("status", Json::num(status))),
    }
}

/// The menus opened once the tutorial is done with a partner.
pub(crate) fn open_menus(r: &mut Json) {
    let buddy = r.get("player").map_or(0, |p| number(p, "buddy_id"));
    if buddy == 0 || progress(r, "tutorial").is_none_or(|p| number(p, "status") < 2) {
        return;
    }
    for key in MENUS {
        raise_progress(r, key, 2);
    }
}

/// The progresses as the game is told them: the store burst battles closed.
pub(crate) fn shown_progresses(progresses: Json) -> Json {
    match progresses {
        Json::Arr(items) => Json::Arr(
            items
                .into_iter()
                .map(|p| if matches!(p.s("progress_key"), "coop" | "coop_2on2") { p.with("status", Json::num(0)) } else { p })
                .collect(),
        ),
        other => other,
    }
}

// ---- CP ----

/// The player's moneys (`game_moneys`).
pub(crate) fn wallet(r: &Json) -> Json {
    list(r, "game_moneys")
}

fn add_money(r: &mut Json, id: u64, amount: i64) {
    let items = list_mut(r, "game_moneys");
    match find(items, &[("game_money_id", id)]) {
        Some(m) => {
            let n = (number(m, "count") as i64 + amount).max(0);
            m.set("count", Json::num(n));
        }
        None => items.push(Json::obj().with("game_money_id", Json::num(id)).with("count", Json::num(amount.max(0)))),
    }
}

/// The costs (`[{game_money_id, count}]`) paid; false (nothing paid) when the player lacks one.
fn spend(r: &mut Json, costs: &Json) -> bool {
    let mut need: Vec<(u64, i64)> = Vec::new();
    for c in costs.items() {
        let (id, n) = (number(c, "game_money_id"), number(c, "count") as i64);
        match need.iter_mut().find(|x| x.0 == id) {
            Some(x) => x.1 += n,
            None => need.push((id, n)),
        }
    }
    let items = list(r, "game_moneys");
    let have = |id: u64| items.items().iter().find(|m| number(m, "game_money_id") == id).map_or(0, |m| number(m, "count") as i64);
    if need.iter().any(|(id, n)| have(*id) < *n) {
        return false;
    }
    for (id, n) in need {
        add_money(r, id, -n);
    }
    true
}

/// The CP a battle pays (0: none, the training modes).
fn payout(b: &Json, duo: bool) -> i64 {
    let outcome = b.s("battle_result").trim().to_ascii_lowercase();
    if !["win", "lose", "loss", "defeat", "draw", "tie", "won", "lost"].contains(&outcome.as_str()) {
        return 0;
    }
    let win = outcome == "win" || outcome == "won";
    let (mode, stage) = (number(b, "mode_id"), number(b, "stage_id"));
    let boss = mode == 20 || (300_001..=300_008).contains(&stage);
    if !boss && mode == 2 {
        return 500;
    }
    if !boss && [3, 4, 10, 11].contains(&mode) {
        return 0;
    }
    let score = parsed(b.get("score"));
    let bonus = (total(Some(&score)) / 25).min(500);
    bonus
        + match (boss, duo, win) {
            (true, _, true) => 2500,
            (true, _, false) => 1500,
            (false, true, true) => 900,
            (false, true, false) => 600,
            (false, false, true) => 1500,
            (false, false, false) => 1000,
        }
}

// ---- rewards ----

/// A reward (`Reward`): its item type, item and count.
fn reward(id: u64) -> Option<(i64, u64, i64)> {
    let t = table("Reward");
    let row = t.find("RewardId", id as i64).next()?;
    Some((t.num(row, "ItemTypeId"), t.num(row, "ItemId").max(0) as u64, t.num(row, "Count")))
}

/// A reward's rewards (a set's expanded).
fn expand(id: u64, depth: u32) -> Vec<u64> {
    match reward(id) {
        Some((99, set, _)) if depth < 5 => {
            let t = table("RewardSetDetail");
            t.find("RewardSetId", set as i64).flat_map(|r| expand(t.num(r, "RewardId").max(0) as u64, depth + 1)).collect()
        }
        Some(_) => vec![id],
        None => {
            log!("galaxy: unknown reward {id}");
            Vec::new()
        }
    }
}

/// The list and keys of an item a reward gives (none: CP, or a kind not kept).
fn item_keys(kind: i64, item: u64) -> Option<(&'static str, Vec<(&'static str, u64)>)> {
    Some(match kind {
        3 => ("weapons", vec![("weapon_id", item)]),
        4 => {
            let t = table("RobotPartDesign");
            let row = t.find("MechaPartDesignId", item as i64).next()?;
            ("mecha_parts", vec![("part_id", t.num(row, "PartId") as u64), ("mecha_id", t.num(row, "MechaId") as u64)])
        }
        5 => ("mecha_colors", vec![("mecha_color_id", item)]),
        6 => ("emblem_parts", vec![("part_id", item)]),
        7 => ("titles", vec![("title_id", item)]),
        11 => ("line_colors", vec![("line_color_id", item)]),
        12 => ("buddy_win_poses", vec![("buddy_id", item / 1000), ("win_pose_id", item % 1000)]),
        _ => return None,
    })
}

/// Whether the player owns a reward's item.
fn owned(r: &Json, id: u64) -> bool {
    let Some((kind, item, _)) = reward(id) else { return false };
    let Some((name, keys)) = item_keys(kind, item) else { return false };
    list(r, name).items().iter().any(|e| keys.iter().all(|(k, v)| number(e, k) == *v))
}

/// A reward given (`update_items` gets the items changed); false when it is not one kept.
fn grant(r: &mut Json, id: u64, update: &mut Json) -> bool {
    let Some((kind, item, n)) = reward(id) else { return false };
    if kind == 1 {
        add_money(r, item, n);
        set_item(update, "game_moneys", &["game_money_id"], wallet(r).items().iter().find(|m| number(m, "game_money_id") == item).cloned());
        return true;
    }
    let Some((name, keys)) = item_keys(kind, item) else {
        log!("galaxy: reward {id} (type {kind}) not given");
        return false;
    };
    let status = || ("status", Json::num(4));
    let zero = || Json::num(0);
    let items = list_mut(r, name);
    match find(items, &keys) {
        Some(e) => {
            // the game keeps one design a part of a mech
            if kind == 4 {
                if let Some(design) = mech_design(item) {
                    e.set("design_id", Json::num(design));
                }
            }
            e.set("status", Json::num(4));
        }
        None => {
            let mut e = Json::obj();
            for (k, v) in &keys {
                e.set(k, Json::num(v));
            }
            let rest: Vec<(&str, Json)> = match kind {
                3 => vec![("color_id", zero()), ("use_count", zero()), ("use_time", zero()), ("favorite", false.into()), status()],
                4 => vec![
                    ("design_id", Json::num(mech_design(item).unwrap_or(1))),
                    ("color_id", zero()),
                    ("use_count", zero()),
                    ("use_time", zero()),
                    ("favorite", false.into()),
                    status(),
                ],
                _ => vec![status()],
            };
            for (k, v) in rest {
                e.set(k, v);
            }
            items.push(e);
        }
    }
    let key_names: Vec<&str> = keys.iter().map(|(k, _)| *k).collect();
    let row = find(list_mut(r, name), &keys).cloned();
    set_item(update, name, &key_names, row);
    true
}

fn mech_design(item: u64) -> Option<u64> {
    let t = table("RobotPartDesign");
    t.find("MechaPartDesignId", item as i64).next().map(|row| t.num(row, "DesignId").max(0) as u64)
}

/// An item put in `update_items` (replacing the one with the same keys).
fn set_item(update: &mut Json, name: &str, keys: &[&str], row: Option<Json>) {
    let Some(row) = row else { return };
    let mut items = update.get(name).map(|l| l.items().to_vec()).unwrap_or_default();
    items.retain(|e| !keys.iter().all(|k| number(e, k) == number(&row, k)));
    items.push(row);
    update.set(name, Json::Arr(items));
}

// ---- the shop ----

/// `shop/buy`: the reward bought (`reward_id`) for its price (`game_moneys`).
pub(crate) fn shop_buy(r: &mut Json, f: &Json) -> Json {
    let refused = || Json::obj().with("result", Json::num(0)).with("update_items", Json::obj()).with("game_moneys", Vec::<Json>::new());
    let costs = parsed(f.get("game_moneys"));
    let id = number(f, "reward_id");
    let kind = reward(id).map_or(0, |r| r.0);
    if costs.items().is_empty() || ![3, 4, 5, 6, 11, 12].contains(&kind) {
        log!("galaxy: shop: reward {id} (type {kind}) not sold");
        return refused();
    }
    let mut bought = r.clone();
    if !spend(&mut bought, &costs) {
        log!("galaxy: shop: reward {id}: not enough CP");
        return refused();
    }
    grant(&mut bought, id, &mut Json::obj());
    *r = bought;
    log!("galaxy: shop: reward {id} bought");
    let mut update = Json::obj();
    for name in ["emblems", "emblem_parts", "line_colors", "mecha_parts", "mecha_colors", "weapons", "game_moneys", "buddy_win_poses"] {
        update.set(name, list(r, name));
    }
    Json::obj().with("result", Json::num(1)).with("update_items", update)
}

/// `shop/mecha_parts/change_color`: each of `details` a part painted (`mecha_part`: its part, mech,
/// colour, design) with a colour bought (`reward_id`, 50xxxxx) or owned, for its price.
pub(crate) fn change_color(r: &mut Json, f: &Json) -> Json {
    let refused = || Json::obj().with("result", Json::num(0)).with("update_items", Json::obj()).with("game_moneys", Vec::<Json>::new());
    let details = parsed(f.get("details"));
    if details.items().is_empty() {
        return refused();
    }
    let colors = table("RobotPartColor");
    let current_set = r.get("player").map_or(0, |p| number(p, "mecha_set_id"));
    let mut painted = r.clone();
    for d in details.items() {
        let part = parsed(d.get("mecha_part"));
        let reward_id = number(d, "reward_id");
        let color = if reward_id / 100_000 == 50 { reward_id - 5_000_000 } else { number(&part, "color_id") };
        if colors.find("MechaPartColorId", color as i64).next().is_none() {
            log!("galaxy: paint: unknown colour {color}");
            return refused();
        }
        if color != 0 {
            add(&mut painted, "mecha_colors", &[("mecha_color_id", color)], &[("status", Json::num(4))]);
            if let Some(c) = find(list_mut(&mut painted, "mecha_colors"), &[("mecha_color_id", color)]) {
                c.set("status", Json::num(4));
            }
        }
        let keys = [("part_id", number(&part, "part_id")), ("mecha_id", number(&part, "mecha_id"))];
        let Some(p) = find(list_mut(&mut painted, "mecha_parts"), &keys) else {
            log!("galaxy: paint: part {:?} not owned", keys);
            return refused();
        };
        p.set("color_id", Json::num(color));
        if let Some(v) = part.get("design_id").filter(|v| !matches!(v, Json::Null)) {
            p.set("design_id", Json::num(value(v)));
        }
        if let Some(v) = part.get("favorite").filter(|v| !matches!(v, Json::Null)) {
            p.set("favorite", v.clone());
        }
        let set = [d.get("mecha_set_id"), part.get("mecha_set_id"), f.get("mecha_set_id")]
            .into_iter()
            .flatten()
            .find(|v| !matches!(v, Json::Null))
            .map_or(current_set, |v| value(v));
        if let Some(sp) = find(list_mut(&mut painted, "mecha_set_parts"), &[("mecha_set_id", set), keys[0], keys[1]]) {
            sp.set("color_id", Json::num(color));
        }
        if !spend(&mut painted, &parsed(d.get("game_moneys"))) {
            log!("galaxy: paint: not enough CP");
            return refused();
        }
    }
    *r = painted;
    let mut update = Json::obj();
    for name in ["mecha_parts", "mecha_colors", "mecha_set_parts"] {
        update.set(name, list(r, name));
    }
    Json::obj().with("result", Json::num(1)).with("update_items", update).with("game_moneys", wallet(r))
}

/// The colour a saved mech part keeps: the game sends 0 (none) for a part painted by the shop.
pub(crate) fn keep_paint(r: &Json, name: &str, entry: &mut Json) {
    let color = number(entry, "color_id");
    if color != 0 {
        return;
    }
    if name == "mecha_set_parts" {
        let current = r.get("player").map_or(0, |p| number(p, "mecha_set_id"));
        if number(entry, "mecha_set_id") != current {
            return;
        }
    }
    let keys = [("part_id", number(entry, "part_id")), ("mecha_id", number(entry, "mecha_id"))];
    let painted = list(r, "mecha_parts").items().iter().find(|p| keys.iter().all(|(k, v)| number(p, k) == *v)).map_or(0, |p| number(p, "color_id"));
    let owned = painted != 0 && list(r, "mecha_colors").items().iter().any(|c| number(c, "mecha_color_id") == painted);
    if owned {
        entry.set("color_id", Json::num(painted));
    }
}

// ---- the server's state of a player ----

fn state(r: &mut Json) -> &mut Json {
    if !matches!(r.get("state"), Some(Json::Obj(_))) {
        r.set("state", Json::obj());
    }
    let s = r.get_mut("state").expect("state");
    for (k, v) in [("stats", Json::obj()), ("seen", Json::Arr(Vec::new())), ("paid", Json::Arr(Vec::new())), ("queue", Json::Arr(Vec::new())), ("buddy", Json::Arr(Vec::new())), ("claims", Json::Arr(Vec::new()))] {
        if s.get(k).is_none() {
            s.set(k, v);
        }
    }
    s
}

fn stat(r: &Json, key: &str) -> i64 {
    r.get("state").and_then(|s| s.get("stats")).map_or(0, |t| number(t, key) as i64)
}

fn set_stat(r: &mut Json, key: &str, v: i64) {
    if let Some(t) = state(r).get_mut("stats") {
        t.set(key, Json::num(v));
    }
}

fn add_stat(r: &mut Json, key: &str, v: i64) -> i64 {
    let n = stat(r, key) + v;
    set_stat(r, key, n);
    n
}

fn has(r: &mut Json, list: &str, key: &str) -> bool {
    state(r).a(list).iter().any(|k| k.as_str() == Some(key))
}

fn push(r: &mut Json, list: &str, v: Json) {
    if let Some(Json::Arr(items)) = state(r).get_mut(list) {
        items.push(v);
        // the matches seen: the last ones are enough to refuse a retry
        if list == "seen" && items.len() > 200 {
            items.remove(0);
        }
    }
}

/// The battle's figures added to the missions' counts (`NormalMissionTypeId`).
fn accumulate(r: &mut Json, b: &Json, buddy: u64) {
    let detail = parsed(b.get("detail"));
    let score = parsed(b.get("score"));
    let win = matches!(b.s("battle_result").to_ascii_lowercase().as_str(), "win" | "won");
    let seconds = add_stat(r, "seconds", count(b.get("play_time").or(b.get("battle_time"))));
    set_stat(r, "200", seconds / 3600);
    add_stat(r, "201", 1);
    add_stat(r, "400", i64::from(win));
    add_stat(r, "402", total(score.get("total")));
    for role in score.a("weapon_roles") {
        add_stat(r, "403", count(role.get("attack")));
        add_stat(r, "404", count(role.get("taken_port")));
        add_stat(r, "405", count(role.get("support")));
    }
    let nice = parsed(b.get("nice_play_ids")).items().len() as i64;
    let best = stat(r, "406").max(nice);
    set_stat(r, "406", best);
    add_stat(r, "407", total(detail.get("player").and_then(|p| p.get("kill_count"))));
    add_stat(r, "408", total(detail.get("mag").and_then(|p| p.get("kill_count"))));
    for (i, key) in ["super_mag", "tower", "grande", "core"].iter().enumerate() {
        add_stat(r, &(409 + i).to_string(), total(detail.get(key).and_then(|p| p.get("give_damage"))));
    }
    for role in detail.get("use_time").map(|u| u.a("weapon_roles").to_vec()).unwrap_or_default() {
        let i = number(&role, "role_id");
        if (1..=3).contains(&i) {
            let secs = add_stat(r, &format!("role{i}"), count(role.get("value_num")));
            set_stat(r, &(412 + i).to_string(), secs / 60);
        }
    }
    if buddy != 0 {
        add_stat(r, &format!("wins{buddy}"), i64::from(win));
        let streak = if win { stat(r, &format!("streak{buddy}")) + 1 } else { 0 };
        set_stat(r, &format!("streak{buddy}"), streak);
    }
}

/// The normal missions reached: their titles given (once), queued for `mission/normal`.
fn evaluate(r: &mut Json) {
    let logins = r.get("logins").cloned().unwrap_or_else(Json::obj);
    set_stat(r, "100", number(&logins, "days") as i64);
    set_stat(r, "101", number(&logins, "consecutive").max(u64::from(number(&logins, "days") > 0)) as i64);
    for (i, name) in ["mecha_parts", "weapons", "titles", "emblem_parts", "line_colors", "buddy_win_poses"].iter().enumerate() {
        let n = list(r, name).items().len() as i64;
        set_stat(r, &(300 + i).to_string(), n);
    }
    let normal = table("NormalMission");
    for row in &normal.rows {
        if normal.num(row, "OptionNormalMissionTypeId") != 0 {
            continue;
        }
        let kind = normal.num(row, "NormalMissionTypeId");
        if stat(r, &kind.to_string()) >= normal.num(row, "ValueInt") {
            unlock(r, &format!("n{}", normal.num(row, "NormalMissionId")), normal.num(row, "RewardId") as u64, "queue");
        }
    }
    let buddies = table("BuddyNormalMission");
    for row in &buddies.rows {
        let who = buddies.num(row, "BuddyId");
        let have = match buddies.num(row, "BuddyNormalMissionTypeId") {
            400 => stat(r, &format!("wins{who}")),
            401 => stat(r, &format!("streak{who}")),
            _ => 0,
        };
        if have >= buddies.num(row, "ValueInt") {
            unlock(r, &format!("b{}", buddies.num(row, "BuddyNormalMissionId")), buddies.num(row, "RewardId") as u64, "buddy");
        }
    }
}

fn unlock(r: &mut Json, key: &str, reward_id: u64, queue: &str) {
    if has(r, "paid", key) {
        return;
    }
    let Some((7, title, _)) = reward(reward_id) else { return };
    push(r, "paid", key.into());
    if add(r, "titles", &[("title_id", title)], &[("status", Json::num(4))]) {
        log!("galaxy: normal mission {key}: title {title}");
        push(r, queue, Json::num(reward_id));
    }
}

/// `mission/normal`: the normal missions' rewards given since the last time.
pub(crate) fn mission_normal(r: &mut Json) -> Json {
    evaluate(r);
    let s = state(r);
    let queue = s.get("queue").cloned().unwrap_or(Json::Arr(Vec::new()));
    let buddy = s.get("buddy").cloned().unwrap_or(Json::Arr(Vec::new()));
    s.set("queue", Json::Arr(Vec::new()));
    s.set("buddy", Json::Arr(Vec::new()));
    let titles: Vec<Json> = queue
        .items()
        .iter()
        .chain(buddy.items())
        .filter_map(|id| reward(id.as_u64()?).map(|(_, title, _)| Json::obj().with("title_id", Json::num(title)).with("status", Json::num(4))))
        .collect();
    Json::obj()
        .with("result", Json::num(1))
        .with("normal_mission_reward_ids", queue)
        .with("buddy_normal_mission_reward_ids", buddy)
        .with("update_items", Json::obj().with("titles", titles))
}

/// `mission/reward/get`: a cleared mission's rewards (`mission_reward_ids`, its own).
pub(crate) fn mission_reward(r: &mut Json, f: &Json) -> Json {
    let id = number(f, "mission_id");
    let mut reply = Json::obj()
        .with("result", Json::num(0))
        .with("intimacy_reward_ids", Vec::<Json>::new())
        .with("update_items", Json::obj())
        .with("update_missions", Vec::<Json>::new());
    let missions = table("Mission");
    let Some(reward_id) = missions.find("MissionId", id as i64).find(|row| missions.cell(row, "IsDev") != "True").map(|row| missions.num(row, "RewardId") as u64) else {
        return reply;
    };
    let clear = table("MissionClear");
    let Some(rule) = clear.find("MissionId", id as i64).next() else { return reply };
    let ids = expand(reward_id, 0);
    let asked = parsed(f.get("mission_reward_ids"));
    if asked.items().iter().any(|x| {
        let x = value(x);
        x != reward_id && !ids.contains(&x)
    }) {
        return reply;
    }
    let Some(m) = list(r, "missions").items().iter().find(|m| number(m, "mission_id") == id).cloned() else { return reply };
    let done = number(&m, "mission_status") == 400
        || if clear.num(rule, "OptionClearTypeId") == 0 {
            number(&m, "clear_num") as i64 >= clear.num(rule, "ClearNum")
        } else {
            number(&m, "clear_count") as i64 >= clear.num(rule, "OptionClearNum").max(1)
        };
    if !done {
        return reply;
    }
    let key = id.to_string();
    if !has(r, "claims", &key) {
        let mut update = Json::obj();
        for reward in &ids {
            grant(r, *reward, &mut update);
        }
        push(r, "claims", key.into());
        if let Some(e) = find(list_mut(r, "missions"), &[("mission_id", id)]) {
            e.set("mission_status", Json::num(400));
            e.set("status", Json::num(4));
        }
        log!("galaxy: mission {id}: rewards {ids:?}");
        reply.set("update_items", update);
    }
    reply.set("update_missions", vec![m.with("mission_status", Json::num(400)).with("status", Json::num(4))]);
    reply.with("result", Json::num(1))
}

// ---- battles ----

/// `battle/record` (`duo`: `battle/record_2on2`): CP, streaks, the missions' counts.
pub(crate) fn battle(r: &mut Json, b: &Json, duo: bool) -> Json {
    let id = b.s("match_id").trim().to_string();
    let key = if duo { format!("duo-{id}") } else { id.clone() };
    let win = matches!(b.s("battle_result").to_ascii_lowercase().as_str(), "win" | "won");
    if id.parse::<u64>().is_ok_and(|n| n > 0) && !has(r, "seen", &key) {
        let amount = payout(b, duo);
        if amount > 0 {
            push(r, "seen", key.clone().into());
            state(r).set("gacha_battle", key.as_str());
            let streak = if duo { "duo_streak" } else { "streak" };
            let n = if win { stat(r, streak) + 1 } else { 0 };
            set_stat(r, streak, n);
            if !duo {
                let buddy = [parsed(b.get("buddy")).get("buddy_id").cloned(), b.get("buddy_id").cloned()]
                    .into_iter()
                    .flatten()
                    .map(|v| value(&v))
                    .find(|n| *n != 0)
                    .unwrap_or_else(|| r.get("player").map_or(0, |p| number(p, "buddy_id")));
                accumulate(r, b, buddy);
                evaluate(r);
            }
            add_money(r, 1, amount);
            log!("galaxy: battle {key}: {} CP", amount);
        }
    }
    let player = r.get("player").cloned().unwrap_or_else(Json::obj);
    let stage = number(b, "stage_id");
    let rank = number(&player, "rank_id").max(1);
    let avg = table("AvgMinuteScore");
    let avg_score = avg.find("StageId", stage as i64).find(|row| avg.num(row, "RankId") == rank as i64).map_or(0, |row| avg.num(row, "AvgMinuteScore"));
    let mut reply = Json::obj()
        .with("result", Json::num(1))
        .with("weapon_roles", Vec::<Json>::new())
        .with("battle_reward_ids", Vec::<Json>::new())
        .with("rank_up_reward_ids", Vec::<Json>::new())
        .with("rank_point_reward_ids", Vec::<Json>::new())
        .with("intimacy_up_reward_ids", Vec::<Json>::new())
        .with("avg_minute_score", Json::obj().with("stage_id", Json::num(stage)).with("rank_id", Json::num(rank)).with("avg_minute_score", Json::num(avg_score)));
    let suffix = if duo { "_2on2" } else { "" };
    let streak = stat(r, if duo { "duo_streak" } else { "streak" });
    reply.set(&format!("winning_streaks{suffix}"), Json::num(streak));
    reply.set(&format!("rank_point{suffix}"), Json::num(number(&player, &format!("rank_point{suffix}"))));
    for k in ["ranking_score", "ranking_high_score", "gained_ranking_score"] {
        reply.set(&format!("{k}{suffix}"), Json::num(0));
    }
    for k in ["is_update_rank_point", "is_update_ranking_score", "is_up_ranking_score", "is_new_record_ranking_score"] {
        reply.set(&format!("{k}{suffix}"), false);
    }
    if !duo {
        reply.set("battle_result_rank_point", Json::num(0));
    }
    reply.with("missions", list(r, "missions")).with("update_items", Json::obj().with("game_moneys", wallet(r)))
}

/// The 2 on 2's winning streak (`game_data/load`).
pub(crate) fn duo_streak(r: &Json) -> i64 {
    stat(r, "duo_streak")
}

// ---- the reward draw ----

/// A random number below `n`.
fn random(n: u64) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEED: AtomicU64 = AtomicU64::new(0);
    let mut x = SEED.load(Ordering::Relaxed);
    if x == 0 {
        x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    SEED.store(x, Ordering::Relaxed);
    if n == 0 {
        0
    } else {
        x % n
    }
}

/// `gacha/draw`: `count` draws of the gacha `gacha_id` for the last battle.
pub(crate) fn gacha(r: &mut Json, f: &Json) -> Json {
    let (gid, n) = (number(f, "gacha_id"), number(f, "count"));
    let empty = || {
        Json::obj()
            .with("result", Json::num(0))
            .with("get_reward_ids", Vec::<Json>::new())
            .with("dup_reward_ids", Vec::<Json>::new())
            .with("update_items", Json::obj())
    };
    let t = table("GachaReward");
    // the pool: rewards of CP, weapons, mech parts and emblem parts, by rate
    let pool: Vec<(u64, i64, u64)> = t
        .find("GachaId", gid as i64)
        .map(|row| (t.num(row, "RewardId") as u64, t.num(row, "Rate"), t.num(row, "ExchangeRewardId1").max(0) as u64))
        .filter(|(id, rate, _)| *rate > 0 && reward(*id).is_some_and(|(k, _, _)| [1, 3, 4, 6].contains(&k)))
        .collect();
    if !(1..=10).contains(&n) || pool.is_empty() {
        return empty();
    }
    let battle = state(r).s("gacha_battle").to_string();
    if battle.is_empty() {
        return empty();
    }
    let gkey = gid.to_string();
    let receipt = state(r).get("gacha_receipt").cloned().filter(|g| g.s("battle") == battle).unwrap_or_else(|| Json::obj().with("battle", battle.as_str()).with("draws", Json::obj()));
    let previous = receipt.get("draws").and_then(|d| d.get(&gkey)).cloned();
    let result = match previous {
        Some(p) if number(&p, "count") != n => return empty(),
        Some(p) => p,
        None => {
            let (mut got, mut dup, mut granted) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..n {
                let available: Vec<&(u64, i64, u64)> = pool.iter().filter(|e| reward(e.0).is_some_and(|(k, _, _)| k == 1) || !owned(r, e.0)).collect();
                let choices: Vec<&(u64, i64, u64)> = if available.is_empty() { pool.iter().collect() } else { available.clone() };
                let sum: i64 = choices.iter().map(|e| e.1).sum();
                let mut pick = random(sum.max(1) as u64) as i64;
                let entry = choices.iter().find(|e| {
                    pick -= e.1;
                    pick < 0
                });
                let entry = entry.copied().unwrap_or(choices[choices.len() - 1]);
                let mut id = entry.0;
                if available.is_empty() {
                    if !reward(entry.2).is_some_and(|(k, _, _)| k == 1) {
                        log!("galaxy: gacha {gid}: reward {id} owned, no CP exchange");
                        return empty();
                    }
                    dup.push(Json::num(id));
                    id = entry.2;
                } else {
                    got.push(Json::num(id));
                }
                grant(r, id, &mut Json::obj());
                granted.push(Json::num(id));
            }
            Json::obj().with("count", Json::num(n)).with("get_reward_ids", got).with("dup_reward_ids", dup).with("granted", granted)
        }
    };
    let mut receipt = receipt;
    if let Some(d) = receipt.get_mut("draws") {
        d.set(&gkey, result.clone());
    }
    state(r).set("gacha_receipt", receipt);
    // the items as they are now
    let mut update = Json::obj();
    let mut done: Vec<u64> = Vec::new();
    for id in result.a("granted").iter().filter_map(Json::as_u64) {
        if done.contains(&id) {
            continue;
        }
        done.push(id);
        let Some((kind, item, _)) = reward(id) else { continue };
        if kind == 1 {
            set_item(&mut update, "game_moneys", &["game_money_id"], wallet(r).items().iter().find(|m| number(m, "game_money_id") == item).cloned());
        } else if let Some((name, keys)) = item_keys(kind, item) {
            let names: Vec<&str> = keys.iter().map(|(k, _)| *k).collect();
            let row = list(r, name).items().iter().find(|e| keys.iter().all(|(k, v)| number(e, k) == *v)).cloned();
            set_item(&mut update, name, &names, row);
        }
    }
    log!("galaxy: gacha {gid} x{n}: {} {}", result.get("get_reward_ids").map_or(String::new(), Json::to_string), result.get("dup_reward_ids").map_or(String::new(), Json::to_string));
    Json::obj()
        .with("result", Json::num(1))
        .with("get_reward_ids", result.get("get_reward_ids").cloned().unwrap_or(Json::Arr(Vec::new())))
        .with("dup_reward_ids", result.get("dup_reward_ids").cloned().unwrap_or(Json::Arr(Vec::new())))
        .with("update_items", update)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payouts() {
        let b = |result: &str, mode: &str, stage: &str, score: &str| {
            Json::obj().with("battle_result", result).with("mode_id", mode).with("stage_id", stage).with("score", score)
        };
        assert_eq!(payout(&b("win", "1", "10000", "{\"total\":2500}"), false), 1600);
        assert_eq!(payout(&b("lose", "1", "10000", ""), true), 600);
        assert_eq!(payout(&b("win", "20", "300001", "{\"total\":99999}"), false), 3000);
        assert_eq!(payout(&b("win", "2", "10000", ""), false), 500);
        assert_eq!(payout(&b("win", "3", "10000", ""), false), 0);
        assert_eq!(payout(&b("abort", "1", "10000", ""), false), 0);
    }

    #[test]
    fn starting_items_once() {
        let mut r = Json::obj().with("player", Json::obj());
        starting_items(&mut r);
        starting_items(&mut r);
        assert_eq!(list(&r, "mecha_parts").items().len(), 5);
        assert_eq!(list(&r, "weapons").items().len(), 12);
        assert_eq!(list(&r, "weapon_role_preset_slots").items().len(), 60);
        assert_eq!(number(&list(&r, "game_moneys").items()[0], "count"), 5000);
        let mut spent = r.clone();
        assert!(spend(&mut spent, &Json::parse("[{\"game_money_id\":1,\"count\":2000}]").unwrap()));
        assert_eq!(number(&wallet(&spent).items()[0], "count"), 3000);
        assert!(!spend(&mut spent, &Json::parse("[{\"game_money_id\":1,\"count\":4000}]").unwrap()));
    }

    #[test]
    fn menus_after_tutorial() {
        let mut r = Json::obj().with("player", Json::obj().with("buddy_id", Json::num(2)));
        raise_progress(&mut r, "tutorial", 2);
        raise_progress(&mut r, "coop", 2);
        open_menus(&mut r);
        assert!(list(&r, "progresses").items().iter().any(|p| p.s("progress_key") == "shop" && number(p, "status") == 2));
        let shown = shown_progresses(list(&r, "progresses"));
        assert!(shown.items().iter().any(|p| p.s("progress_key") == "coop" && number(p, "status") == 0));
    }
}
