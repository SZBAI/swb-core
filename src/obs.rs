//! Compact `uint8` observation ("swb-core obs u8 v2") from the decision
//! player's perspective. Card identities are dense bundle indices + 1 (u16
//! LE, 0 = empty), so the network embeds them; every scalar is clamped to
//! 0..=255. Fixed length, no hidden information: the opponent's hand and both
//! decks contribute counts only.
//!
//! Layout (bytes):
//!   [0, 32)     globals
//!   [32, 104)   own hand: 9 slots x 8
//!   [104, 224)  boards: own 5 slots then enemy 5 slots, x 12
//!   [224, 288)  pending choice options: 16 x 4
//!   [288, 296)  leader area: own/enemy emblem + faith counts and sums
//!   -- v1 --
//!   [296, 304)  header: version, graveyard / public-log / banished counts
//!   [304, 400)  own graveyard, newest first: 32 x 3 (card u16, flags)
//!   [400, 496)  enemy graveyard, same
//!   [496, 656)  own public card history, newest first: 40 x 4
//!               (card u16, kind, turn)
//!   [656, 816)  enemy public card history, same
//!   -- v2 --
//!   [816, 832)  globals 2: class ids, max health, evolutions this match,
//!               enemy cooperation, own followers destroyed / amulets
//!               activated this turn, empty-deck outcomes (see `V2G_*`)
//!   [832, 862)  emblems: own 5 then enemy 5, x 3 (source card u16,
//!               countdown + 1 or 0 = none)
//!   [862, 886)  faiths: own 4 then enemy 4, x 3 (source card u16, value)
//!   [886, 896)  reserved (0)
//!
//! Board slot, amulets (v2): byte 2 clue count, byte 3 = 1 when activated
//! this turn; bytes 10-11 countdown and earth sigils as in v0.
//! Emblem / faith card: dense index + 1 of the source card, 0xFFFF when the
//! source card is not in the bundle.
//!
//! Graveyard flags: bits 0-2 cause (1 spell resolved, 2 combat, 3 zero
//! health, 4 effect destroy, 5 countdown / earth sigil, 6 discard, 7 overdraw
//! or full hand, 0 other), bit 3 token, bit 4 derived, bit 5 follower, bit 6
//! spell, bit 7 amulet.
//! History kinds: 1 played, 2 discarded, 3 token added to hand, 4 returned to
//! hand, 5 banished from the board.

use crate::engine::Engine;
use crate::kw::Rt;
use crate::state::*;

pub const OBS_VERSION: u8 = 2;
pub const OBS_SIZE: usize = 896;
pub const OBS_V3_VERSION: u8 = 3;
pub const OBS_V3_SIZE: usize = 1024;
pub const ORACLE_OBS_SIZE: usize = 256;
const V3_DECK_OFF: usize = OBS_SIZE;        // [896, 976): 40 x u16 LE sorted own remaining deck
const V3_DECK_SLOTS: usize = 40;
const V3_CHOICE_META_OFF: usize = 976;      // [976, 984): 8 bytes choice source + unlock flags
const _: () = assert!(V3_DECK_OFF + V3_DECK_SLOTS * 2 == V3_CHOICE_META_OFF && V3_CHOICE_META_OFF + 8 <= OBS_V3_SIZE);
const HAND_OFF: usize = 32;
const BOARD_OFF: usize = 104;
const CHOICE_OFF: usize = 224;
const LEADER_OFF: usize = 288;
const V1_OFF: usize = 296;
const GY_OFF: usize = 304;
const GY_SLOTS: usize = 32;
const GY_W: usize = 3;
const LOG_OFF: usize = GY_OFF + 2 * GY_SLOTS * GY_W;
const LOG_SLOTS: usize = 40;
const LOG_W: usize = 4;
const V2_OFF: usize = LOG_OFF + 2 * LOG_SLOTS * LOG_W;
const EMBLEM_OFF: usize = V2_OFF + 16;
const EMBLEM_SLOTS: usize = 5;
const FAITH_OFF: usize = EMBLEM_OFF + 2 * EMBLEM_SLOTS * 3;
const FAITH_SLOTS: usize = 4;
const _: () = assert!(V2_OFF == 816 && FAITH_OFF + 2 * FAITH_SLOTS * 3 + 10 == OBS_SIZE);

