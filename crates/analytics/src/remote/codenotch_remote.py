# CodeNotch remote reader (Analytics over SSH).
#
# Sent by CodeNotch over the SSH connection's stdin and run as
#   nice -n 19 python3 -I -c '<bootstrap>'
# where the bootstrap reads "<length>\n<this script>" from stdin and executes it; the request
# (one JSON line) follows on the same stdin. Nothing is installed on or written to this
# machine: the script only lists and reads Claude Code transcripts and Codex rollouts, and
# writes its answer to stdout.
#
# Strictly read-only, standard library only, Python 3.8+.
#
# Privacy: for a usage line it prints a NEW object built from a whitelist (type, timestamp,
# request / message ids, model, working directory, token counts). Message text, tool output,
# branch names and every other field are never printed. Every string is type-checked and
# bounded.
#
# Answer: one record per line, "<tag> <json>":
#   H {"v":1,"py":"3.14.4","zstd":"module"|"cmd"|"none"}     hello (always first)
#   X {"error":"python-old"|"request","py":"..."}             fatal, nothing else follows
#   F {"k":key,"cli":"claude"|"codex","src":root,"reset":b,"from":offset}   a file starts
#   L {...}                                                   one whitelisted usage line
#   E {"k":key,"o":offset,"s":size,"m":mtime,"h":head,"lines":n,"bad":n,"long":n,"partial":b}
#   T {"claude":n,"codex":n,"zst":n}                          test mode counts
#   D {"more":b,"files":n,"read":n,"skippedZst":n,"errors":n} done (always last)
# A file is complete only once its E record arrived; offsets of a .zst are in uncompressed
# bytes. "more": the time or output budget ran out, ask again.

import json
import os
import shutil
import subprocess
import sys
import time

PROTOCOL = 1
MAX_DEPTH = 8
HEAD_LEN = 256
CHUNK = 1 << 20
DEFAULT_MAX_LINE = 32 * 1024 * 1024
MAX_OUTPUT = 64 * 1024 * 1024
MAX_U63 = (1 << 63) - 1

OUT = sys.stdout.buffer
OUT_BYTES = [0]


def emit(tag, obj):
    data = json.dumps(obj, separators=(",", ":"), ensure_ascii=True).encode("ascii")
    OUT.write(tag + b" " + data + b"\n")
    OUT_BYTES[0] += len(data) + 3


def py_version():
    return "%d.%d.%d" % sys.version_info[:3]


# --------------------------------------------------------------------------------------------
# Compressed rollouts
# --------------------------------------------------------------------------------------------

try:
    from compression import zstd as ZSTD_MODULE  # Python 3.14+
    ZSTD_MODE = "module"
except Exception:
    ZSTD_MODULE = None
    ZSTD_MODE = "cmd" if shutil.which("zstd") else "none"


class Opened(object):
    """A readable byte stream of a transcript's content (decompressed for .zst)."""

    def __init__(self, path, compressed):
        self.proc = None
        if not compressed:
            self.f = open(path, "rb")
        elif ZSTD_MODE == "module":
            self.f = ZSTD_MODULE.open(path, "rb")
        else:
            self.proc = subprocess.Popen(
                ["zstd", "-q", "-d", "-c", "--", path],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
            )
            self.f = self.proc.stdout

    def close(self):
        try:
            self.f.close()
        except Exception:
            pass
        if self.proc is not None:
            try:
                self.proc.kill()
            except Exception:
                pass
            try:
                self.proc.wait()
            except Exception:
                pass


def read_exact(f, n):
    out = []
    left = n
    while left > 0:
        b = f.read(min(left, CHUNK))
        if not b:
            break
        out.append(b)
        left -= len(b)
    return b"".join(out)


def skip(f, n):
    """Skip n bytes; False when the content is shorter."""
    left = n
    while left > 0:
        b = f.read(min(left, CHUNK))
        if not b:
            return False
        left -= len(b)
    return True


def fnv64(data):
    h = 0xCBF29CE484222325
    for b in bytearray(data):
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def head_sig(data):
    return "%d:%016x" % (len(data), fnv64(data))


# --------------------------------------------------------------------------------------------
# Whitelist
# --------------------------------------------------------------------------------------------


def text(v, limit):
    if isinstance(v, str) and len(v) <= limit:
        return v
    return None


def number(v):
    if isinstance(v, bool):
        return None
    if isinstance(v, int):
        return v if 0 <= v <= MAX_U63 else None
    if isinstance(v, float):
        if v > 0 and v == v and v < float(MAX_U63):
            return int(v)
    return None


