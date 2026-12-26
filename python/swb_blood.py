"""Python access to the independent Blood library. No Rust dependency."""
from __future__ import annotations

import ctypes as ct
import hashlib
import json
import os
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "out" / os.environ.get("SWB_BLOOD_BUILD", "")
# The single-file extension sets PACKED: the rule library, the embedded
# files and its own path.
PACKED = globals().get("PACKED")
LIB = ct.CDLL(PACKED[0] if PACKED else str(BUILD / ("swb.dll" if os.name == "nt" else "libswb.so")))
U = ct.c_uint64
BUNDLE_PATH = BUILD / "bundle.json"
if not BUNDLE_PATH.is_file():
    BUNDLE_PATH = ROOT.parent / "swb-core/data/bundle.json"


def asset(name):
    """Bytes of a file which belongs to this build."""
    if PACKED:
        return PACKED[1][name]
    if name == "bundle.json":
        return BUNDLE_PATH.read_bytes()
    paths = [BUILD / name, ROOT / name, ROOT / "python" / name]
    return next((p for p in paths if p.is_file()), paths[0]).read_bytes()


BUNDLE_DIGEST = "5df0ca698641d46d7b6fdb460c7290e2e2af3ac8a929abf062468df65dc4045e"
if hasattr(LIB, "swb_bundle_id"):
    LIB.swb_bundle_id.argtypes = [U]
    LIB.swb_bundle_id.restype = U
    BUNDLE_DIGEST = "".join(f"{LIB.swb_bundle_id(i):016x}" for i in range(4))

P = [ct.POINTER(U), ct.c_size_t]
LIB.swb_draft.argtypes = P + P + [U] + P + [U] + P
LIB.swb_validate.argtypes = P * 4 + [ct.POINTER(ct.c_uint8), ct.c_size_t]
LIB.swb_replay.argtypes = P + [U, U, U] + P * 2
LIB.swb_battles.argtypes = P * 4
LIB.swb_lethal.argtypes = P + [U] + P
LIB.blood_last_trap_msg.restype = ct.c_char_p


def _uint(x):
    if not isinstance(x, int) or not 0 <= x < 1 << 64:
        raise ValueError(f"Expected a u64, got {x!r}")
    return x


def _words(values):
    words = [_uint(v) for v in values]
    return (U * len(words))(*words)


def _call(fn, *args):
    params = []
    for arg in args:
        if isinstance(arg, ct.Array):
            params.extend((arg, len(arg)))
        else:
            params.append(_uint(arg))
    ok = fn(*params)
    if LIB.blood_last_trap_code():
        raise RuntimeError(LIB.blood_last_trap_msg())
    if ok != 1:
        raise ValueError(f"{fn.__name__} rejected input")


class Catalog:
    """Use the reviewed bundle only, and expose stable row indices."""

    def __init__(self):
        raw = asset("bundle.json")
        if hashlib.sha256(raw).hexdigest() != BUNDLE_DIGEST:
            raise ValueError("Unreviewed rules bundle")
        self.cards = json.loads(raw)["cards"]
        groups = {}
        data = []
        for i, card in enumerate(self.cards):
            data.extend([card["card_id"], groups.setdefault(card["name"], i),
                         card["class_id"], int(card["is_collectible"])])
        self.meta = _words(data)

    def validate(self, decks):
        """Return a tuple of catalog rows per valid deck, None otherwise."""
        results = [None] * len(decks)
        indices = [i for i, (leader, ids) in enumerate(decks)
                   if 1 <= leader <= 7 and len(ids) == 40 and all(0 < x <= 0xffffffff for x in ids)]
        ids = _words(x for i in indices for x in decks[i][1])
        classes = _words(decks[i][0] for i in indices)
        rows = (U * len(ids))()
        valid = (ct.c_uint8 * len(indices))()
        _call(LIB.swb_validate, self.meta, ids, classes, rows, valid)
        for j, index in enumerate(indices):
            if valid[j]:
                results[index] = tuple(rows[j * 40:(j + 1) * 40])
        return results

    def edit(self, leader, edits, next_slot, allowed=None):
        """Apply (slot, id) changes. ID zero removes a slot. Return size, completed rows and candidates."""
        if allowed is not None and not len(allowed):
            raise ValueError("Empty card pool")
        buf = (U * (42 + len(self.cards)))()
        _call(LIB.swb_draft, self.meta, _words(() if allowed is None else allowed), leader,
              _words(x for slot, card_id in edits for x in (slot, card_id)), next_slot, buf)
        return buf[0], tuple(buf[2:42]) if buf[0] == 40 else None, tuple(buf[42:42+buf[1]])


@dataclass(frozen=True)
class Decision:
    seat: int
    turn: int
    winner: int | None
    legal: tuple[int, ...]
    public_row: tuple[int, ...]

    @property
    def hand(self):
        return self.public_row[13:13 + self.public_row[12]]

    def lethal(self, budget=512):
        """Return a winning line or None, and nodes used. None is inconclusive."""
        if self.winner is not None or not self.legal or self.legal[0]>=45:
            return None, 0
        buf = (U * 34)()
        _call(LIB.swb_lethal, _words(self.public_row), budget, buf)
        return tuple(buf[2:2+buf[0]]) or None, buf[1]


def replay(ids, seed, actions=(), picks=(0, 0)):
    """Replay a supported scenario. Picks are in first/second turn order."""
    if len(picks) != 2:
        raise ValueError("Expected two mulligan masks")
    buf = (U * 92)()
    _call(LIB.swb_replay, _words(ids), seed, *picks, _words(actions), buf)
    bits = buf[75] | buf[76] << 64
    return Decision(buf[77], buf[78], None if buf[79] == 2 else buf[79],
                    tuple(i for i in range(112) if bits >> i & 1), tuple(buf[:75]+buf[80:]))


def battles(ids, seeds):
    """Return (steps after exchange, winner, digest, hp0, hp1) for each seed."""
    seeds = _words(seeds)
    buf = (U * (5 * len(seeds)))()
    _call(LIB.swb_battles, _words(ids), seeds, buf, _words(()))
    return [tuple(buf[i:i+5]) for i in range(0, len(buf), 5)]
