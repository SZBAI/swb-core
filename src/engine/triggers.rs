//! Ability dispatch, card listeners, emblem triggers, faith advancement.

use super::*;
use crate::dict;
use crate::eval::*;
use crate::kw::AbilityKeyword;
use crate::targeting::*;
use crate::val::{Dict, Val};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbilityEvent {
    CardPlayed,
    FollowerSummoned,
    FollowerEvolved,
    FollowerSuperEvolved,
    BeforeAttack,
    BeforeCombat,
    AfterDamage,
    FollowerDestroyed,
}

impl AbilityEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            AbilityEvent::CardPlayed => "card_played",
            AbilityEvent::FollowerSummoned => "follower_summoned",
            AbilityEvent::FollowerEvolved => "follower_evolved",
            AbilityEvent::FollowerSuperEvolved => "follower_super_evolved",
            AbilityEvent::BeforeAttack => "before_attack",
            AbilityEvent::BeforeCombat => "before_combat",
            AbilityEvent::AfterDamage => "after_damage",
            AbilityEvent::FollowerDestroyed => "follower_destroyed",
        }
    }
    pub fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "card_played" => AbilityEvent::CardPlayed,
            "follower_summoned" => AbilityEvent::FollowerSummoned,
            "follower_evolved" => AbilityEvent::FollowerEvolved,
            "follower_super_evolved" => AbilityEvent::FollowerSuperEvolved,
            "before_attack" => AbilityEvent::BeforeAttack,
            "before_combat" => AbilityEvent::BeforeCombat,
            "after_damage" => AbilityEvent::AfterDamage,
            "follower_destroyed" => AbilityEvent::FollowerDestroyed,
            _ => return None,
        })
    }
    pub fn for_event(t: EventType) -> Option<Self> {
        Some(match t {
            EventType::CardPlayed => AbilityEvent::CardPlayed,
            EventType::FollowerSummoned => AbilityEvent::FollowerSummoned,
            EventType::FollowerEvolved => AbilityEvent::FollowerEvolved,
            EventType::FollowerSuperEvolved => AbilityEvent::FollowerSuperEvolved,
            EventType::AttackDeclared => AbilityEvent::BeforeAttack,
            EventType::CombatStarted => AbilityEvent::BeforeCombat,
            EventType::DamageDealt => AbilityEvent::AfterDamage,
            EventType::FollowerDestroyed => AbilityEvent::FollowerDestroyed,
            _ => return None,
        })
    }
}

/// A Unit as referenced by an event (live if still on board, else snapshot).
pub fn val_unit(e: &Engine, v: &Val) -> Option<Unit> {
    match e.live_board(v) {
        Some(BoardCard::Unit(u)) => Some(u.clone()),
        _ => None,
    }
}

impl Engine {
    /// `_dispatch_ability(event, source_unit, target_unit, ...)`.
    pub fn dispatch_ability(
        &mut self,
        event: AbilityEvent,
        source: &Unit,
        target: Option<&Unit>,
        player_index: i64,
        trigger_keywords: bool,
        counts_as_evolution: bool,
    ) {
        if source.printed_abilities_removed {
            return;
        }
        if matches!(event, AbilityEvent::FollowerEvolved | AbilityEvent::FollowerSuperEvolved) {
            let mut triggers = vec![];
            if counts_as_evolution {
                triggers.push(Trigger::SelfEvolved);
            }
            if event == AbilityEvent::FollowerSuperEvolved {
                triggers.push(Trigger::SelfSuperEvolved);
            }
            if trigger_keywords {
                triggers.push(if event == AbilityEvent::FollowerSuperEvolved { Trigger::SuperEvolve } else { Trigger::Evolve });
            }
            self.execute_trigger_rule_batch(&triggers, source, target, player_index);
            return;
        }
        let structured = match event {
            AbilityEvent::BeforeAttack => Some((Trigger::Attack, AbilityKeyword::OnAttack)),
            AbilityEvent::BeforeCombat => Some((Trigger::Clash, AbilityKeyword::OnClash)),
            _ => None,
        };
        if let Some((trig, kw)) = structured {
            if !source.definition.has_ability(kw) && rb().has_rule(source.definition.card_id, trig) {
                self.execute_trigger_rule_batch(&[trig], source, target, player_index);
            }
            // AbilityHandlers.dispatch → handle_on_attack / handle_on_clash
            if source.definition.has_ability(kw) {
                self.execute_trigger_rule_batch(&[trig], source, target, player_index);
            }
        }
        // All other ability handlers only record placeholders.
    }

