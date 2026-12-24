//! Otoca D'or (model `NCG`): its `game` module (the game's `ealocal.dll`), as the open-source
//! Asphyxia CORE plugin `otoca@asphyxia` answers it. The answers are the `game` node, `status`
//! 0 (1: refused, 10: not this player's key card).
//!
//! The players are the printed cards (no e-Amusement pass):
//! - `addUser` (`user_name`, `doll_id`, `doll_name`): a player, its first doll (level 1, the
//!   doll's starting outfit, dollinitdata.csv), a star powder and the first rival card ticket;
//! - `addDoll`: another doll;
//! - `setCardInfo` (a doll card printed): the card's number (`otocard_id`, 8 letters the game
//!   puts in its QR code) and its kira bonus (+1 to 1-3 stats for a kira card); the card keeps
//!   the outfit printed on it;
//! - `getCardInfo` (`otocard_id`, a card scanned): the player, the card's doll in its outfit,
//!   the closet, the scores; an unknown card status 1 (the game plays it offline, from its QR);
//!   the payload's fresh doll cards (`WAL0D0nn`, doll nn) a new player and doll each time;
//! - `bindKeyUser`, `checkKeyUser`: the key card (a second card tied to the player);
//! - `report`, `addExp`, `addStamp` (10 a card, a full card a star powder), `reportMission`
//!   (Nyandora's letters, missions 2-9), `reportQuestion`;
//! - `addItem`, `delItem`, `sellItem`, `composition`, `setMakeup`: the closet;
//! - `receiveGift` (only the game's own offline card's apology gift), `receiveItem` (expired);
//! - `getVersion`: episode 5, the rival card pack's phase (7-11, `WAL_NCG_RIVAL_PACK`, else
//!   random), the version marker 8, the salon's trial ticket.
//!
//! Kept in `dev/nvram/easrv/NCG.kbin`: the players (`user`), dolls (`doll`) and cards (`card`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::cards::DIR;
use crate::kbin::{Node, Value};

const EPISODE: u8 = 5;
/// rivalcard_packdata.csv: the packs' phases (the version 5-7 to 5-11).
const RIVAL_PHASES: [u8; 5] = [7, 8, 9, 10, 11];
/// The letters of the cards' numbers (5 bits each in their QR codes).
const ID_CHARS: &[u8; 32] = b"0123456789ABCDEFGHJKLMNPRSTUWXYZ";
/// equipdata.csv's accessories (kind 4): ranges of `equip_id`.
const ACCESSORY_IDS: [(u32, u32); 14] = [
    (41, 52),
    (144, 203),
    (206, 212),
    (293, 347),
    (351, 356),
    (360, 361),
    (365, 366),
    (470, 531),
    (535, 536),
    (584, 609),
    (619, 626),
    (648, 664),
    (696, 720),
    (731, 740),
];
/// An accessory's stat, skill 1-3 percents (ranges) for grades N, R, SR.
const ACCESSORY_OFFSET: [[(u32, u32); 4]; 3] =
    [[(60, 80), (80, 100), (50, 100), (0, 0)], [(70, 90), (100, 100), (80, 100), (40, 50)], [(80, 100), (100, 100), (100, 100), (80, 100)]];
/// The first key card's accessory (Pink March Ribbon).
const FIRST_KEY_ACCESSORY: u32 = 144;
/// cardbg.csv 29: the wallpaper Nyandora's last letter completes.
const LETTER_WALLPAPER: u32 = 29;
const LAST_MISSION: u32 = 9;
/// The game's own accessory numbers for this play's drops (its sell scene).
const TEMP_ASEQ: u32 = 1_000_000_000;
const MAX_BALANCE: u32 = 9_999_999;

/// dollinitdata.csv: a doll's starting outfit (weapon, top, bottom, shoes).
pub fn doll_outfit(doll_id: u32) -> [u32; 4] {
    match doll_id {
        1 => [9, 18, 29, 40],
        2 => [9, 20, 31, 40],
        3 => [9, 17, 28, 40],
        4 => [9, 19, 30, 40],
        5 => [9, 21, 32, 40],
        6 => [9, 409, 438, 40],
        _ => [0; 4],
    }
}

#[derive(Clone, Default)]
struct Accessory {
    aseq: u32,
    id: u32,
    gr: u32,
    offset: [u32; 4],
}

#[derive(Clone, Default)]
struct User {
    seq: u32,
    /// Shift-JIS.
    name: Vec<u8>,
    keycard_id: String,
    key_inquire_id: String,
    powder: u32,
    stamp: u32,
    stamp_conv: u32,
    stamp_bonus: u32,
    balance: u32,
    ticket_half_price: bool,
    ticket_rc_first: bool,
    /// Count per grade (0-2), accessories apart.
    equip: BTreeMap<u32, [i64; 3]>,
    material: BTreeMap<u32, [i64; 3]>,
    decoseal: BTreeMap<u32, u32>,
    accessory: Vec<Accessory>,
    next_aseq: u32,
    cardbg: Vec<u32>,
    release_state: u32,
    user_flags: Vec<i64>,
    last_time: u32,
    user_marker: u32,
    mission_no: u32,
    question_id: u32,
    sort_type: u32,
    disp_skill: u32,
    /// (team, level) beaten.
    enemy: Vec<(u32, u32)>,
    /// (episode, team, level), the newest first.
    last_enemy: Vec<(u32, u32, u32)>,
    friendly: BTreeMap<u32, u32>,
    gifts_used: Vec<String>,
}

#[derive(Clone, Default)]
struct Doll {
    seq: u32,
    user: u32,
    doll_id: u32,
    /// Shift-JIS.
    name: Vec<u8>,
    seed: u32,
    level: u32,
    /// (equip_id, grade): weapon, top, bottom, shoes.
    equip: Vec<(u32, u32)>,
    accessory: [u32; 2],
    makeup: [u32; 2],
    luck_offset: u32,
}

