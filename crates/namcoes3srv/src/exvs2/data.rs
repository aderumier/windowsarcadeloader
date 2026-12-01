//! The game data (`LoadGameData`): every mobile suit and navigator released, the ranks
//! (echelons) and their matching tables, the versus rules, the Triad CPU courses. The values are
//! EXVS2-POC's (`Command/LoadGameData`, the echelon settings of its database migrations).

use super::set;
use crate::graphene::{Obj, V, uint};

/// The echelons: id, online match rank S / T / E, mobile suit adjustment, down / up default
/// experience, win / lose correction rates, experience width, downgrade threshold.
pub(crate) const ECHELONS: &[[i32; 11]] = &[
    [0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0],
    [1, 0, 0, 0, 1, 0, 0, 0, 0, 99, 0],
    [2, 0, 0, 0, 1, 0, 0, 0, 0, 100, 0],
    [3, 1, 1, 1, 1, 0, 0, 0, 0, 150, 0],
    [4, 1, 1, 1, 1, 0, 0, 0, 0, 300, 0],
    [5, 2, 1, 2, 1, 0, 0, 0, 0, 300, 0],
    [6, 2, 2, 2, 1, 0, 0, 0, 0, 500, 0],
    [7, 2, 2, 2, 1, 0, 0, 0, 0, 750, 0],
    [8, 3, 2, 2, 1, 250, 0, 80, 90, 500, 0],
    [9, 3, 3, 3, 1, 250, 0, 80, 90, 500, -600],
    [10, 4, 3, 4, 1, 250, 0, 80, 90, 500, -400],
    [11, 4, 3, 4, 1, 250, 0, 80, 90, 500, -400],
    [12, 4, 3, 5, 1, 250, 0, 80, 90, 500, -400],
    [13, 5, 3, 5, 1, 500, 0, 80, 90, 800, -550],
    [14, 6, 4, 6, 1, 700, 0, 80, 90, 1000, -400],
    [15, 7, 4, 6, 1, 700, 0, 80, 90, 1000, -400],
    [16, 7, 4, 6, 1, 700, 0, 80, 90, 1000, -400],
    [17, 7, 4, 6, 1, 700, 0, 80, 90, 1000, -400],
    [18, 7, 4, 6, 1, 1200, 0, 80, 90, 1500, -500],
    [19, 8, 5, 7, 0, 1200, 0, 80, 90, 1500, -400],
    [20, 9, 5, 7, 0, 1200, 0, 80, 90, 1500, -400],
    [21, 9, 5, 7, 0, 1200, 0, 80, 90, 1500, -400],
    [22, 9, 5, 7, 0, 1200, 0, 80, 90, 1500, -400],
    [23, 10, 5, 7, 0, 1500, 0, 80, 90, 2000, -500],
    [24, 11, 6, 7, 0, 1000, 0, 90, 95, 2000, -600],
    [25, 12, 6, 7, 0, 1000, 0, 90, 95, 2500, -400],
    [26, 12, 6, 7, 0, 1000, 0, 90, 95, 2500, -400],
    [27, 12, 6, 7, 0, 1000, 0, 90, 95, 2500, -400],
    [28, 12, 6, 7, 0, 4000, 0, 90, 95, 5000, -500],
    [29, 13, 7, 7, 0, 4000, 0, 90, 95, 5500, -500],
    [30, 13, 7, 7, 0, 4000, 0, 90, 95, 5500, -500],
    [31, 13, 7, 7, 0, 4000, 0, 90, 95, 5500, -500],
    [32, 13, 7, 7, 0, 4000, 0, 90, 95, 5500, -500],
    [33, 13, 7, 7, 0, 6000, 0, 90, 95, 7500, -550],
    [34, 13, 7, 7, 0, 7000, 0, 90, 95, 8500, -500],
    [35, 13, 7, 7, 0, 7000, 0, 90, 95, 8500, -500],
    [36, 13, 7, 7, 0, 7000, 0, 90, 95, 8500, -500],
    [37, 13, 7, 7, 0, 7000, 0, 90, 95, 8500, -500],
    [38, 13, 7, 7, 0, 10000, 0, 90, 95, 11500, -550],
    [39, 13, 7, 7, 0, 8000, 0, 100, 100, 11000, -500],
    [40, 13, 7, 7, 0, 8000, 0, 100, 100, 11000, -500],
    [41, 13, 7, 7, 0, 8000, 0, 100, 100, 11000, -500],
    [42, 13, 7, 7, 0, 8000, 0, 100, 100, 11000, -500],
    [43, 13, 7, 7, 0, 16000, 0, 100, 100, 19000, -550],
    [44, 13, 7, 7, 0, 13000, 0, 100, 100, 16000, -450],
    [45, 13, 7, 7, 0, 13000, 0, 100, 100, 16000, -450],
    [46, 13, 7, 7, 0, 13000, 0, 100, 100, 16000, -450],
    [47, 13, 7, 7, 0, 13000, 0, 100, 100, 16000, -450],
    [48, 13, 7, 7, 0, 18000, 0, 100, 100, 21000, -550],
    [49, 13, 7, 7, 0, 18000, 0, 100, 100, 21000, -400],
    [50, 13, 7, 7, 0, 18000, 0, 100, 100, 21000, -400],
    [51, 13, 7, 7, 0, 18000, 0, 100, 100, 21000, -400],
    [52, 13, 7, 7, 0, 18000, 0, 100, 100, 21000, -400],
    [53, 13, 7, 7, 0, 26000, 0, 100, 100, 29000, -500],
    [54, 13, 7, 7, 0, 0, 0, 100, 100, 500, -400],
    [55, 13, 7, 7, 0, 0, 0, 100, 100, 0, 0],
];

