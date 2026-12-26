"""Apply Winterfest Wonders to an immutable pack 10 reference bundle."""

from copy import deepcopy
import json

from .official import INDEX, digest, require
from .rules import crests, make_rules

# The reference is intentionally independent of the release. Both fingerprints
# refer to canonical JSON, so indentation and native line endings do not matter.
BASE_SHA256 = "0f14a40b4da5cb0724638aa9d1650224419c214d3faef774a7954f72dbf453fe"
INDEX_SHA256 = "247f879c0e6abd8db5ae3bff37272e474b5122bdeee60678610585e5957bb014"
CLASS_NAMES = ("中立", "精灵", "皇家护卫", "巫师", "龙族", "梦魇", "主教", "超越者")
NORMALIZE = {"吟唱": "倒数", "启动": "策动", "毁灭": "必杀", "魔力增幅时": "魔力增幅"}
PRINTED = {"守护", "屏障", "突进", "灵气", "必杀", "疾驰"}

# Mentioning Ward, Barrier or Storm in a grant must not confer it on the
# source. These are the actual keywords in force as each follower enters.
INTRINSIC = {
    11111120: "突进", 11122120: "必杀", 11123110: "突进", 11124110: "疾驰",
    11124120: "必杀", 11141110: "守护", 11142120: "守护", 11143110: "突进",
    11151110: "突进", 11151120: "守护", 11152110: "守护", 11153110: "疾驰",
    11161110: "疾驰", 11161120: "突进", 11164110: "守护", 11164120: "守护",
    11171110: "守护", 11172110: "灵气", 11173110: "守护", 11174120: "灵气",
    90001130: "守护", 90001140: "疾驰",
}
SIMPLE = {90001120: "basic", 90001130: "keyword", 90001140: "keyword"}
PROVENANCE = {"format", "upstream", "upstream_commit", "rules_sha256"}


def rules_digest(bundle):
    """Fingerprint the entire effective rule IR, including token order."""
    return digest({k: v for k, v in bundle.items() if k not in PROVENANCE})


def _extend_cards(bundle, index, patch):
    classes = {x["class_id"]: x["class_name"] for x in bundle["cards"]}
    require(classes == dict(enumerate(CLASS_NAMES)), "class registry changed")
    ability_words = {w for c in bundle["cards"] for w in c["ability_keywords"]}
    seen = {c["card_id"] for c in bundle["cards"]}
    for cid, name, set_id, cls, kind, cost, atk, hp, tribe, terms in index["cards"]:
        require(cid not in seen, f"duplicate card {cid}")
        seen.add(cid)
        translated = {NORMALIZE.get(w, w) for w in terms}
        abilities = sorted(translated & ability_words)
        intrinsic = {INTRINSIC[cid]} if cid in INTRINSIC else set()
        require(intrinsic <= translated, f"keyword source changed for {cid}")
        for keyword in sorted((translated & PRINTED) - intrinsic):
            patch.passive(cid, "non_intrinsic_keyword", keyword=keyword)
        if intrinsic:
            bundle["intrinsic_keyword_defs"].append([cid, sorted(intrinsic)])
        bundle["cards"].append(dict(
            card_id=cid, card_set_id=set_id, class_id=cls, class_name=classes[cls], name=name,
            cost=cost, card_type=kind, attack=atk if kind == "随从" else None,
            life=hp if kind == "随从" else None, keywords=terms,
            support_level=SIMPLE.get(cid, "unsupported"),
            is_collectible=cid not in index["extra_ids"], fanfare_effects=[],
            ability_keywords=abilities, abilities=abilities.copy(), tribe_id=tribe,
            tribe_name=index["tribes"][str(tribe)] if tribe else "",
        ))


def _balance(bundle):
    row, = dict(bundle["listener_defs"])[10361120]
    require(row["event"] == "follower_stats_increased" and row["source_relation"] == "self"
            and row["turn_scope"] == "any_turn" and row["once_per_turn"] is False,
            "unexpected baseline for Holy Knight")
    row.update(turn_scope="owner_turn", once_per_turn=True)

    # Official FAQ: Water Mirror's +1/+1 resolves before Krulle's crest.
    # Summoned followers must remain in play until the spell finishes.
    rule, = (r for r in bundle["rules"] if r["card_id"] == 10813310 and r["trigger"] == "play")
    summon, buff = rule["operations"]
    require(summon["kind"] == "summon_from_deck" and buff["kind"] == "buff_unit",
            "unexpected baseline for Water Mirror")
    summon["simultaneous_with_next"] = True


def apply(bundle):
    """Return a fresh bundle. Existing card indices and the input stay intact."""
    require(digest(bundle) == BASE_SHA256, "Winterfest overlay needs the pinned pack 10 reference")
    index = json.loads(INDEX.read_bytes())
    require(digest(index) == INDEX_SHA256, "review Winterfest input drift before regenerating")
    result = deepcopy(bundle)
    patch = make_rules()
    _balance(result)
    _extend_cards(result, index, patch)
    sources = {row["card_id"] for row in patch.rules} | patch.modes.keys() | patch.listeners.keys()
    require(sources | SIMPLE.keys() == {row[0] for row in index["cards"]}, "unmapped card or token")
    result["rules"].extend(sorted(patch.rules, key=lambda r: r["card_id"]))
    for field, rows in [
        ("play_modes", patch.modes), ("passives", patch.passives),
        ("listener_defs", patch.listeners), ("activation_defs", patch.activations),
    ]:
        result[field].extend([cid, entry] for cid, entry in sorted(rows.items()))
    marks = crests()
    require([c["source_card_id"] + 2 for c in marks] == index["crests"], "unmapped crest")
    result["emblem_defs"].extend([c["emblem_id"], c] for c in marks)
    result["rules_sha256"] = rules_digest(result)
    return result


__all__ = ["apply", "rules_digest"]