def put(dst, key, value):
    if value is not None:
        dst[key] = value


class Bad(Exception):
    pass


def obj_or_none(v):
    """A dict, None for null/missing; anything else is a malformed line (as in the Rust parser)."""
    if v is None or isinstance(v, dict):
        return v
    raise Bad()


def claude_record(raw):
    """Whitelisted object of a Claude Code line, None when it carries no usage."""
    if b'"usage"' not in raw:
        return None
    try:
        line = json.loads(raw)
    except Exception:
        raise Bad()
    if not isinstance(line, dict):
        raise Bad()
    message = obj_or_none(line.get("message"))
    usage = obj_or_none(message.get("usage")) if message is not None else None
    cache_creation = obj_or_none(usage.get("cache_creation")) if usage is not None else None
    if line.get("type") != "assistant" or message is None or usage is None:
        return None
    u = {}
    for k in (
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ):
        put(u, k, number(usage.get(k)))
    if cache_creation is not None:
        cc = {}
        put(cc, "ephemeral_1h_input_tokens", number(cache_creation.get("ephemeral_1h_input_tokens")))
        u["cache_creation"] = cc
    put(u, "speed", text(usage.get("speed"), 32))
    m = {}
    put(m, "id", text(message.get("id"), 256))
    put(m, "model", text(message.get("model"), 256))
    m["usage"] = u
    out = {"type": "assistant"}
    put(out, "timestamp", text(line.get("timestamp"), 64))
    put(out, "requestId", text(line.get("requestId"), 256))
    put(out, "cwd", text(line.get("cwd"), 4096))
    out["message"] = m
    return out


CODEX_KINDS = ("session_meta", "turn_context")
CODEX_PAYLOAD_KINDS = ("turn_context", "token_count")
CODEX_TOTALS = (
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
)


def codex_record(raw):
    """Whitelisted object of a Codex rollout line, None when it carries no context or usage."""
    if b"token_count" not in raw and b"turn_context" not in raw and b"session_meta" not in raw:
        return None
    try:
        line = json.loads(raw)
    except Exception:
        raise Bad()
    if not isinstance(line, dict):
        raise Bad()
    payload = obj_or_none(line.get("payload"))
    if payload is None:
        return None
    info = obj_or_none(payload.get("info"))
    total = obj_or_none(info.get("total_token_usage")) if info is not None else None
    kind = line.get("type") if line.get("type") in CODEX_KINDS else None
    pkind = payload.get("type") if payload.get("type") in CODEX_PAYLOAD_KINDS else None
    if kind is not None or pkind == "turn_context":
        p = {}
        put(p, "type", pkind)
        put(p, "cwd", text(payload.get("cwd"), 4096))
        put(p, "model", text(payload.get("model"), 256))
        out = {}
        put(out, "type", kind)
        out["payload"] = p
        return out
    if pkind != "token_count" or total is None:
        return None
    t = {}
    for k in CODEX_TOTALS:
        put(t, k, number(total.get(k)))
    out = {}
    put(out, "timestamp", text(line.get("timestamp"), 64))
    out["payload"] = {"type": "token_count", "info": {"total_token_usage": t}}
    return out


# --------------------------------------------------------------------------------------------
# Discovery
# --------------------------------------------------------------------------------------------


def home_dir():
    return os.environ.get("HOME") or os.path.expanduser("~")


def claude_roots(home):
    """(label, projects folder) of the default profile and of every ~/.claude-* profile."""
    profiles = []
    env = os.environ.get("CLAUDE_CONFIG_DIR")
    profiles.append(env if env else os.path.join(home, ".claude"))
    try:
        names = sorted(os.listdir(home))
    except OSError:
        names = []
    for name in names:
        if name.startswith(".claude-"):
            profiles.append(os.path.join(home, name))
    out = []
    seen = set()
    labels = set()
    for p in profiles:
        root = os.path.join(p, "projects")
        try:
            real = os.path.realpath(root)
        except Exception:
            real = root
        if real in seen or not os.path.isdir(root):
            continue
        seen.add(real)
        label = os.path.basename(os.path.normpath(p)) or "claude"
        base = label
        n = 2
        while label in labels:
            label = "%s#%d" % (base, n)
            n += 1
        labels.add(label)
        out.append((label, root))
    return out


def codex_roots(home):
    env = os.environ.get("CODEX_HOME")
    base = env if env else os.path.join(home, ".codex")
    return [os.path.join(base, "sessions"), os.path.join(base, "archived_sessions")]


