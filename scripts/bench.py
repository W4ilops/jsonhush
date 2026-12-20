#!/usr/bin/env python3
"""Time one jsonhush run per generated fixture and report peak memory.

usage: python3 -I scripts/bench.py PATH-TO-RELEASE-BINARY [--pseudonyms] [--runs N]

Standard library only, synthetic fixtures only, no network. Each fixture is
piped to the binary's stdin and stdout goes to the null device, so the time
includes process startup, reading, masking, verification and writing.

Default mode runs four 8 MiB fixtures through `jsonhush`. `--pseudonyms` runs five
fixtures through `jsonhush --pseudonyms`: repeated strings, one long string,
distinct strings and two saturated alphabets.

Fixtures are written to the pipe in 1 MiB chunks, so the launcher never holds
a whole 8 MiB fixture. Peak memory is the child's ru_maxrss from wait4, in KiB
on Linux. The kernel reports the larger of the child's own peak and the
launcher's resident size at exec, so each line also carries `floor_kib`: the
same measurement for `jsonhush --version`, which must exit 0 or the run stops
before printing a line for that fixture. A `peak_kib` close to `floor_kib` says
nothing about the child.

With --runs N each fixture is run N times; `seconds` is the median and
`peak_kib` the largest value seen. The default is one run, no warm-up.
"""
import os
import signal
import statistics
import subprocess
import sys
import time

CAP = 8 * 1024 * 1024
# The longest string body that pseudonym mode accepts.
BODY_CAP = 4 * 1024 * 1024
DISTINCT_STRINGS = 262_144


CHUNK = 1 << 20


class Fixture:
    """A fixture is described by its pieces and written in small chunks.

    `unit` and `repeats` are printed; `chunks()` yields the bytes in order.
    """

    def __init__(self, unit, repeats, chunks, size):
        self.unit, self.repeats, self.chunks, self.size = unit, repeats, chunks, size


