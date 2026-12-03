# usage: jsonnames.py gcb_r55.fields jk.txt > names.txt
# The game's JSON dumpers (JsonKeys.java: per function, the field names it writes in order) matched
# with the recovered messages: same field count, sub-message fields where the names say so
# (*_info, *_data, *_response, ...), the message's own sub-messages matched recursively.
import re, sys
fields, dumps = sys.argv[1], sys.argv[2]
msgs = {}; order = []; cur = None
for l in open(fields):
    m = re.match(r'message (\S+) \{', l)
    if m: cur = m.group(1); msgs[cur] = []; order.append(cur); continue
    m = re.match(r'\s+(\w+) (\S+) f(\d+) = \d+;', l)
    if m: msgs[cur].append((int(m.group(3)), m.group(1), m.group(2)))
for k in msgs: msgs[k].sort()
dumpers = []
for l in open(dumps):
    p = l.split()
    keys = []
    for k in p[1:]:
        if not keys or keys[-1] != k: keys.append(k)
    dumpers.append((p[0], keys))
SCALAR = {'uint32','int32','uint64','string','bytes','bool','sint32','fixed32'}
def is_msg(t): return t not in SCALAR and not t.startswith('enum')
def score(msg, keys):
    fs = msgs[msg]
    if len(fs) != len(keys): return -1
    s = 0
    for (n, lab, t), k in zip(fs, keys):
        sub = is_msg(t)
        looks = bool(re.search(r'(_info|_data|_response|_result|_detail|_table|^game_parameter$|^server_info$|_infos?$|^load_player|^unit_info$|_deck_info$|^charge_data$|^peer_network_info$|^season_battle_data$|^em_mission_info$|_mission_info$)', k))
        strk = bool(re.search(r'(name|nick|code|uri|_text|_msg|^session_id$|^loc_id$|^chip_id$|^pcb_serial$|^access_code$|^game_id$|^game_ver$|^disk_ver$|^addr\d$|^account_|^tutorial_data$|^binary$|ipaddress$|^global_ipaddress$|^mucha_)', k))
        strt = t in ('string', 'bytes')
        if sub and looks: s += 2
        elif sub != looks: s -= 3
        elif not sub and k.endswith('_at') != (t == 'uint64'): s -= 2
        elif not sub and strk == strt: s += 2 if strt else 1
        elif not sub: s -= 3
        else: s += 1
    return s
# messages whose dumper the scores cannot tell (several of the same shape): by hand
FORCE = {
    'Response_RegisterPcb_GameParameter_AutoPilotLvTable': '140a83200',
    'Response_RegisterPcb_GameParameter_ClassTable': '140a83580',
    'Request_SaveInsideDataS': '140a7bc10',
    'ClassInfo': '140a78fc0',
    'NicknameInfo': '140a79550',
    'SecretaryInfo': '140a841f0',
    'Response_PreLoadCard_LoadPlayer_PlayerSeasonInfo': '140a82870',
    'Response_LoadCard_WaveLineInfo': '140a7fbd0',
    'Response_LoadCard_WebSettingInfo': '140a7fd40',
    'Response_LoadCard_WebSettingInfo_LedColorInfo': '140a7fe30',
    'AutoPilotResult': '140a78cc0',
    'Response_CheckInformation': '140a7e860',
    'Response_CheckInformation_InformationInfo': '140a7e9a0',
    'Request_SaveTutorial': '140a7c7e0',
    'Request_SaveCharge': '140a7b9a0',
    'Request_SaveWaveBattle_SaveWaveLineInfo': '140a7daf0',
    'Response_SaveCharge': '140a83da0',
    'Response_SaveCharge_SaveChargeResult': '140a83e10',
}
best = {}
dumpmap = dict(dumpers)
for msg, addr in FORCE.items():
    if msg in msgs and addr in dumpmap:
        best[msg] = (99, addr, dumpmap[addr])
pairs = []
for msg in order:
    mms = msg.startswith('mms.')
    for addr, keys in dumpers:
        a = int(addr, 16)
        if (a >= 0x140a85000) != mms or not 0x140a72000 <= a < 0x140a90000:
            continue
        sc = score(msg, keys)
        if sc > 0:
            pairs.append((sc, msg, addr, keys))
# one dumper per message, the best scores first (a dumper reused only when none is left)
pairs.sort(key=lambda p: -p[0])
used = {a for _, a, _ in best.values()}
for sc, msg, addr, keys in pairs:
    if msg not in best and addr not in used:
        best[msg] = (sc, addr, keys); used.add(addr)
for sc, msg, addr, keys in pairs:
    if msg not in best:
        best[msg] = (sc, addr, keys)
for msg in order:
    if msg in best:
        s, addr, keys = best[msg]
        print(msg, addr, s, ' '.join('%d=%s' % (f[0], k) for f, k in zip(msgs[msg], keys)))
    else:
        print(msg, '-', 0)
