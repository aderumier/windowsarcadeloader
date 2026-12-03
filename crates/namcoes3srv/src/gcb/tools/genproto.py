import re, sys
# usage: genproto.py gcb_r55.fields gcb_r55.names > gcb_r55.proto (the fields: pbschema.py's output,
# the names: jsonnames.py's, the game's JSON dumpers matched with the messages)
pseudo = sys.argv[1]
JSON = {}
if len(sys.argv) > 2:
    for l in open(sys.argv[2]):
        p = l.split()
        if len(p) > 3:
            JSON[p[0]] = {int(a.split('=')[0]): a.split('=')[1] for a in p[3:]}
# matches the dumpers' field counts could not tell apart: the right dumper by hand
JSON['Response_RegisterPcb_ServerMaintenanceInfo'] = {1: 'maintenance_start_at', 2: 'maintenance_end_at'}
METHODS = ['RegisterPcb','PreLoadCard','LoadCard','RegisterCard','SavePlayerBattle','LoadAccessCode','Ping','CheckTime',
 'SaveCharge','BnpcLock','SaveWaveBattle','SavePeerNetworkInfo','CheckInformation',None,'LoadRanking','SaveLocalBattle',
 'UseBuyModeS','UseBuyModeT','LoadCardT','RegisterPcbAck','SaveCardPayS','SaveCardPayT','SaveStarterPay','SaveTutorial',
 'VerifyBanacoin','ExecuteBanacoin','LoadBanacoin','AlertBanacoin','AlertPlayerBattleInit','SaveUserPlayResearchData',
 'SaveInsideDataS','SaveInsideDataT','LoadEmergencyMission','LoadSeasonBattleData','LoadGhost','SaveSeasonBattle']
NAMES = {
 'AcidResponse': {1:'acid_error',2:'acid_result',3:'acid_card_detail',4:'acid_accd_detail'},
 'AcidResponse.AcidCardDetail': {1:'mb_id',2:'am_id',3:'access_code',4:'publish_flag',5:'having_card_num',6:'registed_country_name_code',7:'purpose_id',8:'region_id'},
 'AcidResponse.AcidAccdDetail': {1:'am_id',2:'access_code',3:'is_am_id'},
 'Request.RegisterPcb': {1:'pcb_type',2:'loc_name',3:'loc_nick',4:'pref_code',5:'addr0',6:'addr1',7:'addr2',8:'addr3',9:'loc_id',10:'country_code',11:'game_id',12:'game_ver',13:'disk_ver'},
 'Response.RegisterPcb': {1:'server_info',2:'game_parameter',3:'maintenance',4:'f4',5:'f5',6:'f6'},
 'Response.RegisterPcb.ServerInfo': {1:'server_type',2:'uri',3:'port',4:'account_name',5:'account_pass'},
 'Response.RegisterPcb.ServerMaintenanceInfo': {1:'start_at',2:'end_at'},
 'Request.PreLoadCard': {1:'is_card',2:'access_code',3:'chip_id',4:'mucha_country_code'},
 'Request.RegisterCard': {1:'is_card',2:'access_code',3:'chip_id',4:'mucha_country_code'},
 'Response.PreLoadCard': {1:'session_id',2:'acid_response',3:'mb_id',4:'load_player'},
 'Response.RegisterCard': {1:'session_id',2:'acid_response',3:'pilot_id'},
 'Request.LoadCard': {1:'session_id',2:'pilot_id'},
 'Request.LoadAccessCode': {1:'chip_id'},
 'Response.LoadAccessCode': {1:'acid_response',2:'access_code'},
 'Request.Ping': {1:'request_at'},
 'Response.Ping': {1:'response_at',2:'game_server',3:'acid_server',4:'matchmaking_server',5:'f5'},
 'Response.CheckTime': {1:'at'},
 'Request.SaveCharge': {1:'charge_data'},
 'Request.SaveCharge.ChargeData': {1:'index',2:'pcb_serial',3:'charge_loc_id',4:'played_at',5:'charge_type',6:'amount'},
 'Response.SaveCharge': {1:'save_charge_result'},
 'Response.SaveCharge.SaveChargeResult': {1:'hc2_error',2:'hc2_error_msg'},
 'BnidResponse': {1:'bnid_error',2:'f2',3:'f3'},
}
def snake(s): return re.sub(r'(?<=[a-z0-9])([A-Z])', r'_\1', s).lower()
def flat(n): return n.replace('mms.', 'Mms_')
msgs = []; cur = None
for l in open(pseudo):
    m = re.match(r'message (\S+) \{', l)
    if m: cur = (m.group(1), []); msgs.append(cur); continue
    m = re.match(r'\s+(\w+) (\S+) f(\d+) = \d+;', l)
    if m: cur[1].append((m.group(1), m.group(2), int(m.group(3))))
enums = set(); out = ['syntax = "proto2";', '// Mobile Suit Gundam U.C. Card Builder title server protocol (nue.protocol.gcb.r55, protobuf-lite),',
  '// recovered from GAC_MasterArcade.exe build 13109 generated code (field numbers, types, required fields,',
  '// enum ranges). Field names: the nue framework ones where known, else f<number>.',
  'package gcb;', '']
for name, fields in msgs:
    dotted = name.split('.')[-1].replace('_', '.')
    out.append('message %s {' % flat(name))
    used = set()
    for label, ty, f in fields:
        if name in ('Request', 'Response') and f >= 100:
            meth = METHODS[f - 100]
            ty = '%s_%s' % (name, meth); fname = snake(meth)
        else:
            fname = JSON.get(name, {}).get(f) or NAMES.get(dotted, {}).get(f)
            fname = fname or 'f%d' % f
            if fname in used: fname = '%s_%d' % (fname, f)
            used.add(fname)
            if name == 'Request': fname = {1:'type',2:'request_id',10:'pcb_serial',11:'loc_id',12:'am_id'}[f]
            if name == 'Response': fname = {1:'type',2:'request_id',20:'error',21:'error_msg'}[f]
        if ty == 'fixed32':
            ty = 'float'  # the schema's only fixed32 fields: the class table's exp rates
        if ty.startswith('enum'):
            enums.add(ty); ty = 'E' + ty[4:]
        elif ty not in ('uint32','int32','uint64','string','bytes','bool','sint32','fixed32'):
            ty = flat(ty)
        out.append('  %s %s %s = %d;' % (label, ty, fname, f))
    out.append('}')
for e in sorted(enums):
    lo, n = map(int, e[4:].split('_'))
    out.append('enum E%d_%d {' % (lo, n))
    out += ['  E%d_%d_V%d = %d;' % (lo, n, v, v) for v in range(lo, lo + n)]
    out.append('}')
print('\n'.join(out))