    pub fn execute_trigger_rule_batch(&mut self, triggers: &[Trigger], source: &Unit, target: Option<&Unit>, controller: i64) {
        if source.printed_abilities_removed {
            return;
        }
        let pending: Vec<(Trigger, Ops)> = triggers
            .iter()
            .filter_map(|&t| {
                let ops = rb().operations_for(source.definition.card_id, t);
                if ops.is_empty() {
                    None
                } else {
                    Some((t, ops.clone()))
                }
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        for (t, ops) in pending.into_iter().rev() {
            let at = if matches!(t, Trigger::Attack | Trigger::Clash) { target.map(|u| u.entity_id) } else { None };
            self.queue_effects(
                source.definition,
                Some(source.entity_id),
                ops,
                controller,
                t.as_str(),
                StartOpts { attack_target_entity_id: at, ..Default::default() },
            );
        }
        self.continue_effects();
    }

    // ------------------------------------------------------------ listeners

    fn listener_scope_matches(owner: i64, d: &CardListenerDefinition, ev: &GameEvent, active: i64, sid: i64) -> bool {
        if d.event_scope == EventScope::OwnerEvent && ev.player_index != owner {
            return false;
        }
        if d.event_scope == EventScope::OpponentEvent && ev.player_index == owner {
            return false;
        }
        if d.turn_scope == TurnScope::OwnerTurn && active != owner {
            return false;
        }
        if d.turn_scope == TurnScope::OpponentTurn && active == owner {
            return false;
        }
        match d.source_relation {
            SourceRelation::SelfRel => ev.source_id == Some(sid),
            SourceRelation::Other => ev.source_id.map_or(false, |s| s != sid),
            SourceRelation::Any => true,
        }
    }

    fn listener_can_activate(&self, eid: i64, cid: i64, di: i64, d: &CardListenerDefinition) -> bool {
        let key = (eid, cid, di);
        if d.once_per_turn && self.state.listener_once_per_turn_used.contains(&key) {
            return false;
        }
        match d.max_activations {
            None => true,
            Some(m) => {
                self.state.listener_activation_counts.iter().find(|(k, _)| *k == key).map_or(0, |(_, v)| *v) < m
            }
        }
    }

    fn record_listener_activation(&mut self, eid: i64, cid: i64, di: i64, d: &CardListenerDefinition) -> i64 {
        let key = (eid, cid, di);
        let counts = &mut self.state.listener_activation_counts;
        let c = match counts.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => {
                slot.1 += 1;
                slot.1
            }
            None => {
                counts.push((key, 1));
                1
            }
        };
        if d.once_per_turn && !self.state.listener_once_per_turn_used.contains(&key) {
            self.state.listener_once_per_turn_used.push(key);
        }
        c
    }

    fn listener_source_records(&self, ev: &GameEvent) -> Vec<Dict> {
        if matches!(&ev.listener_sources, Some(v) if v.is_empty()) || !rb().has_listener_event(ev.etype) {
            return vec![];
        }
        if let Some(ls) = &ev.listener_sources {
            let any_relevant = ls.iter().any(|(_, _, _, cid)| {
                rb().card(*cid).is_some_and(|card| card.listens_to(ev.etype))
            });
            if !any_relevant {
                return vec![];
            }
        }
        let active = if matches!(ev.etype, EventType::TurnStarted | EventType::TurnEnded) {
            ev.player_index
        } else {
            self.state.active_player
        };
        let mut records: Vec<(Vec<i64>, Dict)> = vec![];
        for owner in 0..2i64 {
            let p = self.p(owner);
            let mut zs: Vec<(i64, i64, i64, i64, Card)> = vec![];
            for (i, e) in p.board.iter().enumerate() {
                zs.push((0, i as i64, 0, e.entity_id(), e.definition()));
            }
            for (i, c) in p.hand.iter().enumerate() {
                zs.push((1, i as i64, 0, c.entity_id, c.definition));
            }
            for (seq, sub, eid) in self.leader_area_listener_sources(owner) {
                let cid = p
                    .emblems
                    .iter()
                    .find(|e| e.entity_id == eid)
                    .map(|e| e.source_card_id())
                    .or_else(|| p.faiths.iter().find(|f| f.entity_id == eid).map(|f| f.source_card_id()));
                if let Some(cid) = cid {
                    if let Some(d) = self.listener_source_definition(owner, "leader_area", eid, cid) {
                        zs.push((2, seq, sub, eid, d));
                    }
                }
            }
            for (zo, so, sub, eid, card) in zs {
                if !card.listens_to(ev.etype) {
                    continue;
                }
                let zone = match zo {
                    0 => ListenerZone::Board,
                    1 => ListenerZone::Hand,
                    _ => ListenerZone::LeaderArea,
                };
                if let Some(ls) = &ev.listener_sources {
                    if !ls.iter().any(|(o, z, e, c)| *o == owner && **z == *zone.as_str() && *e == eid && *c == card.card_id) {
                        continue;
                    }
                }
                for (di, d) in rb().listeners_for(card.card_id).iter().enumerate() {
                    if d.zone != zone || d.event != ev.etype {
                        continue;
                    }
                    if !Self::listener_scope_matches(owner, d, ev, active, eid) {
                        continue;
                    }
                    if let Some(f) = &d.event_filter {
                        if !self.event_card_filter_matches(Some(f), ev.etype.as_str(), Some(&ev.metadata)) {
                            continue;
                        }
                    }
                    if !self.listener_can_activate(eid, card.card_id, di as i64, d) {
                        continue;
                    }
                    let order = vec![if owner == active { 0 } else { 1 }, zo, so, sub, di as i64];
                    let rec = dict! {
                        "owner" => owner,
                        "zone" => zone.as_str(),
                        "source_entity_id" => eid,
                        "source_card_id" => card.card_id,
                        "definition_index" => di as i64,
                        "order" => Val::ints(&order),
                    };
                    records.push((order, rec));
                }
            }
        }
        records.sort_by(|a, b| a.0.cmp(&b.0));
        records.into_iter().map(|(_, r)| r).collect()
    }

    pub fn dispatch_card_listeners(&mut self, ev: &GameEvent) {
        let records = self.listener_source_records(ev);
        if records.is_empty() {
            return;
        }
        let bid = self.next_listener_batch_id;
        self.next_listener_batch_id += 1;
        let batch = dict! {
            "records" => Val::List(records.into_iter().map(Val::Dict).collect()),
            "event_type" => ev.etype.as_str(),
            "event_player" => ev.player_index,
            "event_source_id" => ev.source_id,
            "event_target_id" => ev.target_id,
            "event_amount" => ev.amount,
            "event_metadata" => Val::Dict(ev.metadata.clone()),
        };
        self.listener_batches.push((bid, batch));
        self.queue_next_card_listener(bid);
        self.continue_effects();
    }

    pub fn queue_next_card_listener(&mut self, bid: i64) {
        if Self::dict_get(&self.listener_batches, bid).is_none() {
            return;
        }
        if self.terminated() {
            Self::dict_pop(&mut self.listener_batches, bid);
            return;
        }
        loop {
            let rec = {
                let b = Self::dict_get_mut(&mut self.listener_batches, bid).unwrap();
                match b.get_mut("records") {
                    Some(Val::List(v)) => {
                        if v.is_empty() {
                            None
                        } else {
                            Some(v.remove(0))
                        }
                    }
                    _ => None,
                }
            };
            let rec = match rec {
                None => break,
                Some(Val::Dict(d)) => d,
                Some(_) => unreachable!(),
            };
            self.step();
            let owner = rec.int("owner").unwrap();
            let zone: Str = match rec.get("zone") { Some(Val::Str(z)) => z.clone(), _ => unreachable!() };
            let eid = rec.int("source_entity_id").unwrap();
            let cid = rec.int("source_card_id").unwrap();
            let di = rec.int("definition_index").unwrap();
            let source_card = match self.listener_source_definition(owner, &zone, eid, cid) {
                None => continue,
                Some(c) => c,
            };
            let defs = rb().listeners_for(cid);
            if di as usize >= defs.len() {
                continue;
            }
            let d = defs[di as usize].clone();
            if !self.listener_can_activate(eid, cid, di, &d) {
                continue;
            }
            let mut sb = 0;
            if &*zone == "hand" {
                match self.find_hand_card(owner, eid) {
                    Some(i) => sb = self.p(owner).hand[i].spellboost_count,
                    None => continue,
                }
            }
            if !d.conditions.is_empty() {
                let mut c = self.ectx(owner);
                c.source_entity_id = Some(eid);
                c.source_spellboost_count = sb;
                // `turn_ended` listeners of the ending player see the combo
                // count the turn ended with.
                let b = Self::dict_get(&self.listener_batches, bid).unwrap();
                if b.get("event_type").and_then(|v| v.as_str()) == Some("turn_ended") && b.int("event_player") == Some(owner) {
                    if let Some(Val::Dict(m)) = b.get("event_metadata") {
                        if let Some(Val::Int(n)) = m.get("cards_played_this_turn") {
                            c.combo_override = Some(*n);
                        }
                    }
                }
                if evaluate_conditions_without_target(&d.conditions, &c) != Partial::True {
                    continue;
                }
            }
            let count = self.record_listener_activation(eid, cid, di, &d);
            let b = Self::dict_get(&self.listener_batches, bid).unwrap();
            let etype = b.get("event_type").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let esid = b.int("event_source_id");
            let base_cost = match b.get("event_metadata") {
                Some(Val::Dict(m)) => m.int("base_cost"),
                _ => None,
            };
            let source_object = match b.get("event_metadata") {
                Some(Val::Dict(m)) => match m.get("source") {
                    Some(Val::Board(o)) => Some(o.clone()),
                    _ => None,
                },
                _ => None,
            };
            let fi = self.queue_effects(
                source_card,
                Some(eid),
                d.operations.clone(),
                owner,
                &format!("监听 {etype}"),
                StartOpts { source_spellboost_count: sb, ..Default::default() },
            );
            let f = &mut self.state.effect_stack[fi];
            f.listener_batch_id = Some(bid);
            f.listener_activation_owner = Some(owner);
            f.listener_activation_zone = Some(zone);
            f.listener_activation_entity_id = Some(eid);
            f.listener_activation_card_id = Some(cid);
            f.listener_activation_definition_index = Some(di);
            f.listener_activation_count = count;
            f.event_source_entity_id = esid;
            f.event_source_object = source_object;
            f.event_source_base_cost = base_cost.filter(|c| *c >= 0);
            return;
        }
        Self::dict_pop(&mut self.listener_batches, bid);
    }

    pub fn card_listener_batch_active(&self) -> bool {
        self.state.effect_stack.iter().any(|f| f.listener_batch_id.is_some())
    }

    // ------------------------------------------------------------ event card filters

    /// `_event_card_filter_matches(event_filter, event_type, event_metadata)`.
    pub fn event_card_filter_matches(&self, f: Option<&EventCardFilter>, event_type: &'static str, md: Option<&Dict>) -> bool {
        let f = match f {
            None => return true,
            Some(f) => f,
        };
        let empty = Dict::new();
        let md = md.unwrap_or(&empty);
        if let Some(cause) = &f.leave_cause {
            if md.get("cause").and_then(|v| v.as_str()) != Some(&**cause) {
                return false;
            }
        }
        if let Some(want) = f.health_decreased {
            let decreased = md.get("health_delta").and_then(|v| v.as_int()).unwrap_or(0) < 0;
            if decreased != want {
                return false;
            }
        }
        if event_type == "card_fused" {
            return match md.get("material_definitions") {
                Some(Val::List(defs)) => defs.iter().any(|d| match d {
                    Val::Card(c) => event_filter_matches(
                        f,
                        Some(c),
                        &EventSourceView { current_cost: None, has_keyword: None, card_type: None },
                        None,
                        false,
                        false,
                    ),
                    _ => false,
                }),
                _ => false,
            };
        }
        let mut source = md.getv("source");
        if source.is_none() {
            source = md.getv("definition");
        }
        if source.is_none() {
            source = md.getv("card");
        }
        let mut enhanced = false;
        if event_type == "card_played" {
            if let (Some(Val::Int(cid)), Some(Val::Str(mid))) = (md.get("card_id"), md.get("mode_id")) {
                enhanced = rb().modes_for(*cid).iter().any(|m| m.mode_id == *mid && m.is_enhance());
            }
        }
        let kws: Option<Vec<Str>> = match md.get("keywords") {
            Some(Val::List(v)) => Some(v.iter().filter_map(|x| match x { Val::Str(s) => Some(s.clone()), _ => None }).collect()),
            _ => None,
        };
        let cost_changed = md.get("cost_changed").map_or(false, |v| v.truthy());
        let md_card_type = if f.card_type.is_some() { md.get("card_type").and_then(|v| v.as_str()) } else { None };
        match source {
            Val::Card(c) => event_filter_matches(
                f,
                Some(c),
                &EventSourceView { current_cost: None, has_keyword: None, card_type: md_card_type },
                kws.as_deref(),
                enhanced,
                cost_changed,
            ),
            Val::Board(_) => {
                let e = self.live_board(source).unwrap();
                match e {
                    BoardCard::Unit(u) => {
                        let hk = |k: &str| u.has_keyword(k);
                        event_filter_matches(
                            f,
                            Some(u.definition),
                            &EventSourceView { current_cost: None, has_keyword: Some(&hk), card_type: None },
                            kws.as_deref(),
                            enhanced,
                            cost_changed,
                        )
                    }
                    BoardCard::Amulet(a) => event_filter_matches(
                        f,
                        Some(a.definition),
                        &EventSourceView { current_cost: None, has_keyword: None, card_type: Some("护符") },
                        kws.as_deref(),
                        enhanced,
                        cost_changed,
                    ),
                }
            }
            Val::Hand(h) => {
                let hk = |k: &str| h.has_keyword(k);
                event_filter_matches(
                    f,
                    Some(h.definition),
                    &EventSourceView { current_cost: Some(h.current_cost()), has_keyword: Some(&hk), card_type: None },
                    kws.as_deref(),
                    enhanced,
                    cost_changed,
                )
            }
            other => event_filter_matches(
                f,
                other.card_definition(),
                &EventSourceView { current_cost: None, has_keyword: None, card_type: md_card_type },
                kws.as_deref(),
                enhanced,
                cost_changed,
            ),
        }
    }

    // ------------------------------------------------------------ emblems

    pub fn emblem_trigger_for_event(ev: &GameEvent) -> Option<&'static str> {
        let t = match ev.etype {
            EventType::CardPlayed => Some("card_played"),
            EventType::CardDrawn => Some("card_drawn"),
            EventType::CardFused => Some("card_fused"),
            EventType::FollowerSummoned => Some("follower_summoned"),
            EventType::FollowerEvolved => Some("follower_evolved"),
            EventType::FollowerDestroyed => Some("follower_destroyed"),
            EventType::AmuletDestroyed => Some("amulet_destroyed"),
            EventType::DeathBatchEnd => Some("death_batch_end"),
            EventType::LeaderHealed => Some("leader_healed"),
            EventType::AmuletActivated => Some("amulet_activated"),
            EventType::AttackDeclared => Some("attack_declared"),
            _ => None,
        };
        if ev.etype == EventType::FollowerSuperEvolved && Self::event_counts_as_evolution(ev) {
            return Some("follower_evolved");
        }
        t
    }