def repeated(unit, head, tail, size=CAP):
    """`head`, then `unit` as often as fits below `size`, then `tail`."""
    repeats = (size - len(head) - len(tail)) // len(unit)

    def chunks():
        yield head
        per_chunk = max(CHUNK // len(unit), 1)
        block = unit * per_chunk
        left = repeats
        while left >= per_chunk:
            yield block
            left -= per_chunk
        yield unit * left
        yield tail

    return Fixture(unit, repeats, chunks, len(head) + repeats * len(unit) + len(tail))


def whole(unit, repeats, data):
    return Fixture(unit, repeats, lambda: iter([data]), len(data))


def numbered(width, count):
    """`count` distinct strings of `width` decimal digits, in 4096-string chunks."""

    def chunks():
        yield b"["
        for first in range(0, count, 4096):
            last = min(first + 4096, count)
            part = b",".join(b'"%0*d"' % (width, n) for n in range(first, last))
            yield (b"," if first else b"") + part
        yield b"]"

    size = 2 + count * (width + 2) + (count - 1)
    return Fixture(b'"%%0%dd",' % width, count, chunks, size)


def alphabet(chars, label):
    """Every character once, as its own one-character string."""
    items = [b'"' + c.encode("utf-8") + b'"' for c in chars]
    return whole(label, len(items), b"[" + b",".join(items) + b"]")


RAW_ASCII = [chr(c) for c in range(0x20, 0x7F) if chr(c) not in '"\\']
# The two-byte alphabet of jsonhush's pseudonym mode, 608 scalars.
TWO_BYTE = [
    chr(c)
    for lo, hi in [
        (0xC0, 0xD6), (0xD8, 0xF6), (0xF8, 0x2AF), (0x3B1, 0x3C9),
        (0x430, 0x44F), (0x5D0, 0x5EA), (0x627, 0x63A), (0x641, 0x64A),
    ]
    for c in range(lo, hi + 1)
]

# name, function returning a Fixture. Fixtures are built one at a time.
FIXTURES = [
    ("ascii", lambda: repeated(b"a", b'"', b'"')),
    ("unicode", lambda: repeated("\u4e2d".encode("utf-8"), b'"', b'"')),
    ("short-strings", lambda: repeated(b'"ab",', b"[", b"1]")),
    ("numbers", lambda: repeated(b"12,", b"[", b"1]")),
]

PSEUDONYM_FIXTURES = [
    ("repeated", lambda: repeated(b'"ab",', b"[", b"1]")),
    ("long", lambda: repeated(b"a", b'["', b'"]', BODY_CAP + 4)),
    ("distinct", lambda: numbered(7, DISTINCT_STRINGS)),
    ("saturated-ascii", lambda: alphabet(RAW_ASCII, b'"<printable ASCII>",')),
    ("saturated-two-byte", lambda: alphabet(TWO_BYTE, b'"<two-byte letter>",')),
]


def run_child(args, chunks):
    """Return (exit code, seconds, peak KiB, delivered).

    `chunks` is an iterable of byte strings written to the child's stdin.
    delivered is False when the child closed its stdin before everything was
    written, even if it then exited with status 0.

    The child is waited for in exactly one place, the `wait4` in the last
    `finally`, and never through Popen's own poll, wait or kill, which could
    reap it first. If the writer raises, the child is killed there (the signal
    works on a running child and on one that exited and is not yet reaped) and
    the writer's exception is the one that propagates.
    """
    delivered = True
    start = time.perf_counter()
    with open(os.devnull, "wb") as null:
        child = subprocess.Popen(
            args, stdin=subprocess.PIPE, stdout=null, stderr=subprocess.DEVNULL
        )
        try:
            try:
                for chunk in chunks:
                    child.stdin.write(chunk)
            except BrokenPipeError:
                delivered = False
            finally:
                try:
                    child.stdin.close()
                except BrokenPipeError:
                    delivered = False
        except BaseException:
            os.kill(child.pid, signal.SIGKILL)
            raise
        finally:
            _, status, usage = os.wait4(child.pid, 0)
            seconds = time.perf_counter() - start
            exit_code = os.waitstatus_to_exitcode(status)
            # wait4 bypassed Popen, so its own bookkeeping must be told that
            # the child is gone; otherwise Popen warns about a running child.
            child.returncode = exit_code
    return exit_code, seconds, usage.ru_maxrss, delivered


def measure(binary, flags, fixture, runs):
    """Median seconds and largest peak over `runs` runs of one fixture."""
    times, peaks = [], []
    for _ in range(runs):
        code, seconds, peak, delivered = run_child([binary, *flags], fixture.chunks())
        if not delivered:
            return code, None, None, False
        times.append(seconds)
        peaks.append(peak)
        if code != 0:
            break
    return code, statistics.median(times), max(peaks), True


def main(argv):
    flags, runs, binary = [], 1, None
    args = iter(argv[1:])
    for arg in args:
        if arg == "--pseudonyms":
            flags = ["--pseudonyms"]
        elif arg == "--runs":
            runs = int(next(args, "0"))
        elif binary is None and not arg.startswith("-"):
            binary = arg
        else:
            runs = 0
    if binary is None or runs < 1:
        sys.exit("usage: bench.py PATH-TO-RELEASE-BINARY [--pseudonyms] [--runs N]")
    if not sys.platform.startswith("linux"):
        sys.exit("peak memory in KiB is only defined here for Linux")
    fixtures = PSEUDONYM_FIXTURES if flags else FIXTURES
    for name, make in fixtures:
        fixture = make()
        floor_code, _, floor, _ = run_child([binary, "--version"], [])
        if floor_code != 0:
            sys.exit(f"{name}: the --version baseline exited with {floor_code}")
        code, seconds, peak, delivered = measure(binary, flags, fixture, runs)
        if not delivered:
            sys.exit(f"{name}: the child did not consume the whole fixture (exit {code})")
        print(
            f"{name} unit={fixture.unit!r} repeats={fixture.repeats} bytes={fixture.size} "
            f"exit={code} seconds={seconds:.4f} peak_kib={peak} floor_kib={floor}"
        )
        if code != 0:
            sys.exit(f"{name}: jsonhush exited with {code}")
        del fixture


if __name__ == "__main__":
    main(sys.argv)