/// An echelon's settings.
pub(crate) fn echelon(id: u64) -> Option<&'static [i32; 11]> {
    ECHELONS.iter().find(|e| e[0] as u64 == id)
}

/// The solo (shuffle) matching table: online match rank, try, sequence, make a room.
const MATCHING_S: &[[u32; 4]] = &[
    [0, 1, 1, 1],
    [1, 1, 1, 0],
    [1, 2, 3, 1],
    [2, 1, 1, 0],
    [2, 2, 3, 1],
    [3, 1, 1, 0],
    [3, 2, 2, 1],
    [4, 1, 1, 0],
    [4, 2, 3, 1],
    [5, 1, 1, 0],
    [5, 2, 2, 1],
    [9, 1, 1, 0],
    [9, 2, 3, 1],
    [13, 1, 1, 0],
    [13, 2, 2, 1],
];

/// The team matching table: the first try alone, then a room after sequence 3 (ranks 0..3 and
/// 6) or 4 (4, 5, 7).
const MATCHING_T: &[[u32; 4]] = &[
    [0, 1, 1, 0],
    [0, 2, 3, 1],
    [1, 1, 1, 0],
    [1, 2, 3, 1],
    [2, 1, 1, 0],
    [2, 2, 3, 1],
    [3, 1, 1, 0],
    [3, 2, 3, 1],
    [4, 1, 1, 0],
    [4, 2, 4, 1],
    [5, 1, 1, 0],
    [5, 2, 4, 1],
    [6, 1, 1, 0],
    [6, 2, 3, 1],
    [7, 1, 1, 0],
    [7, 2, 4, 1],
];

/// The versus adjustments (solo and team alike): rank, max, min, num.
const VS_ADJUST: &[[i32; 4]] = &[
    [1, 60, 60, 5],
    [2, 59, 55, 3],
    [3, 54, 31, 2],
    [4, 30, 21, 1],
    [5, 20, -3, 0],
    [6, -4, -10, -1],
    [7, -11, -20, -3],
    [8, -21, -59, -5],
    [9, -60, -60, -10],
];