#[derive(Clone, Default)]
struct Card {
    id: String,
    inquire_id: String,
    user: u32,
    doll: u32,
    kira_type: u32,
    kira: [u32; 4],
    /// The outfit printed on the card.
    equip: Vec<(u32, u32)>,
    accessory: Vec<Accessory>,
    decoseal_id: u32,
    from: String,
    created: u32,
}

#[derive(Default)]
struct Db {
    next_user: u32,
    next_doll: u32,
    users: Vec<User>,
    dolls: Vec<Doll>,
    cards: Vec<Card>,
}

static DB: Mutex<Option<Db>> = Mutex::new(None);

fn now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0)
}

/// A random number below `n` (xorshift, seeded from the clock).
fn rand(n: u32) -> u32 {
    static STATE: Mutex<u64> = Mutex::new(0);
    let mut s = STATE.lock().unwrap();
    if *s == 0 {
        *s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    }
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    if n == 0 { 0 } else { (*s % n as u64) as u32 }
}

// ── storage ─────────────────────────────────────────────────────────────────────────────────

fn path() -> String {
    format!("{DIR}/NCG.kbin")
}

fn join<T: ToString>(v: impl IntoIterator<Item = T>) -> String {
    v.into_iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ")
}

fn nums(s: &str) -> Vec<i64> {
    s.split_whitespace().filter_map(|x| x.parse().ok()).collect()
}

fn pairs(s: &str) -> Vec<(u32, u32)> {
    s.split_whitespace().filter_map(|p| p.split_once(':')).filter_map(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).collect()
}

fn join_pairs(v: &[(u32, u32)]) -> String {
    join(v.iter().map(|(a, b)| format!("{a}:{b}")))
}

fn grades(m: &BTreeMap<u32, [i64; 3]>) -> String {
    join(m.iter().map(|(id, g)| format!("{id}:{}:{}:{}", g[0], g[1], g[2])))
}

fn parse_grades(s: &str) -> BTreeMap<u32, [i64; 3]> {
    s.split_whitespace()
        .filter_map(|e| {
            let v: Vec<i64> = e.split(':').filter_map(|x| x.parse().ok()).collect();
            (v.len() == 4).then(|| (v[0] as u32, [v[1], v[2], v[3]]))
        })
        .collect()
}

fn accessories(v: &[Accessory]) -> String {
    join(v.iter().map(|a| format!("{}:{}:{}:{}:{}:{}:{}", a.aseq, a.id, a.gr, a.offset[0], a.offset[1], a.offset[2], a.offset[3])))
}

fn parse_accessories(s: &str) -> Vec<Accessory> {
    s.split_whitespace()
        .filter_map(|e| {
            let v: Vec<u32> = e.split(':').filter_map(|x| x.parse().ok()).collect();
            (v.len() == 7).then(|| Accessory { aseq: v[0], id: v[1], gr: v[2], offset: [v[3], v[4], v[5], v[6]] })
        })
        .collect()
}

fn a<'a>(n: &'a Node, k: &str) -> &'a str {
    n.get_attr(k).unwrap_or("")
}

fn an(n: &Node, k: &str) -> u32 {
    a(n, k).parse().unwrap_or(0)
}

impl User {
    fn to_node(&self) -> Node {
        Node::new("user")
            .attr("seq", self.seq)
            .attr("name", hex(&self.name))
            .attr("keycard_id", &self.keycard_id)
            .attr("key_inquire_id", &self.key_inquire_id)
            .attr("powder", self.powder)
            .attr("stamp", self.stamp)
            .attr("stamp_conv", self.stamp_conv)
            .attr("stamp_bonus", self.stamp_bonus)
            .attr("balance", self.balance)
            .attr("ticket_half_price", self.ticket_half_price as u8)
            .attr("ticket_rc_first", self.ticket_rc_first as u8)
            .attr("equip", grades(&self.equip))
            .attr("material", grades(&self.material))
            .attr("decoseal", join(self.decoseal.iter().map(|(k, v)| format!("{k}:{v}"))))
            .attr("accessory", accessories(&self.accessory))
            .attr("next_aseq", self.next_aseq)
            .attr("cardbg", join(&self.cardbg))
            .attr("release_state", self.release_state)
            .attr("user_flags", join(&self.user_flags))
            .attr("last_time", self.last_time)
            .attr("user_marker", self.user_marker)
            .attr("mission_no", self.mission_no)
            .attr("question_id", self.question_id)
            .attr("sort_type", self.sort_type)
            .attr("disp_skill", self.disp_skill)
            .attr("enemy", join_pairs(&self.enemy))
            .attr("last_enemy", join(self.last_enemy.iter().map(|(e, t, l)| format!("{e}:{t}:{l}"))))
            .attr("friendly", join(self.friendly.iter().map(|(k, v)| format!("{k}:{v}"))))
            .attr("gifts_used", join(&self.gifts_used))
    }

