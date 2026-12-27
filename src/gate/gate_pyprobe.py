"""Records what Python functions return, for `codeos gate`.

Loaded into the project's own test run with `pytest -p gate_pyprobe`. Every function of the
files in GATE_FILES is wrapped as its module is imported (the source is not touched); each
distinct input is written once with its result, as one JSON line, to GATE_OUT.<pid>. The old
and the new version run the same tests, and the gate joins the two files on function and
input. With GATE_GEN=<n>, each recorded call is also repeated n times with one argument
changed, the same way in both versions.

Values are rendered without calling any method of the project, so looking never changes what
is looked at.

What makes a program answer differently by itself is held still, so that every run sees the
same: each test starts at GATE_NOW and time passes only as it sleeps (see `_now`), and every
source of random numbers starts again from the test's name. Environment: GATE_ROOT, GATE_FILES (JSON list, relative to the root), GATE_OUT,
GATE_GEN, GATE_FOCUS, GATE_NOW (seconds), GATE_LINES (the changed line ranges by file), GATE_LIMIT (distinct inputs per function), GATE_SECONDS (budget of generated calls).

With GATE_MODE=reach nothing is wrapped: each function of those files only notes that it was
entered, and the run says which tests reach which of them. GATE_SELECT (a file with a JSON list
of tests) runs those tests only, in that order; GATE_FIRST (JSON list of test files) runs them
before the others. With GATE_MODE=checks the run says how many checks each passing test made: the
`assert`s and calls such as `assertEqual` in the project's test files. At GATE_DEADLINE seconds the run ends by itself after the test it is in.
"""
import ast
import builtins
import copy
import dis
import functools
import hashlib
import importlib.abc
import importlib.machinery
import importlib.util
import inspect
import itertools
import json
import os
import random
import _random
import re
import signal
import sys
import threading
import time
import types
import typing

import pytest

ROOT = os.path.realpath(os.environ.get("GATE_ROOT", "."))
FILES = {os.path.join(ROOT, f): f for f in json.loads(os.environ.get("GATE_FILES", "[]"))}
GEN = int(os.environ.get("GATE_GEN", "0"))
LIMIT = int(os.environ.get("GATE_LIMIT", "2000"))
# The changed functions; a few calls of the others in their files are
# recorded too: they show what a difference does to their callers.
FOCUS = set(json.loads(os.environ.get("GATE_FOCUS", "[]")))
# Those of them that both versions have.
MAKE = set(json.loads(os.environ.get("GATE_MAKE", "[]")))
GEN_INPUTS = 40
# At the end, for the changed functions: calls with one argument of a kept call changed, and
# calls put together from values seen elsewhere and from type hints.
MORE = 60
MADE = 40
REACH = os.environ.get("GATE_MODE") == "reach"
COUNT = os.environ.get("GATE_MODE") == "checks"
DEADLINE = float(os.environ.get("GATE_DEADLINE", "0"))
_started = time.perf_counter()
GEN_BUDGET = float(os.environ.get("GATE_SECONDS", "60"))
NOW = int(os.environ.get("GATE_NOW", "0"))
OUT = os.environ.get("GATE_OUT", "")
SELECT = os.environ.get("GATE_SELECT", "")
FIRST = json.loads(os.environ.get("GATE_FIRST", "[]"))
# Which lines changed is not the same in both versions, and what a program does with its
# environment (keeps it, prints it, gives it to a child) would show that.
_changed_lines = json.loads(os.environ.get("GATE_LINES", "{}"))
for _name in [n for n in os.environ if n.startswith("GATE_")]:
    del os.environ[_name]
SHOW = 400
NODES = 800
DEPTH = 7

_out = None
_lock = threading.RLock()
_tl = threading.local()
_seen = {}
_seen_gen = {}
_calls = {}
# Looking is counted, not timed, so that both versions stop at the same call: the values looked
# at in all, and those for each function.
_looked = [0]
_cost = {}
_gen_off = set()
_gen_done = {}
_gen_used = [0.0]
_test = [""]
_raw_time = time.perf_counter
_raw_open = open


def write(row):
    global _out
    with _lock:
        if _out is None or _out[0] != os.getpid():
            _out = (os.getpid(), _raw_open("%s.%d" % (OUT, os.getpid()), "a", encoding="utf-8", errors="backslashreplace"))
        _out[1].write(json.dumps(row) + "\n")
        _out[1].flush()


def digest(text):
    return hashlib.blake2b(text.encode("utf-8", "surrogatepass"), digest_size=10).hexdigest()


# ---- the clock and the random numbers ----

class _Held:
    """Stands in for a built-in function. An object, not a function: a class that keeps one
    as an attribute would turn a function into a method."""

    def __init__(self, raw, do):
        self.__name__ = self.__qualname__ = raw.__name__
        self.__module__ = raw.__module__
        self.__doc__ = raw.__doc__
        self.do = do

    def __call__(self, *args, **kwargs):
        return self.do(*args, **kwargs)

    def __repr__(self):
        return "<built-in function %s>" % self.__name__

    def __reduce__(self):
        return self.__name__


class _hold:
    test = 0            # counts the tests; 0 while they are collected
    began = 0.0
    reads = 0
    free = False        # the clock runs again


_raw_monotonic = time.monotonic
_raw_sleep = time.sleep
_raw_urandom = os.urandom
HELD_READS = 20000      # a loop that waits for the clock to move
HELD_SECONDS = 5.0      # a test that waits for something else


def _slept():
    test, seconds = getattr(_tl, "slept", (0, 0.0))
    return seconds if test == _hold.test else 0.0


def _passed(since, seconds):
    """This thread has waited: only its own clock moves, so that no thread changes what
    another one reads. A little more than asked, as a real one."""
    _tl.slept = (_hold.test, max(_slept(), since + max(seconds, 0) + 0.001))


def _now():
    """The time in ns. A test that reads it very often or takes long waits for it to pass."""
    past = _slept()
    if not _hold.free:
        _hold.reads += 1
        if _hold.reads > HELD_READS or (_hold.test and _raw_monotonic() - _hold.began > HELD_SECONDS):
            _hold.free = True
    if _hold.free:
        past = max(past, _raw_monotonic() - _hold.began)
    return NOW * 10 ** 9 + 123456000 + int(past * 10 ** 6) * 1000


def _hold_clock():
    if importlib.util.find_spec("time_machine"):
        return      # it writes into the built-in functions themselves
    raw = types.SimpleNamespace(**{n: getattr(time, n, None) for n in ("localtime", "gmtime", "ctime", "asctime", "strftime", "clock_gettime", "clock_gettime_ns")})

    def seconds():
        return _now() / 1e9

    def sleep(secs):
        since = _slept()
        _raw_sleep(secs)
        _passed(since, float(secs))

    do = {
        "time": seconds,
        "time_ns": _now,
        "sleep": sleep,
        "localtime": lambda secs=None: raw.localtime(seconds() if secs is None else secs),
        "gmtime": lambda secs=None: raw.gmtime(seconds() if secs is None else secs),
        "ctime": lambda secs=None: raw.ctime(seconds() if secs is None else secs),
        "asctime": lambda *t: raw.asctime(*t or (raw.localtime(seconds()),)),
        "strftime": lambda f, *t: raw.strftime(f, *t or (raw.localtime(seconds()),)),
    }
    if raw.clock_gettime:
        do["clock_gettime"] = lambda c: seconds() if c == time.CLOCK_REALTIME else raw.clock_gettime(c)
        do["clock_gettime_ns"] = lambda c: _now() if c == time.CLOCK_REALTIME else raw.clock_gettime_ns(c)
    for n, f in do.items():
        setattr(time, n, _Held(getattr(time, n), f))

    # datetime.now reads the system's clock in C. The class must stay the same object, so its
    # two methods are changed in place; date.today and datetime.today ask time.time.
    import ctypes
    import datetime
    import gc
    import warnings
    cls = datetime.datetime
    fields = next(x for x in gc.get_referents(cls.__dict__) if type(x) is dict)
    at = cls.__dict__["fromtimestamp"]

    def now(cls, tz=None):
        return at.__get__(None, cls)(seconds(), tz)

    def utcnow(cls):
        if sys.version_info >= (3, 12):
            warnings.warn("datetime.datetime.utcnow() is deprecated and scheduled for removal in a future version. Use timezone-aware objects to represent datetimes in UTC: datetime.datetime.now(datetime.UTC).", DeprecationWarning, stacklevel=2)
        return at.__get__(None, cls)(seconds(), datetime.timezone.utc).replace(tzinfo=None)

    fields["now"] = classmethod(now)
    fields["utcnow"] = classmethod(utcnow)
    ctypes.pythonapi.PyType_Modified(ctypes.py_object(cls))

    import asyncio
    raw_wait = asyncio.sleep

    @functools.wraps(raw_wait)
    async def wait(delay, *args, **kwargs):
        since = _slept()
        value = await raw_wait(delay, *args, **kwargs)
        _passed(since, float(delay))
        return value

    asyncio.sleep = asyncio.tasks.sleep = wait


