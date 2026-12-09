//! Zone helpers: entity lookup, hand cards, `_emit`, `_ensure_entity_ids`,
//! `_expire_modifiers`, listener source lookup.

use super::exec::expire_duration_values;
use super::*;
use crate::kw::Rt;
use crate::val::Val;
use crate::{illegal, internal};

/// Bitset over entity ids (`seen: set[int]` in `_ensure_entity_ids`).
struct SeenSet {
    bits: Vec<u64>,
}

impl SeenSet {
    fn new(limit: i64) -> Self {
        SeenSet { bits: vec![0; (limit.max(1) as usize + 64) / 64 + 1] }
    }
    fn contains(&self, id: &i64) -> bool {
        let i = *id as usize;
        *id >= 0 && i / 64 < self.bits.len() && self.bits[i / 64] & (1 << (i % 64)) != 0
    }
    fn push(&mut self, id: i64) {
        if id < 0 {
            return;
        }
        let i = id as usize;
        if i / 64 >= self.bits.len() {
            self.bits.resize(i / 64 + 1, 0);
        }
        self.bits[i / 64] |= 1 << (i % 64);
    }
}

impl Engine {
    pub fn try_find_board_entity(&self, id: i64) -> Option<&BoardCard> {
        self.state.players.iter().flat_map(|p| p.board.iter()).find(|e| e.entity_id() == id)
    }
    pub fn find_board_entity(&self, id: Option<i64>) -> &BoardCard {
        let id = match id {
            None => illegal!("A board entity target is required"),
            Some(i) => i,
        };
        match self.try_find_board_entity(id) {
            Some(e) => e,
            None => illegal!("Board entity {id} does not exist"),
        }
    }
    pub fn find_board_entity_mut(&mut self, id: i64) -> &mut BoardCard {
        for p in self.state.players.iter_mut() {
            for e in p.board.iter_mut() {
                if e.entity_id() == id {
                    return e;
                }
            }
        }
        illegal!("Board entity {id} does not exist")
    }
    pub fn find_unit(&self, id: i64) -> &Unit {
        match self.find_board_entity(Some(id)) {
            BoardCard::Unit(u) => u,
            _ => illegal!("Unit {id} is not on the expected board"),
        }
    }
    pub fn find_unit_mut(&mut self, id: i64) -> &mut Unit {
        match self.find_board_entity_mut(id) {
            BoardCard::Unit(u) => u,
            _ => illegal!("Unit {id} is not on the expected board"),
        }
    }
    pub fn entity_owner(&self, id: i64) -> i64 {
        for (i, p) in self.state.players.iter().enumerate() {
            if p.board.iter().any(|e| e.entity_id() == id) {
                return i as i64;
            }
        }
        illegal!("Board entity {id} does not have an owner")
    }
    pub fn try_entity_owner(&self, id: i64) -> Option<i64> {
        self.state.players.iter().position(|p| p.board.iter().any(|e| e.entity_id() == id)).map(|i| i as i64)
    }
    pub fn board_index(&self, pi: i64, id: i64) -> Option<usize> {
        self.p(pi).board.iter().position(|e| e.entity_id() == id)
    }

    /// `_find_hand_card` → index (None if absent; callers raise as needed).
    pub fn find_hand_card(&self, pi: i64, id: i64) -> Option<usize> {
        self.p(pi).hand.iter().position(|c| c.entity_id == id)
    }
    pub fn find_hand_card_req(&self, pi: i64, id: Option<i64>) -> usize {
        let id = match id {
            None => illegal!("A hand target is required"),
            Some(i) => i,
        };
        match self.find_hand_card(pi, id) {
            Some(i) => i,
            None => illegal!("Hand entity {id} does not exist"),
        }
    }
    pub fn find_hand_card_with_owner(&self, id: Option<i64>) -> (i64, usize) {
        let id = match id {
            None => illegal!("A hand target is required"),
            Some(i) => i,
        };
        for owner in 0..2 {
            if let Some(i) = self.find_hand_card(owner, id) {
                return (owner, i);
            }
        }
        illegal!("Hand entity {id} does not exist")
    }