    fn from_node(n: &Node) -> User {
        User {
            seq: an(n, "seq"),
            name: unhex(a(n, "name")),
            keycard_id: a(n, "keycard_id").into(),
            key_inquire_id: a(n, "key_inquire_id").into(),
            powder: an(n, "powder"),
            stamp: an(n, "stamp"),
            stamp_conv: an(n, "stamp_conv"),
            stamp_bonus: an(n, "stamp_bonus"),
            balance: an(n, "balance"),
            ticket_half_price: an(n, "ticket_half_price") != 0,
            ticket_rc_first: an(n, "ticket_rc_first") != 0,
            equip: parse_grades(a(n, "equip")),
            material: parse_grades(a(n, "material")),
            decoseal: pairs(a(n, "decoseal")).into_iter().collect(),
            accessory: parse_accessories(a(n, "accessory")),
            next_aseq: an(n, "next_aseq").max(1),
            cardbg: nums(a(n, "cardbg")).into_iter().map(|v| v as u32).collect(),
            release_state: an(n, "release_state"),
            user_flags: nums(a(n, "user_flags")),
            last_time: an(n, "last_time"),
            user_marker: an(n, "user_marker"),
            mission_no: an(n, "mission_no"),
            question_id: an(n, "question_id"),
            sort_type: an(n, "sort_type"),
            disp_skill: an(n, "disp_skill"),
            enemy: pairs(a(n, "enemy")),
            last_enemy: a(n, "last_enemy")
                .split_whitespace()
                .filter_map(|e| {
                    let v: Vec<u32> = e.split(':').filter_map(|x| x.parse().ok()).collect();
                    (v.len() == 3).then(|| (v[0], v[1], v[2]))
                })
                .collect(),
            friendly: pairs(a(n, "friendly")).into_iter().collect(),
            gifts_used: a(n, "gifts_used").split_whitespace().map(String::from).collect(),
        }
    }
}

impl Doll {
    fn to_node(&self) -> Node {
        Node::new("doll")
            .attr("seq", self.seq)
            .attr("user", self.user)
            .attr("doll_id", self.doll_id)
            .attr("name", hex(&self.name))
            .attr("seed", self.seed)
            .attr("level", self.level)
            .attr("equip", join_pairs(&self.equip))
            .attr("accessory", join(self.accessory))
            .attr("makeup", join(self.makeup))
            .attr("luck_offset", self.luck_offset)
    }

    fn from_node(n: &Node) -> Doll {
        let two = |k: &str| {
            let v = nums(a(n, k));
            [v.first().copied().unwrap_or(0) as u32, v.get(1).copied().unwrap_or(0) as u32]
        };
        Doll {
            seq: an(n, "seq"),
            user: an(n, "user"),
            doll_id: an(n, "doll_id"),
            name: unhex(a(n, "name")),
            seed: an(n, "seed"),
            level: an(n, "level"),
            equip: pairs(a(n, "equip")),
            accessory: two("accessory"),
            makeup: two("makeup"),
            luck_offset: an(n, "luck_offset"),
        }
    }
}

impl Card {
    fn to_node(&self) -> Node {
        Node::new("card")
            .attr("id", &self.id)
            .attr("inquire_id", &self.inquire_id)
            .attr("user", self.user)
            .attr("doll", self.doll)
            .attr("kira_type", self.kira_type)
            .attr("kira", join(self.kira))
            .attr("equip", join_pairs(&self.equip))
            .attr("accessory", accessories(&self.accessory))
            .attr("decoseal_id", self.decoseal_id)
            .attr("from", &self.from)
            .attr("created", self.created)
    }

    fn from_node(n: &Node) -> Card {
        let k = nums(a(n, "kira"));
        Card {
            id: a(n, "id").into(),
            inquire_id: a(n, "inquire_id").into(),
            user: an(n, "user"),
            doll: an(n, "doll"),
            kira_type: an(n, "kira_type"),
            kira: std::array::from_fn(|i| k.get(i).copied().unwrap_or(0) as u32),
            equip: pairs(a(n, "equip")),
            accessory: parse_accessories(a(n, "accessory")),
            decoseal_id: an(n, "decoseal_id"),
            from: a(n, "from").into(),
            created: an(n, "created"),
        }
    }
}

fn load() -> Db {
    let Some(root) = std::fs::read(path()).ok().and_then(|b| Node::from_binary(&b)) else { return Db::default() };
    Db {
        next_user: an(&root, "next_user"),
        next_doll: an(&root, "next_doll"),
        users: root.children.iter().filter(|c| c.name == "user").map(User::from_node).collect(),
        dolls: root.children.iter().filter(|c| c.name == "doll").map(Doll::from_node).collect(),
        cards: root.children.iter().filter(|c| c.name == "card").map(Card::from_node).collect(),
    }
}

fn save(db: &Db) {
    let root = Node::new("ncg")
        .attr("next_user", db.next_user)
        .attr("next_doll", db.next_doll)
        .children(db.users.iter().map(User::to_node))
        .children(db.dolls.iter().map(Doll::to_node))
        .children(db.cards.iter().map(Card::to_node));
    let _ = std::fs::create_dir_all(DIR);
    if let Err(e) = std::fs::write(path(), root.to_binary()) {
        crate::log!("easrv: NCG: {e}");
    }
}

// ── the closet ──────────────────────────────────────────────────────────────────────────────

fn is_accessory(kind: u32, id: u32) -> bool {
    kind == 0 && ACCESSORY_IDS.iter().any(|&(lo, hi)| (lo..=hi).contains(&id))
}

fn add_count(bag: &mut BTreeMap<u32, [i64; 3]>, id: u32, grade: u32, n: i64) {
    if id == 0 || grade > 2 {
        return;
    }
    let g = bag.entry(id).or_insert([0; 3]);
    g[grade as usize] = (g[grade as usize] + n).max(0);
    if g.iter().all(|&c| c <= 0) {
        bag.remove(&id);
    }
}

fn make_accessory(u: &mut User, id: u32, grade: u32) -> Accessory {
    let gr = grade.min(2);
    let offset = ACCESSORY_OFFSET[gr as usize].map(|(lo, hi)| lo + rand(hi - lo + 1));
    let acc = Accessory { aseq: u.next_aseq.max(1), id, gr, offset };
    u.next_aseq = acc.aseq + 1;
    u.accessory.push(acc.clone());
    acc
}