def walk(root):
    """(path relative to root, absolute path, stat) of regular files, depth <= MAX_DEPTH,
    symlinks never followed below the root."""
    stack = [(root, "", 0)]
    while stack:
        folder, rel, depth = stack.pop()
        try:
            entries = list(os.scandir(folder))
        except OSError:
            continue
        for e in entries:
            try:
                if e.is_dir(follow_symlinks=False):
                    if depth < MAX_DEPTH:
                        stack.append((e.path, rel + e.name + "/", depth + 1))
                elif e.is_file(follow_symlinks=False):
                    yield rel + e.name, e.path, e.stat(follow_symlinks=False)
            except OSError:
                continue


def codex_stem(name):
    lower = name.lower()
    if not lower.startswith("rollout-"):
        return None, False
    if lower.endswith(".jsonl"):
        return name[: -len(".jsonl")], False
    if lower.endswith(".jsonl.zst"):
        return name[: -len(".jsonl.zst")], True
    return None, False


def discover(since):
    """Candidate files, newest first: dicts with key, cli, src, path, size, mtime, zst."""
    home = home_dir()
    files = []
    for label, root in claude_roots(home):
        for rel, path, st in walk(root):
            if not rel.lower().endswith(".jsonl"):
                continue
            files.append(
                {
                    "key": "claude:%s/%s" % (label, rel),
                    "cli": "claude",
                    "src": "claude:" + label,
                    "path": path,
                    "size": st.st_size,
                    "mtime": int(st.st_mtime),
                    "zst": False,
                }
            )
    rollouts = {}
    for root in codex_roots(home):
        if not os.path.isdir(root):
            continue
        for rel, path, st in walk(root):
            stem, zst = codex_stem(os.path.basename(rel))
            if stem is None:
                continue
            f = {
                "key": "codex:" + stem,
                "cli": "codex",
                "src": "codex",
                "path": path,
                "size": st.st_size,
                "mtime": int(st.st_mtime),
                "zst": zst,
            }
            old = rollouts.get(stem)
            # One entry per rollout: the plain form wins over the compressed one, then the
            # larger (an archived copy may still be finishing).
            if old is None or (old["zst"] and not zst) or (old["zst"] == zst and f["size"] > old["size"]):
                rollouts[stem] = f
    files.extend(rollouts.values())
    if since is not None:
        files = [f for f in files if f["mtime"] >= since]
    files.sort(key=lambda f: (-f["mtime"], f["key"]))
    return files


# --------------------------------------------------------------------------------------------
# Reading
# --------------------------------------------------------------------------------------------


class Budget(object):
    """Time and output budget of a round. A round always reads at least its first changed
    file up to 2000 lines, so it makes progress whatever the budget."""

    def __init__(self, seconds):
        self.deadline = time.monotonic() + max(0.0, float(seconds))

    def over(self):
        return time.monotonic() >= self.deadline or OUT_BYTES[0] >= MAX_OUTPUT