/// The Triad CPU courses open (since 2017-12-31).
const CPU_COURSES: &[(u32, u32)] = &[(1, 13), (16, 28), (31, 41), (46, 54), (100, 103)];
const COURSES_OPENED_AT: u64 = 1514739500;

fn matching(table: &[[u32; 4]]) -> V {
    V::List(
        table
            .iter()
            .map(|r| {
                vec![
                    ("online_match_rank", V::U(r[0] as u64)),
                    ("matching_try_num", V::U(r[1] as u64)),
                    ("seq_num", V::U(r[2] as u64)),
                    ("make_room_flag", V::U(r[3] as u64)),
                ]
            })
            .collect(),
    )
}

fn vs_adjust() -> V {
    V::List(
        VS_ADJUST
            .iter()
            .map(|r| vec![("rank_id", V::U(r[0] as u64)), ("max", V::I(r[1] as i64)), ("min", V::I(r[2] as i64)), ("num", V::I(r[3] as i64))])
            .collect(),
    )
}

pub(crate) fn load_game_data() -> Obj {
    let all_ms: Vec<u64> = (1..=294).collect();
    let echelons = ECHELONS
        .iter()
        .map(|e| {
            vec![
                ("echelon_id", V::U(e[0] as u64)),
                ("online_match_rank_s", V::U(e[1] as u64)),
                ("online_match_rank_t", V::U(e[2] as u64)),
                ("online_match_rank_e", V::U(e[3] as u64)),
                ("ms_adjust_flag", V::U(e[4] as u64)),
                ("down_default_exp", V::I(e[5] as i64)),
                ("up_default_exp", V::I(e[6] as i64)),
                ("win_correction_rate", V::U(e[7] as u64)),
                ("lose_correction_rate", V::U(e[8] as u64)),
            ]
        })
        .collect();
    let courses = CPU_COURSES
        .iter()
        .flat_map(|&(from, to)| from..to)
        .map(|id| vec![("course_id", V::U(id as u64)), ("opened_at", V::U(COURSES_OPENED_AT))])
        .collect();
    let ex_matching = (1..=5u64).map(|i| vec![("matching_try_num", V::U(i)), ("seq_num", V::U(2000 + i)), ("make_room_flag", V::U((i == 5) as u64))]).collect();
    vec![
        ("release_ms_id", V::Ints(all_ms.clone())),
        ("displayable_ms_id", V::Ints(all_ms)),
        ("release_guest_nav_id", V::Ints((0..43).collect())),
        ("echelon_tables", V::List(echelons)),
        ("team_echelon_coefficient", V::U(0)),
        ("echelon_matching_tables_s", matching(MATCHING_S)),
        ("echelon_matching_tables_t", matching(MATCHING_T)),
        ("vs_adjust_s", vs_adjust()),
        ("vs_adjust_t", vs_adjust()),
        (
            "on_vs_info",
            V::M(vec![("rule_time_limit_team", V::U(210)), ("rule_time_limit_shuffle", V::U(210)), ("rule_damage_level_team", V::U(2)), ("rule_damage_level_shuffle", V::U(2))]),
        ),
        // the replays from every echelon (the network's: 9, advanced 19)
        ("replay_under_echelon_id", V::U(0)),
        ("advanced_replay_under_echelon_id", V::U(0)),
        ("release_cpu_course", V::List(courses)),
        ("release_cpu_scene", V::Ints(vec![1, 2, 3, 4, 5])),
        ("weekly_rank_info", V::M(vec![("weekly_rank_no", V::U(0)), ("weekly_rank_course_id", V::U(1))])),
        ("ex_matching_tables", V::List(ex_matching)),
    ]
}

// --- XBoost (4.50) ---