/// item_type 0 an equip (an accessory: made, returned), 1 a material, 2 a deco seal.
fn give_item(u: &mut User, kind: u32, id: u32, grade: u32) -> Option<Accessory> {
    if is_accessory(kind, id) {
        return Some(make_accessory(u, id, grade));
    }
    match kind {
        0 => add_count(&mut u.equip, id, grade, 1),
        1 => add_count(&mut u.material, id, grade, 1),
        2 if id != 0 => *u.decoseal.entry(id).or_insert(0) += 1,
        _ => {}
    }
    None
}

fn take_item(db: &mut Db, user: usize, aseq: u32, kind: u32, id: u32, grade: u32, n: i64) {
    let u = &mut db.users[user];
    if aseq != 0 {
        u.accessory.retain(|a| a.aseq != aseq);
        // (the game takes it off the doll wearing it too)
        let seq = u.seq;
        for d in db.dolls.iter_mut().filter(|d| d.user == seq) {
            for s in d.accessory.iter_mut().filter(|s| **s == aseq) {
                *s = 0;
            }
        }
    } else if kind == 0 {
        add_count(&mut u.equip, id, grade, -n);
    } else if kind == 1 {
        add_count(&mut u.material, id, grade, -n);
    }
}

/// A string node of Shift-JIS bytes.
fn sjis(name: &str, bytes: &[u8]) -> Node {
    Node { kind: 11, raw: bytes.to_vec(), ..Node::new(name) }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
}

fn u8n(name: &str, v: u32) -> Node {
    Node::value(name, Value::U8(v as u8))
}

fn u32n(name: &str, v: u32) -> Node {
    Node::value(name, Value::U32(v))
}

fn booln(name: &str, v: bool) -> Node {
    Node::value(name, Value::Bool(v))
}

fn time(name: &str, v: u32) -> Node {
    Node { kind: 13, raw: v.to_be_bytes().to_vec(), ..Node::new(name) }
}

fn bool_array(name: &str, v: &[bool]) -> Node {
    Node { kind: 52, array: true, raw: v.iter().map(|&b| b as u8).collect(), ..Node::new(name) }
}

fn accessory_node(name: &str, acc: &Accessory) -> Node {
    Node::new(name).children([
        u32n("accessory_seq", acc.aseq),
        u32n("equip_id", acc.id),
        u8n("equip_grade", acc.gr),
        u8n("param_offset", acc.offset[0]),
        u8n("skill_offset_1", acc.offset[1]),
        u8n("skill_offset_2", acc.offset[2]),
        u8n("skill_offset_3", acc.offset[3]),
    ])
}

/// getCardInfo's compact closet list: an `i` per id, `gr` the count of each grade (-1 none).
fn grade_list(bag: &BTreeMap<u32, [i64; 3]>) -> Vec<Node> {
    bag.iter()
        .map(|(&id, g)| Node::new("i").child(u32n("id", id)).child(Node::array("gr", "s16", &g.map(|c| if c > 0 { c } else { -1 }))))
        .collect()
}

// ── players ─────────────────────────────────────────────────────────────────────────────────

/// A fresh card or key number, unused.
fn new_id(db: &Db) -> String {
    loop {
        let id: String = (0..8).map(|_| ID_CHARS[rand(32) as usize] as char).collect();
        if id != "00000000" && !db.cards.iter().any(|c| c.id == id) && !db.users.iter().any(|u| u.keycard_id == id) {
            return id;
        }
    }
}

fn new_user(db: &mut Db, name: &[u8]) -> usize {
    db.next_user += 1;
    db.users.push(User {
        seq: db.next_user,
        name: name.into(),
        // the first play's powder message, with the first stamp card the 2 kira cards
        powder: 1,
        ticket_rc_first: true,
        next_aseq: 1,
        user_flags: vec![0; 4],
        // (0: the missions never start)
        mission_no: 1,
        ..Default::default()
    });
    db.users.len() - 1
}

/// As the game does: level 1, the doll's starting outfit (grade 0), also in the closet.
fn new_doll(db: &mut Db, user: usize, doll_id: u32, name: &[u8]) -> usize {
    let init = doll_outfit(doll_id);
    db.next_doll += 1;
    let u = &mut db.users[user];
    for id in init {
        add_count(&mut u.equip, id, 0, 1);
    }
    db.dolls.push(Doll {
        seq: db.next_doll,
        user: u.seq,
        doll_id,
        name: name.into(),
        // its growth type and five stat offsets in base 6 (23328 and up: no growth)
        seed: rand(23328),
        level: 1,
        equip: init.iter().map(|&id| (id, 0)).collect(),
        ..Default::default()
    });
    db.dolls.len() - 1
}

/// "New doll" on the entry menu: once a doll reached level 5.
fn update_release(db: &mut Db, user: usize) {
    let seq = db.users[user].seq;
    if db.dolls.iter().any(|d| d.user == seq && d.level >= 5) {
        db.users[user].release_state = 1;
    }
}

/// 1 played again within a day, 2 back after two weeks.
fn greeting(last: u32) -> u32 {
    if last == 0 {
        return 0;
    }
    let days = now().saturating_sub(last) as f64 / 86400.0;
    if days < 1.0 {
        1
    } else if days >= 14.0 {
        2
    } else {
        0
    }
}

fn phase() -> u8 {
    let pack = std::env::var("WAL_NCG_RIVAL_PACK").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|p| (1..=5).contains(p));
    match pack {
        Some(p) => RIVAL_PHASES[p - 1],
        None => RIVAL_PHASES[rand(5) as usize],
    }
}

// ── the requests ────────────────────────────────────────────────────────────────────────────

struct Req<'a>(Option<&'a Node>);