_entropy = _random.Random(0)


def _hold_random():
    """os.urandom and what is made of it (uuid4, secrets, SystemRandom, names of temporary
    files, a Random without a seed) give the same bytes in every run."""
    def urandom(size):
        if type(size) is not int or size <= 0:
            return _raw_urandom(size)
        return _entropy.getrandbits(size * 8).to_bytes(size, "little")

    os.urandom = random._urandom = _Held(_raw_urandom, urandom)
    raw_seed = random.Random.seed

    @functools.wraps(raw_seed)
    def seed(self, a=None, version=2):
        raw_seed(self, _entropy.getrandbits(256) if a is None else a, version)

    random.Random.seed = seed
    random.seed = random._inst.seed
    if hasattr(os, "register_at_fork"):
        # A child must not make the names and ids its parent makes.
        os.register_at_fork(after_in_child=lambda: _entropy.seed(int.from_bytes(_raw_urandom(32), "little")))


def _start_test(name):
    _hold.test += 1
    _hold.began, _hold.reads, _hold.free = _raw_monotonic(), 0, False
    _entropy.seed(int(digest(name), 16))
    random.seed(0)
    import tempfile
    tempfile._name_sequence = None
    numpy = sys.modules.get("numpy.random")
    if numpy is not None:
        try:
            numpy.seed(0)
        except Exception:
            pass


def _random_state():
    """Where the shared random numbers are: an input that no argument shows."""
    numpy = sys.modules.get("numpy.random")
    try:
        other = numpy.get_state()[1:3] if numpy is not None else None
        return random.getstate(), other and (other[0].tobytes(), other[1])
    except Exception:
        return None


# ---- rendering ----

ADDRESS = re.compile(r"\b0x[0-9a-fA-F]{6,}\b")
# The folder of this run's project, home and temporary files; the other runs have another.
OWN = os.path.dirname(ROOT)
# Where a changed file says something of itself (a traceback, a warning): the line moves with
# every line added above it.
LINE = re.compile(r"(<gate>/%s/(?:%s)(?::|\"?,? line ))\d+" % (re.escape(os.path.basename(ROOT)), "|".join(map(re.escape, FILES.values()))))


def plain(text):
    """Without the places that are others in every run: folders and addresses."""
    if OWN in text and len(OWN) > 1:
        text = LINE.sub(r"\1", text.replace(OWN, "<gate>"))
    return re.sub(r" at 0x[0-9a-fA-F]{6,}", " at 0x", text) if " at 0x" in text else text
_getattribute = object.__getattribute__


def _type_name(t):
    m = type.__getattribute__(t, "__module__") if isinstance(t, type) else "?"
    q = type.__getattribute__(t, "__qualname__")
    return q if m == "builtins" else "%s.%s" % (m, q)


def _slots(t):
    names = []
    for c in type.__getattribute__(t, "__mro__"):
        s = c.__dict__.get("__slots__", ())
        for n in (s,) if isinstance(s, str) else tuple(s):
            if n not in ("__dict__", "__weakref__"):
                names.append((c, "_%s%s" % (c.__name__.lstrip("_"), n) if n.startswith("__") and not n.endswith("__") else n))
    return names


def _state(o):
    """The fields of an object, read without its own __getattr__ or properties."""
    fields = {}
    try:
        d = _getattribute(o, "__dict__")
        if isinstance(d, dict):
            for k in list(dict.keys(d)):
                fields[str(k)] = dict.get(d, k)
    except Exception:
        pass
    for c, n in _slots(type(o)):
        m = c.__dict__.get(n)
        if type(m) is types.MemberDescriptorType:
            try:
                fields[n] = m.__get__(o, type(o))
            except AttributeError:
                pass
    return fields