/// XBoost's echelons' down default experience (EXVS2-POC's `EchelonTableCommand`): each class
/// of four echelons its value, the class' last echelon (13, 18, ...: the promotion's) none.
fn down_default_exp_xboost(id: u32) -> i64 {
    match id {
        8..=12 => 250,
        14..=17 => 700,
        19..=22 => 1200,
        24..=27 => 1000,
        29..=32 => 4000,
        34..=37 => 7000,
        39..=42 => 8000,
        44..=47 => 13000,
        48..=52 => 18000,
        53 => 26000,
        _ => 0,
    }
}

/// The offline result points by consecutive wins: id, upper and lower threshold, point.
const OFFLINE_ECHELON: &[[i64; 4]] = &[[1, 9, 0, 0], [2, 15, 10, 5], [3, 55, 16, 10]];

/// The Xross Fes rule of the day (Sunday first): 1 vs 1 cost 3000, 1 vs 1 2500, dual select,
/// score battle, attack score battle, attack boost, 1 vs 1 2000.
const FES_RULES: [u64; 7] = [11, 12, 1, 2, 4, 5, 13];
/// Mobile suits out of the Xross Fes.
const FES_BLOCKLIST: [u64; 5] = [24, 235, 199, 133, 252];

/// Today (UTC): its start (Unix time) and weekday (0 Sunday).
fn today() -> (u64, usize) {
    let day = super::now() / 86400;
    // 1970-01-01 was a Thursday
    (day * 86400, ((day + 4) % 7) as usize)
}

/// XBoost's game data (EXVS2-POC's `Server`): every mobile suit and navigator released, all
/// game rules, the CPU courses (200..206: the Xross Fes' F courses), the day's Xross Fes, the
/// casual and offline points.
pub(crate) fn load_game_data_xboost() -> Obj {
    let now = super::now();
    let all: Vec<u64> = (1..=400).collect();
    let echelons = (0..=55u32).map(|id| vec![("echelon_id", V::U(id as u64)), ("down_default_exp", V::I(down_default_exp_xboost(id))), ("up_default_exp", V::I(0))]).collect();
    let courses = (1..=206u64).map(|id| vec![("course_id", V::U(id)), ("opened_at", V::U(now.saturating_sub(10 * 86400)))]).collect();
    let casual = [[0, 1, 3], [1, 1, 4], [2, 1, 2]]
        .iter()
        .map(|r| vec![("matching_rank", V::U(r[0])), ("matching_try_num", V::U(r[1])), ("seq_num", V::U(r[2])), ("make_room_flag", V::U(1))])
        .collect();
    let casual_ranks = (0..10u64).map(|wins| vec![("win_num", V::U(wins)), ("matching_rank", V::U(match wins { 0 | 1 => 0, 2..=4 => 1, _ => 2 }))]).collect();
    let offline = || V::List(OFFLINE_ECHELON.iter().map(|r| vec![("id", V::U(r[0] as u64)), ("upper_threshold", V::I(r[1])), ("lower_threshold", V::I(r[2])), ("point", V::I(r[3]))]).collect());
    let (day_start, weekday) = today();
    vec![
        ("release_ms_id", V::Ints(all.clone())),
        ("displayable_ms_id", V::Ints(all.clone())),
        // the Triad's partners
        ("release_guest_nav_id", V::Ints(all)),
        ("release_game_rule", V::Ints((0..=14).collect())),
        ("echelon_tables", V::List(echelons)),
        (
            "on_vs_info",
            V::M(vec![
                ("rule_time_limit_rank", V::U(230)),
                ("rule_time_limit_casual", V::U(230)),
                ("rule_time_limit_ex", V::U(230)),
                ("rule_damage_level_team", V::U(2)),
                ("rule_damage_level_shuffle", V::U(2)),
            ]),
        ),
        // the replays from every echelon and rank (the network's: 9 / 19, ranks 9 / 14)
        ("replay_under_echelon_id", V::U(1)),
        ("advanced_replay_under_echelon_id", V::U(1)),
        ("replay_under_rank_id", V::U(1)),
        ("advanced_replay_under_rank_id", V::U(1)),
        ("release_cpu_course", V::List(courses)),
        ("release_cpu_scene", V::Ints(vec![1, 2])),
        // the red-targeted mobile suits
        ("mst_mobile_suit_id", V::Ints(vec![1, 2])),
        ("training_time_limit", V::U(12)),
        ("pcoin_lose_exp_relaxation_rate", V::U(50)),
        ("pcoin_team_gp_increase_rate", V::U(50)),
        ("newcard_campaign_flag", V::U(1)),
        ("casual_matching_tables", V::List(casual)),
        ("casual_match_rank_tables", V::List(casual_ranks)),
        ("casual_base_win_point", V::I(10)),
        ("casual_base_lose_point", V::I(0)),
        ("casual_lose_result_bonus", V::I(5)),
        ("offline_base_win_point", V::I(15)),
        ("offline_base_lose_point", V::I(-15)),
        ("offline_lose_result_bonus", V::I(5)),
        ("offline_win_echelon_num", offline()),
        ("offline_lose_echelon_num", offline()),
        // the wanted (Triad bounty) units' strength
        ("wanted_attack_level", V::U(2)),
        ("wanted_ps_attack_level", V::U(2)),
        ("wanted_ps_defence_level", V::U(1)),
        ("wanted_down_level", V::U(2000)),
        (
            "fes_setting",
            V::M(vec![
                ("rule_type", V::U(FES_RULES[weekday])),
                ("start_date", V::U(day_start)),
                ("end_date", V::U(day_start + 86399)),
                ("burst_xross_flag", V::U(1)),
                ("timer", V::U(420)),
                ("matching_border", V::U(0)),
                ("mobile_suit_blocklist", V::Ints(FES_BLOCKLIST.to_vec())),
            ]),
        ),
        ("load_game_data_ver", V::U(8)),
        (
            "score_battle_point",
            V::M(vec![
                ("score_battle_1500_point", V::U(1500)),
                ("score_battle_2000_point", V::U(2500)),
                ("score_battle_2500_point", V::U(3000)),
                ("score_battle_3000_point", V::U(4500)),
            ]),
        ),
        ("attack_score_setting", V::M(vec![("down_score_times", V::U(1)), ("last_30_count_score_times", V::U(1)), ("no_attack_decrease_score", V::U(10))])),
    ]
}

