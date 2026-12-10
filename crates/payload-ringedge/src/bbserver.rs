//! Border Break Scramble's title server (the ALL.Net power-on's uri `/SBVA/`, the router's port
//! 80, `wal_payload_common::allnet`'s server). Enabled with `WAL_RINGEDGE_ALLNET=borderbreak`.
//!
//! The game's own HTTP client (`RingEdge-BorderBreak/4.5`) posts each request as a form
//! (`command=init_request&protocol_version=...`), deflated then base64 (`Pragma: DFI`), and reads
//! the answer the same way (`NetData*Response::Text2Class`, 0x92bb10 for init): `key=value`
//! pairs separated by `&`. A value is URL-encoded after the game's escaping (`d` `d0`, `e` `e0`,
//! `x` `xx`, the empty string `x`); a structure's fields end with `del` (`command_common`: the
//! request's number, a time; `response_header`: a number). The answer to `init_request`
//! (`init_response`): `command`, `protocol_version`, `command_common`, `response_header`,
//! `local_uid`, `db_start_time`, `db_stop_time`. `attend_request`: the shop's settings
//! ([`attend`]); a structure's arrays and sub-structures each end with one more `del`. The other
//! requests are logged, not answered yet.

use wal_payload_common::log;

fn value<'a>(form: &'a str, key: &str) -> &'a str {
    form.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).unwrap_or("")
}