    pub fn event_counts_as_evolution(ev: &GameEvent) -> bool {
        ev.etype == EventType::FollowerEvolved
            || (ev.etype == EventType::FollowerSuperEvolved
                && ev.metadata.get("counts_as_evolution").map_or(true, |v| v.truthy()))
    }

    fn check_emblem_trigger_scope(&self, pi: i64, tr: &EmblemTriggerRule, event_type: &'static str, event_player: Option<i64>) -> bool {
        let active = self.state.active_player;
        let ts_turn = matches!(event_type, "turn_start" | "turn_end");
        let ts = tr.turn_scope.unwrap_or(if ts_turn { TurnScope::OwnerTurn } else { TurnScope::AnyTurn });
        let es = tr.event_scope.unwrap_or(if ts_turn { EventScope::AnyEvent } else { EventScope::OwnerEvent });
        if ts == TurnScope::OwnerTurn && active != pi {
            return false;
        }
        if ts == TurnScope::OpponentTurn && active == pi {
            return false;
        }
        match es {
            EventScope::OwnerEvent => event_player == Some(pi),
            EventScope::OpponentEvent => event_player.map_or(false, |e| e != pi),
            EventScope::AnyEvent => true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_emblem_triggers(
        &mut self,
        event_type: &'static str,
        event_player: Option<i64>,
        source_id: Option<i64>,
        md: Option<&Dict>,
        eligible: Option<&[(i64, i64)]>,
        freeze: bool,
    ) {
        let mut records: Vec<(i64, i64, i64, Str, bool)> = vec![];
        for pi in 0..2i64 {
            for ei in &self.p(pi).emblems {
                if let Some(el) = eligible {
                    if !el.contains(&(pi, ei.entity_id)) {
                        continue;
                    }
                }
                for (ti, tr) in ei.definition.triggers.iter().enumerate() {
                    if &*tr.trigger != event_type {
                        continue;
                    }
                    if !(ei.can_activate(ti)
                        && self.check_emblem_trigger_scope(pi, tr, event_type, event_player)
                        && self.event_card_filter_matches(tr.event_filter.as_ref(), event_type, md))
                    {
                        continue;
                    }
                    if freeze {
                        let mut c = self.ectx(pi);
                        c.source_entity_id = source_id;
                        if evaluate_conditions_without_target(&tr.conditions, &c) != Partial::True {
                            continue;
                        }
                        if tr.operations.is_empty()
                            || !tr.operations.iter().any(|op| {
                                self.emblem_operation_can_start(op, pi, source_id, Some(ei.entity_id), ei.activation_count(ti) + 1)
                            })
                        {
                            continue;
                        }
                    }
                    records.push((pi, ei.entity_id, ti as i64, event_type.into(), freeze));
                }
            }
        }
        records.sort_by_key(|r| self.emblem_order_key(r.0, r.1, r.2));
        if records.is_empty() {
            return;
        }
        let event_target = md.map(|m| m.getv("target").clone()).unwrap_or(Val::None);
        let at = if event_type == "attack_declared" { event_target.entity_id() } else { None };
        let bid = self.next_emblem_batch_id;
        self.next_emblem_batch_id += 1;
        let g = |k: &str| md.map(|m| m.getv(k).clone()).unwrap_or(Val::None);
        let batch = dict! {
            "records" => Val::List(records.into_iter().map(|(a, b, c, d, e)| Val::List(vec![a.into(), b.into(), c.into(), Val::Str(d), e.into()])).collect()),
            "source_id" => source_id,
            "attack_target_entity_id" => at,
            "event_player" => event_player,
            "trigger_batch_id" => g("batch_id"),
            "trigger_batch_order_index" => g("batch_order_index"),
            "trigger_batch_record_count" => g("batch_record_count"),
        };
        self.emblem_batches.push((bid, batch));
        self.queue_next_emblem_trigger(bid);
        self.continue_effects();
    }

    fn emblem_order_key(&self, pi: i64, eid: i64, ti: i64) -> (i64, i64, i64) {
        let seq = self.p(pi).emblems.iter().find(|e| e.entity_id == eid).map_or(1_000_000_000, |e| e.created_sequence);
        (if pi == self.state.active_player { 0 } else { 1 }, seq, ti)
    }

    pub fn queue_next_emblem_trigger(&mut self, bid: i64) {
        if Self::dict_get(&self.emblem_batches, bid).is_none() {
            return;
        }
        if self.terminated() {
            Self::dict_pop(&mut self.emblem_batches, bid);
            return;
        }
        loop {
            let rec = {
                let b = Self::dict_get_mut(&mut self.emblem_batches, bid).unwrap();
                match b.get_mut("records") {
                    Some(Val::List(v)) if !v.is_empty() => Some(v.remove(0)),
                    _ => None,
                }
            };
            let rec = match rec {
                None => break,
                Some(Val::List(r)) => r,
                _ => unreachable!(),
            };
            let pi = rec[0].as_int().unwrap();
            let eid = rec[1].as_int().unwrap();
            let ti = rec[2].as_int().unwrap() as usize;
            let et: Str = match &rec[3] { Val::Str(z) => z.clone(), _ => unreachable!() };
            let frozen = rec.len() >= 5 && rec[4].truthy();
            let ei = match self.p(pi).emblems.iter().find(|e| e.entity_id == eid) {
                None => continue,
                Some(e) => e.clone(),
            };
            if ti >= ei.definition.triggers.len() {
                continue;
            }
            let tr = ei.definition.triggers[ti].clone();
            if tr.trigger != et {
                continue;
            }
            if !ei.can_activate(ti) {
                continue;
            }
            let (bsrc, bat) = {
                let b = Self::dict_get(&self.emblem_batches, bid).unwrap();
                (b.int("source_id"), b.int("attack_target_entity_id"))
            };
            if !tr.conditions.is_empty() && !frozen {
                let mut c = self.ectx(pi);
                c.source_entity_id = bsrc;
                c.attack_target_entity_id = bat;
                if evaluate_conditions_without_target(&tr.conditions, &c) != Partial::True {
                    continue;
                }
            }
            if tr.operations.is_empty() {
                continue;
            }
            if !frozen
                && !tr.operations.iter().any(|op| self.emblem_operation_can_start(op, pi, bsrc, Some(ei.entity_id), ei.activation_count(ti) + 1))
            {
                continue;
            }
            let source_card = match rb().card(ei.definition.source_card_id) {
                Some(c) => c,
                None => crate::unsupported!("emblem source card {} missing", ei.definition.source_card_id),
            };
            let fi = self.queue_effects(
                source_card,
                bsrc,
                tr.operations.clone(),
                pi,
                &format!("纹章 {et}"),
                StartOpts { attack_target_entity_id: bat, ..Default::default() },
            );
            let f = &mut self.state.effect_stack[fi];
            f.event_source_entity_id = bsrc;
            f.emblem_batch_id = Some(bid);
            f.emblem_activation_owner = Some(pi);
            f.emblem_activation_entity_id = Some(ei.entity_id);
            f.emblem_activation_trigger_index = Some(ti as i64);
            f.listener_activation_count = ei.activation_count(ti) + 1;
            return;
        }
        Self::dict_pop(&mut self.emblem_batches, bid);
    }

    pub fn record_emblem_frame_activation(&mut self, f: &EffectFrame) {
        let (pi, eid, ti) = match (f.emblem_activation_owner, f.emblem_activation_entity_id, f.emblem_activation_trigger_index) {
            (Some(a), Some(b), Some(c)) => (a, b, c as usize),
            _ => return,
        };
        if f.decision_meta.get("optional_declined").map_or(false, |v| v.truthy())
            && !f.decision_meta.get("optional_accepted").map_or(false, |v| v.truthy())
        {
            return;
        }
        if let Some(e) = self.pm(pi).emblems.iter_mut().find(|e| e.entity_id == eid) {
            if e.can_activate(ti) {
                e.record_activation(ti);
            }
        }
    }

    pub fn emblem_operation_can_start(&self, op: &Op, controller: i64, sid: Option<i64>, emblem_eid: Option<i64>, activation_count: i64) -> bool {
        if op.kind == EffectKind::TargetExists {
            let branch = if self.target_exists_for(op, controller, sid, 0) { &op.then_operations } else { &op.else_operations };
            return !branch.is_empty();
        }
        let cs = {
            let mut c = self.ectx(controller);
            c.source_entity_id = sid;
            c.listener_activation_count = activation_count;
            evaluate_conditions_without_target(&op.conditions, &c)
        };
        if op.kind == EffectKind::Conditional {
            let branch: Vec<OpRef> = match cs {
                Partial::True => op.then_operations.to_vec(),
                Partial::False => op.else_operations.to_vec(),
                Partial::DependsOnTarget => {
                    let mut v = op.then_operations.to_vec();
                    v.extend(op.else_operations.iter().cloned());
                    v
                }
            };
            return branch.iter().any(|b| self.emblem_operation_can_start(b, controller, sid, emblem_eid, activation_count));
        }
        if cs == Partial::False {
            return false;
        }
        match op.target {
            TargetKind::OwnLeader | TargetKind::EnemyLeader => return true,
            TargetKind::EmblemSelf => {
                return emblem_eid.map_or(false, |e| {
                    self.state.players.iter().any(|p| p.emblems.iter().any(|x| x.entity_id == e))
                })
            }
            TargetKind::SelfTarget => {
                let s = match sid {
                    None => return false,
                    Some(s) => s,
                };
                if self.try_find_board_entity(s).is_none() {
                    return matches!(op.kind, EffectKind::ReduceCountdown | EffectKind::IncreaseCountdown)
                        && self.state.players.iter().any(|p| p.emblems.iter().any(|x| x.entity_id == s));
                }
                return true;
            }
            TargetKind::PreviousTarget => return false,
            _ => {}
        }
        if op.kind == EffectKind::DistributeDamage {
            return op.include_leader || self.p(1 - controller).board.iter().any(|e| e.is_unit());
        }
        match op.target {
            TargetKind::OwnHand
            | TargetKind::RandomOwnHand
            | TargetKind::RandomEnemyHand
            | TargetKind::AllOwnHand
            | TargetKind::AllEnemyHand => return !hand_candidates(op, controller, &self.state.players, sid).1.is_empty(),
            TargetKind::AllLeaders => return !leader_target_ids(op, &self.state.players).is_empty(),
            TargetKind::AllEnemyUnitsAndLeader => return true,
            TargetKind::AllOwnEmblems => {
                return self
                    .p(controller)
                    .emblems
                    .iter()
                    .any(|e| e.countdown.is_some() && op.emblem_id.as_ref().map_or(true, |id| *id == e.emblem_id))
            }
            _ => {}
        }
        if is_graveyard_target(op.target) {
            return !graveyard_candidates(op, controller, &self.state.players).is_empty();
        }
        if is_choice_target(op.target) || is_random_target(op.target) || is_all_target(op.target) {
            let mut c = target_candidates(op, controller, &self.state.players, sid);
            if is_choice_target(op.target) {
                c.retain(|&e| {
                    let ent = self.find_board_entity(Some(e));
                    !(ent.as_unit().map_or(false, |u| u.ambush_active) && self.entity_owner(e) != controller)
                });
            }
            if cs == Partial::DependsOnTarget {
                c.retain(|&e| self.target_conditions_met(&op.conditions, e, controller, sid, 0));
            }
            return !c.is_empty();
        }
        true
    }

    // ------------------------------------------------------------ faiths

    pub fn advance_faiths_for_event(&mut self, pi: i64, trigger: FaithTrigger, ev: &GameEvent) {
        let mut order: Vec<usize> = (0..self.p(pi).faiths.len()).collect();
        order.sort_by_key(|&i| self.p(pi).faiths[i].created_sequence);
        for &i in &order {
            let rules = self.p(pi).faiths[i].definition.triggers.clone();
            for rule in &rules {
                if rule.trigger != trigger {
                    continue;
                }
                if !self.event_card_filter_matches(rule.event_filter.as_ref(), ev.etype.as_str(), Some(&ev.metadata)) {
                    continue;
                }
                let delta = rule.amount * if trigger == FaithTrigger::ModeSelected { ev.amount } else { 1 };
                let inst = &mut self.pm(pi).faiths[i];
                let before = inst.value;
                inst.value += delta;
                let (eid, fid, scid, after) = (inst.entity_id, inst.faith_id().clone(), inst.source_card_id(), inst.value);
                let se = match ev.metadata.get("super_evolution") {
                    Some(v) => v.truthy(),
                    None => ev.etype == EventType::FollowerSuperEvolved,
                };
                let mut e = GameEvent::new(EventType::FaithValueChanged, pi);
                e.source_id = Some(eid);
                e.amount = delta;
                e.metadata = dict! {
                    "faith_id" => Val::Str(fid),
                    "source_card_id" => scid,
                    "faith_value_before" => before,
                    "faith_value_after" => after,
                    "trigger" => trigger.as_str(),
                    "trigger_source_id" => ev.source_id,
                    "super_evolution" => se,
                };
                self.emit(e);
            }
        }
        let mut accepted: Vec<(i64, Str, Str, i64, Ops, Card)> = vec![];
        for &i in &order {
            let inst = &self.p(pi).faiths[i];
            let sc = match self.listener_source_definition(pi, "leader_area", inst.entity_id, inst.source_card_id()) {
                None => continue,
                Some(c) => c,
            };
            let mut abil = inst.granted_abilities.clone();
            abil.sort_by_key(|a| a.granted_sequence);
            for a in abil {
                if a.trigger == trigger {
                    accepted.push((inst.entity_id, inst.faith_id().clone(), a.ability_id.clone(), a.granted_sequence, a.operations.clone(), sc));
                }
            }
        }
        for (eid, fid, aid, gs, _, _) in &accepted {
            let mut e = GameEvent::new(EventType::FaithAbilityTriggered, pi);
            e.source_id = Some(*eid);
            e.target_id = ev.source_id;
            e.metadata = dict! {
                "faith_id" => Val::Str(fid.clone()),
                "ability_id" => Val::Str(aid.clone()),
                "faith_trigger" => trigger.as_str(),
                "granted_sequence" => *gs,
                "trigger_source_id" => ev.source_id,
            };
            self.emit(e);
        }
        for (eid, _, aid, _, ops, sc) in accepted.iter().rev() {
            self.queue_effects(sc, Some(*eid), ops.clone(), pi, &format!("信仰能力:{aid}"), StartOpts::default());
        }
        if !accepted.is_empty() {
            self.continue_effects();
        }
    }
}
