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
GATE_GEN, GATE_FOCUS, GATE_NOW (seconds), GATE_ONLY (JSON list of the tests to run), GATE_LIMIT (distinct inputs per function), GATE_SECONDS (budget of generated calls).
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

ROOT = os.path.realpath(os.environ.get("GATE_ROOT", "."))
FILES = {os.path.join(ROOT, f): f for f in json.loads(os.environ.get("GATE_FILES", "[]"))}
GEN = int(os.environ.get("GATE_GEN", "0"))
LIMIT = int(os.environ.get("GATE_LIMIT", "2000"))
# The changed functions; a few calls of the others in their files are
# recorded too: they show what a difference does to their callers.
FOCUS = set(json.loads(os.environ.get("GATE_FOCUS", "[]")))
GEN_INPUTS = 40
GEN_BUDGET = float(os.environ.get("GATE_SECONDS", "60"))
NOW = int(os.environ.get("GATE_NOW", "0"))
ONLY = set(json.loads(os.environ.get("GATE_ONLY", "[]")))
SHOW = 400
NODES = 800
DEPTH = 7

_out = None
_lock = threading.RLock()
_tl = threading.local()
_seen = {}
_seen_gen = {}
_calls = {}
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
            _out = (os.getpid(), _raw_open("%s.%d" % (os.environ["GATE_OUT"], os.getpid()), "a", encoding="utf-8", errors="backslashreplace"))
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
    def __init__(self):
        self.nodes = 0
        self.open = {}

    def many(self, items, d):
        out = []
        for i, x in enumerate(items):
            if i >= 200 or self.nodes > NODES:
                out.append("...")
                break
            out.append(self.one(x, d))
        return out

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
        if self.nodes > NODES or d > DEPTH:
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
            return "{%s}" % ", ".join("%s: %s" % (self.one(k, d), self.one(v, d)) for k, v in itertools.islice(list(dict.items(o)), 200))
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


def render_call(names, args, kwargs):
    r = Render()
    parts = []
    for i, a in enumerate(args):
        n = names[i] if i < len(names) else "*%d" % i
        parts.append("%s=%s" % (n, r.one(a)))
    for k in sorted(kwargs):
        parts.append("%s=%s" % (k, r.one(kwargs[k])))
    return parts


# ---- recording ----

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


def _generate(fn, raw, key, args, kwargs, first, defaults):
    """Calls `raw` again with one argument changed, the same change in both versions."""
    rng = random.Random(digest(fn + key))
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
    for _ in range(GEN):
        if _gen_used[0] > GEN_BUDGET or fn in _gen_off:
            return
        t0 = _raw_time()
        try:
            a, kw = copy.deepcopy((args, kwargs))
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
        _tl.gen = True
        old = None
        try:
            if main:
                old = signal.signal(signal.SIGALRM, _late)
                signal.setitimer(signal.ITIMER_REAL, 2.0)
            try:
                _record(fn, raw, a, kw)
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
            _tl.gen = False
            _gen_used[0] += _raw_time() - t0


def _begin(fn, raw, args, kwargs):
    """The rendered input, or None when this call is not to be recorded."""
    if getattr(_tl, "quiet", False):
        return None
    n = _calls.get(fn, 0)
    limit, calls = (LIMIT, LIMIT * 5) if not FOCUS or fn in FOCUS else (30, 90)
    if n > calls:
        return None
    _calls[fn] = n + 1
    seen = _seen.setdefault(fn, set())
    if len(seen) >= limit:
        return None
    _tl.quiet = True
    try:
        before = render_call(raw.__code__.co_varnames, args, kwargs)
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
        return before, text, key, _random_state()
    except RecursionError:
        return None
    finally:
        _tl.quiet = False


def _finish(fn, raw, at, args, kwargs, out, effects, whole=True):
    """Writes the record. `whole`: nothing else ran between the call and its answer."""
    before, text, key, drawn = at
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
        row = {"fn": fn, "k": key, "in": text[:SHOW], "v": digest(out), "out": out[:SHOW], "src": "gen" if getattr(_tl, "gen", False) else "real", "t": _test[0]}
        if moved:
            row["s"] = digest(repr(drawn))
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
    _tl.quiet = True
    try:
        return call()
    finally:
        _tl.quiet = False