/// The game's escaping (`d` `d0`, `e` `e0`, `x` `xx`, empty `x`), then URL-encoding.
fn encode(s: &str) -> String {
    if s.is_empty() {
        return "x".into();
    }
    let mut escaped = String::new();
    for c in s.chars() {
        match c {
            'd' => escaped.push_str("d0"),
            'e' => escaped.push_str("e0"),
            'x' => escaped.push_str("xx"),
            c => escaped.push(c),
        }
    }
    let mut out = String::new();
    for b in escaped.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The game's escaping undone (`d0` `d`, `e0` `e`, `xx` `x`).
fn unescape(s: &str) -> String {
    s.replace("d0", "d").replace("e0", "e").replace("xx", "x")
}

/// The server's time as the game writes it (`2026-11-13 19:38:13.0`).
fn now() -> String {
    let mut t = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.0", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// A structure's scalar fields, `0` each (`0del`).
fn zeros(n: usize) -> String {
    "0del".repeat(n)
}

/// An array of `n` zeros: its fields, then its closing `del`.
fn array(n: usize) -> String {
    zeros(n) + "del"
}

/// `count` elements of a sub-structure, each closed by one more `del`, then the list's closing.
fn elements(count: usize, element: &str) -> String {
    format!("{element}del").repeat(count) + "del"
}

/// One `rules` element (`FUN_008fa2e0`): 161 fields, 187 `del`s.
fn rule() -> String {
    // the stages: the game's stage table (0x1280490: 0 NULL, an empty field; 11 ILND01, 13
    // EURO01, 15 CANY01, 22 BILD01...)
    let stages = "11del13del15del22deldel";
    // rotation_repeat_count[4], then the battle's settings (the rule's dump, FUN_008fc5f0):
    // map_member, bot_member, map_limit_time, map_limit_core, tmp_limit_time, tmp_limit_core,
    // battle_time (seconds), respawn_interval, map_to_truemap, map_to_tempmap,
    // map_close_team_diff, break_chance_rate, doubleup_rate, cp_bounus_rate, ev_bonus_rate,
    // sp_bonus_rate, battle_kind, (unnamed), extra_flag, disp_info_dist_ratio, lockon_dist_ratio,
    // cp_vital_ratio, cp_conquer_ratio; all 0, a battle ends as it starts
    let settings = [10, 10, 600, 100, 600, 100, 600, 10, 0, 0, 0, 100, 100, 100, 100, 100, 0, 0, 0, 100, 100, 100, 100];
    let mut r = stages.to_string() + &array(4) + &settings.iter().map(|v| format!("{v}del")).collect::<String>();
    r += &elements(4, &zeros(2));
    r += &elements(4, &array(4));
    r += &array(16);
    r += &array(2);
    r += &zeros(3);
    r += &elements(5, &zeros(7));
    r += &array(40);
    r += &array(10);
    r
}

/// One `event_param` element (`FUN_008f33e0`): 123 fields, 144 `del`s (strings empty, `x`).
fn event_param() -> String {
    let mut p = "xdel".repeat(4) + &zeros(4) + &"xdel".repeat(4) + &zeros(2);
    p += &array(4).repeat(4);
    p += &elements(4, &zeros(2));
    p += &array(16);
    p += &array(22);
    p += &array(2);
    p += &array(4).repeat(4);
    p += &array(3);
    p += &zeros(3);
    for _ in 0..3 {
        p += &array(3);
        p += &zeros(1);
    }
    p += &array(4);
    p += &zeros(7);
    p
}

/// `attend_response` (`FUN_00902040`): the shop's game settings, all zero; the lists' sizes fixed
/// by the parser (`map_id` 40, `rules` 16, `event_attr`/`event_param`/`event_result` 3,
/// `ranking` 4), every key required.
fn attend(protocol: &str, common: &str) -> String {
    let update = encode("2026-01-01 00:00:00.0");
    let mut kv: Vec<(&str, String)> = vec![
        ("command", encode("attend_response")),
        ("protocol_version", protocol.into()),
        ("command_common", common.into()),
        ("response_header", "0del".into()),
        ("ms_url", encode("")),
        // the matching server's hours and maintenance: full times (the game reads them with its
        // `YYYY-MM-DD hh:mm:ss` parser, else the answer is refused), open all day
        ("ms_open", encode("2000-01-01 00:00:00.0")),
        ("ms_close", encode("2000-01-01 23:59:00.0")),
        ("ms_maintenance_time", encode("2000-01-01 05:00:00.0")),
        ("gp_rate_tempmap", "0".into()),
        ("cp_rate_on_time", "0".into()),
        ("map_id", zeros(40)),
        ("rules", format!("{}del", rule()).repeat(16)),
        ("ranking_coefficient", zeros(9)),
        ("event_attr", format!("{}del", zeros(3)).repeat(3)),
        ("event_param", format!("{}del", event_param()).repeat(3)),
        ("event_result", format!("{}del", zeros(2) + &array(5)).repeat(3)),
        ("ranking", format!("{}del", array(3).repeat(8)).repeat(4)),
    ];
    for key in ["ngword_update", "ranking_update", "event_update", "replay_update", "seal_update", "cap_update", "paramadjust_update", "placelist_update", "nickname_update", "attend_update", "book_keep_flg"] {
        kv.push((key, update.clone()));
    }
    for key in [
        "ms_port", "ms_ping", "ms_maintenance_week", "ms_match_flag", "ul_start", "dl_start", "ul_interval", "dl_interval", "ul_max_size", "dl_count", "illegal_delay", "illegal_recovery",
        "exchange_rate", "max_exchange_rearity", "material_daily_bonus_table", "material_daily_bonus_num", "material_bonus_probability", "material_multi_ratio", "bonus_adder_open",
        "gp_by_1credit", "gp_by_2credit", "gp_by_3credit", "gp_by_5credit", "gp_continue_bonus", "gp_bonus_count", "gp_tutorial1", "gp_tutorial2", "gp_color_change",
        "gp_character_change", "cp_rate_by_gp", "cp_max", "chip_max_battle_time", "chip_max_point", "new_material_probability", "sv_setting_version", "rank_battle_count_max",
        "max_scrm_rank", "max_team_scrm_rank", "ms_stop_flag", "pushed_flag", "extra_flag",
    ] {
        kv.push((key, "0".into()));
    }
    kv.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// A response: the header (`command`, `protocol_version`, `command_common`,
/// `response_header`), then the command's own `key=value` pairs.
fn response(name: &str, protocol: &str, common: &str, fields: &[(&str, String)]) -> String {
    let mut out = format!("command={}&protocol_version={protocol}&command_common={common}&response_header=0del", encode(name));
    for (k, v) in fields {
        out += &format!("&{k}={v}");
    }
    out
}

/// The data's last update (a full time: the game parses it, else drops the answer).
fn update() -> String {
    encode("2026-01-01 00:00:00")
}

/// `params_response`: the game's 256 float and 256 integer parameters.
fn params(protocol: &str, common: &str) -> String {
    response("params_response", protocol, common, &[("update_timestamp", update()), ("param_update", "0".into()), ("param_floatval", zeros(256)), ("param_intbal", zeros(256))])
}

/// `seal_response`: the 256 seal items.
fn seal(protocol: &str, common: &str) -> String {
    response("seal_response", protocol, common, &[("update_timestamp", update()), ("param_update", "0".into()), ("seal_item_id", zeros(256))])
}

/// `cap_response`: no items (`have_item` / `have_avater`, base64, empty).
fn cap(protocol: &str, common: &str) -> String {
    response(
        "cap_response",
        protocol,
        common,
        &[("update_timestamp", update()), ("cap_update", "0".into()), ("have_item", encode("")), ("have_avater", encode("")), ("cap_open_rank", "0".into())],
    )
}

/// `advertiseinfo_response`: the stages (2 current, 2 next: a 4-int array and 2 ints each).
fn advertiseinfo(protocol: &str, common: &str) -> String {
    let stage = format!("{}{}del", array(4), zeros(2));
    response(
        "advertiseinfo_response",
        protocol,
        common,
        &[("publicity_image_id", "0".into()), ("current_stage_idx", zeros(2)), ("next_stage", stage.repeat(2)), ("next_stage_start", update())],
    )
}

/// `ping_response`: no news, no file to fetch, no operator command; `book_keep_flg` 8 zero
/// bytes (base64).
fn ping(protocol: &str, common: &str) -> String {
    let int = |k| (k, "0".to_string());
    response(
        "ping_response",
        protocol,
        common,
        &[
            ("attend_update", update()),
            ("book_keep_flg", encode("AAAAAAAAAAA=")),
            int("ms_stop_flag"),
            int("client_stat"),
            ("news_text", encode("")),
            int("news_kind"),
            ("news_update", update()),
            int("book_keep_id"),
            ("book_keep_req_time", update()),
            int("file_type"),
            ("file_file_name", encode("")),
            int("file_command_id"),
            int("file_unit_size"),
            int("file_interval"),
            int("opcmd_id"),
            int("opcmd_command"),
            int("opcmd_param"),
        ],
    )
}

/// The executable's base address.
fn base() -> usize {
    unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as usize }
}

/// One build of `nrs.exe`: the addresses (RVAs) of its settings ([`set_role`], [`free_play`]).
pub(crate) struct Build {
    /// the settings record's CRC (its first dword) and role byte
    role_crc: usize,
    role: usize,
    /// amCredit initialized, its configuration's FREE PLAY byte, the EEPROM credit record's
    credit_ready: usize,
    credit_config: usize,
    credit_record: usize,
    /// a later protocol (Border Break X): the answers completed by the game's own classes
    /// ([`hook_responses`])
    pub(crate) complete: bool,
}

/// Border Break Scramble 4.5.0 (built 2014-11-28): the addresses found first (FUN_0048f9c0's
/// copy of the role, amCreditInit FUN_0097d320).
const SCRAMBLE: Build = Build { role_crc: 0x1296aa8, role: 0x1296ad8, credit_ready: 0xe88550, credit_config: 0xe8855a, credit_record: 0x12014e2, complete: false };

/// Border Break X 5.7.1 (built 2017-11-06): the same code, its data moved.
const X: Build = Build { role_crc: 0x1216c48, role: 0x1216c78, credit_ready: 0xe4ae90, credit_config: 0xe4ae9a, credit_record: 0x11c3e22, complete: true };

/// Border Break Air Burst 1.00.00 (built 2010-09-07): an older protocol (flat attend settings),
/// its answers completed by the game's classes as X's. amCreditInit FUN_007acff0 (its
/// configuration copied from 0xf08fbc, the backup's credit record); its role left as it is (the
/// boot shows SERVER: 01).
const AIR_BURST: Build = Build { role_crc: 0, role: 0, credit_ready: 0x8cbbf0, credit_config: 0x8cbbf6, credit_record: 0xb08fbe, complete: true };

/// The running build, told by its PE header's time stamp (Scramble's when unknown).
pub(crate) fn build() -> &'static Build {
    let base = base();
    let stamp = unsafe {
        let pe = base + std::ptr::read_unaligned((base + 0x3c) as *const u32) as usize;
        std::ptr::read_unaligned((pe + 8) as *const u32)
    };
    match stamp {
        0x59ff_cf08 => &X,
        0x5477_ee2e => &SCRAMBLE,
        0x4c85_fcaf => &AIR_BURST,
        _ => {
            log!("bbserver: unknown build {stamp:#x}, Scramble's addresses");
            &SCRAMBLE
        }
    }
}

/// `WAL_RINGEDGE_BB_ROLE` (default `1`): the cabinet's role in the shop (0 satellite, 1 server,
/// 2 title server, 3 live), byte 0x30 of its settings record, copied to DAT_01696ad8 at boot
/// (FUN_0048f9c0). A satellite (a new backup's 0) waits for its shop's server cabinet at "LOCAL
/// GAME SERVER ..." (its LFS client's UDP discovery, port 30001); the server runs the shop's LFS
/// server itself. Set right after the copy (its CRC, the record's first dword, set).
pub(crate) fn set_role() {
    let role = std::env::var("WAL_RINGEDGE_BB_ROLE").ok().and_then(|v| v.trim().parse::<u8>().ok()).unwrap_or(1);
    let (base, build) = (base(), build());
    if build.role == 0 {
        return;
    }
    std::thread::spawn(move || {
        let (crc, at) = ((base + build.role_crc) as *const u32, (base + build.role) as *mut u8);
        for _ in 0..60_000 {
            if unsafe { std::ptr::read_volatile(crc) } != 0 {
                let old = unsafe { std::ptr::read_volatile(at) };
                unsafe { std::ptr::write_volatile(at, role) };
                log!("bbserver: cabinet role {old} -> {role}");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });
}

/// The common free play option (`WAL_RINGEDGE_FREEPLAY`, else `WAL_FREEPLAY`): the system test
/// menu's FREE PLAY, amCredit's configuration byte 2 (0x128855a: its coin and credit checks
/// skipped when 1), copied at boot from the EEPROM credit record's byte 0xa (0x16014e2) by
/// amCreditInit (FUN_0097d320, done when 0x1288550 is set): both set once it has run. Off: the
/// game's own setting. (A code patch can't do it: the image is relocated, its addresses too.)
pub(crate) fn free_play() {
    if wal_payload_common::free_play("WAL_RINGEDGE_FREEPLAY") != Some(true) {
        return;
    }
    let (base, build) = (base(), build());
    if build.credit_ready == 0 {
        return;
    }
    std::thread::spawn(move || {
        let (ready, config, record) = ((base + build.credit_ready) as *const u32, (base + build.credit_config) as *mut u8, (base + build.credit_record) as *mut u8);
        for _ in 0..120_000 {
            if unsafe { std::ptr::read_volatile(ready) } != 0 {
                unsafe {
                    std::ptr::write_volatile(config, 1);
                    std::ptr::write_volatile(record, 1);
                }
                log!("bbserver: free play");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });
}

/// The extended image (the cabinet's second program, its storage's `Y:\SBVA.extend`) marked
/// installed: the boot checks for the two files (empty) on its data root Y:, else "Error 0913
/// Game Program Not Found on Storage Device". Created when missing.
pub(crate) fn extend_markers() {
    for name in ["Y:\\SBVA.extend", "Y:\\SBVA.extend.complete"] {
        if !std::path::Path::new(name).exists() {
            match std::fs::write(name, b"") {
                Ok(()) => log!("bbserver: {name} created"),
                Err(e) => log!("bbserver: {name}: {e}"),
            }
        }
    }
}

pub(crate) fn answer(path: &str, body: &[u8]) -> Vec<u8> {
    // the form deflated (zlib) then base64 (`Pragma: DFI`), or plain
    let inflated = miniz_oxide::inflate::decompress_to_vec_zlib(&wal_payload_common::allnet::base64_decode(body)).ok();
    let text = String::from_utf8_lossy(inflated.as_deref().unwrap_or(body)).into_owned();
    let command = value(&text, "command");
    log!("bbserver: {path} ({} bytes): {}", body.len(), text.trim());
    let protocol = value(&text, "protocol_version");
    // command_common: the request's number, echoed with the server's time
    let number = value(&text, "command_common").split("del").next().unwrap_or("0");
    let common = format!("{number}del{}del", encode(&now()));
    let (p, c) = (protocol, common.as_str());
    let header = |name: &str, fields: &[(&str, String)]| response(name, p, c, fields);
    let int = |k| (k, "0".to_string());
    let answer = match unescape(command).as_str() {
        "init_request" => header(
            "init_response",
            &[("local_uid", "1".into()), ("db_start_time", encode("2000-01-01 00:00:00.0")), ("db_stop_time", encode("2099-12-31 23:59:59.0"))],
        ),
        "attend_request" => attend(p, c),
        "params_request" => params(p, c),
        "seal_request" => seal(p, c),
        "cap_request" => cap(p, c),
        "advertiseinfo_request" => advertiseinfo(p, c),
        "ping_request" => ping(p, c),
        // no delivery (`instruction_id` 0; its times must still be valid)
        "delivinst_request" => header(
            "delivinst_response",
            &[
                int("instruction_id"),
                ("instruction_order_time", update()),
                ("instruction_release_time", update()),
                ("instruction_interval", zeros(4)),
                ("instruction_cloud", zeros(48)),
                int("instruction_part_size"),
                int("instruction_report_interval"),
                int("instruction_flag"),
                ("instruction_partition", encode("")),
            ],
        ),
        // reports and the event ranking: no answer parsed, the header frees the connection
        "delivreport_request" => header("delivreport_response", &[]),
        "event_rank_request" => header("event_rank_response", &[]),
        "places_request" => header("places_response", &[("placelist_update", update()), ("placelist", encode(""))]),
        "ngword_request" => header("ngword_response", &[("ng_word", encode(""))]),
        // no ranking (an empty `ranking_flag`)
        "rank_request" => header(
            "rank_response",
            &[
                ("ranking_flag", encode("")),
                int("ranking_data_version"),
                ("ranking_start", update()),
                ("ranking_end", update()),
                int("ranking_is_compleat"),
                int("ranking_month"),
                ("ranking_param", encode("")),
            ],
        ),
        "nickname_request" => header("nickname_response", &[("nickname_update", update()), ("nickname_perts_string", encode(""))]),
        // no image to download (an empty file list)
        "imginfo_request" => header(
            "imginfo_response",
            &[
                int("image_list_id"),
                ("image_open_time", update()),
                ("image_close_time", update()),
                ("image_release_time", update()),
                int("image_dl_interval"),
                ("image_filelist", encode("")),
            ],
        ),
        "image_request" => header("image_response", &[("image_file_binary", encode("")), int("image_file_size"), int("image_crc")]),
        "eventinfo_request" => header(
            "eventinfo_response",
            &[("event_attr", format!("{}del", zeros(3)).repeat(3)), ("event_result", format!("{}del", zeros(2) + &array(5)).repeat(3))],
        ),
        "file_request" => header("file_response", &[int("file_file_index"), int("file_index")]),
        "selecterinfo_request" => header("selecterinfo_response", &[int("clan_id"), int("playing_member_clan")]),
        // the other commands: the header, the class's defaults the rest (Border Break X)
        other if build().complete && other.ends_with("_request") => header(&other.replace("_request", "_response"), &[]),
        _ => String::new(),
    };
    if !answer.is_empty() {
        log!("bbserver: -> ({} bytes) {}", answer.len(), &answer[..answer.len().min(300)]);
    }
    answer.into_bytes()
}

// --- the answers completed by the game's own classes (Border Break X) ---

/// MSVC 2008's `std::string` (28 bytes): its allocator's word, the text in place (shorter than
/// 16) or its pointer, the length, the capacity.
#[repr(C)]
struct MsvcString {
    proxy: usize,
    buf: [u8; 16],
    size: usize,
    res: usize,
}

impl MsvcString {
    fn bytes(&self) -> &[u8] {
        let at = if self.res >= 16 { usize::from_le_bytes(self.buf[..4].try_into().unwrap()) as *const u8 } else { self.buf.as_ptr() };
        unsafe { std::slice::from_raw_parts(at, self.size) }
    }

    /// A string over `text` (never freed nor changed by the game's parser: a `const&`).
    fn over(text: &[u8]) -> Self {
        let mut buf = [0; 16];
        buf[..4].copy_from_slice(&(text.as_ptr() as usize).to_le_bytes());
        MsvcString { proxy: 0, buf, size: text.len(), res: text.len().max(16) }
    }
}

/// Each response class's vtable and its own `initializeFromString` (slot 1: the trampoline).
static PARSERS: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// A form's `key=value` pairs, in order.
fn pairs(text: &str) -> Vec<(String, String)> {
    text.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').map_or((p.into(), String::new()), |(k, v)| (k.into(), v.into()))).collect()
}

/// `NetData*Response::initializeFromString` (thiscall, `this`, the server's text): every key
/// the class reads, the server's value when it has the same shape (its count of `del`s), else
/// the class's own default (`class2string`, vtable slot 2, of the object just made: zeros,
/// empty strings, its lists' full sizes), then [`complete`]'s values.
unsafe extern "thiscall" fn parse(this: *mut usize, text: *const MsvcString) -> i32 {
    let vtable = unsafe { *this };
    let Some(original) = PARSERS.lock().unwrap().iter().find(|(v, _)| *v == vtable).map(|(_, o)| *o) else {
        return 0;
    };
    let original: unsafe extern "thiscall" fn(*mut usize, *const MsvcString) -> i32 = unsafe { std::mem::transmute(original) };
    let class2string: unsafe extern "thiscall" fn(*mut usize, *mut MsvcString) -> *mut MsvcString = unsafe { std::mem::transmute(*((vtable + 8) as *const usize)) };
    let mut defaults = MsvcString { proxy: 0, buf: [0; 16], size: 0, res: 0 };
    unsafe { class2string(this, &mut defaults) };
    // (the default's text left to the game's heap: a few kilobytes an answer)
    let defaults = String::from_utf8_lossy(defaults.bytes()).into_owned();
    let server = pairs(&String::from_utf8_lossy(unsafe { (*text).bytes() }));
    let shape = |v: &str| v.matches("del").count();
    let mut merged = pairs(&defaults);
    for (k, v) in merged.iter_mut() {
        if let Some((_, s)) = server.iter().find(|(sk, sv)| sk == k && shape(sv) == shape(v)) {
            v.clone_from(s);
        }
    }
    let command = merged.iter().find(|(k, _)| k == "command").map(|(_, v)| unescape(v)).unwrap_or_default();
    complete(&command, &mut merged);
    let text = merged.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let result = unsafe { original(this, &MsvcString::over(text.as_bytes())) };
    log!("bbserver: {command} completed ({} keys, {} bytes): {result}", merged.len(), text.len());
    if std::env::var("WAL_BB_RESPONSE_DUMP").is_ok_and(|v| v.trim() == "1") {
        log!("bbserver: {command} default: {defaults}");
    }
    result
}

/// `WAL_RINGEDGE_BB_STAGES`: the 4 stages of the shop's rotation (numbers of the game's stage
/// table, nrs.exe 0x1242810 in X: 0 NULL, 11 ILND01, 12 ILND02, 13 EURO01, 14 EURO02, 15 CANY01,
/// 16 CANY02, 18 RUIN01, 20 VALY01, 22 BILD01, 24 HABR01...), default `11,13,15,22`.
fn stages() -> [u32; 4] {
    let mut stages = [11, 13, 15, 22];
    if let Ok(v) = std::env::var("WAL_RINGEDGE_BB_STAGES") {
        let list: Vec<u32> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        for (i, stage) in stages.iter_mut().enumerate() {
            if let Some(s) = list.get(i).or(list.last()) {
                *stage = *s;
            }
        }
    }
    stages
}

/// The values an answer needs beyond the class's defaults: `attend_response`'s 16 rules
/// (`JcvRule`, its fields in their order of the pdb's class: `stage_id[4]`,
/// `rotation_repeat_count[4]`, then 29 integers from `map_member` to `cp_player_damage_ratio`)
/// with Scramble's stages and battle settings (all 0: no stage, a battle over as it starts).
fn complete(command: &str, pairs: &mut [(String, String)]) {
    if command != "attend_response" {
        return;
    }
    if pairs.iter().any(|(k, _)| k == "gp_by_1credit") {
        return complete_flat(pairs);
    }
    let Some((_, rules)) = pairs.iter_mut().find(|(k, _)| k == "rules") else {
        return;
    };
    let mut fields: Vec<String> = rules.split("del").map(String::from).collect();
    fields.pop();
    if fields.len() % 16 != 0 || fields.len() / 16 < 39 {
        log!("bbserver: attend_response: {} rule fields, left as they are", fields.len());
        return;
    }
    // map_member, bot_member, map_limit_time, map_limit_core, tmp_limit_time, tmp_limit_core,
    // battle_time (seconds), respawn_interval, map_to_truemap, map_to_tempmap,
    // map_close_team_diff, low_rank_cli_end, low_num_cli_end_anteroom, low_num_cli_end_room,
    // break_chance_rate, doubleup_rate, cp_bounus_rate, ev_bonus_rate, sp_bonus_rate,
    // tb_bonus_probability, battle_kind, flag, extra_flag, disp_info_dist_ratio,
    // lockon_dist_ratio, cp_vital_ratio, cp_conquer_ratio, cp_conquest_damage,
    // cp_player_damage_ratio
    let settings = [10, 10, 600, 100, 600, 100, 600, 10, 0, 0, 0, 0, 0, 0, 100, 100, 100, 100, 100, 0, 0, 0, 0, 100, 100, 100, 100, 0, 100];
    let stages = stages();
    let size = fields.len() / 16;
    for rule in fields.chunks_mut(size) {
        for (field, stage) in rule.iter_mut().zip(stages) {
            *field = stage.to_string();
        }
        // (field 4 closes the stages, 5-8 rotation_repeat_count, 9 closes it)
        for (field, value) in rule[10..].iter_mut().zip(settings) {
            *field = value.to_string();
        }
    }
    *rules = fields.iter().map(|f| format!("{f}del")).collect();
}

/// Border Break Air Burst's `attend_response`: its settings flat, each rule's field a key of
/// its own with one value per rule (8), the GP a credit buys as a key each (all 0 by default:
/// "0 GP" for any credit). Its stages 11 ILND01, 12 ILND02, 13 EURO01, 14 EURO02, 15 CANY01,
/// 16 CANY02 (`WAL_RINGEDGE_BB_STAGES`, default `11,13,15,12`).
fn complete_flat(pairs: &mut [(String, String)]) {
    let stages = match std::env::var("WAL_RINGEDGE_BB_STAGES") {
        Ok(_) => stages(),
        Err(_) => [11, 13, 15, 12],
    };
    let mut per_rule: Vec<(&str, u32)> = vec![
        ("map_member", 10),
        ("bot_member", 10),
        ("map_limit_time", 600),
        ("map_limit_core", 100),
        ("tmp_limit_time", 600),
        ("tmp_limit_core", 100),
        // seconds
        ("battle_time", 600),
        ("respawn_interval", 10),
        ("break_chance_rate", 100),
        ("doubleup_rate", 100),
        ("cp_bounus_rate", 100),
    ];
    let names = ["stage_id_1", "stage_id_2", "stage_id_3", "stage_id_4"];
    per_rule.extend(names.iter().zip(stages).map(|(n, s)| (*n, s)));
    // the arcade's prices: 260 GP a credit
    let single = [("gp_by_1credit", 260), ("gp_by_2credit", 520), ("gp_by_3credit", 780), ("gp_by_5credit", 1300)];
    for (key, value) in pairs.iter_mut() {
        if let Some((_, v)) = per_rule.iter().find(|(k, _)| k == key) {
            let count = value.matches("del").count();
            *value = format!("{v}del").repeat(count);
        } else if let Some((_, v)) = single.iter().find(|(k, _)| k == key) {
            *value = v.to_string();
        }
    }
}

/// The game's response classes (`NetData<Command>Response`, found by their RTTI names) parse
/// through [`parse`]: Border Break X's protocol (~690 more keys than Scramble's, its lists and
/// rules longer) answered with the server's few values, the rest the classes' defaults.
pub(crate) fn hook_responses() {
    let base = base();
    let sections = unsafe {
        let pe = base + std::ptr::read_unaligned((base + 0x3c) as *const u32) as usize;
        let count = std::ptr::read_unaligned((pe + 6) as *const u16) as usize;
        let table = pe + 24 + std::ptr::read_unaligned((pe + 20) as *const u16) as usize;
        (0..count)
            .map(|i| {
                let e = table + 40 * i;
                let (size, rva) = (std::ptr::read_unaligned((e + 8) as *const u32) as usize, std::ptr::read_unaligned((e + 12) as *const u32) as usize);
                (base + rva, size)
            })
            .collect::<Vec<_>>()
    };
    let dwords = |f: &mut dyn FnMut(usize, u32)| {
        for &(at, size) in &sections {
            for p in (at..at + size - 3).step_by(4) {
                f(p, unsafe { std::ptr::read_unaligned(p as *const u32) });
            }
        }
    };
    // the type descriptors (vtable pointer, spare, then the name `.?AVNetData...Response@@`)
    let mut types = Vec::new();
    for &(at, size) in &sections {
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, size) };
        let mut i = 0;
        while let Some(p) = bytes[i..].windows(11).position(|w| w == b".?AVNetData") {
            let name_at = i + p;
            let end = bytes[name_at..].iter().position(|b| *b == 0).map_or(name_at, |e| name_at + e);
            if bytes[name_at..end].ends_with(b"Response@@") && name_at >= 8 {
                types.push(((at + name_at - 8) as u32, String::from_utf8_lossy(&bytes[name_at + 4..end - 2]).into_owned()));
            }
            i = name_at + 11;
        }
    }
    // their complete object locators (signature, offset, constructor offset 0, the type) ...
    let mut locators = Vec::new();
    dwords(&mut |p, v| {
        if p >= 12 && types.iter().any(|(t, _)| *t == v) && unsafe { std::slice::from_raw_parts((p - 12) as *const u32, 3) } == [0, 0, 0] {
            locators.push(((p - 12) as u32, v));
        }
    });
    // ... and the vtables (each just after its locator's address)
    let mut parsers = Vec::new();
    dwords(&mut |p, v| {
        if let Some((_, t)) = locators.iter().find(|(l, _)| *l == v) {
            parsers.push((p + 4, *t));
        }
    });
    let mut table = PARSERS.lock().unwrap();
    for (vtable, t) in parsers {
        // the class's parser (vtable slot 1, called directly by the game): a jump to `parse`
        // over its frame's first instructions (push ebp; mov ebp, esp; and esp, -8)
        let function = unsafe { *((vtable + 4) as *const usize) };
        let Some(original) = (unsafe { wal_payload_common::patches::detour(function, &[0x55, 0x8b, 0xec, 0x83, 0xe4, 0xf8], parse as *const () as usize) }) else {
            log!("bbserver: parser {:#x}: unknown code", function - base);
            continue;
        };
        table.push((vtable, original));
        let name = types.iter().find(|(d, _)| *d == t).map_or("?", |(_, n)| n.as_str());
        log!("bbserver: {name} ({:#x}) parsed by the payload", function - base);
    }
}