/// XBoost's rank matches (EXVS2-POC's `LoadRankMatch`): a season open since 10 days for a year,
/// the first rank zone active.
pub(crate) fn load_rank_match() -> Obj {
    let now = super::now();
    vec![
        (
            "rank_match_season",
            V::List(vec![vec![
                ("season_id", V::U(1)),
                ("start_date", V::U(now.saturating_sub(10 * 86400))),
                ("end_date", V::U(now + 365 * 86400)),
                ("off_end_date", V::U(now + 366 * 86400)),
            ]]),
        ),
        ("rank_match_active", V::List(vec![vec![("team_type", V::U(1)), ("rank_zone", V::U(1)), ("matching_rank_zone", V::U(1))]])),
        ("rank_base_win_point", V::I(20)),
        ("rank_base_lose_point", V::I(1)),
        ("rank_lose_result_bonus", V::I(1)),
        ("rank_match_num_days", V::U(360)),
        ("rank_win_point_bonus_1", V::U(1)),
        ("rank_win_point_bonus_2", V::U(1)),
        ("rank_win_point_bonus_3", V::U(1)),
        ("rank_lose_point_bonus_1", V::U(1)),
        ("rank_lose_point_bonus_2", V::U(1)),
        ("rank_lose_point_bonus_3", V::U(1)),
        ("exx_threshold_order", V::U(1)),
        ("exx_threshold_point", V::U(1)),
    ]
}

// --- OverBoost (4.80) ---