def _record(fn, raw, args, kwargs):
    at = _begin(fn, raw, args, kwargs)
    if at is None:
        return raw(*args, **kwargs)
    stack, mine = _effects_open()
    try:
        try:
            value = raw(*args, **kwargs)
        finally:
            stack.remove(mine) if mine in stack else None
    except _Late:
        raise
    except BaseException as e:
        _finish(fn, raw, at, args, kwargs, "raises " + _shown(lambda: render(e)), mine)
        raise
    _finish(fn, raw, at, args, kwargs, "returns " + _shown(lambda: render(value)), mine)
    return value


def wrap(fn, first):
    def deco(raw):
        if not isinstance(raw, types.FunctionType):
            return raw
        if inspect.isasyncgenfunction(raw):
            return raw
        if inspect.iscoroutinefunction(raw):
            @functools.wraps(raw)
            async def call(*args, **kwargs):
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
            return call
        if inspect.isgeneratorfunction(raw):
            @functools.wraps(raw)
            def call(*args, **kwargs):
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
            return call
        defaults = {}
        if GEN:
            try:
                for p in inspect.signature(raw).parameters.values():
                    if type(p.default) in (bool, int, str, float) and p.kind in (p.POSITIONAL_OR_KEYWORD, p.KEYWORD_ONLY):
                        defaults[p.name] = p.default
            except Exception:
                pass

        @functools.wraps(raw)
        def call(*args, **kwargs):
            if GEN and (not FOCUS or fn in FOCUS) and not getattr(_tl, "gen", False) and not getattr(_tl, "quiet", False) and fn not in _gen_off and _gen_done.get(fn, 0) < GEN_INPUTS:
                fresh = len(_seen.get(fn, ()))
                _tl.quiet = True
                try:
                    try:
                        kept = copy.deepcopy((args, kwargs))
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
                        _gen_done[fn] = _gen_done.get(fn, 0) + 1
                    elif len(_seen.get(fn, ())) > fresh:
                        _gen_done[fn] = _gen_done.get(fn, 0) + 1
                        _generate(fn, raw, key, kept[0], kept[1], first, defaults)
            return _record(fn, raw, args, kwargs)
        return call
    return deco


# ---- wrapping modules as they are imported ----

SKIP = {"__getattribute__", "__getattr__", "__setattr__", "__delattr__", "__del__", "__hash__", "__instancecheck__", "__subclasscheck__", "__reduce__", "__reduce_ex__", "__deepcopy__", "__copy__", "__getstate__", "__setstate__", "__sizeof__", "__class_getitem__"}


class Wrapper(ast.NodeTransformer):
    def __init__(self, rel):
        self.rel = rel
        self.stack = []

    def visit_ClassDef(self, node):
        self.stack.append((node.name, True))
        self.generic_visit(node)
        self.stack.pop()
        return node

    def visit_FunctionDef(self, node):
        in_class = bool(self.stack) and self.stack[-1][1]
        name = ".".join([n for n, _ in self.stack] + [node.name])
        self.stack.append((node.name, False))
        self.generic_visit(node)
        self.stack.pop()
        decorated = [d.id if isinstance(d, ast.Name) else d.attr if isinstance(d, ast.Attribute) else "" for d in node.decorator_list]
        if node.name in SKIP or "overload" in decorated:
            return node
        first = 1 if in_class and "staticmethod" not in decorated else 0
        # Accessors that share one name are told apart.
        kind = next((d for d in decorated if d in ("setter", "deleter")), "")
        fn = "%s::%s%s" % (self.rel, name, "." + kind if kind else "")
        deco = ast.Call(func=ast.Name("__gate_wrap__", ast.Load()), args=[ast.Constant(fn), ast.Constant(first)], keywords=[])
        for n in ast.walk(deco):
            ast.copy_location(n, node)
        node.decorator_list.append(deco)
        return node

    visit_AsyncFunctionDef = visit_FunctionDef


class Loader(importlib.machinery.SourceFileLoader):
    def get_code(self, fullname):
        path = self.get_filename(fullname)
        data = self.get_data(path)
        tree = ast.parse(data, path)
        Wrapper(FILES[os.path.realpath(path)]).visit(tree)
        code = compile(tree, path, "exec", dont_inherit=True)
        _code_lines(code, _code.setdefault(FILES[os.path.realpath(path)], set()))
        return code

    def exec_module(self, module):
        super().exec_module(module)
        define(FILES[os.path.realpath(self.path)], module)