// v2 globals, offsets from `V2_OFF`.
pub const V2G_CLASS: usize = 0; // own, enemy
pub const V2G_MAX_HEALTH: usize = 2; // own, enemy
pub const V2G_EVOLVED_MATCH: usize = 4; // own, enemy followers_evolved_this_match
pub const V2G_ENEMY_COOPERATION: usize = 6;
pub const V2G_OWN_DESTROYED_TURN: usize = 7;
pub const V2G_OWN_AMULETS_ACTIVATED: usize = 8;
pub const V2G_EMPTY_DECK: usize = 9; // own, enemy: 0 defeat, 1 victory

fn source_card(card_id: i64) -> u32 {
    crate::bundle::bundle().card(card_id).map_or(u16::MAX as u32, |c| c.index + 1)
}

pub fn obs_version() -> u8 {
    OBS_VERSION
}

fn gy_cause(c: &str) -> u8 {
    match c {
        "spell_resolved" => 1,
        "combat" => 2,
        "zero_health" => 3,
        "effect_destroy" => 4,
        "countdown_expired" | "earth_sigil_depleted" => 5,
        "discard" => 6,
        "overdraw" | "hand_full" => 7,
        _ => 0,
    }
}

#[inline]
fn c8(x: i64) -> u8 {
    x.clamp(0, 255) as u8
}

