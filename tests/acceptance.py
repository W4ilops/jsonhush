"""Black-box checks of the jsonhush binary. Run via bash check.sh.

Every subprocess run goes through `run()`, so the final count covers check()
and pseudo() alike. Expectations are computed here, independently of the Rust
code.
"""
import json
import random
import re
import subprocess
import sys
import tempfile
from pathlib import Path

exe = Path(sys.argv[1]).resolve()
count = 0
LEAKS = (b"PRIVATE", b"panicked", b"SECRET")


def run(data, args, timeout):
    """Run the binary once and count the run."""
    global count
    count += 1
    return subprocess.run([exe, *args], input=data, capture_output=True, timeout=timeout)


def check(data, code, expected=b"", args=()):
    """Exit status, exact stdout and no leaked text in stderr.

    `expected=None` checks the exit status and the diagnostics only.
    """
    p = run(data, args, 10)
    if (p.returncode != code or (expected is not None and p.stdout != expected) or
            any(s in p.stderr for s in LEAKS)):
        raise SystemExit(f"run {count} failed: exit={p.returncode}, "
                         f"stdout={p.stdout[:80]!r}, stderr={p.stderr[:80]!r}")

sample = b'{\r\n\t"key": "PRIVATE",\r\n}'
masked = b'{\r\n\t"xxx": "xxxxxxx",\r\n}'
check(sample, 0, masked)
check(b'["x",true,false,null,-15.09e+3]', 0, b'["y",true,false,null,-20.10e+0]', ["-"])
check(b'["a",,"SECRET"]', 0, b'["x",,"xxxxxx"]')
check(b'["a"', 0, b'["x"')
check(b'{"a" 42}', 0, b'{"x" 10}')
check(b'["a" "b"]', 0, b'["x" "x"]')
# Escapes and non-ASCII text are masked, see the Unicode checks below.
for bad in (b"", b"{}", b'"PRIVATE', b'"\xff"',
            b'["a",,PRIVATE]', b'["a",01]', b'"a\tb"', b' ' * (8*1024*1024+1)):
    check(bad, 3)

# Unicode and escapes keep their byte length and layout.
check('["é","中","😀","مرحبا"]'.encode(), 0, '["ä","一","😁","äääää"]'.encode())
check(b'"a\\n"', 0, b'"x\\/"')
check('{\r\n\t"名前": "Zoë 😀",\r\n}'.encode(), 0,
      '{\r\n\t"一一": "xxäx😁",\r\n}'.encode())
check(rb'["a\"b","\\","\/","\u0041","\u00E9","\ud83d\ude00","\uD83C\uDF89"]', 0,
      rb'["x\/x","\/","\\","\u0078","\u00e4","\ud83d\ude01","\ud83d\ude00"]')
check(b'["a",,"\\u00e9"]', 0, b'["x",,"\\u00e4"]')
check('["e\u0301", "\u200d"]'.encode(), 0, '["xä", "一"]'.encode())
# Malformed strings are refused whole, also after an earlier syntax error.
for bad in (b'"\\x"', b'"\\u12"', b'"\\u12g4"', b'"\\ud800"', b'"\\udc00"',
            b'"\\ud83d\\u0041"', b'"\\ud83d"', b'"\\ud83d\\ud83d"',
            b'"\xc3"', b'"\xc3("', b'"\xe3\x81"', b'"\xf0\x9f\x98"', b'"\xed\xa0\x80"',
            b'"\xc0\x80"', b'"\xf4\x90\x80\x80"', b'"\x80"', b'"a\x01"', b'"\\',
            b'["a",,"PRIVATE\xff"]', b'["a" "PRIVATE\\ud800"]', b'["a",] "\xf0\x9f\x98"',
            b'[1 2 "PRIVATE\\q"]'):
    check(bad, 3)

# Random strings against an independent model of the masking policy.
FILL = {1: ("x", "y"), 2: ("\u00e4", "\u00f6"), 3: ("\u4e00", "\u4e8c"),
        4: ("\U0001f600", "\U0001f601")}