impl Req<'_> {
    fn num(&self, path: &str) -> u32 {
        self.0.and_then(|g| g.path(path)).map(|n| n.int().max(0) as u32).unwrap_or(0)
    }

    fn has(&self, path: &str) -> bool {
        self.0.and_then(|g| g.path(path)).is_some()
    }

    fn str(&self, path: &str) -> String {
        self.0.and_then(|g| g.path(path)).map(|n| n.text()).unwrap_or_default()
    }

    /// A string's bytes (Shift-JIS).
    fn bytes(&self, path: &str) -> Vec<u8> {
        self.0.and_then(|g| g.path(path)).map(|n| n.raw.clone()).unwrap_or_default()
    }

    fn all(&self, name: &str) -> Vec<&Node> {
        self.0.map(|g| g.children.iter().filter(|c| c.name == name).collect()).unwrap_or_default()
    }
}

fn child_num(n: &Node, name: &str) -> u32 {
    n.find(name).map(|c| c.int().max(0) as u32).unwrap_or(0)
}

/// The answer to `game.<method>`, or None (not this module).
pub fn handle(module: &str, method: &str, req: Option<&Node>) -> Option<Node> {
    if module != "game" {
        return None;
    }
    let r = Req(req.and_then(|r| r.find("game")));
    let ok = || Node::new("game").attr("status", 0);
    let deny = || Node::new("game").attr("status", 1);
    let mut guard = DB.lock().unwrap();
    let db = guard.get_or_insert_with(load);
    let user = |db: &Db, seq: u32| db.users.iter().position(|u| u.seq == seq && seq != 0);
    let doll = |db: &Db, seq: u32| db.dolls.iter().position(|d| d.seq == seq && seq != 0);
    let answer = match method {
        "getVersion" => ok().children([
            u32n("expire", 600),
            u8n("episode", EPISODE as u32),
            u8n("phase", phase() as u32),
            u8n("marker", 8),
            Node::new("campaign").children([
                booln("trial_play", false),
                booln("trial_shop", true),
                booln("starkira_free", false),
                booln("stamp_double", false),
                bool_array("limited_enemy", &[false; 8]),
            ]),
            Node::new("question").child(u8n("id", 0)).child(Node::new("reward").children([u8n("type", 0), u32n("id", 0), u8n("grade", 0)])),
        ]),
        "addUser" => {
            let u = new_user(db, &r.bytes("user_name"));
            let d = new_doll(db, u, r.num("doll_id"), &r.bytes("doll_name"));
            let (u, d) = (&db.users[u], &db.dolls[d]);
            let answer = ok().children([
                u32n("user_seq", u.seq),
                u32n("doll_seq", d.seq),
                u32n("doll_seed", d.seed),
                u32n("powder_num", u.powder),
                u32n("stamp_num", u.stamp),
                u8n("mission_no", u.mission_no),
                u8n("question_id", u.question_id),
                booln("ticket_rc_first", u.ticket_rc_first),
            ]);
            save(db);
            answer
        }
        "addDoll" => match user(db, r.num("user_seq")) {
            Some(u) => {
                let d = new_doll(db, u, r.num("doll_id"), &r.bytes("doll_name"));
                let answer = ok().child(u32n("doll_seq", db.dolls[d].seq)).child(u32n("doll_seed", db.dolls[d].seed));
                save(db);
                answer
            }
            None => deny(),
        },
        "getCardInfo" => {
            let id = r.str("otocard_id");
            if let Some(doll_id) = fresh_doll(&id)
                && !db.cards.iter().any(|c| c.id == id && c.created != 0)
            {
                new_player(db, &id, doll_id);
            }
            get_card_info(db, &id).unwrap_or_else(deny)
        }
        "checkKeyUser" => {
            let key = r.str("keycard_id");
            match user(db, r.num("user_seq")).map(|u| &db.users[u]) {
                Some(u) if !u.keycard_id.is_empty() && u.keycard_id == key => {
                    ok().child(Node::str("keycard_id", &u.keycard_id)).child(Node::str("key_inquire_id", &u.key_inquire_id))
                }
                // (the game: "not the key", scan again)
                _ => Node::new("game").attr("status", 10),
            }
        }
        "bindKeyUser" => match user(db, r.num("user_seq")) {
            Some(u) => {
                let (key, inquire) = (new_id(db), new_id(db));
                let first = r.num("is_first") != 0;
                let user = &mut db.users[u];
                user.keycard_id = key;
                user.key_inquire_id = inquire;
                // (the first key comes with the tailor tutorial's ribbon)
                let bonus = if first { make_accessory(user, FIRST_KEY_ACCESSORY, 0) } else { Accessory::default() };
                let answer = ok()
                    .child(Node::str("keycard_id", &user.keycard_id))
                    .child(Node::str("key_inquire_id", &user.key_inquire_id))
                    .child(accessory_node("accessory", &bonus));
                save(db);
                answer
            }
            None => deny(),
        },
        "setCardInfo" => set_card_info(db, &r).unwrap_or_else(deny),
        "setRivalCard" => {
            let card = db.cards.iter().find(|c| c.id == r.str("otocard_id")).map(|c| c.user);
            if let Some(u) = card.and_then(|seq| user(db, seq))
                && db.users[u].ticket_rc_first
            {
                db.users[u].ticket_rc_first = false;
                save(db);
            }
            ok()
        }
        "report" => {
            if let Some(u) = user(db, r.num("user_seq")) {
                let user = &mut db.users[u];
                if r.has("battle") {
                    let (team, level, episode) = (r.num("battle/enemy_team_id"), r.num("battle/enemy_team_level"), r.num("battle/episode"));
                    // battle_result 0 a win
                    let won = r.has("battle/battle_result") && r.num("battle/battle_result") == 0;
                    if team != 0 && won && user.enemy.len() < 200 && !user.enemy.contains(&(team, level)) {
                        user.enemy.push((team, level));
                    }
                    if team != 0 {
                        user.last_enemy.retain(|e| e.0 != episode);
                        user.last_enemy.insert(0, (episode, team, level));
                        user.last_enemy.truncate(6);
                    }
                }
                if let Some(f) = r.0.and_then(|g| g.find("user_flags")) {
                    user.user_flags = f.ints();
                }
                if r.has("user_marker") {
                    user.user_marker = r.num("user_marker");
                }
                if r.has("setting/sort_type") {
                    user.sort_type = r.num("setting/sort_type");
                }
                if r.has("setting/disp_skill") {
                    user.disp_skill = r.num("setting/disp_skill");
                }
                user.last_time = now();
                let seq = user.seq;
                if let Some(d) = doll(db, r.num("doll_seq")).filter(|&d| db.dolls[d].user == seq)
                    && r.has("doll_level")
                {
                    db.dolls[d].level = r.num("doll_level").clamp(1, 31);
                }
                update_release(db, u);
                save(db);
            }
            ok()
        }
        "addExp" => match user(db, r.num("user_seq")) {
            Some(u) => {
                let user = &mut db.users[u];
                user.balance = (user.balance + r.num("gold/add_amount")).min(MAX_BALANCE);
                let team = r.num("friendly/enemy_team_id");
                if team != 0 {
                    *user.friendly.entry(team).or_insert(0) += r.num("friendly/add_point");
                }
                let answer = ok()
                    .child(u32n("balance", user.balance))
                    .child(u32n("friend_point", if team != 0 { user.friendly[&team] } else { 0 }));
                save(db);
                answer
            }
            None => deny(),
        },
        "addStamp" => match user(db, r.num("user_seq")) {
            Some(u) => {
                let user = &mut db.users[u];
                // a stamp a play, the gifts' too
                let after = user.stamp + 1 + user.stamp_bonus;
                user.stamp_bonus = 0;
                let full = after / 10;
                user.stamp = after % 10;
                user.powder += full;
                user.stamp_conv += full;
                let answer = ok().children([
                    u32n("powder_num", user.powder),
                    u32n("stamp_num", user.stamp),
                    u32n("stamp_conv_rate", 10),
                    u32n("stamp_after_num", after),
                ]);
                save(db);
                answer
            }
            None => deny(),
        },
        "reportMission" => {
            let n = r.num("mission_no");
            if let Some(u) = user(db, r.num("user_seq")) {
                let user = &mut db.users[u];
                if (1..=LAST_MISSION).contains(&n) && user.mission_no == n {
                    user.mission_no = n + 1;
                    if n == LAST_MISSION && !user.cardbg.contains(&LETTER_WALLPAPER) && user.cardbg.len() < 4 {
                        user.cardbg.push(LETTER_WALLPAPER);
                    }
                    save(db);
                }
            }
            ok()
        }
        "reportQuestion" => {
            if let Some(u) = user(db, r.num("user_seq")) {
                db.users[u].question_id = 0;
                save(db);
            }
            ok()
        }
        "addItem" => match user(db, r.num("user_seq")) {
            Some(u) => {
                let user = &mut db.users[u];
                // (accessory[i] for item[i], zero for the others)
                let made: Vec<Accessory> = r
                    .all("item")
                    .iter()
                    .map(|i| give_item(user, child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade")).unwrap_or_default())
                    .collect();
                let gift = r.str("gift_code");
                // gift_type 4: the offline card's present, a stamp too
                if r.num("gift_type") == 4 && !gift.is_empty() && !user.gifts_used.contains(&gift) {
                    user.gifts_used.push(gift);
                    user.stamp_bonus += 1;
                }
                let answer = ok().children(made.iter().map(|m| accessory_node("accessory", m)));
                save(db);
                answer
            }
            None => deny(),
        },
        "delItem" => match user(db, r.num("user_seq")) {
            Some(u) => {
                // drop: this play's drops kept; item: what the player threw away
                for i in r.all("drop") {
                    give_item(&mut db.users[u], child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade"));
                }
                for i in r.all("item") {
                    take_item(db, u, child_num(i, "accessory_seq"), child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade"), 1);
                }
                save(db);
                ok()
            }
            None => deny(),
        },
        "sellItem" => match user(db, r.num("user_seq")) {
            Some(u) => {
                let items = r.all("item");
                let sold_temp: Vec<u32> = items.iter().map(|i| child_num(i, "accessory_seq")).filter(|&s| s >= TEMP_ASEQ).collect();
                let mut made = Vec::new();
                for (n, i) in r.all("drop").iter().enumerate() {
                    let (kind, id, grade) = (child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade"));
                    // (a drop sold at once: TEMP_ASEQ + its index)
                    if is_accessory(kind, id) && sold_temp.contains(&(TEMP_ASEQ + n as u32)) {
                        continue;
                    }
                    if let Some(acc) = give_item(&mut db.users[u], kind, id, grade) {
                        made.push(acc);
                    }
                }
                for i in &items {
                    let aseq = child_num(i, "accessory_seq");
                    if aseq >= TEMP_ASEQ {
                        continue;
                    }
                    let n = if i.find("item_num").is_some() { child_num(i, "item_num") as i64 } else { 1 };
                    take_item(db, u, aseq, child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade"), n);
                }
                // (the game counts the balance after selling)
                let user = &mut db.users[u];
                if r.has("balance") {
                    user.balance = r.num("balance").min(MAX_BALANCE);
                }
                let answer = ok().child(u32n("balance", user.balance)).children(made.iter().map(|m| accessory_node("accessory", m)));
                save(db);
                answer
            }
            None => deny(),
        },
        "composition" => match user(db, r.num("user_seq")) {
            Some(u) => {
                for k in ["item_in_1", "item_in_2"] {
                    if let Some(i) = r.0.and_then(|g| g.find(k)) {
                        take_item(db, u, child_num(i, "accessory_seq"), child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade"), 1);
                    }
                }
                let made = r
                    .0
                    .and_then(|g| g.find("item_result"))
                    .and_then(|i| give_item(&mut db.users[u], child_num(i, "item_type"), child_num(i, "item_id"), child_num(i, "item_grade")))
                    .unwrap_or_default();
                save(db);
                ok().child(accessory_node("accessory", &made))
            }
            None => deny(),
        },
        "setMakeup" => match (user(db, r.num("user_seq")), doll(db, r.num("doll_seq"))) {
            (Some(u), Some(d)) => {
                db.dolls[d].makeup = [r.num("makeup/hair_color"), r.num("makeup/eye_color")];
                let user = &mut db.users[u];
                if r.has("balance") {
                    user.balance = r.num("balance").min(MAX_BALANCE);
                }
                if r.num("ticket_type") == 1 {
                    user.ticket_half_price = false;
                }
                let answer = ok().child(u32n("balance", user.balance));
                save(db);
                answer
            }
            _ => deny(),
        },
        "receiveGift" => {
            let u = user(db, r.num("user_seq")).map(|u| &db.users[u]);
            let (kind, code) = (r.num("info/gift_type"), r.str("info/gift_code"));
            // only the offline card's (type 4); the campaigns' expired (5)
            let status = if kind != 4 {
                5
            } else if u.is_some_and(|u| u.gifts_used.contains(&code)) {
                2
            } else {
                1
            };
            ok().child(u32n("powder_num", u.map(|u| u.powder).unwrap_or(0)))
                .child(Node::new("status").child(u8n("gift_type", kind)).child(u8n("gift_status", status)))
        }
        "receiveItem" => ok().child(u8n("gift_type", 7)).child(u8n("gift_status", 5)),
        // cancel, copyKeyCard, checkRivalCard, reportTrial, the others: done
        _ => ok(),
    };
    Some(answer)
}

/// A fresh card's player and doll names (Shift-JIS: "わたし", dolldata.csv's names): the game
/// draws a name with the picture of its length (`afp_name_<n>`), none for an empty one (a crash).
const PLAYER_NAME: &[u8] = b"\x82\xed\x82\xbd\x82\xb5";
const DOLL_NAMES: [&[u8]; 6] = [
    b"\x83\x54\x83\x6a\x81\x5b",
    b"\x83\x8d\x81\x5b\x83\x59",
    b"\x82\xa0\x82\xa2",
    b"\x83\x8a\x83\x8a\x83\x4a",
    b"\x83\x5a\x83\x43\x83\x69",
    b"\x83\x52\x83\x52",
];

/// The loader's fresh doll cards (the payload's card binder): number `WAL0D0nn`, doll nn.
pub const FRESH_PREFIX: &str = "WAL0D0";

fn fresh_doll(id: &str) -> Option<u32> {
    id.strip_prefix(FRESH_PREFIX)?.parse().ok().filter(|d| (1..=6).contains(d))
}

/// A fresh doll card scanned: a new player and doll (as the shop's cards bring), the card theirs
/// for this play (`created` 0: the next scan of it makes another player).
fn new_player(db: &mut Db, id: &str, doll_id: u32) {
    let u = new_user(db, PLAYER_NAME);
    let d = new_doll(db, u, doll_id, DOLL_NAMES[doll_id as usize - 1]);
    let (user, doll) = (db.users[u].seq, db.dolls[d].seq);
    let equip = db.dolls[d].equip.clone();
    db.cards.retain(|c| c.id != id);
    db.cards.push(Card { id: id.into(), user, doll, equip, ..Default::default() });
    crate::log!("easrv: NCG fresh doll card {id}: player {user}, doll {doll_id}");
    save(db);
}

fn get_card_info(db: &Db, otocard_id: &str) -> Option<Node> {
    let card = db.cards.iter().find(|c| c.id == otocard_id && !otocard_id.is_empty())?;
    let u = db.users.iter().find(|u| u.seq == card.user)?;
    let d = db.dolls.iter().find(|d| d.seq == card.doll)?;
    // the closet's equips count the accessories too
    let mut equip = u.equip.clone();
    for acc in &u.accessory {
        add_count(&mut equip, acc.id, acc.gr, 1);
    }
    let worn = card.equip.iter().copied().chain(card.accessory.iter().map(|acc| (acc.id, acc.gr)));
    Some(
        Node::new("game")
            .attr("status", 0)
            .children([
                u32n("user_seq", u.seq),
                sjis("user_name", &u.name),
                u32n("doll_seq", d.seq),
                u32n("doll_id", d.doll_id),
                sjis("doll_name", &d.name),
                u32n("doll_level", d.level),
                u32n("doll_seed", d.seed),
                booln("locked", !u.keycard_id.is_empty()),
                u32n("luck_offset", d.luck_offset),
            ])
            .children(worn.map(|(id, gr)| Node::new("equip").child(u32n("equip_id", id)).child(u8n("equip_grade", gr))))
            .children(card.accessory.iter().map(|acc| accessory_node("accessory", acc)))
            .child(
                Node::new("score")
                    .children([
                        u32n("release_state", u.release_state),
                        u32n("stamp_conv_num", u.stamp_conv),
                        Node::array("user_flags", "u8", &u.user_flags),
                        time("last_time", u.last_time),
                        time("curr_time", now()),
                        u8n("greeting_level", greeting(u.last_time)),
                        u8n("user_marker", u.user_marker),
                        u8n("mission_no", u.mission_no),
                        Node::new("setting").child(u8n("sort_type", u.sort_type)).child(u8n("disp_skill", u.disp_skill)),
                        u8n("question_id", u.question_id),
                    ])
                    .children(u.enemy.iter().map(|&(t, l)| Node::new("enemy").child(u32n("enemy_team_id", t)).child(u32n("enemy_team_level", l))))
                    .children(u.last_enemy.iter().map(|&(e, t, l)| {
                        Node::new("last_enemy").child(u8n("episode", e)).child(u32n("enemy_team_id", t)).child(u32n("enemy_team_level", l))
                    }))
                    .child(Node::new("enemy_detail").children(
                        u.friendly.iter().map(|(&t, &p)| Node::new("i").child(Node::value("id", Value::U16(t as u16))).child(u32n("pt", p))),
                    )),
            )
            .child(Node::new("offset").children([
                u8n("kira_hp", card.kira[0]),
                u8n("kira_atk", card.kira[1]),
                u8n("kira_mat", card.kira[2]),
                u8n("kira_spd", card.kira[3]),
            ]))
            .child(booln("active_key", !u.keycard_id.is_empty()))
            .child(Node::new("version").child(u8n("episode", EPISODE as u32)).child(u8n("phase", phase() as u32)))
            .child(Node::new("makeup").child(u8n("hair_color", d.makeup[0])).child(u8n("eye_color", d.makeup[1])))
            .child(
                Node::new("closet")
                    .children([
                        u32n("powder_num", u.powder),
                        u32n("stamp_num", u.stamp),
                        Node::new("wallet").children([
                            u32n("balance", u.balance),
                            booln("ticket_half_price", u.ticket_half_price),
                            booln("ticket_rc_first", u.ticket_rc_first),
                        ]),
                        Node::new("equip").children(grade_list(&equip)),
                        Node::new("material").children(grade_list(&u.material)),
                    ])
                    .children(
                        u.decoseal.iter().take(1).map(|(&id, &n)| Node::new("decoseal").child(u32n("decoseal_id", id)).child(u32n("decoseal_num", n))),
                    )
                    .child(Node::new("accessory").children(u.accessory.iter().map(|acc| {
                        Node::new("i").children([
                            u32n("aseq", acc.aseq),
                            u32n("id", acc.id),
                            u8n("gr", acc.gr),
                            Node::array("offset", "u8", &acc.offset.map(|o| o as i64)),
                        ])
                    })))
                    .children(u.cardbg.iter().take(4).map(|&id| Node::new("cardbg").child(u8n("id", id)))),
            ),
    )
}

fn set_card_info(db: &mut Db, r: &Req) -> Option<Node> {
    let d = db.dolls.iter().position(|d| d.seq == r.num("doll_seq") && d.seq != 0)?;
    let u = db.users.iter().position(|u| u.seq == db.dolls[d].user)?;
    let doll = &mut db.dolls[d];
    if r.has("doll_level") {
        doll.level = r.num("doll_level").clamp(1, 31);
    }
    if r.has("doll_name") {
        doll.name = r.bytes("doll_name");
    }
    doll.equip = r.all("equip").iter().take(4).map(|e| (child_num(e, "equip_id"), child_num(e, "equip_grade"))).collect();
    let worn: Vec<u32> = r.0.and_then(|g| g.find("accessory_seq")).map(|n| n.ints().into_iter().map(|v| v.max(0) as u32).collect()).unwrap_or_default();
    doll.accessory = [worn.first().copied().unwrap_or(0), worn.get(1).copied().unwrap_or(0)];
    // kira_type 0 normal, 1 star, 2 gold: +1 to 1-3 random stats
    let kira_type = r.num("kira_type");
    let mut kira = [0u32; 4];
    if kira_type != 0 {
        let mut order = [0usize, 1, 2, 3];
        for i in (1..4).rev() {
            order.swap(i, rand(i as u32 + 1) as usize);
        }
        for &k in order.iter().take(1 + rand(3) as usize) {
            kira[k] = 1;
        }
    }
    let accessory_seqs = doll.accessory;
    let (doll_seq, equip) = (doll.seq, doll.equip.clone());
    let user = &mut db.users[u];
    if kira_type == 1 {
        user.powder = user.powder.saturating_sub(1);
    }
    let decoseal_id = r.num("decoseal_id");
    if let Some(n) = user.decoseal.get_mut(&decoseal_id).filter(|n| **n > 0) {
        *n -= 1;
    }
    update_release(db, u);
    // the accessories worn, as they are now (one sold since: the scanned card's)
    let from = r.str("otocard_id");
    let accessory: Vec<Accessory> = accessory_seqs
        .iter()
        .map(|&s| {
            let found = (s != 0).then(|| {
                db.users[u]
                    .accessory
                    .iter()
                    .find(|acc| acc.aseq == s)
                    .or_else(|| db.cards.iter().find(|c| c.id == from).and_then(|c| c.accessory.iter().find(|acc| acc.aseq == s)))
                    .cloned()
            });
            found.flatten().unwrap_or_default()
        })
        .collect();
    let card = Card {
        id: new_id(db),
        inquire_id: new_id(db),
        user: db.users[u].seq,
        doll: doll_seq,
        kira_type,
        kira,
        equip,
        accessory,
        decoseal_id,
        from,
        created: now(),
    };
    crate::log!("easrv: NCG card printed: {} (kira {kira:?})", card.id);
    let answer = Node::new("game").attr("status", 0).child(Node::str("otocard_id", &card.id)).child(Node::str("inquire_id", &card.inquire_id)).child(
        Node::new("offset").children([u8n("kira_hp", kira[0]), u8n("kira_atk", kira[1]), u8n("kira_mat", kira[2]), u8n("kira_spd", kira[3])]),
    );
    db.cards.push(card);
    save(db);
    Some(answer)
}