/// OverBoost's Xross Fes rule of the day (Sunday first, EXVS2-POC's week): unlimited EX burst,
/// dual select, score battle, attack score battle, attack boost, 1 vs 1 all costs, EX mugen
/// shooting.
const FES_RULES_OVERBOOST: [u64; 7] = [6, 1, 2, 4, 5, 10, 7];

/// The mobile suits out of an OverBoost Xross Fes rule, and its timer.
fn fes_overboost(rule: u64) -> (Vec<u64>, u64) {
    let blocklist: &[u64] = match rule {
        // unlimited EX burst
        6 => &[139, 162, 165],
        // EX mugen shooting
        7 => &[5, 39, 58, 198, 214, 215, 218, 241, 256, 288],
        // 1 vs 1
        10..=14 => &[24, 235, 199, 133, 252],
        // 1 vs 1 unlimited EX burst
        20..=24 => &[24, 235, 199, 133, 252, 139, 162, 165],
        _ => &[],
    };
    let timer = if matches!(rule, 13 | 14 | 23 | 24) { 240 } else { 210 };
    (blocklist.to_vec(), timer)
}

/// Infinite Boost's game data (the IB server fork of EXVS2-POC's): OverBoost's, its new and
/// updated mobile suits, 100 navigators, the route battles' level points and badges, the Xross
/// Fes playable all day.
pub(crate) fn load_game_data_infinite_boost() -> Obj {
    let mut data = load_game_data_overboost();
    set(&mut data, "new_ms_id", V::Ints(vec![330, 331, 332, 333, 334, 335]));
    set(&mut data, "release_guest_nav_id", V::Ints((1..=100).collect()));
    set(
        &mut data,
        "update_ms_id",
        V::Ints(vec![
            19, 250, 142, 64, 112, 164, 108, 259, 90, 146, 265, 252, 191, 327, 318, 140, 269, 325, 288, 290, 294, 224, 97, 242, 5, 330, 279, 170, 165, 41, 156, 37, 127, 308, 293,
            79, 253, 168, 166, 301, 292, 21, 8, 195, 176, 129, 270, 91, 289, 326, 331, 152, 187, 207, 300, 216, 205, 98,
        ]),
    );
    for (name, value) in [
        ("vs_player_level_point", V::U(10)),
        ("cpu_player_level_point", V::U(5)),
        ("class_win_badge_point", V::U(20)),
        ("class_lose_badge_point", V::I(-10)),
        ("class_win_badge_bonus1", V::U(5)),
        ("class_win_badge_bonus2", V::I(10)),
        ("class_lose_badge_bonus", V::U(5)),
        ("root_win_badge_point1", V::U(10)),
        ("root_win_badge_point2", V::U(20)),
        ("root_win_badge_point3", V::U(30)),
        ("root_win_badge_point4", V::U(40)),
        ("root_lose_badge_point", V::I(-5)),
        ("root_difficulty_badge_bonus1", V::U(0)),
        ("root_difficulty_badge_bonus2", V::U(5)),
        ("root_difficulty_badge_bonus3", V::U(10)),
        ("root_pattern_id", V::U(1)),
    ] {
        set(&mut data, name, value);
    }
    if let Some((_, V::M(fes))) = data.iter_mut().find(|(n, _)| *n == "fes_setting") {
        let (start, end) = (uint(fes, "start_date"), uint(fes, "end_date"));
        set(fes, "playable_start_date", V::U(start));
        set(fes, "playable_end_date", V::U(end));
    }
    data
}