SHORT = {'"': '"', "\\": "\\", "/": "/", "\b": "b", "\f": "f", "\n": "n", "\r": "r", "\t": "t"}

def fill(ch):
    main, alt = FILL[len(ch.encode())]
    return alt if ch == main else main

def units(ch):
    data = ch.encode("utf-16-le")
    return [int.from_bytes(data[i:i + 2], "little") for i in range(0, len(data), 2)]

def spell(rnd, ch):
    """Return (source text, expected masked text) for one scalar."""
    forms = ["u"]
    if ch >= " " and ch not in '"\\':
        forms.append("raw")
    if ch in SHORT:
        forms.append("short")
    form = rnd.choice(forms)
    if form == "raw":
        return ch, fill(ch)
    if form == "short":
        return "\\" + SHORT[ch], "\\\\" if ch == "/" else "\\/"
    case = rnd.choice(["x", "X"])
    src = "".join("\\u" + format(u, "04" + case) for u in units(ch))
    return src, "".join("\\u" + format(u, "04x") for u in units(fill(ch)))

POOL = ("abcxyz 09~{}[],:" + '"\\/\b\f\n\r\t\x00\x1f\x7f' + "éüàçــ" + "ا" + "中文日本語한" +
        "\u0301\u200d\u2028\u0085\ufeff\uffff" + "😀😁🎉𠀀\U0010ffff")
rnd = random.Random(2)
for _ in range(250):
    pairs = [spell(rnd, rnd.choice(POOL)) for _ in range(rnd.randint(1, 8))]
    src = "".join(a for a, _ in pairs)
    want = "".join(b for _, b in pairs)
    check(f'["{src}"]'.encode(), 0, f'["{want}"]'.encode())
    if rnd.random() < 0.3:  # corrupt one byte inside the string: refused whole
        data = bytearray(f'["a","{src}"]'.encode())
        at = rnd.randint(6, len(data) - 3)
        data[at:at] = rnd.choice([b"\xff", b"\xc3", b"\x01", b"\\q", b"\xed\xa0\x80"])
        # Inserting after a lone backslash can still leave a valid document, so
        # only count a refusal when the model also says the result is invalid.
        try:
            probe = bytes(data).decode("utf-8")
            json.loads(probe, strict=True)
            continue
        except (UnicodeDecodeError, ValueError):
            check(bytes(data), 3)
# --pseudonyms. The seed is fresh on every run, so the checks are properties of
# an independent model, never exact bytes. The default mode is unchanged.
check(b'["ab","cd","ab"]', 0, b'["xx","xx","xx"]')
for bad_args in (["--pseudonyms", "--pseudonyms"], ["--pseudonyms", "a", "b"],
                 ["--pseudonyms", "--help"], ["--help", "--pseudonyms"],
                 ["--pseudonyms", "-x"], ["--pseudonym"]):
    check(b'["a"]', 2, args=bad_args)
for impossible in (b'["PRIVATE/","PRIVATE\\/"]', b'{"\\/":1,"/":2}',
                   b'["a",,"x/" "x\\/"'):
    check(impossible, 3, args=["--pseudonyms"])
    check(impossible, 0, expected=None)  # the default mode takes it
for bad in (b"[]", b'["a","a","b\\q"]', b'["a","a","\\ud800"]', b'["a","a","\xff"]',
            b'["a","a","b', b'["a",,"a","x\ty"]', b'["a" "a" @'):
    check(bad, 3, args=["--pseudonyms"])
check(b' ' * (8 * 1024 * 1024 + 1), 3, args=["--pseudonyms"])

STRING = re.compile(rb'"((?:[^"\\]|\\.)*)"', re.S)

def strings_of(data):
    return [json.loads(b'"' + m.group(1) + b'"') for m in STRING.finditer(data)]

def pseudo(data, code=0, args=("--pseudonyms",)):
    """Run pseudonym mode; stdout must be empty unless it succeeds."""
    p = run(data, args, 30)
    if (p.returncode != code or (code != 0 and p.stdout) or
            any(s in p.stderr for s in LEAKS)):
        raise SystemExit(f"run {count} failed: exit={p.returncode}, "
                         f"stdin={data[:80]!r}, stderr={p.stderr[:80]!r}")
    return p.stdout