def read_file(f, known, budget, max_line):
    """Read one file from its known offset. None: unchanged, nothing sent; True: it stopped
    on the budget (partial); False: read to its last complete line."""
    size = f["size"]
    mtime = f["mtime"]
    zst = f["zst"]
    o = int(known.get("o") or 0)
    s = known.get("s")
    m = known.get("m")
    h = known.get("h") if isinstance(known.get("h"), str) else None
    if not zst:
        unchanged = s == size and o <= size and (m is None or m == mtime)
        if unchanged and (o > 0 or size == 0):
            return None
    elif s == size and m == mtime and o > 0:
        return None

    reset = False
    stream = Opened(f["path"], zst)
    try:
        if not zst and size < o:
            reset = True
        elif o > 0 and h:
            try:
                n = int(h.split(":", 1)[0])
            except Exception:
                n = HEAD_LEN
            if head_sig(read_exact(stream.f, n)) != h:
                reset = True
        if reset:
            o = 0
        # Head of the current content, then position at the offset: a seek for a plain file,
        # decompressing up to it for a compressed one.
        pending = b""
        if zst:
            stream.close()
            stream = Opened(f["path"], zst)
            head = read_exact(stream.f, HEAD_LEN)
            if o >= len(head):
                if not skip(stream.f, o - len(head)):
                    # Shorter than what was read before (replaced): start over.
                    reset = True
                    o = 0
                    stream.close()
                    stream = Opened(f["path"], zst)
                    head = read_exact(stream.f, HEAD_LEN)
                    pending = head
            else:
                pending = head[o:]
        else:
            stream.f.seek(0)
            head = read_exact(stream.f, min(HEAD_LEN, size))
            stream.f.seek(o)
        emit(b"F", {"k": f["key"], "cli": f["cli"], "src": f["src"], "reset": reset, "from": o})
        lines = bad = long_lines = 0
        partial = False
        record = claude_record if f["cli"] == "claude" else codex_record
        while True:
            if lines % 2000 == 0 and lines and budget.over():
                partial = True
                break
            # One complete line, never buffering more than max_line bytes of it.
            parts = []
            kept = 0
            too_long = False
            consumed = 0
            complete = False
            if pending:
                nl = pending.find(b"\n")
                if nl >= 0:
                    parts.append(pending[:nl])
                    consumed = nl + 1
                    pending = pending[nl + 1:]
                    complete = True
                else:
                    parts.append(pending)
                    kept = consumed = len(pending)
                    pending = b""
            while not complete:
                piece = stream.f.readline(CHUNK)
                if not piece:
                    break
                consumed += len(piece)
                if piece.endswith(b"\n"):
                    piece = piece[:-1]
                    complete = True
                if not too_long and kept + len(piece) <= max_line:
                    parts.append(piece)
                    kept += len(piece)
                else:
                    too_long = True
                    parts = []
            if not complete:
                break  # incomplete last line: left for next time
            o += consumed
            lines += 1
            if too_long:
                long_lines += 1
                continue
            raw = b"".join(parts)
            if raw.endswith(b"\r"):
                raw = raw[:-1]
            if not raw.strip():
                continue
            try:
                rec = record(raw)
            except Bad:
                bad += 1
                continue
            if rec is not None:
                emit(b"L", rec)
        # A file left part-read on the budget must not look unchanged next round: its size is
        # then recorded as what was read (0 for a compressed one).
        emit(
            b"E",
            {
                "k": f["key"],
                "o": o,
                "s": (0 if zst else o) if partial else size,
                "m": mtime,
                "h": head_sig(head),
                "lines": lines,
                "bad": bad,
                "long": long_lines,
                "partial": partial,
            },
        )
        return partial
    finally:
        stream.close()


def run(request):
    mode = request.get("mode")
    since = request.get("since")
    since = since if isinstance(since, int) and not isinstance(since, bool) else None
    if mode == "test":
        files = discover(None)
        claude = sum(1 for f in files if f["cli"] == "claude")
        codex = sum(1 for f in files if f["cli"] == "codex")
        zst = sum(1 for f in files if f["zst"])
        emit(b"T", {"claude": claude, "codex": codex, "zst": zst})
        emit(b"D", {"more": False, "files": len(files), "read": 0, "skippedZst": 0, "errors": 0})
        return
    seconds = request.get("budget")
    if not isinstance(seconds, (int, float)) or isinstance(seconds, bool):
        seconds = 45
    budget = Budget(seconds)
    max_line = request.get("maxLine")
    if not isinstance(max_line, int) or isinstance(max_line, bool) or max_line <= 0:
        max_line = DEFAULT_MAX_LINE
    known_all = request.get("files")
    if not isinstance(known_all, dict):
        known_all = {}
    files = discover(since)
    more = False
    read = skipped_zst = errors = 0
    started = False
    for f in files:
        if f["zst"] and ZSTD_MODE == "none":
            skipped_zst += 1
            continue
        if started and budget.over():
            more = True
            break
        known = known_all.get(f["key"])
        if not isinstance(known, dict):
            known = {}
        try:
            result = read_file(f, known, budget, max_line)
            if result is None:
                continue  # unchanged
            started = True
            if result:
                more = True
                break
            read += 1
        except Exception:
            # Unreadable now (removed while listed, permissions, corrupt .zst): its F record,
            # if any, has no E record, so nothing of it is committed. Tried again next round.
            errors += 1
    emit(
        b"D",
        {"more": more, "files": len(files), "read": read, "skippedZst": skipped_zst, "errors": errors},
    )


def main():
    if sys.version_info < (3, 8):
        emit(b"X", {"error": "python-old", "py": py_version()})
        return
    emit(b"H", {"v": PROTOCOL, "py": py_version(), "zstd": ZSTD_MODE})
    try:
        request = json.loads(sys.stdin.buffer.readline())
        if not isinstance(request, dict) or request.get("v") != PROTOCOL:
            raise ValueError()
    except Exception:
        emit(b"X", {"error": "request", "py": py_version()})
        return
    run(request)


try:
    main()
finally:
    try:
        OUT.flush()
    except Exception:
        pass