    /// Resolve an object reference stored in event metadata to the live board
    /// entity (Python keeps the object; we keep a snapshot + id).
    pub fn live_board<'a>(&'a self, v: &'a Val) -> Option<&'a BoardCard> {
        match v {
            Val::Board(b) => self.resolve_object(b),
            _ => None,
        }
    }

    /// The current state of the Python object a snapshot refers to.
    pub fn resolve_object(&self, r: &crate::val::ObjRef) -> Option<&BoardCard> {
        let oid = r.oid;
        if let Some(e) = self.state.players.iter().flat_map(|p| p.board.iter()).find(|e| e.oid() == oid) {
            return Some(e);
        }
        self.departed.iter().rev().find(|e| e.oid() == oid)
    }

    pub fn remove_board_at(&mut self, pi: i64, idx: usize) -> BoardCard {
        let e = self.pm(pi).board.remove(idx);
        self.departed.push(e.clone());
        e
    }

    /// Drop departed objects nothing references any more (called between
    /// transitions; keeps clones memcpy-cheap).
    pub fn prune_departed(&mut self) {
        if self.departed.is_empty() {
            return;
        }
        let mut live: Vec<u64> = vec![];
        fn walk(v: &Val, out: &mut Vec<u64>) {
            match v {
                Val::Board(b) => out.push(b.oid),
                Val::List(x) | Val::Set(x) => x.iter().for_each(|i| walk(i, out)),
                Val::Dict(d) => d.0.iter().for_each(|(_, i)| walk(i, out)),
                Val::IntDict(d) => d.iter().for_each(|(_, i)| walk(i, out)),
                Val::Event(e) => e.metadata.0.iter().for_each(|(_, i)| walk(i, out)),
                Val::Frame(f) => f.decision_meta.0.iter().for_each(|(_, i)| walk(i, out)),
                _ => {}
            }
        }
        for e in &self.state.event_queue {
            e.metadata.0.iter().for_each(|(_, v)| walk(v, &mut live));
        }
        for f in &self.state.effect_stack {
            f.decision_meta.0.iter().for_each(|(_, v)| walk(v, &mut live));
            if let Some(o) = &f.event_source_object {
                live.push(o.oid);
            }
        }
        for d in self.suspended_action_state.iter().chain(&self.suspended_event_stack) {
            d.0.iter().for_each(|(_, v)| walk(v, &mut live));
        }
        for (_, d) in self.listener_batches.iter().chain(self.emblem_batches.iter()).chain(self.emblem_expiration_batches.iter()) {
            d.0.iter().for_each(|(_, v)| walk(v, &mut live));
        }
        self.departed.retain(|e| live.contains(&e.oid()));
    }

    pub fn replace_board_at(&mut self, pi: i64, idx: usize, new: BoardCard) {
        let old = std::mem::replace(&mut self.pm(pi).board[idx], new);
        self.departed.push(old);
    }

    /// `_ensure_entity_ids`. With `ensure_fixes == 0` over every acceptance
    /// run, release builds only keep the hand-id view and the rulebook-derived
    /// hand fields in sync (allocation-free); debug builds run the full check.
    pub fn ensure_entity_ids(&mut self) {
        if self.entity_check_version == self.state_version {
            return;
        }
        #[cfg(not(debug_assertions))]
        {
            let mut odd = false;
            for p in self.state.players.iter_mut() {
                if p.hand_entity_ids.len() != p.hand.len() {
                    odd = true;
                }
                for (i, c) in p.hand.iter_mut().enumerate() {
                    c.spellboost_cost_reduction = c.definition.sb_reduction;
                    c.cannot_be_played = c.definition.cannot_play;
                    if c.entity_id <= 0 || p.hand_entity_ids.get(i) != Some(&c.entity_id) {
                        odd = true;
                    }
                }
                if p.board.iter().any(|e| e.entity_id() <= 0) {
                    odd = true;
                }
            }
            if !odd {
                self.entity_check_version = self.state_version;
                return;
            }
        }
        self.ensure_entity_ids_full();
        self.entity_check_version = self.state_version;
    }

