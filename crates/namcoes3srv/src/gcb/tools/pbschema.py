import re, sys
# usage: pbschema.py pb.c callees.txt > gcb_r55.fields (PbDump.java / PbCallees.java output of
# GAC_MasterArcade.exe in Ghidra): every nue message class, its fields from its generated code.
src, callees_path = sys.argv[1], sys.argv[2]
helpers = {}
for l in open(callees_path):
    f, c = l.split()
    helpers[f] = c.split('::')[-1] if '::gcb::' in c else 'mms.' + c.split('::')[-1]
text = open(src).read()
parts = re.split(r'^//@@ (\S+) (\S+) \S+\n', text, flags=re.M)
cls = {}
for i in range(1, len(parts), 3):
    cls.setdefault(parts[i], {})[parts[i+1]] = parts[i+2]
W = {'FUN_140a99be0':'uint32','FUN_140a99980':'message','FUN_140a99af0':'string','FUN_140a998f0':'int32',
     'FUN_140a99c20':'uint64','FUN_140a997c0':'bool','FUN_140a999d0':'sint32','FUN_140a99940':'fixed32',
     'FUN_140a99800':'bytes','FUN_140a99a10':'string'}
def num(s): return int(s, 16) if s.startswith('0x') else int(s)
out = []
for name, fns in cls.items():
    ser, mer, ini = fns.get('Serialize',''), fns.get('Merge',''), fns.get('IsInitialized','')
    # required mask(s)
    req = set()
    def addmask(off, m):
        for b in range(64):
            if m >> b & 1: req.add(off * 8 + b)
    for off, mask in re.findall(r'\(param_1 \+ (0x[0-9a-f]+|\d+)\) & (0x[0-9a-f]+|\d+)\)? ?[!=]= \2\b', ini):
        addmask(num(off), num(mask))
    for off, mask in re.findall(r'return \*\(\w+ \*\)\(param_1 \+ (0x[0-9a-f]+|\d+)\) & (0x[0-9a-f]+|\d+);', ini):
        addmask(num(off), num(mask))
    for off, sh in re.findall(r'return \*\(\w+ \*\)\(param_1 \+ (0x[0-9a-f]+|\d+)\) >> (0x[0-9a-f]+|\d+) & 1;', ini):
        addmask(num(off), 1 << num(sh))
    for var, off, mask in re.findall(r'(uVar\d+) = \*\(\w+ \*\)\(param_1 \+ (0x[0-9a-f]+|\d+)\) & (0x[0-9a-f]+|\d+);', ini):
        if re.search(var + r' == ' + mask + r'\b', ini): addmask(num(off), num(mask))
    for off, v in re.findall(r'\*\(char \*\)\(param_1 \+ (0x[0-9a-f]+|\d+)\) == -(0x[0-9a-f]+|\d+)', ini):
        addmask(num(off), (256 - num(v)) & 0xff)
    if re.search(r'return true;|return 1;', ini) and not req: pass
    # merge: field -> label / helper
    lab = {}
    for f, tag, l in re.findall(r'case (0x[0-9a-f]+|\d+):\s*if \(\w+ == (0x[0-9a-f]+|\d+)\) goto (LAB_\w+);', mer):
        lab[num(f)] = l
    def helper_after(pos):
        for m in re.finditer(r'(FUN_\w+)\(param_2,', mer[pos:]):
            if m.group(1) in helpers: return helpers[m.group(1)]
            # stop at the next label (another field)
        return None
    msgtype = {}
    def cval(s):
        s = s.strip()
        if s.startswith("'"):
            body = s[1:-1]
            esc = {'\\n':10,'\\t':9,'\\r':13,'\\"':34,"\\'":39,'\\\\':92,'\\a':7,'\\b':8,'\\f':12,'\\v':11,'\\0':0}
            if body in esc: return esc[body]
            if body.startswith('\\x'): return int(body[2:], 16)
            return ord(body)
        v = int(s, 16) if s.lstrip('-').startswith('0x') else int(s)
        return v & 0xff if v < 0 else v
    toks = []
    for m in re.finditer(r"(?:==|!=) ('(?:[^'\\]|\\.)+'|-?0x[0-9a-f]+|-?\d+)\)?", mer):
        try: v = cval(m.group(1))
        except Exception: continue
        toks.append((m.start(), v))
    # two-byte tags: a byte with bit 7 followed by pcVar[1] == next
    tags = []
    for i, (p, v) in enumerate(toks):
        if 0x80 <= v <= 0xff and i + 1 < len(toks) and toks[i+1][0] - p < 80 and toks[i+1][1] < 0x80:
            tags.append((p, (v & 0x7f) | (toks[i+1][1] << 7)))
        elif (8 <= v < 0x80 or v > 0xff) and not (i > 0 and 0x80 <= toks[i-1][1] <= 0xff and p - toks[i-1][0] < 80):
            tags.append((p, v))
    for m in re.finditer(r'(FUN_\w+)\(param_2,', mer):
        if m.group(1) not in helpers: continue
        prev = [t for p, t in tags if p < m.start() and t & 7 == 2 and t > 7]
        if prev: msgtype.setdefault(prev[-1] >> 3, helpers[m.group(1)])
    enumr = {}
    for i, (p, t) in enumerate(tags):
        if t & 7 != 0 or t < 8: continue
        q = tags[i+1][0] if i + 1 < len(tags) else len(mer)
        seg = mer[p:q]
        m = re.search(r'if \(\(?\w+(?:\[0\])? - (0x[0-9a-f]+|\d+)\)? < (0x[0-9a-f]+|\d+)\)', seg)
        if m: enumr.setdefault(t >> 3, (num(m.group(1)), num(m.group(2)))); continue
        m = re.search(r'if \(\w+(?:\[0\])? < (0x[0-9a-f]+|\d+)\) \{', seg)
        if m and 'FUN_140a99100' in seg: enumr.setdefault(t >> 3, (0, num(m.group(1))))
    fields = []
    lines = ser.split('\n')
    for idx, ln in enumerate(lines):
        m = re.search(r'(FUN_\w+)\((0x[0-9a-f]+|\d+),', ln)
        if not m or m.group(1) not in W: continue
        f = num(m.group(2)); t = W[m.group(1)]
        rep = any('do {' in lines[j] for j in range(max(0, idx-3), idx))
        # has bit
        hb = None
        for j in range(idx-1, max(0, idx-6), -1):
            h = re.search(r'\(param_1 \+ (0x[0-9a-f]+|\d+)\)( >> (0x[0-9a-f]+|\d+))? & (1|0x[0-9a-f]+)\) != 0', lines[j])
            if h:
                off = num(h.group(1)); b = num(h.group(3)) if h.group(3) else 0
                if not h.group(3): b = num(h.group(4)).bit_length()-1
                hb = off * 8 + b; break
        if t == 'message': t = msgtype.get(f, 'UNKNOWN')
        label = 'repeated' if rep else ('required' if hb in req else 'optional')
        if t == 'int32' and f in enumr: t = 'enum%d_%d' % enumr[f]
        fields.append((f, label, t))
    out.append((name, fields))
for name, fields in out:
    print('message', name.split('::')[-1] if '::gcb::' in name else 'mms.'+name.split('::')[-1], '{')
    for f, l, t in sorted(set(fields)):
        print(f'  {l} {t} f{f} = {f};')
    print('}')