HIDDEN = {"__builtins__", "__cached__", "__file__", "__loader__", "__spec__", "__path__", "__package__", "__name__", "__doc__", "__annotations__", "__annotate__", "__annotate_func__", "__conditional_annotations__", "__dict__", "__weakref__", "__module__", "__firstlineno__", "__static_attributes__", "__qualname__", "__annotations_cache__"}


def _signature(f):
    parts = []
    for p in inspect.signature(f).parameters.values():
        star = {p.VAR_POSITIONAL: "*", p.VAR_KEYWORD: "**", p.KEYWORD_ONLY: "kw "}.get(p.kind, "")
        parts.append(star + p.name + ("" if p.default is p.empty else "=" + render(p.default)))
    return "def(%s)" % ", ".join(parts)


def _defined(v, module):
    f = v.__func__ if isinstance(v, (staticmethod, classmethod)) else v
    if isinstance(f, types.FunctionType):
        return type(v).__name__ + " " + _signature(f)
    if isinstance(v, property):
        return "property"
    return render(v)


def define(rel, module):
    """What the module defines: constants with their values, functions and methods with their
    parameters and defaults, classes with their bases. Type hints and docstrings are left out."""
    _tl.quiet = True
    try:
        rows = {}

        def add(name, v):
            try:
                rows[name] = _defined(v, module)
            except (KeyboardInterrupt, SystemExit):
                raise
            except BaseException as e:
                rows[name] = "<not readable: %s>" % type(e).__name__

        for name, v in list(vars(module).items()):
            if name in HIDDEN:
                continue
            if isinstance(v, type) and type.__getattribute__(v, "__module__") == module.__name__:
                rows[name] = "class(%s)" % ", ".join(_type_name(b) for b in type.__getattribute__(v, "__bases__"))
                for n, x in list(type.__getattribute__(v, "__dict__").items()):
                    if n not in HIDDEN and type(x) is not types.MemberDescriptorType and type(x) is not types.GetSetDescriptorType and not n.startswith("_abc_"):
                        add(name + "." + n, x)
            else:
                add(name, v)
        for name, text in rows.items():
            text = plain(text)
            write({"fn": "%s::%s" % (rel, name), "k": "def", "in": "", "v": digest(text), "out": text[:SHOW], "src": "def", "t": ""})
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


def _watch_lines():
    mon = getattr(sys, "monitoring", None)
    if mon is not None:
        tool = 4
        mon.use_tool_id(tool, "codeos gate")

        def line(code, number):
            rel = FILES.get(code.co_filename) or FILES.get(os.path.realpath(code.co_filename))
            if rel is not None and not getattr(_tl, "quiet", False):
                _lines.setdefault(rel, set()).add(number)
            return mon.DISABLE

        mon.register_callback(tool, mon.events.LINE, line)
        mon.set_events(tool, mon.events.LINE)
        return

    def local(frame, event, arg):
        if event == "line":
            _lines.setdefault(FILES[frame.f_code.co_filename], set()).add(frame.f_lineno)
        return local

    def trace(frame, event, arg):
        return local if frame.f_code.co_filename in FILES else None

    sys.settrace(trace)
    threading.settrace(trace)


# ---- the pytest plugin ----

def pytest_runtest_logstart(nodeid, location):
    _test[0] = nodeid
    _start_test(nodeid)


def pytest_collection_modifyitems(config, items):
    if ONLY:
        items[:] = [i for i in items if i.nodeid in ONLY]


def pytest_runtest_logreport(report):
    if report.when == "call" or report.outcome != "passed":
        row = {"test": report.nodeid, "when": report.when, "outcome": report.outcome}
        if report.outcome == "failed":
            row["why"] = str(getattr(getattr(report.longrepr, "reprcrash", None), "message", "") or "")[:SHOW]
        write(row)


def pytest_collectreport(report):
    if report.outcome == "failed":
        write({"test": report.nodeid, "when": "collect", "outcome": "failed", "why": str(report.longrepr)[-SHOW:]})


def pytest_sessionfinish(session, exitstatus):
    write({"end": int(exitstatus), "lines": {f: sorted(n) for f, n in _lines.items()}, "code": {f: sorted(n) for f, n in _code.items()}, "gen_seconds": round(_gen_used[0], 2)})


if FILES and "GATE_OUT" in os.environ:
    builtins.__gate_wrap__ = wrap
    sys.meta_path.insert(0, Finder())
    sys.addaudithook(_audit)
    _watch_lines()
    if NOW:
        _hold_random()
        _start_test("")
        _hold.test = 0
        try:
            _hold_clock()
        except Exception:
            pass