def relations(src, out):
    """Equality of decoded strings in both directions over every occurrence,
    every scalar changed at its position, same UTF-8 widths, same length."""
    if len(src) != len(out):
        raise SystemExit(f"length changed: {src[:80]!r}")
    a, b = strings_of(src), strings_of(out)
    if len(a) != len(b):
        raise SystemExit(f"string count changed: {src[:80]!r}")
    forward, backward = {}, {}
    for x, y in zip(a, b):
        if len(x) != len(y) or any(c == d or len(c.encode()) != len(d.encode())
                                   for c, d in zip(x, y)):
            raise SystemExit(f"scalar rule broken: {x!r} -> {y!r}")
        if forward.setdefault(x, y) != y or backward.setdefault(y, x) != x:
            raise SystemExit(f"equality broken: {x!r} -> {y!r}")

relations(b'["alice","bob","alice"]', pseudo(b'["alice","bob","alice"]'))
tight = b"[" + b",".join(b'"' + bytes([c]) + b'"' for c in range(0x20, 0x7f)
                         if c not in b'"\\') + b"]"  # 93 keys, 93 pseudonyms
relations(tight, pseudo(tight))
check(b"[" + b",".join(b'"' + bytes([c]) + b'"' for c in range(0x20, 0x80)
                       if c not in b'"\\') + b"]", 3, args=["--pseudonyms"])
relations(b'["\\b","\\t","\\n","\\f","\\r","\\"","\\\\","\\/"]',
          pseudo(b'["\\b","\\t","\\n","\\f","\\r","\\"","\\\\","\\/"]'))
for pseudo_sample in (b'["a",,"a" "b" "a"]', b'{"k" "v" "k": "v",', b'["a" "b"',
               '["e\u0301","\\u00e9","\u00e9","e\\u0301"]'.encode(),
               b'["\\ud83d\\ude00","\xf0\x9f\x98\x80","\\ud83d\\ude01"]'):
    relations(pseudo_sample, pseudo(pseudo_sample))

POOL2 = 'abxy /\\"\n\t' + "éü中日😀𠀀"

def spell_form(rnd, ch):
    forms = ["u"]
    if ch >= " " and ch not in '"\\':
        forms.append("raw")
    if ch in SHORT:
        forms.append("short")
    form = rnd.choice(forms)
    if form == "raw":
        return ch, form
    if form == "short":
        return "\\" + SHORT[ch], form
    case = rnd.choice(["x", "X"])
    return "".join("\\u" + format(u, "04" + case) for u in units(ch)), form

rnd = random.Random(3)
for _ in range(150):
    texts, spelled, slash_forms = [], [], {}
    for _ in range(rnd.randint(2, 7)):
        if texts and rnd.random() < 0.35:
            text = rnd.choice(texts)
        else:
            text = "".join(rnd.choice(POOL2) for _ in range(rnd.randint(0, 4)))
            texts.append(text)
        body = ""
        for at, ch in enumerate(text):
            src, form = spell_form(rnd, ch)
            body += src
            if ch == "/":
                slash_forms.setdefault((text, at), set()).add(form)
        spelled.append(body)
    doc = ("[" + ",".join('"' + s + '"' for s in spelled) + "]").encode()
    if not any(texts):
        pseudo(doc, 3)  # nothing to mask
    elif any({"raw", "short"} <= forms for forms in slash_forms.values()):
        pseudo(doc, 3)  # a raw and an escaped slash cannot get one pseudonym
    else:
        relations(doc, pseudo(doc))
check(b"", 2, args=["--unknown"])
with tempfile.TemporaryDirectory() as folder:
    path = Path(folder) / "PRIVATE.json"
    check(b"", 1, args=[path])
    path.write_bytes(sample)
    check(b"", 0, masked, [path])
    if path.read_bytes() != sample:
        raise SystemExit("input modified")
print(f"{count} CLI runs checked")