    pub fn ensure_entity_ids_full(&mut self) {
        let mut seen = SeenSet::new(self.state.next_entity_id);
        let mut fixes = false;
        for pi in 0..self.state.players.len() {
            for m in &self.state.players[pi].fusion_materials {
                if m.entity_id <= 0 {
                    illegal!("Fusion material entity_id must be positive");
                }
                if seen.contains(&m.entity_id) {
                    illegal!("Fusion material {} exists in multiple zones", m.entity_id);
                }
                seen.push(m.entity_id);
            }
            let n = self.state.players[pi].hand.len();
            for i in 0..n {
                let old = self.state.players[pi].hand_entity_ids.get(i).copied().unwrap_or(0);
                let c = &mut self.state.players[pi].hand[i];
                if c.entity_id <= 0 {
                    c.entity_id = old;
                }
                c.spellboost_cost_reduction = c.definition.sb_reduction;
                c.cannot_be_played = c.definition.cannot_play;
                if c.entity_id <= 0 || seen.contains(&c.entity_id) {
                    fixes = true;
                    let nid = self.state.allocate_entity_id();
                    self.state.players[pi].hand[i].entity_id = nid;
                }
                seen.push(self.state.players[pi].hand[i].entity_id);
            }
            let ids: Vec<i64> = self.state.players[pi].hand.iter().map(|c| c.entity_id).collect();
            self.state.players[pi].hand_entity_ids = ids;
            let nb = self.state.players[pi].board.len();
            for i in 0..nb {
                let id = self.state.players[pi].board[i].entity_id();
                if id <= 0 || seen.contains(&id) {
                    fixes = true;
                    let nid = self.state.allocate_entity_id();
                    match &mut self.state.players[pi].board[i] {
                        BoardCard::Unit(u) => u.entity_id = nid,
                        BoardCard::Amulet(a) => a.entity_id = nid,
                    }
                }
                seen.push(self.state.players[pi].board[i].entity_id());
            }
            let ne = self.state.players[pi].emblems.len();
            for i in 0..ne {
                let id = self.state.players[pi].emblems[i].entity_id;
                if id <= 0 || seen.contains(&id) {
                    fixes = true;
                    let nid = self.state.allocate_entity_id();
                    self.state.players[pi].emblems[i].entity_id = nid;
                }
                seen.push(self.state.players[pi].emblems[i].entity_id);
            }
            let nf = self.state.players[pi].faiths.len();
            for i in 0..nf {
                let id = self.state.players[pi].faiths[i].entity_id;
                if id <= 0 || seen.contains(&id) {
                    fixes = true;
                    let nid = self.state.allocate_entity_id();
                    self.state.players[pi].faiths[i].entity_id = nid;
                }
                seen.push(self.state.players[pi].faiths[i].entity_id);
            }
            for g in self.state.players[pi].graveyard.iter() {
                if g.entity_id <= 0 {
                    illegal!("Graveyard entity_id must be positive");
                }
                if seen.contains(&g.entity_id) {
                    illegal!("Entity {} exists in multiple zones", g.entity_id);
                }
                seen.push(g.entity_id);
            }
        }
        if fixes {
            self.ensure_fixes += 1;
        }
    }