/// OverBoost's game data (EXVS2-POC's `Server-Over`): every mobile suit and navigator released
/// (the new and updated ones marked), all game rules and CPU scenes, the CPU courses (200..212:
/// the Xross Fes' F courses, 250..), the player levels, the free matches' tables, the day's
/// Xross Fes, the Triad's wanted unit.
pub(crate) fn load_game_data_overboost() -> Obj {
    let now = super::now();
    let all: Vec<u64> = (1..=400).collect();
    let opened = now.saturating_sub(10 * 86400);
    let courses = (1..=212u64).chain(250..250 + 266).map(|id| vec![("course_id", V::U(id)), ("opened_at", V::U(opened))]).collect();
    let free = [[0, 1, 3], [1, 1, 4], [2, 1, 2]]
        .iter()
        .map(|r| vec![("matching_rank", V::U(r[0])), ("matching_try_num", V::U(r[1])), ("seq_num", V::U(r[2])), ("make_room_flag", V::U(1))])
        .collect();
    let free_ranks = (0..10u64).map(|rank| vec![("win_num", V::U(match rank { 0 | 1 => 0, 2..=4 => 1, _ => 2 })), ("matching_rank", V::U(rank))]).collect();
    let (day_start, weekday) = today();
    let rule = FES_RULES_OVERBOOST[weekday];
    let (blocklist, timer) = fes_overboost(rule);
    vec![
        ("release_ms_id", V::Ints(all.clone())),
        ("new_ms_id", V::Ints(vec![135, 323, 326])),
        ("displayable_ms_id", V::Ints(all)),
        // the Triad's partners
        ("release_guest_nav_id", V::Ints((1..=51).collect())),
        ("release_game_rule", V::Ints((0..=24).collect())),
        (
            "on_vs_info",
            V::M(vec![("rule_time_limit_class", V::U(230)), ("rule_time_limit_free", V::U(210)), ("rule_damage_level_team", V::U(2)), ("rule_damage_level_shuffle", V::U(2))]),
        ),
        (
            "update_ms_id",
            V::Ints(vec![
                3, 7, 13, 37, 54, 58, 62, 80, 92, 105, 107, 108, 113, 114, 116, 121, 131, 144, 151, 157, 169, 180, 181, 183, 191, 192, 194, 195, 199, 209, 222, 287, 288, 291, 305,
                306, 310, 313, 321, 322,
            ]),
        ),
        ("release_cpu_course", V::List(courses)),
        ("release_cpu_scene", V::Ints((1..=7).collect())),
        // the Triad's wanted (red-targeted) mobile suit
        ("mst_mobile_suit_id", V::Ints(vec![72])),
        ("training_time_limit", V::U(12)),
        ("newcard_campaign_flag", V::U(1)),
        ("free_matching_tables", V::List(free)),
        ("free_match_rank_tables", V::List(free_ranks)),
        ("score_display_interval", V::Ints(vec![10, 20, 30, 60, 120, 180, 240])),
        ("base_win_point", V::U(20)),
        ("base_lose_point", V::U(20)),
        ("win_bonus", V::U(20)),
        ("win_result_top_bonus", V::U(20)),
        ("lose_result_top_bonus", V::U(20)),
        ("player_level_exp_2", V::U(360)),
        ("player_level_exp_3", V::I(450)),
        ("player_level_exp_4", V::U(570)),
        ("p_level_bonus_rate", V::F(1.2)),
        ("wanted_attack_level", V::U(2)),
        ("wanted_ps_attack_level", V::U(2)),
        ("wanted_ps_defence_level", V::U(1)),
        ("wanted_down_level", V::U(2000)),
        (
            "fes_setting",
            V::M(vec![
                ("rule_type", V::U(rule)),
                ("start_date", V::U(day_start)),
                ("end_date", V::U(day_start + 86399)),
                ("burst_xross_flag", V::U(1)),
                ("timer", V::U(timer)),
                ("matching_border", V::U(0)),
                ("mobile_suit_blocklist", V::Ints(blocklist)),
            ]),
        ),
        ("load_game_data_ver", V::U(8)),
        (
            "score_battle_point",
            V::M(vec![
                ("score_battle_1500_point", V::U(1500)),
                ("score_battle_2000_point", V::U(2500)),
                ("score_battle_2500_point", V::U(3000)),
                ("score_battle_3000_point", V::U(4500)),
            ]),
        ),
        ("attack_score_setting", V::M(vec![("down_score_times", V::U(1)), ("last_30_count_score_times", V::U(1)), ("no_attack_decrease_score", V::U(10))])),
        ("ob_pass_bonus_gp", V::U(100)),
        ("mobile_suit_blocklist", V::Ints(vec![5, 39, 58, 198, 214, 215, 218, 241, 256, 288])),
    ]
}