fn put_u16(buf: &mut [u8], at: usize, v: u32) {
    let v = v.min(u16::MAX as u32) as u16;
    buf[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn encode(e: &Engine, perspective: i64, out: &mut [u8]) {
    debug_assert!(out.len() >= OBS_SIZE);
    out[..OBS_SIZE].fill(0);
    let st = &e.state;
    let me = &st.players[perspective as usize];
    let op = &st.players[(1 - perspective) as usize];
    let g = &mut out[..32];
    g[0] = c8(st.turn);
    g[1] = match st.phase {
        Phase::Mulligan => 0,
        Phase::Main => 1,
        Phase::AwaitingChoice => 2,
        Phase::Finished => 3,
    };
    g[2] = (st.active_player == perspective) as u8;
    g[3] = (st.first_player == perspective) as u8;
    g[4] = c8(me.health);
    g[5] = c8(op.health);
    g[6] = c8(me.mana);
    g[7] = c8(me.max_mana);
    g[8] = c8(op.max_mana);
    g[9] = c8(me.evolution_points);
    g[10] = c8(me.super_evolution_points);
    g[11] = c8(op.evolution_points);
    g[12] = c8(op.super_evolution_points);
    g[13] = c8(me.deck.len() as i64);
    g[14] = c8(op.deck.len() as i64);
    g[15] = c8(me.hand.len() as i64);
    g[16] = c8(op.hand.len() as i64);
    g[17] = c8(me.shadows);
    g[18] = c8(op.shadows);
    g[19] = c8(me.cooperation);
    g[20] = c8(me.cards_played_this_turn);
    g[21] = c8(me.turns_started);
    g[22] = c8(op.turns_started);
    g[23] = (me.evolved_this_turn as u8) | ((me.super_evolved_this_turn as u8) << 1) | ((op.evolved_this_turn as u8) << 2);
    g[24] = (me.extra_pp_available as u8) | ((me.extra_pp_pending as u8) << 1) | ((op.extra_pp_available as u8) << 2);
    g[25] = c8(me.earth_sigils());
    g[26] = c8(op.earth_sigils());
    if let Some(r) = &st.pending_choice {
        g[27] = 1 + r.choice_kind as u8;
        g[28] = c8(r.target_count);
        g[29] = c8(r.selected_options.len() as i64);
        g[30] = c8(r.options.len() as i64);
    }
    g[31] = c8(me.follower_attacks_this_turn);

    for (i, c) in me.hand.iter().take(9).enumerate() {
        let b = HAND_OFF + i * 8;
        put_u16(out, b, c.definition.index + 1);
        out[b + 2] = c8(c.current_cost());
        out[b + 3] = c8(c.attack().unwrap_or(0));
        out[b + 4] = c8(c.life().unwrap_or(0));
        out[b + 5] = (c.definition.is_follower as u8) | ((c.definition.is_spell as u8) << 1) | ((c.definition.is_amulet as u8) << 2)
            | ((c.cannot_be_played as u8) << 3)
            | (((c.cost_modifiers.len() + c.stat_modifiers.len() > 0) as u8) << 4);
        out[b + 6] = c8(c.spellboost_count);
        out[b + 7] = c8(c.union_burst_gauge(me.turns_started));
    }
    for (side, p) in [me, op].iter().enumerate() {
        for (i, ent) in p.board.iter().take(5).enumerate() {
            let b = BOARD_OFF + (side * 5 + i) * 12;
            put_u16(out, b, ent.definition().index + 1);
            match ent {
                BoardCard::Unit(u) => {
                    out[b + 2] = c8(u.attack);
                    out[b + 3] = c8(u.health);
                    out[b + 4] = c8(u.max_health);
                    let rt = u.effective_rt();
                    put_u16(out, b + 5, rt as u32);
                    out[b + 7] = (u.can_attack as u8)
                        | ((u.rush_only as u8) << 1)
                        | ((u.evolved as u8) << 2)
                        | ((u.super_evolved as u8) << 3)
                        | (((u.barrier_charges > 0) as u8) << 4)
                        | ((u.ambush_active as u8) << 5)
                        | ((u.summoned_this_turn as u8) << 6)
                        | ((u.can_attack_leader() as u8) << 7);
                    out[b + 8] = c8(u.attacks_remaining);
                    out[b + 9] = (u.printed_abilities_removed as u8) | (((!u.granted_last_words.is_empty()) as u8) << 1);
                }
                BoardCard::Amulet(a) => {
                    out[b + 2] = c8(a.clue_count);
                    out[b + 3] = (a.activated_turn == Some(st.turn)) as u8;
                    out[b + 10] = 1 + c8(a.countdown.unwrap_or(-1) + 1);
                    out[b + 11] = c8(a.earth_sigil_count);
                }
            }
        }
    }
    if let Some(r) = &st.pending_choice {
        for (i, o) in r.options.iter().take(16).enumerate() {
            let b = CHOICE_OFF + i * 4;
            // kind: 1 board entity, 2 hand, 3 leader, 4 other
            let (kind, slot) = if let Some(l) = o.leader_player_index {
                (3u8, if l == perspective { 0 } else { 1 })
            } else if o.option_id.starts_with("hand:") {
                (2, o.entity_id.and_then(|id| me.hand.iter().position(|c| c.entity_id == id)).map_or(255, |x| x as u8))
            } else if let Some(id) = o.entity_id {
                let own = me.board.iter().position(|x| x.entity_id() == id).map(|x| x as u8);
                let enemy = op.board.iter().position(|x| x.entity_id() == id).map(|x| x as u8 + 5);
                (1, own.or(enemy).unwrap_or(255))
            } else {
                (4, i as u8)
            };
            out[b] = kind;
            out[b + 1] = slot;
            let card = o
                .entity_id
                .and_then(|id| {
                    st.players
                        .iter()
                        .flat_map(|p| p.board.iter().map(|x| (x.entity_id(), x.definition())))
                        .chain(st.players.iter().flat_map(|p| p.hand.iter().map(|c| (c.entity_id, c.definition))))
                        .chain(st.players.iter().flat_map(|p| p.graveyard.iter().map(|g| (g.entity_id, g.definition))))
                        .find(|(e, _)| *e == id)
                        .map(|(_, d)| d.index + 1)
                })
                .unwrap_or(0);
            put_u16(out, b + 2, card);
        }
    }
    let l = &mut out[LEADER_OFF..LEADER_OFF + 8];
    l[0] = c8(me.emblems.len() as i64);
    l[1] = c8(op.emblems.len() as i64);
    l[2] = c8(me.faiths.len() as i64);
    l[3] = c8(op.faiths.len() as i64);
    l[4] = c8(me.faiths.iter().map(|f| f.value).sum());
    l[5] = c8(op.faiths.iter().map(|f| f.value).sum());
    l[6] = c8(me.leader_barrier_charges);
    l[7] = c8(op.leader_barrier_charges);
    let _ = Rt::Ward;

    let pi = perspective as u8;
    out[V1_OFF] = OBS_VERSION;
    out[V1_OFF + 1] = c8(me.graveyard.len() as i64);
    out[V1_OFF + 2] = c8(op.graveyard.len() as i64);
    let mut log_totals = [0i64; 2];
    let mut log_written = [0usize; 2];
    for x in e.public_log.iter().rev() {
        let side = usize::from(x.owner != pi);
        log_totals[side] += 1;
        let i = log_written[side];
        if i < LOG_SLOTS {
            let b = LOG_OFF + (side * LOG_SLOTS + i) * LOG_W;
            put_u16(out, b, x.card as u32);
            out[b + 2] = x.kind;
            out[b + 3] = x.turn;
            log_written[side] += 1;
        }
    }
    out[V1_OFF + 3] = c8(log_totals[0]);
    out[V1_OFF + 4] = c8(log_totals[1]);
    out[V1_OFF + 5] = c8(me.banished.len() as i64);
    out[V1_OFF + 6] = c8(op.banished.len() as i64);
    for (side, p) in [me, op].iter().enumerate() {
        for (i, g) in p.graveyard.iter().rev().take(GY_SLOTS).enumerate() {
            let b = GY_OFF + (side * GY_SLOTS + i) * GY_W;
            let d = g.definition;
            put_u16(out, b, d.index + 1);
            out[b + 2] = gy_cause(g.entry_cause)
                | ((g.token as u8) << 3)
                | ((g.derived as u8) << 4)
                | ((d.is_follower as u8) << 5)
                | ((d.is_spell as u8) << 6)
                | ((d.is_amulet as u8) << 7);
        }
    }
    let g = &mut out[V2_OFF..V2_OFF + 16];
    for (k, p) in [me, op].iter().enumerate() {
        g[V2G_CLASS + k] = c8(p.class_id);
        g[V2G_MAX_HEALTH + k] = c8(p.max_health);
        g[V2G_EVOLVED_MATCH + k] = c8(p.followers_evolved_this_match);
        g[V2G_EMPTY_DECK + k] = (p.empty_deck_outcome == crate::types::EmptyDeckOutcome::Victory) as u8;
    }
    g[V2G_ENEMY_COOPERATION] = c8(op.cooperation);
    g[V2G_OWN_DESTROYED_TURN] = c8(me.followers_destroyed_this_turn);
    g[V2G_OWN_AMULETS_ACTIVATED] = c8(me.amulets_activated_this_turn.len() as i64);
    for (side, p) in [me, op].iter().enumerate() {
        for (i, em) in p.emblems.iter().take(EMBLEM_SLOTS).enumerate() {
            let b = EMBLEM_OFF + (side * EMBLEM_SLOTS + i) * 3;
            put_u16(out, b, source_card(em.source_card_id()));
            out[b + 2] = em.countdown.map_or(0, |c| c8(c + 1));
        }
        for (i, f) in p.faiths.iter().take(FAITH_SLOTS).enumerate() {
            let b = FAITH_OFF + (side * FAITH_SLOTS + i) * 3;
            put_u16(out, b, source_card(f.source_card_id()));
            out[b + 2] = c8(f.value);
        }
    }
}

fn encode_hand_slots(hand: &[HandCard], out: &mut [u8], turns_started: i64) {
    for (i, c) in hand.iter().take(9).enumerate() {
        let b = i * 8;
        put_u16(out, b, c.definition.index + 1);
        out[b + 2] = c8(c.current_cost());
        out[b + 3] = c8(c.attack().unwrap_or(0));
        out[b + 4] = c8(c.life().unwrap_or(0));
        out[b + 5] = (c.definition.is_follower as u8)
            | ((c.definition.is_spell as u8) << 1)
            | ((c.definition.is_amulet as u8) << 2)
            | ((c.cannot_be_played as u8) << 3)
            | (((c.cost_modifiers.len() + c.stat_modifiers.len() > 0) as u8) << 4);
        out[b + 6] = c8(c.spellboost_count);
        out[b + 7] = c8(c.union_burst_gauge(turns_started));
    }
}

fn deck_id(d: &DeckEntry) -> u16 {
    (d.card.index + 1).min(u16::MAX as u32) as u16
}

fn write_sorted_ids(ids: &[u16], out: &mut [u8]) {
    for (i, &v) in ids.iter().enumerate() {
        let b = i * 2;
        out[b] = (v & 0xff) as u8;
        out[b + 1] = (v >> 8) as u8;
    }
}

fn encode_sorted_deck_bag(deck: &[DeckEntry], out: &mut [u8]) {
    let mut ids: [u16; V3_DECK_SLOTS] = [0; V3_DECK_SLOTS];
    let n = deck.len().min(V3_DECK_SLOTS);
    for (i, d) in deck.iter().take(n).enumerate() {
        ids[i] = deck_id(d);
    }
    ids[..n].sort_unstable();
    write_sorted_ids(&ids[..n], out);
}

/// Exact-sequence-validated sorted deck multiset cache for batch workers.
/// Deck order itself is part of the validation key, so a hit never changes
/// the encoded bytes; reordered decks simply miss and are sorted again.
#[derive(Clone, Debug)]
pub(crate) struct DeckBagCache {
    len: usize,
    valid: bool,
    order: [u16; V3_DECK_SLOTS],
    sorted: [u16; V3_DECK_SLOTS],
}

impl DeckBagCache {
    pub(crate) fn new() -> Self {
        DeckBagCache { len: 0, valid: false, order: [0; V3_DECK_SLOTS], sorted: [0; V3_DECK_SLOTS] }
    }

    pub(crate) fn update(&mut self, deck: &[DeckEntry]) {
        let n = deck.len().min(V3_DECK_SLOTS);
        let mut same = self.valid && self.len == n;
        if same {
            for (i, d) in deck.iter().take(n).enumerate() {
                let id = deck_id(d);
                if self.order[i] != id {
                    same = false;
                    break;
                }
            }
        }
        if same {
            return;
        }
        self.order = [0; V3_DECK_SLOTS];
        for (i, d) in deck.iter().take(n).enumerate() {
            self.order[i] = deck_id(d);
        }
        self.sorted = self.order;
        self.sorted[..n].sort_unstable();
        self.len = n;
        self.valid = true;
    }

    fn write_to(&self, out: &mut [u8]) {
        write_sorted_ids(&self.sorted[..self.len], out);
    }
}

/// Public-only v3 observation (1024 B):
///   [0, 896)    exact obs_v2 layout (so v2 models can consume obs_v3[:, :896] directly!)
///   [896, 976)  own remaining deck multiset (sorted 40 x u16 LE, zero deck-order leakage)
///   [976, 984)  pending choice source card + semantic flags + evo/sevo unlock flags
///   [984, 1024) reserved (0)
pub fn encode_v3(e: &Engine, perspective: i64, out: &mut [u8]) {
    encode_v3_with_bag(e, perspective, out, None);
}

pub(crate) fn encode_v3_with_bag(e: &Engine, perspective: i64, out: &mut [u8], deck_bag: Option<&DeckBagCache>) {
    debug_assert!(out.len() >= OBS_V3_SIZE);
    encode(e, perspective, &mut out[..OBS_SIZE]);
    out[OBS_SIZE..OBS_V3_SIZE].fill(0);
    let st = &e.state;
    let me = &st.players[perspective as usize];
    let op = &st.players[(1 - perspective) as usize];
    if let Some(bag) = deck_bag {
        bag.write_to(&mut out[V3_DECK_OFF..V3_DECK_OFF + V3_DECK_SLOTS * 2]);
    } else {
        encode_sorted_deck_bag(&me.deck, &mut out[V3_DECK_OFF..V3_DECK_OFF + V3_DECK_SLOTS * 2]);
    }

    let mut src_card: u32 = 0;
    let mut cflags: u8 = 0;
    if let Some(req) = &st.pending_choice {
        if let Some(frame) = st.effect_stack.last() {
            src_card = frame.source_card.index + 1;
        } else if req.choice_kind == ChoiceKind::Fusion {
            if let Some(rest) = req.continuation_id.strip_prefix("fusion:") {
                if let Ok(eid) = rest.parse::<i64>() {
                    if let Some(hc) = me.hand.iter().find(|c| c.entity_id == eid) {
                        src_card = hc.definition.index + 1;
                    }
                }
            }
        }
        let is_mulligan = req.continuation_id.as_str() == "match_mulligan";
        cflags = (is_mulligan as u8)
            | (((req.choice_kind == ChoiceKind::Fusion) as u8) << 1)
            | (((req.choice_kind == ChoiceKind::Mode) as u8) << 2)
            | (((req.choice_kind == ChoiceKind::Hand) as u8) << 3)
            | (((req.choice_kind == ChoiceKind::Board) as u8) << 4)
            | (((req.choice_kind == ChoiceKind::Graveyard) as u8) << 5)
            | (((req.choice_kind == ChoiceKind::Confirm) as u8) << 6)
            | ((req.allow_duplicate_targets as u8) << 7);
    }
    put_u16(out, V3_CHOICE_META_OFF, src_card);
    out[V3_CHOICE_META_OFF + 2] = cflags;
    out[V3_CHOICE_META_OFF + 3] = c8(st.effect_stack.len() as i64);
    let me_evo_turn = e.evolution_unlock_turn(perspective);
    let me_sevo_turn = e.super_evolution_unlock_turn(perspective);
    let op_evo_turn = e.evolution_unlock_turn(1 - perspective);
    let op_sevo_turn = e.super_evolution_unlock_turn(1 - perspective);
    out[V3_CHOICE_META_OFF + 4] = ((me.turns_started >= me_evo_turn) as u8)
        | (((me.turns_started >= me_sevo_turn) as u8) << 1)
        | (((op.turns_started >= op_evo_turn) as u8) << 2)
        | (((op.turns_started >= op_sevo_turn) as u8) << 3);
    out[V3_CHOICE_META_OFF + 5] = c8((me_sevo_turn - me.turns_started).max(0));
    out[V3_CHOICE_META_OFF + 6] = c8((op_sevo_turn - op.turns_started).max(0));
    out[V3_CHOICE_META_OFF + 7] = c8(me.deck.len() as i64);
}

/// Privileged training-only observation (256 B) for the Oracle Critic:
///   [0, 72)    opponent true hand (9 x 8 B, identical layout to own hand)
///   [72, 152)  opponent remaining deck multiset (sorted 40 x u16 LE)
///   [152, 164) top 3 cards of own deck (3 x u16 LE) + top 3 of opp deck (3 x u16 LE)
///   [164, 176) oracle threat scalars
///   [176, 256) reserved (0)
pub fn encode_oracle(e: &Engine, perspective: i64, out: &mut [u8]) {
    encode_oracle_with_bag(e, perspective, out, None);
}

pub(crate) fn encode_oracle_with_bag(e: &Engine, perspective: i64, out: &mut [u8], deck_bag: Option<&DeckBagCache>) {
    debug_assert!(out.len() >= ORACLE_OBS_SIZE);
    out[..ORACLE_OBS_SIZE].fill(0);
    let st = &e.state;
    let me = &st.players[perspective as usize];
    let op = &st.players[(1 - perspective) as usize];
    encode_hand_slots(&op.hand, &mut out[0..72], op.turns_started);
    if let Some(bag) = deck_bag {
        bag.write_to(&mut out[72..152]);
    } else {
        encode_sorted_deck_bag(&op.deck, &mut out[72..152]);
    }
    // Deck top is at the end (pop from back) or front? Check deck draw order; encode both top 3 safely via rev()
    // Note: in swb-core `deck.remove(0)` draws from index 0 (front). Take first 3!
    for (i, d) in me.deck.iter().take(3).enumerate() {
        put_u16(out, 152 + i * 2, d.card.index + 1);
    }
    for (i, d) in op.deck.iter().take(3).enumerate() {
        put_u16(out, 158 + i * 2, d.card.index + 1);
    }
    let next_pp = (op.max_mana + 1).min(10);
    let mut playable_next = 0i64;
    let mut storm_atk = 0i64;
    let mut ward_cnt = 0i64;
    for c in &op.hand {
        if c.current_cost() <= next_pp {
            playable_next += 1;
            if c.definition.is_follower && (c.definition.orig_rt & Rt::Storm.bit() != 0) {
                storm_atk += c.attack().unwrap_or(0).max(0);
            }
            if c.definition.is_follower && (c.definition.orig_rt & Rt::Ward.bit() != 0) {
                ward_cnt += 1;
            }
        }
    }
    out[164] = c8(playable_next);
    out[165] = c8(storm_atk);
    out[166] = c8(ward_cnt);
    out[167] = ((op.turns_started + 1) >= e.evolution_unlock_turn(1 - perspective)) as u8;
    out[168] = ((op.turns_started + 1) >= e.super_evolution_unlock_turn(1 - perspective)) as u8;
}