    pub fn make_hand_card(def: Card, entity_id: i64, origin: CardOrigin, source_origin: Option<CardOrigin>, fused: &[i64]) -> HandCard {
        let mut c = HandCard::new(def, entity_id);
        c.spellboost_cost_reduction = rb().spellboost_cost_reduction(def.card_id);
        c.cannot_be_played = rb().cannot_be_played(def.card_id);
        c.origin = origin;
        c.source_origin = source_origin;
        c.fused_material_ids = fused.to_vec();
        for k in rb().non_intrinsic_keywords(def.card_id) {
            match Rt::from_str_opt(&k) {
                Some(rt) => c.printed_keyword_overrides |= rt.bit(),
                None => internal!("non-runtime printed keyword override {k}"),
            }
        }
        c
    }

    /// `_append_hand_card`; returns the new hand card's entity id.
    pub fn append_hand_card(&mut self, pi: i64, entry: DeckEntry, origin: CardOrigin, source_origin: Option<CardOrigin>) -> i64 {
        self.append_hand_card_fused(pi, entry, origin, source_origin, &[])
    }

    pub fn append_hand_card_fused(
        &mut self,
        pi: i64,
        entry: DeckEntry,
        origin: CardOrigin,
        source_origin: Option<CardOrigin>,
        fused: &[i64],
    ) -> i64 {
        let eid = self.state.allocate_entity_id();
        let mut c = Self::make_hand_card(entry.card, eid, origin, source_origin, fused);
        if let Some(m) = entry.mods {
            c.cost_modifiers.extend(m.cost_modifiers);
            c.stat_modifiers.extend(m.stat_modifiers);
            c.spellboost_count += m.spellboost_count;
        }
        let p = self.pm(pi);
        p.hand.push(c);
        p.hand_entity_ids.push(eid);
        eid
    }

    pub fn apply_hand_card_runtime_to_unit(&mut self, hc: &HandCard, uid: i64) {
        let u = self.find_unit_mut(uid);
        for name in crate::kw::rt_names_sorted(hc.permanent_keywords) {
            u.add_keyword(Rt::from_str_opt(name).unwrap(), "permanent", None);
        }
        for m in &hc.temporary_keywords {
            u.add_keyword(m.keyword, &m.duration, m.expires_for_player);
        }
        for name in crate::kw::rt_names_sorted(hc.removed_keywords) {
            u.remove_keyword(Rt::from_str_opt(name).unwrap(), "permanent", None);
        }
        for m in &hc.temporary_keyword_removals {
            u.remove_keyword(m.keyword, &m.duration, Some(m.expires_for_player));
        }
        u.granted_last_words = hc.granted_last_words.clone();
        u.effect_destroy_immunity = hc.effect_destroy_immunity;
        if hc.last_words_removed {
            u.last_words_removed = true;
        }
    }

    pub fn expire_modifiers(&mut self, d: ModifierDuration, pi: i64) {
        let durs = expire_duration_values(d);
        for p in self.state.players.iter_mut() {
            for ds in durs {
                p.expire_leader_damage_modifiers(ds, pi);
            }
            for e in p.board.iter_mut() {
                if let BoardCard::Unit(u) = e {
                    for ds in durs {
                        u.expire_keywords(ds, pi);
                        u.expire_stat_modifiers(ds, pi);
                        u.expire_attack_capacity(ds, pi);
                        u.expire_attack_restrictions(ds, pi);
                        u.expire_targeting_restrictions(ds, pi);
                    }
                }
            }
            for c in p.hand.iter_mut() {
                for ds in durs {
                    c.expire_cost_modifiers(ds, pi);
                    c.expire_stat_modifiers(ds, pi);
                    c.expire_keywords(ds, pi);
                }
            }
        }
    }

    pub fn leader_area_listener_sources(&self, pi: i64) -> Vec<(i64, i64, i64)> {
        let p = self.p(pi);
        let mut v: Vec<(i64, i64, i64)> = p.emblems.iter().map(|e| (e.created_sequence, 0, e.entity_id)).collect();
        v.extend(p.faiths.iter().map(|f| (f.created_sequence, 1, f.entity_id)));
        v.sort();
        v
    }