/// The class match rates' positions (percent of the players), between the top (0) and the
/// bottom (100).
const RATE_POSITIONS: [u64; 21] = [1, 3, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95];

/// OverBoost's class matches (EXVS2-POC's `LoadClassMatch`): the rate's constants, a schedule
/// open since 10 days for a year, the rates of the four classes (pilot, valiant, ace, over) solo
/// and team: the top at the default rate 1500 (the cabinet's players are not ranked), the
/// others 0; promoted 10 %, relegated 90 % (over: none promoted, 80 % solo / 85 % team
/// relegated). The classes change on Mondays.
pub(crate) fn load_class_match() -> Obj {
    let now = super::now();
    let threshold = |team: u64, class: u64| {
        let mut positions = vec![vec![("percentage", V::U(0)), ("rate", V::U(1500))]];
        positions.extend(RATE_POSITIONS.iter().chain(&[100]).map(|&p| vec![("percentage", V::U(p)), ("rate", V::U(0))]));
        vec![("team_type", V::U(team)), ("class_id", V::U(class)), ("rate_position", V::List(positions))]
    };
    let thresholds = |class: u64| V::List(vec![threshold(0, class), threshold(1, class)]);
    let changes = (1..=4u64)
        .flat_map(|class| {
            [0u64, 1].map(|team| {
                let (promote, relegate) = match (class, team) {
                    (4, 0) => (0, 80),
                    (4, _) => (0, 85),
                    _ => (10, 90),
                };
                vec![("team_type", V::U(team)), ("class_id", V::U(class)), ("promote_percentage", V::U(promote)), ("relagate_percentage", V::U(relegate))]
            })
        })
        .collect();
    // the next Monday (today on Mondays), as `yyyy.M.dd`
    let (day_start, weekday) = today();
    let (y, m, d) = civil(day_start as i64 / 86400 + (8 - weekday as i64) % 7);
    vec![
        ("constant_rate", V::U(10)),
        ("win_score_coefficient", V::U(25000)),
        ("class_base_win_point", V::U(50)),
        ("class_base_lose_point", V::U(10)),
        ("class_win_result_bonus", V::U(1)),
        ("class_lose_result_bonus", V::U(0)),
        ("class_win_bonus", V::U(1)),
        ("rate_thresholds_1", thresholds(1)),
        ("rate_thresholds_2", thresholds(2)),
        ("rate_thresholds_3", thresholds(3)),
        ("rate_thresholds_4", thresholds(4)),
        ("search_ratio_1", V::U(1)),
        ("search_ratio_2", V::U(2)),
        ("search_ratio_3", V::U(3)),
        ("class_matching_time_schedule", V::List(vec![vec![("start_at", V::U(now.saturating_sub(10 * 86400))), ("end_at", V::U(now + 365 * 86400)), ("pattern_id", V::U(1))]])),
        ("class_matching_pattern_table", V::List(vec![vec![("pattern_id", V::U(1))]])),
        ("class_matching_request_table", V::List(vec![vec![("room_search_id", V::U(1)), ("matching_try_num", V::U(1)), ("seq_num", V::U(1)), ("make_room_flag", V::U(1))]])),
        ("next_class_update_date", V::S(format!("{y}.{m}.{d:02}"))),
        ("class_change_percentage", V::List(changes)),
        ("over_start_date", V::U(now.saturating_sub(10 * 86400))),
    ]
}

/// The date (year, month, day) of a day since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}