class Render:
    """The text of a value. `cut` tells that some of it is not in the text."""

    def __init__(self, nodes=NODES, depth=DEPTH):
        self.nodes = 0
        self.open = {}
        self.most = (nodes, depth)
        self.cut = False

    def many(self, items, d):
        out, items = [], iter(items)
        for i, x in enumerate(items):
            if i >= max(200, self.most[0] // 100) or self.nodes > self.most[0]:
                out.append("...%s" % self.rest(itertools.chain([x], items)))
                break
            out.append(self.one(x, d))
        return out

    def rest(self, items):
        """What is left of a long list: a hash when it is plain values."""
        h, n = hashlib.md5(), 0
        for x in items:
            for y in x if type(x) is tuple else (x,):
                if n > 200000 or y is not None and type(y) not in (str, int, bool, float, bytes):
                    self.cut = True
                    return ""
                n += 1
                h.update(plain(repr(y)).encode("utf-8", "surrogatepass"))
        return h.hexdigest()[:12]

    def one(self, o, d=0):
        self.nodes += 1
        t = type(o)
        if o is None or t is bool or t is int:
            try:
                return repr(o)
            except ValueError:
                return "int:" + hex(o)
        if t is float or t is complex:
            return repr(o)
        if t is str or t is bytes:
            if len(o) <= 2000:
                return repr(o)
            whole = plain(o if t is str else o.decode("latin-1"))
            return "%r...(%d, %s)" % (o[:200], len(whole), hashlib.md5(whole.encode("utf-8", "surrogatepass")).hexdigest())
        if self.nodes > self.most[0] or d > self.most[1]:
            self.cut = True
            return "<%s ...>" % _type_name(t)
        if isinstance(o, type):
            return "<class %s>" % _type_name(o)
        if t is _Held:
            return "<function %s>" % o.__name__
        if isinstance(o, _random.Random) and not isinstance(o, random.SystemRandom):
            return "%s(state %s)" % (_type_name(t), digest(repr(_random.Random.getstate(o)))[:8])
        if t in (types.FunctionType, types.BuiltinFunctionType, types.MethodType, functools.partial, types.MethodDescriptorType, types.WrapperDescriptorType):
            f = o.func if t is functools.partial else o
            return "<function %s>" % getattr(f, "__qualname__", "?")
        if t is types.ModuleType:
            return "<module %s>" % o.__name__
        if id(o) in self.open:
            return "<cycle %d>" % (len(self.open) - self.open[id(o)])
        self.open[id(o)] = len(self.open)
        try:
            return self.compound(o, t, d + 1)
        except (KeyboardInterrupt, SystemExit):
            raise
        except BaseException as e:
            return "<%s, not readable: %s>" % (_type_name(t), type(e).__name__)
        finally:
            del self.open[id(o)]

    def compound(self, o, t, d):
        if t is list:
            return "[%s]" % ", ".join(self.many(list.__iter__(o), d))
        if t is tuple:
            return "(%s,)" % ", ".join(self.many(o, d))
        if t is set or t is frozenset:
            return "%s{%s}" % (t.__name__, ", ".join(sorted(self.many(list(o), d))))
        if t is dict:
            items = list(dict.items(o))
            most = max(200, self.most[0] // 100)
            out = ["%s: %s" % (self.one(k, d), self.one(v, d)) for k, v in items[:most]]
            if len(items) > most:
                out.append("...%s" % self.rest(items[most:]))
            return "{%s}" % ", ".join(out)
        if isinstance(o, BaseException):
            return "%s(%s)" % (_type_name(t), ", ".join(self.many(BaseException.args.__get__(o), d)))
        if isinstance(o, (types.GeneratorType, types.CoroutineType, types.AsyncGeneratorType)):
            return "<generator %s>" % o.__qualname__
        base = ""
        for b, name in ((dict, "dict"), (list, "list"), (tuple, "tuple"), (str, "str"), (bytes, "bytes"), (int, "int"), (float, "float"), (set, "set"), (frozenset, "frozenset")):
            if isinstance(o, b):
                if b is dict:
                    inner = {k: dict.__getitem__(o, k) for k in list(dict.keys(o))}
                    base = self.one(inner, d) if inner else "{}"
                elif b in (str, bytes, int, float):
                    base = b.__repr__(o)
                else:
                    base = self.one(b(b.__iter__(o)), d)
                break
        fields = _state(o)
        if fields:
            shown = ", ".join("%s=%s" % (k, self.one(v, d)) for k, v in fields.items() if not k.startswith("__gate"))
            return "%s(%s)" % (_type_name(t), "; ".join(x for x in (base, shown) if x))
        if base:
            return "%s(%s)" % (_type_name(t), base)
        if type.__getattribute__(t, "__module__") in ("_thread", "threading", "_weakref", "weakref", "_io", "_socket", "sqlite3"):
            return "<%s>" % _type_name(t)
        # A C or standard library value: its own repr, without addresses.
        own = type.__getattribute__(t, "__repr__")
        if type(own) is types.WrapperDescriptorType or type.__getattribute__(t, "__module__").split(".")[0] in sys.stdlib_module_names if hasattr(sys, "stdlib_module_names") else True:
            return ADDRESS.sub("0x", repr(o))[:4000]
        return "<%s>" % _type_name(t)


def render(o):
    return Render().one(o)


class _TooBig(Exception):
    pass


class _Bounded(dict):
    """What deepcopy has copied so far. It asks for every object, so this is where a copy that
    drags in half the program (a syntax tree with links to its parents) is given up."""
    asked = 0

    def get(self, key, default=None):
        self.asked += 1
        if self.asked > 20000:
            raise _TooBig()
        return dict.get(self, key, default)


def _copied(value):
    return copy.deepcopy(value, _Bounded())


def render_call(names, args, kwargs):
    r = Render()
    parts = []
    for i, a in enumerate(args):
        n = names[i] if i < len(names) else "*%d" % i
        parts.append("%s=%s" % (n, r.one(a)))
    for k in sorted(kwargs):
        parts.append("%s=%s" % (k, r.one(kwargs[k])))
    _looked[0] += r.nodes
    return parts


# ---- recording ----

ROOM = 500
_room = [0, 0]          # how many use it, and the limit before


class _Room:
    """More stack for the probe's own work. A program that recurses until Python stops it must
    fail as it does by itself: with the stack full the probe looks at nothing, and before
    Python 3.9 going on there would end the whole process."""

    def __enter__(self):
        self.ok = False
        with _lock:
            try:
                if not _room[0]:
                    _room[1] = sys.getrecursionlimit()
                    # Refused when the stack is nearly full.
                    sys.setrecursionlimit(_room[1])
                    sys.setrecursionlimit(_room[1] + ROOM)
                _room[0] += 1
                self.ok = True
            except RecursionError:
                pass
        return self.ok

    def __exit__(self, *_):
        if self.ok:
            with _lock:
                _room[0] -= 1
                if not _room[0]:
                    try:
                        sys.setrecursionlimit(_room[1])
                    except RecursionError:
                        pass

EFFECTS = {"os.remove", "os.rename", "os.mkdir", "os.rmdir", "os.chmod", "os.chown", "os.link", "os.symlink", "os.truncate", "os.system", "os.exec", "os.fork", "os.posix_spawn", "os.kill", "os.putenv", "os.unsetenv",
           "subprocess.Popen", "socket.connect", "socket.bind", "socket.sendto", "shutil.rmtree", "shutil.move", "shutil.copyfile", "shutil.copytree", "ftplib.connect", "smtplib.connect", "sqlite3.connect", "webbrowser.open", "signal.pthread_kill"}


def _audit(event, args):
    # The names here are gone already when the interpreter ends.
    if EFFECTS is None or event not in EFFECTS and event != "open":
        return
    if getattr(_tl, "quiet", False):
        return
    if event == "open":
        path, mode, flags = args
        writes = (isinstance(mode, str) and any(c in mode for c in "wax+")) or (mode is None and isinstance(flags, int) and flags & (os.O_WRONLY | os.O_RDWR | os.O_CREAT))
        if not writes or path == os.devnull:
            return
    if getattr(_tl, "gen", False):
        _tl.blocked = True
        raise PermissionError("the gate allows no effects in generated calls")
    for s in getattr(_tl, "effects", ()):
        s.append(event)


class _Late(BaseException):
    pass


def _late(*_):
    raise _Late()


STRINGS = ["", " ", "a", "0", "-1", "\n", "\t x", "None", "é", "日本", "'", '"', "\\", "a b", "A", "%s", "{}", "<b>", "&", "/", "..", "#", "1.5", "1e9", "\x00"]


def _leaves(o, path, out, d=0):
    if len(out) > 60 or d > 4:
        return
    t = type(o)
    if t in (str, int, float, bool, bytes):
        out.append(path)
    elif t in (list, tuple):
        out.append(path)
        for i, x in enumerate(o[:8]):
            _leaves(x, path + (i,), out, d + 1)
    elif t is dict:
        out.append(path)
        for k in list(o)[:8]:
            _leaves(o[k], path + (k,), out, d + 1)


def _mutate(v, rng):
    t = type(v)
    if t is bool:
        return not v
    if t is int:
        return rng.choice([0, 1, -1, v + 1, v - 1, -v, v * 10, v * 1000 + 7, 2 ** 31, 2 ** 63])
    if t is float:
        return rng.choice([0.0, -v, v / 3, v * 1e6, 1e-9, float("inf"), float("nan"), v + 0.5])
    if t is str or t is bytes:
        s = v if t is str else v.decode("latin-1")
        n = len(s)
        i, j = rng.randrange(n + 1), rng.randrange(n + 1)
        i, j = min(i, j), max(i, j)
        extra = rng.choice(STRINGS)
        r = rng.choice([s[:i] + extra + s[i:], s[:i] + s[j:], s[:j] + s[i:], s[:i] + extra + s[j:], s[i:j], s.swapcase(), s + s, s[::-1], extra, re.sub(r"\d+", lambda m: str(int(m.group()[:18]) + 1), s), " " + s, s + "\n"])
        return r if t is str else r.encode("latin-1", "replace")
    if t in (list, tuple):
        x = list(v)
        if not x:
            return v
        i = rng.randrange(len(x))
        x = rng.choice([[], x[:i] + x[i + 1:], x[:i] + [x[i]] + x[i:], x[::-1], x[:1], x + x])
        return t(x)
    if t is dict:
        if not v:
            return v
        drop = rng.choice(list(v))
        return {k: x for k, x in v.items() if k != drop}
    return v


def _replaced(o, path, rng):
    if not path:
        return _mutate(o, rng)
    k = path[0]
    if type(o) is tuple:
        return o[:k] + (_replaced(o[k], path[1:], rng),) + o[k + 1:]
    o = copy.copy(o)
    o[k] = _replaced(o[k], path[1:], rng)
    return o


def _generate(fn, raw, key, args, kwargs, first, defaults, times=GEN, salt=""):
    """Calls `raw` again with one argument changed, the same change in both versions."""
    rng = random.Random(digest(fn + key + salt))
    leaves = []
    for i, a in enumerate(args[first:]):
        _leaves(a, (0, i + first), leaves)
    for k in sorted(kwargs):
        _leaves(kwargs[k], (1, k), leaves)
    given = set(kwargs) | set(raw.__code__.co_varnames[:len(args)])
    flips = [n for n in defaults if n not in given]
    if not leaves and not flips:
        return
    main = hasattr(signal, "setitimer") and threading.current_thread() is threading.main_thread()
    for _ in range(times):
        if _gen_used[0] > GEN_BUDGET or fn in _gen_off:
            return
        t0 = _raw_time()
        try:
            a, kw = _copied((args, kwargs))
            pick = rng.randrange(len(leaves) + len(flips))
            if pick < len(leaves):
                p = leaves[pick]
                if p[0] == 0:
                    a = a[:p[1]] + (_replaced(a[p[1]], p[2:], rng),) + a[p[1] + 1:]
                else:
                    kw[p[1]] = _replaced(kw[p[1]], p[2:], rng)
            else:
                n = flips[pick - len(leaves)]
                kw[n] = _mutate(defaults[n], rng)
        except Exception:
            _gen_off.add(fn)
            return
        _try(fn, lambda: _call(fn, raw, a, kw), "gen", main)
        _gen_used[0] += _raw_time() - t0


def _try(fn, call, source, main):
    """One call the gate makes itself: no effects, two seconds at most."""
    _tl.gen, _tl.blocked, _tl.ran, _tl.outer = source, False, set(), fn
    old = None
    try:
        if main:
            old = signal.signal(signal.SIGALRM, _late)
            signal.setitimer(signal.ITIMER_REAL, 2.0)
        try:
            call()
        except _Late:
            _gen_off.add(fn)
        except (KeyboardInterrupt, MemoryError):
            raise
        except BaseException:
            pass
    finally:
        if main:
            try:
                signal.setitimer(signal.ITIMER_REAL, 0)
            except _Late:
                pass
            signal.signal(signal.SIGALRM, old or signal.SIG_DFL)
        _tl.gen, _tl.blocked, _tl.ran = False, False, None


def _begin(fn, raw, args, kwargs):
    """The rendered input, or None when this call is not to be recorded."""
    if getattr(_tl, "quiet", False):
        return None
    n = _calls.get(fn, 0)
    limit, calls = (LIMIT, LIMIT * 5) if not FOCUS or fn in FOCUS else (30, 90)
    if n > calls or _cost.get(fn, 0) > calls * 120:
        return None
    _calls[fn] = n + 1
    seen = _seen.setdefault(fn, set())
    if len(seen) >= limit:
        return None
    with _Room() as is_room:
        return _look(fn, raw, args, kwargs, seen, limit) if is_room else None


def _look(fn, raw, args, kwargs, seen, limit):
    _tl.quiet = True
    try:
        looked = _looked[0]
        before = render_call(raw.__code__.co_varnames, args, kwargs)
        _cost[fn] = _cost.get(fn, 0) + _looked[0] - looked
        text = plain(", ".join(before))
        key = digest(text)
        # A generated call, which may have no effects, does not stand in for a real one.
        if key in seen:
            return None
        if getattr(_tl, "gen", False):
            made = _seen_gen.setdefault(fn, set())
            if key in made or len(made) >= limit:
                return None
            made.add(key)
        else:
            seen.add(key)
            if fn in _lacking and len(seen) > MADE:
                _lacking.discard(fn)
            if _lacking and len(seen) <= 4 and len(text) < 20000:
                _keep_values(before, raw, args, kwargs)
        return before, text, key, _random_state()
    except RecursionError:
        return None
    finally:
        _tl.quiet = False


# ---- calls for changed functions that few tests call ----

_wrapped = {}
_said = set()
_kept = {}
_lacking = set(MAKE) if GEN else set()
_by_name = {}
_by_type = {}
_copying = [0.0]


def _keep_values(before, raw, args, kwargs):
    """Remembers what the tests pass around, by parameter name and by class."""
    if _copying[0] > 10:
        return
    t0 = _raw_time()
    names = raw.__code__.co_varnames
    values = [(names[i] if i < len(names) else "*", a) for i, a in enumerate(args)] + [(k, kwargs[k]) for k in sorted(kwargs)]
    for text, (name, v) in zip(before, values):
        places = [_by_name.setdefault(name, {})] if name not in ("self", "cls", "*") else []
        if type(v).__module__ != "builtins" and not isinstance(v, type):
            places.append(_by_type.setdefault(type(v), {}))
        places = [p for p in places if len(p) < 6 and text not in p]
        if places:
            try:
                v = _copied(v)
            except (KeyboardInterrupt, SystemExit):
                raise
            except BaseException:
                continue
            for p in places:
                p[text] = v
    _copying[0] += _raw_time() - t0


def _keep_call(fn, args, kwargs):
    if fn in MAKE and GEN and len(_kept.setdefault(fn, [])) < 12 and not getattr(_tl, "gen", False) and not getattr(_tl, "quiet", False):
        with _Room() as is_room:
            _tl.quiet = True
            try:
                if is_room:
                    _kept[fn].append(_copied((args, kwargs)))
            except (KeyboardInterrupt, SystemExit):
                raise
            except BaseException:
                pass
            finally:
                _tl.quiet = False


def _call(fn, raw, args, kwargs):
    """Calls and records; a generator is read, a coroutine is run as far as it goes alone."""
    if inspect.isgeneratorfunction(raw):
        for _ in itertools.islice(_wrapped[fn][0](*args, **kwargs), 500):
            pass
    elif inspect.iscoroutinefunction(raw):
        c = _wrapped[fn][0](*args, **kwargs)
        try:
            c.send(None)
            _tl.blocked = True
        except StopIteration:
            pass
        finally:
            c.close()
    else:
        _record(fn, raw, args, kwargs)


class _NoValue(Exception):
    pass


def _owner(raw):
    """The class a method is defined in."""
    o = sys.modules.get(raw.__module__)
    for part in raw.__qualname__.split(".")[:-1]:
        o = getattr(o, part, None)
    return o if isinstance(o, type) else None


def _of_class(cls, depth):
    """Objects of a class: those the tests used, else one made from its constructor's hints."""
    have = [v for t, vs in _by_type.items() if issubclass(t, cls) for v in vs.values()]
    if have or depth > 1 or cls.__module__ == "builtins" or cls.__module__.split(".")[0] in getattr(sys, "stdlib_module_names", ("pathlib", "os", "io", "socket", "threading", "subprocess")):
        return have
    if inspect.isabstract(cls):
        return []
    try:
        init = inspect.signature(cls)
        return [cls(**{n: v[0] for n, v in _candidates(init, _hints(cls.__init__), depth + 1).items() if init.parameters[n].default is inspect.Parameter.empty})]
    except Exception:
        return []


def _hints(f):
    try:
        return typing.get_type_hints(f)
    except Exception:
        pass
    # One name that is only imported for type checkers spoils them all: read them one by one.
    known = getattr(f, "__globals__", {})

    class Seen(dict):
        def __missing__(self, name):
            if name in known or hasattr(builtins, name):
                raise KeyError(name)
            return next(t for t in _by_type if t.__name__ == name)
    out = {}
    for n, h in getattr(f, "__annotations__", {}).items():
        try:
            out[n] = eval(h, known, Seen()) if isinstance(h, str) else h
        except Exception:
            pass
    return out


def _of_hint(h, depth=0):
    origin, args = getattr(h, "__origin__", None), getattr(h, "__args__", None) or ()
    simple = {bool: [True, False], int: [1, 0, 2, -1, 7, 100], float: [1.5, 0.0, -2.0, 1e6], bytes: [b"a", b"", b"hello world"], type(None): [None], None: [None]}
    if isinstance(h, type) and h in simple or h is None:
        return simple[h]
    if h is str:
        return list(dict.fromkeys([v for vs in _by_name.values() for v in vs.values() if type(v) is str][:6] + ["a", "", "hello world", "12", "A-b_c d"]))
    if depth > 3:
        return []
    if origin is typing.Union or type(h).__name__ == "UnionType":
        return [v for a in args for v in _of_hint(a, depth + 1)]
    if type(h).__name__ in ("_LiteralGenericAlias", "_Literal"):
        return list(args or getattr(h, "__values__", ()))
    if isinstance(h, typing.TypeVar):
        return _of_hint(h.__bound__ or (h.__constraints__ or (str,))[0], depth + 1)
    kind = origin if isinstance(origin, type) else h if isinstance(h, type) else None
    if kind is None:
        return []
    name = kind.__name__
    if name in ("list", "List", "Sequence", "Iterable", "Collection", "MutableSequence", "Iterator", "set", "Set", "frozenset", "AbstractSet"):
        x = _of_hint(args[0], depth + 1) if args and args[0] is not str else ["a", "b", "hello world"] if args else [1, 2, 3]
        make = kind if kind in (set, frozenset) else iter if name == "Iterator" else set if "Set" in name else list
        return [make(x[:n]) for n in (2, 0, 1, 4)] if x else []
    if kind is tuple:
        if len(args) == 2 and args[1] is Ellipsis:
            x = _of_hint(args[0], depth + 1)
            return [tuple(x[:n]) for n in (2, 0, 1)]
        each = [_of_hint(a, depth + 1) for a in args]
        return [tuple(e[i % len(e)] for e in each) for i in range(3)] if each and all(each) else []
    if name in ("dict", "Dict", "Mapping", "MutableMapping"):
        k, v = [_of_hint(a, depth + 1) for a in args] if len(args) == 2 else (["a", "b"], [1, 2])
        return [dict(list(zip(k, v))[:n]) for n in (2, 0, 1)] if k and v else []
    if any(c.__name__ == "Enum" for c in kind.__mro__):
        return list(kind)[:8]
    return _of_class(kind, depth)


def _candidates(signature, hints, depth=0):
    """Values for each parameter: the ones it was seen with, what its hint allows, its default."""
    out = {}
    for n, p in signature.parameters.items():
        if p.kind in (p.VAR_POSITIONAL, p.VAR_KEYWORD):
            continue
        values = list(_by_name.get(n, {}).values()) + (_of_hint(hints[n], depth) if n in hints else [])
        if p.default is not p.empty:
            values.append(p.default)
            if type(p.default) is bool:
                values.append(not p.default)
        if not values:
            raise _NoValue(n)
        out[n] = values
    return out


def _made_calls():
    """After the tests: more calls of the changed functions, the same ones in both versions."""
    budget = _raw_time() + (max(2.0, DEADLINE * 0.15) if DEADLINE else 20.0)
    main = hasattr(signal, "setitimer") and threading.current_thread() is threading.main_thread()
    for fn in sorted(MAKE & set(_wrapped)):
        _, raw, first, defaults = _wrapped[fn]
        _test[0] = ""
        _start_test(fn)
        for n, (args, kwargs) in enumerate(list(_kept.get(fn, []))):
            if _raw_time() < budget:
                _generate(fn, raw, "more", args, kwargs, first, defaults, max(1, MORE // len(_kept[fn])), str(n))
        if "<locals>" in raw.__qualname__ or len(_seen.get(fn, ())) > MADE or fn in _gen_off:
            continue
        owner = _owner(raw) if "." in raw.__qualname__ else None
        name = raw.__name__
        ready = {}

        def prepare():
            try:
                signature = inspect.signature(raw)
                ready["signature"] = signature.replace(parameters=list(signature.parameters.values())[first:])
                ready["values"] = _candidates(ready["signature"], _hints(raw))
            except _NoValue as e:
                ready["no"] = str(e)
        _try(fn, prepare, "made", main)
        if "values" not in ready:
            if "no" in ready and not _seen.get(fn):
                write({"no": fn, "why": "the gate has no value for its parameter %s" % ready["no"]})
            continue
        signature, values = ready["signature"], ready["values"]
        rng = random.Random(digest(fn))
        for _ in range(MADE):
            if _raw_time() > budget or fn in _gen_off:
                break
            pick = {n: v[rng.randrange(len(v))] for n, v in values.items() if signature.parameters[n].default is inspect.Parameter.empty or rng.random() < 0.5}
            at = rng.random()

            def call():
                args, kwargs = [], {}
                if first:
                    if owner is None:
                        return
                    of = inspect.getattr_static(owner, name, None)
                    if isinstance(of, classmethod) or name in ("__new__", "__init_subclass__"):
                        args.append(owner)
                    elif name == "__init__":
                        args.append(owner.__new__(owner))
                    else:
                        have = _of_class(owner, 0)
                        if not have:
                            return
                        args.append(_copied(have[int(at * len(have))]))
                for n, v in _copied(pick).items():
                    if signature.parameters[n].kind is inspect.Parameter.POSITIONAL_ONLY:
                        args.append(v)
                    else:
                        kwargs[n] = v
                _call(fn, raw, tuple(args), kwargs)
            _try(fn, call, "made", main)
        if not _seen.get(fn) and not _seen_gen.get(fn):
            write({"no": fn, "why": "the gate could make no %s to call it on" % owner.__name__ if owner else "no call the gate made came to an answer"})


def _finish(*args):
    with _Room() as is_room:
        if is_room:
            _write_record(*args)


def _write_record(fn, raw, at, args, kwargs, out, effects, whole=True):
    """`whole`: nothing else ran between the call and its answer."""
    before, text, key, drawn = at
    gen = getattr(_tl, "gen", False)
    if gen and getattr(_tl, "blocked", False):
        # What the gate's own refusal made of it is not an answer.
        return
    _tl.quiet = True
    try:
        after = render_call(raw.__code__.co_varnames, args, kwargs)
        changed = [x for x, y in zip(after, before) if x != y]
        if changed:
            out += " ; then " + ", ".join(changed)
        if effects:
            out += " ; effects " + ", ".join(sorted(set(effects)))
        left = _random_state()
        if drawn and left and drawn[1] is None:
            left = (left[0], None)      # numpy was imported meanwhile
        moved = drawn != left
        if moved and whole:
            out += " ; random numbers left at " + digest(repr(left))[:8]
        out = plain(out)
        row = {"fn": fn, "k": key, "in": text[:SHOW], "v": digest(out), "out": out[:SHOW], "src": gen or "real", "t": _test[0]}
        if moved:
            row["s"] = digest(repr(drawn))
        ran = getattr(_tl, "ran", None)
        if gen and ran and _tl.outer == fn:
            # Lines only this call has run count when the other version was given it too.
            row["ran"] = sorted(ran)
        if effects:
            row["fx"] = sorted(set(effects))
        write(row)
    except RecursionError:
        pass
    finally:
        _tl.quiet = False


def _effects_open():
    stack = getattr(_tl, "effects", None)
    if stack is None:
        stack = _tl.effects = []
    mine = []
    stack.append(mine)
    return stack, mine


def _shown(call):
    with _Room() as is_room:
        _tl.quiet = True
        try:
            return call() if is_room else "<no stack left to look>"
        finally:
            _tl.quiet = False


def _record(fn, raw, args, kwargs):
    at = _begin(fn, raw, args, kwargs)
    if at is None:
        return _run(fn, raw, args, kwargs)
    stack, mine = _effects_open()
    try:
        try:
            value = _run(fn, raw, args, kwargs)
        finally:
            stack.remove(mine) if mine in stack else None
    except _Late:
        raise
    except BaseException as e:
        _finish(fn, raw, at, args, kwargs, "raises " + _shown(lambda: render(e)), mine)
        raise
    _finish(fn, raw, at, args, kwargs, "returns " + _shown(lambda: render(value)), mine)
    return value


def wrap(fn, first, seen=True):
    """`seen`: a decorator or another module may look at it (not a plain function in a function)."""
    def deco(raw):
        call = wrapped(fn, first, raw) if isinstance(raw, types.FunctionType) else raw
        if seen and call is not raw:
            try:
                # For decorators that look at the function itself and not at what it wraps.
                call.__signature__ = inspect.signature(raw)
            except (ValueError, TypeError):
                pass
            call.__defaults__, call.__kwdefaults__ = raw.__defaults__, raw.__kwdefaults__
        return call
    return deco


def wrapped(fn, first, raw):
    other = bool(FOCUS) and fn not in FOCUS
    if other and _calls.get(fn, 0) > 90:
        return raw
    if inspect.isasyncgenfunction(raw):
        if fn in MAKE and fn not in _said:
            _said.add(fn)
            write({"no": fn, "why": "async generators are not recorded"})
        return raw
    if inspect.iscoroutinefunction(raw):
        @functools.wraps(raw)
        async def call(*args, **kwargs):
            _keep_call(fn, args, kwargs)
            at = _begin(fn, raw, args, kwargs)
            if at is None:
                return await raw(*args, **kwargs)
            try:
                value = await raw(*args, **kwargs)
            except BaseException as e:
                _finish(fn, raw, at, args, kwargs, "raises " + _shown(lambda: render(e)), [], False)
                raise
            _finish(fn, raw, at, args, kwargs, "returns " + _shown(lambda: render(value)), [], False)
            return value
        _wrapped[fn] = (call, raw, first, {})
        return call
    if inspect.isgeneratorfunction(raw):
        @functools.wraps(raw)
        def call(*args, **kwargs):
            _keep_call(fn, args, kwargs)
            at = _begin(fn, raw, args, kwargs)
            if at is None:
                return (yield from raw(*args, **kwargs))
            items = []

            def note(x):
                if len(items) < 500:
                    items.append(_shown(lambda: render(x)))
            end = "stopped early"
            it = raw(*args, **kwargs)
            try:
                try:
                    x = next(it)
                    while True:
                        note(x)
                        try:
                            sent = yield x
                        except GeneratorExit:
                            it.close()
                            raise
                        except BaseException as e:
                            x = it.throw(e)
                        else:
                            x = next(it) if sent is None else it.send(sent)
                except StopIteration as e:
                    end = "end " + _shown(lambda: render(e.value))
                    return e.value
                except GeneratorExit:
                    raise
                except BaseException as e:
                    end = "raises " + _shown(lambda: render(e))
                    raise
            finally:
                _finish(fn, raw, at, args, kwargs, "yields [%s] %s" % (", ".join(items), end), [], False)
        _wrapped[fn] = (call, raw, first, {})
        return call
    defaults = {}
    if GEN and (not FOCUS or fn in FOCUS):
        try:
            for p in inspect.signature(raw).parameters.values():
                if type(p.default) in (bool, int, str, float) and p.kind in (p.POSITIONAL_OR_KEYWORD, p.KEYWORD_ONLY):
                    defaults[p.name] = p.default
        except Exception:
            pass


    @functools.wraps(raw)
    def call(*args, **kwargs):
        if other and _calls.get(fn, 0) > 90:
            # Enough is known of a function that did not change.
            return raw(*args, **kwargs)
        if GEN and (not FOCUS or fn in FOCUS) and not getattr(_tl, "gen", False) and not getattr(_tl, "quiet", False) and fn not in _gen_off and _gen_done.get(fn, 0) < GEN_INPUTS:
            fresh = len(_seen.get(fn, ()))
            kept = None
            with _Room() as is_room:
                _tl.quiet = True
                try:
                    if is_room:
                        kept = _copied((args, kwargs))
                        key = digest(plain(", ".join(render_call(raw.__code__.co_varnames, args, kwargs))))
                except (KeyboardInterrupt, SystemExit):
                    raise
                except BaseException:
                    kept = None
                finally:
                    _tl.quiet = False
            try:
                return _record(fn, raw, args, kwargs)
            finally:
                if kept is None:
                    _gen_done[fn] = _gen_done.get(fn, 0) + 5
                elif len(_seen.get(fn, ())) > fresh:
                    _gen_done[fn] = _gen_done.get(fn, 0) + 1
                    if fn in MAKE and len(_kept.setdefault(fn, [])) < 12:
                        _kept[fn].append(kept)
                    _generate(fn, raw, key, kept[0], kept[1], first, defaults)
        return _record(fn, raw, args, kwargs)
    _wrapped[fn] = (call, raw, first, defaults)
    return call


# ---- wrapping modules as they are imported ----

SKIP = {"__getattribute__", "__getattr__", "__setattr__", "__delattr__", "__del__", "__hash__", "__instancecheck__", "__subclasscheck__", "__reduce__", "__reduce_ex__", "__deepcopy__", "__copy__", "__getstate__", "__setstate__", "__sizeof__", "__class_getitem__"}


# Parts of a changed line that run or not by themselves (`b` in `a or b`) are numbered from here
# on, on top of their line.
PART = 1000000


class Wrapper(ast.NodeTransformer):
    def __init__(self, rel):
        self.rel = rel
        self.stack = []
        self.parts = {}

    def part(self, whole, node, n):
        """The call that notes that this part of a changed line ran, or None for other lines."""
        lines = range(getattr(node, "lineno", 0), getattr(node, "end_lineno", None) or getattr(node, "lineno", 0))
        line = next((i for i in itertools.chain(lines, [lines.stop]) if i in CHANGED.get(self.rel, ())), None)
        if REACH or line is None:
            return None
        while line + PART * n in self.parts:
            n += 1
        self.parts[line + PART * n] = digest("%s %s" % (".".join(x for x, _ in self.stack), whole))
        return ast.Call(func=ast.Name("__gate_part__", ast.Load()), args=[ast.Constant(self.rel), ast.Constant(line + PART * n)], keywords=[])

    def noted(self, whole, node, n=1):
        call = self.part(whole, node, n)
        if call is None:
            return node
        one = ast.Subscript(ast.Tuple([call, node], ast.Load()), ast.Constant(1) if sys.version_info >= (3, 9) else ast.Index(ast.Constant(1)), ast.Load())
        for n in (one, one.value, one.slice, call, *ast.walk(call)):
            ast.copy_location(n, node)
        return ast.fix_missing_locations(one)

    def whole(self, node):
        return "" if REACH or self.rel not in CHANGED else ast.dump(node)

    def visit_IfExp(self, node):
        text = self.whole(node)
        self.generic_visit(node)
        node.body, node.orelse = self.noted(text + " then", node.body), self.noted(text + " else", node.orelse)
        return node

    def visit_BoolOp(self, node):
        text = self.whole(node)
        self.generic_visit(node)
        node.values = node.values[:1] + [self.noted("%s %d" % (text, i), v) for i, v in enumerate(node.values[1:], 1)]
        return node

    def visit_ListComp(self, node):
        text = self.whole(node)
        self.generic_visit(node)
        node.elt = self.noted(text, node.elt)
        return node

    visit_SetComp = visit_GeneratorExp = visit_ListComp

    def visit_DictComp(self, node):
        text = self.whole(node)
        self.generic_visit(node)
        node.value = self.noted(text, node.value)
        return node

    def visit_If(self, node):
        """And whatever else can have its statements on its own line."""
        text = self.whole(node)
        self.generic_visit(node)
        for name in ("body", "orelse", "finalbody"):
            of = getattr(node, name, None)
            if of and isinstance(of, list) and of[0].lineno == node.lineno:
                call = self.part("%s %s" % (text, name), of[0], 1)
                if call is not None:
                    note = ast.Expr(call)
                    for n in ast.walk(note):
                        ast.copy_location(n, of[0])
                    of.insert(0, note)
        return node

    visit_While = visit_For = visit_AsyncFor = visit_With = visit_AsyncWith = visit_Try = visit_ExceptHandler = visit_If

    def visit_arg(self, node):
        return node     # a type hint can be kept as text

    def visit_AnnAssign(self, node):
        if node.value is not None:
            node.value = self.visit(node.value)
        return node

    def visit_ClassDef(self, node):
        self.stack.append((node.name, True))
        self.generic_visit(node)
        self.stack.pop()
        return node

    def visit_FunctionDef(self, node):
        in_class = bool(self.stack) and self.stack[-1][1]
        name = ".".join([n for n, _ in self.stack] + [node.name])
        self.stack.append((node.name, False))
        returns, node.returns = node.returns, None
        self.generic_visit(node)
        node.returns = returns
        self.stack.pop()
        decorated = [d.id if isinstance(d, ast.Name) else d.attr if isinstance(d, ast.Attribute) else "" for d in node.decorator_list]
        # Accessors that share one name are told apart.
        kind = next((d for d in decorated if d in ("setter", "deleter")), "")
        fn = "%s::%s%s" % (self.rel, name, "." + kind if kind else "")
        if REACH:
            hit = ast.Expr(_hit_call(fn))
            for n in ast.walk(hit):
                ast.copy_location(n, node)
            node.body.insert(0 if ast.get_docstring(node, clean=False) is None else 1, hit)
            return node
        if node.name in SKIP or "overload" in decorated:
            return node
        first = 1 if in_class and "staticmethod" not in decorated else 0
        deco = ast.Call(func=ast.Name("__gate_wrap__", ast.Load()), args=[ast.Constant(fn), ast.Constant(first), ast.Constant(bool(node.decorator_list) or not any(not c for _, c in self.stack))], keywords=[])
        for n in ast.walk(deco):
            ast.copy_location(n, node)
        node.decorator_list.append(deco)
        return node

    visit_AsyncFunctionDef = visit_FunctionDef

    def visit_Lambda(self, node):
        text = self.whole(node)
        self.generic_visit(node)
        node.body = self.noted(text, node.body)
        if REACH:
            inside = "<module>" if all(c for _, c in self.stack) else ".".join(n for n, _ in self.stack)
            node.body = ast.Subscript(ast.Tuple([_hit_call("%s::%s" % (self.rel, inside)), node.body], ast.Load()), ast.Constant(1) if sys.version_info >= (3, 9) else ast.Index(ast.Constant(1)), ast.Load())
            ast.fix_missing_locations(node)
        return node


def _hit_call(name):
    return ast.Call(func=ast.Name("__gate_hit__", ast.Load()), args=[ast.Constant(name)], keywords=[])


# What was entered since the test began; import, collection and shared fixtures have their own.
_entered = [set()]


def _hit(name):
    _entered[-1].add(name)


def _reached(key, names):
    """Which changed functions `key` entered (a test, or the start of the names of the tests it
    serves), and whether it entered another one of their files."""
    if names:
        write({"reach": key, "fns": sorted(n for n in names if n in FOCUS or n.endswith("::<module>")), "files": sorted({n.split("::")[0] for n in names})})


class Loader(importlib.machinery.SourceFileLoader):
    def get_code(self, fullname):
        path = self.get_filename(fullname)
        data = self.get_data(path)
        tree = ast.parse(data, path)
        rel = FILES[os.path.realpath(path)]
        wrapper = Wrapper(rel)
        wrapper.visit(tree)
        code = compile(tree, path, "exec", dont_inherit=True)
        if REACH:
            return code
        _watch_code(code, rel)
        _trace_strays()
        _code_lines(code, _code.setdefault(rel, set()))
        if wrapper.parts:
            _code[rel].update(wrapper.parts)
            write({"parts": rel, "of": {str(n): d for n, d in wrapper.parts.items()}})
        return code

    def exec_module(self, module):
        rel = FILES[os.path.realpath(self.path)]
        if not REACH:
            super().exec_module(module)
            _trace_strays()
            define(rel, module)
            return
        # What runs while a module loads is there for every test after it.
        write({"loads": rel, "by": _test[0]})
        _entered.append(set())
        try:
            super().exec_module(module)
        finally:
            _reached("", _entered.pop())


HIDDEN = {"__builtins__", "__cached__", "__file__", "__loader__", "__spec__", "__path__", "__package__", "__name__", "__doc__", "__annotations__", "__annotate__", "__annotate_func__", "__conditional_annotations__", "__dict__", "__weakref__", "__warningregistry__", "__module__", "__firstlineno__", "__static_attributes__", "__qualname__", "__annotations_cache__"}


def _signature(f):
    parts = []
    for p in inspect.signature(f).parameters.values():
        star = {p.VAR_POSITIONAL: "*", p.VAR_KEYWORD: "**", p.KEYWORD_ONLY: "kw "}.get(p.kind, "")
        parts.append(star + p.name + ("" if p.default is p.empty else "=" + render(p.default)))
    return "def(%s)" % ", ".join(parts)


def _defined(v, module, r):
    f = v.__func__ if isinstance(v, (staticmethod, classmethod)) else v
    if isinstance(f, types.FunctionType):
        return type(v).__name__ + " " + _signature(f)
    if isinstance(v, property):
        return "property"
    return r.one(v)


def _imports(rel, module):
    """The names a module only imports: 2 from outside the project, 1 from inside. A package's
    `__init__.py` imports names to offer them, so there they are its own."""
    if rel.endswith("__init__.py"):
        return {}
    try:
        with _raw_open(module.__file__, "rb") as f:
            tree = ast.parse(f.read())
    except (OSError, SyntaxError, ValueError, TypeError, AttributeError):
        return {}
    out, own, todo = {}, module.__name__.split(".")[0], list(tree.body)
    while todo:
        n = todo.pop()
        if isinstance(n, (ast.If, ast.Try)):
            todo.extend(n.body + n.orelse + [x for h in getattr(n, "handlers", []) for x in h.body] + getattr(n, "finalbody", []))
        elif isinstance(n, (ast.Import, ast.ImportFrom)):
            for a in n.names:
                of = a.name if isinstance(n, ast.Import) else n.module or ""
                out[a.asname or a.name.split(".")[0]] = 1 if getattr(n, "level", 0) or of.split(".")[0] == own else 2
    return out


def define(rel, module):
    """What the module defines: constants with their values, functions and methods with their
    parameters and defaults, classes with their bases. Type hints and docstrings are left out."""
    _tl.quiet = True
    try:
        rows, cut = {}, set()

        def add(name, v):
            r = Render(60000, 12)
            try:
                rows[name] = _defined(v, module, r)
            except (KeyboardInterrupt, SystemExit):
                raise
            except BaseException as e:
                rows[name] = "<not readable: %s>" % type(e).__name__
                r.cut = True
            if r.cut:
                cut.add(name)

        def of_class(name, v, d):
            rows[name] = "class(%s)" % ", ".join(_type_name(b) for b in type.__getattribute__(v, "__bases__"))
            for n, x in list(type.__getattribute__(v, "__dict__").items()):
                if n in HIDDEN or type(x) is types.MemberDescriptorType or type(x) is types.GetSetDescriptorType or n.startswith("_abc_"):
                    continue
                if d < 5 and isinstance(x, type) and type.__getattribute__(x, "__module__") == module.__name__:
                    of_class(name + "." + n, x, d + 1)
                else:
                    add(name + "." + n, x)

        for name, v in list(vars(module).items()):
            if name in HIDDEN:
                continue
            if isinstance(v, type) and type.__getattribute__(v, "__module__") == module.__name__:
                of_class(name, v, 0)
            else:
                add(name, v)
        imports = _imports(rel, module)
        for name, text in rows.items():
            text = plain(text)
            write({"fn": "%s::%s" % (rel, name), "k": "def", "in": "", "v": digest(text), "out": text[:SHOW], "src": "def", "t": "", "imp": imports.get(name, 0), "cut": name in cut})
    finally:
        _tl.quiet = False


class Finder(importlib.abc.MetaPathFinder):
    busy = False

    def find_spec(self, name, path, target=None):
        for f in sys.meta_path:
            if f is self or not hasattr(f, "find_spec"):
                continue
            spec = f.find_spec(name, path, target)
            if spec is None:
                continue
            if spec.origin and os.path.realpath(spec.origin) in FILES and spec.origin.endswith(".py"):
                spec.loader = Loader(name, spec.origin)
            return spec
        return None


# ---- which lines ran ----

_lines = {}


_code = {}


def _code_lines(code, into):
    into.update(n for _, _, n in code.co_lines() if n) if hasattr(code, "co_lines") else into.update(n for _, n in dis.findlinestarts(code) if n)
    for c in code.co_consts:
        if isinstance(c, types.CodeType):
            _code_lines(c, into)


# The changed lines of each file: only the code that holds one is watched, and only until its
# changed lines have all run, so that the rest keeps its speed.
CHANGED = {f: {n for a, b in of for n in range(a, b + 1)} for f, of in _changed_lines.items()}
_left = {}


# Before Python 3.12 watching slows every call in the process. It is on while a changed function
# runs, and all the time only for the code in `_stray`, which runs in no such call.
_stray = set()
_own = {}       # changed function: its code and that of its comprehensions
_trace = [None]


def _watch_code(code, rel, name="", owner=None):
    own = set()
    if hasattr(code, "co_lines"):
        own.update(n for _, _, n in code.co_lines() if n)
    else:
        own.update(n for _, n in dis.findlinestarts(code) if n)
    own &= CHANGED.get(rel, own)
    if own:
        _left[code] = own
        if hasattr(sys, "monitoring"):
            sys.monitoring.set_local_events(4, code, sys.monitoring.events.LINE)
        elif owner:
            _own.setdefault(owner, []).append(code)
        else:
            _stray.add(code)
    for c in code.co_consts:
        if isinstance(c, types.CodeType):
            if c.co_name in ("<listcomp>", "<setcomp>", "<dictcomp>", "<genexpr>"):
                _watch_code(c, rel, name, owner)
                continue
            inner = (name + "." if name else "") + c.co_name
            fn = "%s::%s" % (rel, inner)
            known = fn in FOCUS and c.co_name not in SKIP and not c.co_flags & (inspect.CO_GENERATOR | inspect.CO_COROUTINE | inspect.CO_ASYNC_GENERATOR)
            _watch_code(c, rel, inner, fn if known else None)


def _run(fn, raw, args, kwargs):
    if _trace[0] is None or fn not in _own or sys.gettrace() is not None:
        return raw(*args, **kwargs)
    if not any(_left.get(c) for c in _own[fn]):
        del _own[fn]
        return raw(*args, **kwargs)
    sys.settrace(_trace[0])
    try:
        return raw(*args, **kwargs)
    finally:
        sys.settrace(None)


def _line_ran(code, number):
    """Whether this line needs no more looking at."""
    return _note(FILES.get(code.co_filename) or FILES.get(os.path.realpath(code.co_filename)), number)


def _note(rel, number):
    if getattr(_tl, "ran", None) is None:
        _lines.setdefault(rel, set()).add(number)
        return True
    # In a call of the gate's own. It stays on: a test may still come here.
    if number not in _lines.get(rel, ()):
        _tl.ran.add((rel, number))
    return False


def _watch_lines():
    mon = getattr(sys, "monitoring", None)
    if mon is not None:
        mon.use_tool_id(4, "codeos gate")
        mon.register_callback(4, mon.events.LINE, lambda code, number: mon.DISABLE if _line_ran(code, number) else None)
        return

    def local(frame, event, arg):
        if event == "line":
            left = _left.get(frame.f_code)
            if not left:
                return None
            if frame.f_lineno in left and _line_ran(frame.f_code, frame.f_lineno):
                left.discard(frame.f_lineno)
                if not left:
                    _stray.discard(frame.f_code)
        return local

    def trace(frame, event, arg):
        return local if _left and _left.get(frame.f_code) else None

    _trace[0] = trace


def _trace_strays():
    if _trace[0] is not None:
        sys.settrace(_trace[0] if _stray else None)
        threading.settrace(_trace[0] if _stray else None)


# ---- how much the tests check ----

_checks = {}
CHECK = re.compile(r"_*(assert|check|expect|verify)|(raises|warns|fail)$", re.I)


def _checked(at):
    _checks[at] = _checks.get(at, 0) + 1


class Counter(ast.NodeTransformer):
    def __init__(self, path):
        self.path = path

    def _call(self, node):
        at = "%s:%d:%d" % (self.path, node.lineno, node.col_offset)
        return ast.Call(func=ast.Name("__gate_checked__", ast.Load()), args=[ast.Constant(at)], keywords=[])

    def visit_Assert(self, node):
        self.generic_visit(node)
        note = ast.Expr(self._call(node))
        for n in ast.walk(note):
            ast.copy_location(n, node)
        return [note, node]

    def visit_Call(self, node):
        self.generic_visit(node)
        f = node.func
        name = f.attr if isinstance(f, ast.Attribute) else f.id if isinstance(f, ast.Name) else ""
        if not CHECK.match(name):
            return node
        call = self._call(node)
        one = ast.Subscript(ast.Tuple([call, node], ast.Load()), ast.Constant(1) if sys.version_info >= (3, 9) else ast.Index(ast.Constant(1)), ast.Load())
        for n in (one, one.value, one.slice, *ast.walk(one.slice), *ast.walk(call)):
            ast.copy_location(n, node)
        return one


def _is_test_file(path):
    rel = os.path.relpath(os.path.realpath(path), ROOT)
    parts = rel.split(os.sep)
    return parts[0] != ".." and "site-packages" not in parts and (any(p in ("test", "tests", "testing") for p in parts[:-1]) or parts[-1].startswith(("test", "conftest")) or parts[-1].endswith(("_test.py", "_tests.py")))


def _count_checks():
    import _pytest.assertion.rewrite as rewrite
    builtins.__gate_checked__ = _checked
    raw = rewrite.rewrite_asserts

    def rewrite_asserts(mod, *args, **kwargs):
        # Older versions give the path after the tree, newer ones after the source.
        path = next((os.fsdecode(a) for a in (*args, *kwargs.values()) if isinstance(a, (str, os.PathLike))), "")
        if _is_test_file(path):
            Counter(path).visit(mod)
        return raw(mod, *args, **kwargs)
    rewrite.rewrite_asserts = rewrite_asserts
    code = importlib.machinery.SourceFileLoader.source_to_code

    def source_to_code(self, data, path, *args, **kwargs):
        if isinstance(path, str) and _is_test_file(path) and not isinstance(data, ast.AST):
            data = ast.parse(data, path)
            Counter(path).visit(data)
        return code(self, data, path, *args, **kwargs)
    importlib.machinery.SourceFileLoader.source_to_code = source_to_code


# ---- the pytest plugin ----

_session = [None]


def pytest_sessionstart(session):
    _session[0] = session


@pytest.hookimpl(hookwrapper=True)
def pytest_make_collect_report(collector):
    before, _test[0] = _test[0], collector.nodeid
    _entered.append(set())
    yield
    _reached(collector.nodeid, _entered.pop())
    _test[0] = before


@pytest.hookimpl(hookwrapper=True)
def pytest_fixture_setup(fixturedef, request):
    if not REACH or request.scope == "function":
        yield
        return
    _entered.append(set())
    yield
    _reached("" if request.scope in ("session", "package") else request.node.nodeid, _entered.pop())


@pytest.hookimpl(trylast=True)
def pytest_collection_modifyitems(items):
    if SELECT:
        with _raw_open(SELECT, encoding="utf-8") as f:
            order = {t: i for i, t in enumerate(json.load(f))}
        items[:] = sorted((i for i in items if i.nodeid in order), key=lambda i: order[i.nodeid])
    first = {t: i for i, t in enumerate(FIRST)}
    if first:
        items.sort(key=lambda i: first.get(i.nodeid.split("::")[0], len(first)))
    write({"collected": [i.nodeid for i in items]})
    _reached("", _entered[-1])


def pytest_runtest_logstart(nodeid, location):
    if not REACH:
        _trace_strays()
    _test[0] = nodeid
    _entered[-1] = set()
    if FILES or COUNT:
        _start_test(nodeid)


@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_protocol(item):
    # Around the whole test; pytest_runtest_logfinish came only with pytest 3.4.
    _checks.clear()
    yield
    if COUNT and _test[0] in _passing:
        # How often a property is tried is up to its library: there each check counts once.
        tried = hasattr(getattr(item, "obj", None), "hypothesis") or getattr(getattr(item, "obj", None), "is_hypothesis_test", False)
        write({"checks": item.nodeid, "n": len(_checks) if tried else sum(_checks.values())})
    if REACH:
        _reached(item.nodeid, _entered[-1])
        _entered[-1] = set()
    else:
        _write_lines()
    if DEADLINE and time.perf_counter() - _started > DEADLINE:
        _session[0].shouldstop = "the gate's time is over"


_passing = set()


def pytest_runtest_logreport(report):
    if report.when == "call" and report.outcome == "passed" and not hasattr(report, "wasxfail"):
        _passing.add(report.nodeid)
    if report.when == "call" or report.outcome != "passed":
        row = {"test": report.nodeid, "when": report.when, "outcome": report.outcome}
        if report.outcome == "failed":
            row["why"] = str(getattr(getattr(report.longrepr, "reprcrash", None), "message", "") or getattr(report.longrepr, "errorstring", ""))[:SHOW]
        write(row)


def pytest_collectreport(report):
    if report.outcome == "failed":
        write({"test": report.nodeid, "when": "collect", "outcome": "failed", "why": str(report.longrepr)[-SHOW:]})


_written = {}


def _write_lines():
    """The lines that ran since the last time, so that a run that is stopped has them too."""
    row = {"lines": {}, "code": {}}
    for kind, of in (("lines", _lines), ("code", _code)):
        for f, numbers in list(of.items()):
            fresh = set(numbers) - _written.get((kind, f), set())
            if fresh or (kind, f) not in _written:
                row[kind][f] = sorted(fresh)
                _written.setdefault((kind, f), set()).update(fresh)
    if row["lines"] or row["code"]:
        write(row)


def pytest_sessionfinish(session, exitstatus):
    _write_lines()
    if GEN and MAKE and not REACH:
        _made_calls()
    write({"end": int(exitstatus), "gen_seconds": round(_gen_used[0], 2)})


if FILES and OUT:
    sys.meta_path.insert(0, Finder())
    if REACH:
        builtins.__gate_hit__ = _hit
    else:
        builtins.__gate_wrap__ = wrap
        builtins.__gate_part__ = _note
        sys.addaudithook(_audit)
        _watch_lines()
if COUNT and OUT:
    _count_checks()
if (FILES or COUNT) and OUT:
    if NOW:
        _hold_random()
        _start_test("")
        _hold.test = 0
        try:
            _hold_clock()
        except Exception:
            pass