    fn leader_area_card_id(&self, pi: i64, eid: i64) -> Option<i64> {
        let p = self.p(pi);
        p.emblems
            .iter()
            .find(|e| e.entity_id == eid)
            .map(|e| e.source_card_id())
            .or_else(|| p.faiths.iter().find(|f| f.entity_id == eid).map(|f| f.source_card_id()))
    }

    fn log_public(&mut self, ev: &GameEvent) {
        let kind = match ev.etype {
            EventType::CardPlayed => 1,
            EventType::CardDiscarded => 2,
            EventType::CardAddedToHand => 3,
            EventType::CardReturnedToHand => 4,
            EventType::CardBanished => 5,
            _ => return,
        };
        let md = &ev.metadata;
        let card = match kind {
            3 if md.get("token").and_then(|v| v.as_bool()) != Some(true)
                || md.get("revealed").and_then(|v| v.as_bool()) == Some(false) =>
            {
                return
            }
            1..=3 => md.get("card_id").and_then(|v| v.as_int()).and_then(|c| rb().card(c)),
            _ => match md.get("source") {
                Some(Val::Board(b)) => Some(b.card),
                _ => None,
            },
        };
        let Some(card) = card else { return };
        let e = PubCard {
            owner: ev.player_index.clamp(0, 1) as u8,
            kind,
            turn: self.state.turn.clamp(0, 255) as u8,
            card: (card.index + 1).min(u16::MAX as u32) as u16,
        };
        hist_mut(&mut self.public_log).push(e);
    }

    fn event_card_id(ev: &GameEvent) -> Option<i64> {
        let md = &ev.metadata;
        if let Some(cid) = md.get("card_id").and_then(|v| v.as_int()) {
            return Some(cid);
        }
        if let Some(Val::Card(c)) = md.get("card") {
            return Some(c.card_id);
        }
        if let Some(Val::Card(c)) = md.get("definition") {
            return Some(c.card_id);
        }
        match md.get("source") {
            Some(Val::Board(b)) => Some(b.card.card_id),
            Some(Val::Hand(h)) => Some(h.definition.card_id),
            Some(Val::Card(c)) => Some(c.card_id),
            _ => None,
        }
    }

    fn record_event(&mut self, ev: &GameEvent) {
        let md = &ev.metadata;
        let seat = ev.player_index;
        let turn = self.state.turn;
        let mut rec = |kind: &'static str| -> RecordedEvent {
            self.next_event_seq += 1;
            RecordedEvent {
                seq: self.next_event_seq,
                turn,
                kind,
                seat,
                card_id: None,
                card_public: true,
                target_seat: None,
                target_zone: None,
                target_card_id: None,
                amount: None,
                mode: None,
                cause: None,
            }
        };
        let out = match ev.etype {
            EventType::TurnStarted => rec("turn_started"),
            EventType::TurnEnded => rec("turn_ended"),
            EventType::CardDrawn => {
                let mut r = rec("card_drawn");
                r.card_id = Self::event_card_id(ev);
                r.card_public = false;
                r
            }
            EventType::CardPlayed => {
                let mut r = rec("card_played");
                r.card_id = Self::event_card_id(ev);
                r.mode = md.get("mode_id").and_then(|v| v.as_str()).map(str::to_string);
                r
            }
            EventType::FollowerSummoned => {
                let mut r = rec("follower_summoned");
                r.card_id = Self::event_card_id(ev);
                r.cause = md.get("via").and_then(|v| v.as_str()).map(str::to_string);
                r
            }
            EventType::AmuletEntered => {
                let mut r = rec("amulet_entered");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::SpellResolved => {
                let mut r = rec("spell_resolved");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::FollowerEvolved => {
                let mut r = rec("follower_evolved");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::FollowerSuperEvolved => {
                let mut r = rec("follower_super_evolved");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::AttackDeclared => {
                let mut r = rec("attack_declared");
                r.card_id = Self::event_card_id(ev);
                r.target_seat = Some(1 - seat);
                match md.get("target") {
                    Some(Val::Board(b)) => {
                        r.target_zone = Some("board");
                        r.target_card_id = Some(b.card.card_id);
                    }
                    _ => {
                        r.target_zone = Some("leader");
                    }
                }
                r
            }
            EventType::DamageApplied => {
                let mut r = rec("damage_applied");
                r.amount = Some(ev.amount);
                r.cause = md.get("damage_type").and_then(|v| v.as_str()).map(str::to_string);
                if let Some(tp) = md.get("target_player").and_then(|v| v.as_int()) {
                    r.target_seat = Some(tp);
                    r.target_zone = Some("leader");
                } else if let Some(tid) = ev.target_id {
                    r.target_zone = Some("board");
                    r.target_seat = self.try_entity_owner(tid);
                    r.target_card_id = self
                        .try_find_board_entity(tid)
                        .map(|b| b.definition().card_id)
                        .or_else(|| self.departed.iter().rev().find(|b| b.entity_id() == tid).map(|b| b.definition().card_id));
                }
                r
            }
            EventType::LeaderHealed => {
                let mut r = rec("leader_healed");
                r.amount = Some(ev.amount);
                r
            }
            EventType::DrainHealed => {
                let mut r = rec("drain_healed");
                r.card_id = Self::event_card_id(ev);
                r.amount = Some(ev.amount);
                r
            }
            EventType::BarrierConsumed => {
                let mut r = rec("barrier_consumed");
                if let Some(tp) = md.get("target_player").and_then(|v| v.as_int()) {
                    r.target_seat = Some(tp);
                    r.target_zone = Some("leader");
                } else if let Some(tid) = ev.target_id {
                    r.target_seat = self.try_entity_owner(tid);
                    r.target_zone = Some("board");
                    r.target_card_id = md.get("card_id").and_then(|v| v.as_int());
                }
                r
            }
            EventType::FollowerDestroyed => {
                let mut r = rec("follower_destroyed");
                r.card_id = Self::event_card_id(ev);
                r.cause = md.get("cause").and_then(|v| v.as_str()).map(str::to_string);
                r
            }
            EventType::AmuletDestroyed => {
                let mut r = rec("amulet_destroyed");
                r.card_id = Self::event_card_id(ev);
                r.cause = md.get("cause").and_then(|v| v.as_str()).map(str::to_string);
                r
            }
            EventType::CardBanished => {
                let mut r = rec("card_banished");
                r.card_id = Self::event_card_id(ev);
                let from_zone = md.get("from_zone").and_then(|v| v.as_str());
                // Only cards banished from the face-up board are publicly identified;
                // deck/hand/graveyard banishes keep card_id private to the owner.
                r.card_public = matches!(from_zone, None | Some("board"))
                    && matches!(md.get("source"), Some(Val::Board(_)));
                r.cause = md
                    .get("replaced_leave_cause")
                    .or_else(|| md.get("cause"))
                    .or_else(|| md.get("from_zone"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                r
            }
            EventType::CardDiscarded => {
                let mut r = rec("card_discarded");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::CardReturnedToHand => {
                let mut r = rec("card_returned_to_hand");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::CardAddedToHand => {
                let mut r = rec("card_added_to_hand");
                r.card_id = Self::event_card_id(ev);
                r.card_public = md.get("revealed").and_then(|v| v.as_bool()) != Some(false);
                r
            }
            EventType::CardFused => {
                let mut r = rec("card_fused");
                r.card_id = md.get("fusion_card_id").and_then(|v| v.as_int());
                r.card_public = true;
                r.amount = Some(ev.amount);
                r
            }
            EventType::GraveyardEntered => {
                let cause = md.get("cause").and_then(|v| v.as_str());
                if !matches!(cause, Some("overdraw" | "hand_full")) {
                    return;
                }
                let mut r = rec("card_burned");
                r.card_id = Self::event_card_id(ev);
                r.card_public = false;
                r.cause = cause.map(str::to_string);
                r
            }
            EventType::AmuletActivated => {
                let mut r = rec("amulet_activated");
                r.card_id = Self::event_card_id(ev);
                r
            }
            EventType::ExtraPpUsed => rec("extra_pp_used"),
            EventType::GameEnded => {
                if self.recorded_events.iter().any(|r| r.kind == "game_ended") {
                    return;
                }
                let mut r = rec("game_ended");
                r.target_seat = md.get("winner").and_then(|v| v.as_int());
                r
            }
            _ => return,
        };
        self.recorded_events.push(out);
    }

    pub fn emit(&mut self, mut ev: GameEvent) {
        if ev.etype == EventType::CardPlayed {
            let played = match ev.metadata.get("card") {
                Some(Val::Card(c)) => Some(*c),
                _ => match ev.metadata.get("source") {
                    Some(v @ (Val::Board(_) | Val::Hand(_))) => v.card_definition(),
                    _ => None,
                },
            };
            if let Some(c) = played {
                hist_mut(&mut self.pm(ev.player_index).played_cards).push(c);
            }
        }
        self.log_public(&ev);
        if self.record_events {
            self.record_event(&ev);
        }
        if ev.listener_sources.is_none() {
            let mut ls: Vec<(i64, Str, i64, i64)> = vec![];
            for owner in 0..2i64 {
                let p = self.p(owner);
                for e in &p.board {
                    if e.definition().has_listeners {
                        ls.push((owner, "board".into(), e.entity_id(), e.definition().card_id));
                    }
                }
                for c in &p.hand {
                    if c.definition.has_listeners {
                        ls.push((owner, "hand".into(), c.entity_id, c.card_id()));
                    }
                }
                for (_, _, eid) in self.leader_area_listener_sources(owner) {
                    if let Some(cid) = self.leader_area_card_id(owner, eid) {
                        if rb().card(cid).map_or(false, |c| c.has_listeners) {
                            ls.push((owner, "leader_area".into(), eid, cid));
                        }
                    }
                }
            }
            ev.listener_sources = Some(ls);
        }
        if ev.emblem_sources.is_none() {
            let mut es = vec![];
            for (owner, p) in self.state.players.iter().enumerate() {
                for e in &p.emblems {
                    es.push((owner as i64, e.entity_id));
                }
            }
            ev.emblem_sources = Some(es);
        }
        self.events_emitted += 1;
        self.state.event_queue.push_back(ev);
    }

    pub fn listener_source_definition(&self, owner: i64, zone: &str, entity_id: i64, card_id: i64) -> Option<Card> {
        if owner != 0 && owner != 1 {
            return None;
        }
        let p = self.p(owner);
        match zone {
            "board" => {
                for e in &p.board {
                    if e.entity_id() == entity_id && e.definition().card_id == card_id {
                        if let BoardCard::Unit(u) = e {
                            if u.printed_abilities_removed {
                                return None;
                            }
                        }
                        return Some(e.definition());
                    }
                }
                None
            }
            "hand" => p.hand.iter().find(|c| c.entity_id == entity_id && c.card_id() == card_id).map(|c| c.definition),
            "leader_area" => {
                let present = p.emblems.iter().any(|e| e.entity_id == entity_id && e.source_card_id() == card_id)
                    || p.faiths.iter().any(|f| f.entity_id == entity_id && f.source_card_id() == card_id);
                if !present {
                    return None;
                }
                if let Some(c) = rb().card(card_id) {
                    return Some(c);
                }
                self.deck_lists[owner as usize].iter().find(|c| c.card_id == card_id).copied()
            }
            _ => None,
        }
    }
}
