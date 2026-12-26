//! Select from destruction history, independent of the current graveyard.
use super::*;

/// Draw uniformly from physical destruction records, excluding all records
/// of the selected name before the next draw.
fn sample_distinct_history<T>(
    rng: &mut crate::mt::Mt19937,
    mut records: Vec<T>,
    limit: usize,
    name: impl Fn(&T) -> &str,
) -> Vec<T> {
    let mut selected = Vec::with_capacity(limit.min(records.len()));
    while selected.len() < limit && !records.is_empty() {
        let index = rng.choice_index(records.len());
        let chosen = records.swap_remove(index);
        records.retain(|record| name(record) != name(&chosen));
        selected.push(chosen);
    }
    selected
}

impl Engine {
    /// `_destroyed_follower_choices`.
    fn destroyed_follower_pool(&self, effect: &OpRef, fid: u64) -> RuleResult<Vec<(i64, Card)>> {
        let controller = self.fr(fid)?.controller;
        let mut records: Vec<(i64, Card)> = self
            .state
            .destroyed_followers
            .iter()
            .filter(|r| r.owner == controller)
            .filter(|r| {
                effect.history_filter.as_ref().is_none_or(|f| crate::eval::hand_filter_matches_card(f, r.definition))
            })
            .map(|r| (r.death_sequence, r.definition))
            .collect();
        records.sort_by_key(|r| r.0);
        if effect.highest_base_cost_only && !records.is_empty() {
            let hi = records.iter().map(|r| r.1.cost).max().unwrap();
            records.retain(|r| r.1.cost == hi);
        }
        if effect.distinct_card_names {
            let mut seen: Vec<&str> = vec![];
            records.retain(|r| {
                if seen.contains(&&*r.1.name) {
                    false
                } else {
                    seen.push(&r.1.name);
                    true
                }
            });
        }
        Ok(records)
    }

    fn destroyed_follower_choices(&mut self, effect: &OpRef, fid: u64, records: &[(i64, Card)]) -> RuleResult<Vec<i64>> {
        let controller = self.fr(fid)?.controller;
        if records.is_empty() {
            return Ok(vec![]);
        }
        if effect.kind == EffectKind::SummonDestroyedFollowers {
            let slots = self.cfg.max_board as i64 - self.p(controller).board.len() as i64;
            let count = effect.amount.min(slots.max(0)).min(records.len() as i64).max(0) as usize;
            return Ok(self.rng.sample(records, count).into_iter().map(|r| r.1.card_id).collect());
        }
        Ok((0..effect.amount.max(0)).map(|_| self.rng.choice(records).1.card_id).collect())
    }

    pub(super) fn execute_summon_destroyed_followers(&mut self, effect: &OpRef, fid: u64) -> RuleResult {
        let records = self.destroyed_follower_pool(effect, fid)?;
        for cid in self.destroyed_follower_choices(effect, fid, &records)? {
            let op = Self::op_with(effect, |o| {
                o.kind = EffectKind::Summon;
                o.target = TargetKind::OwnLeader;
                o.card_id = Some(cid);
                o.target_key = None;
            });
            self.execute_summon(&op, fid)?;
        }
        Ok(())
    }

    pub(super) fn execute_copy_destroyed_followers_to_deck(&mut self, effect: &OpRef, fid: u64) -> RuleResult {
        let records = self.destroyed_follower_pool(effect, fid)?;
        for cid in self.destroyed_follower_choices(effect, fid, &records)? {
            let op = Self::op_with(effect, |o| {
                o.kind = EffectKind::AddCardToDeck;
                o.card_id = Some(cid);
            });
            self.insert_deck_card(&op, fid, records.iter().map(|r| r.1.card_id).collect(), false)?;
        }
        Ok(())
    }

    pub(super) fn execute_summon_destroyed_amulets(&mut self, effect: &OpRef, fid: u64) -> RuleResult {
        let controller = self.fr(fid)?.controller;
        let slots = self.cfg.max_board as i64 - self.p(controller).board.len() as i64;
        if slots <= 0 {
            if let Some(tk) = &effect.target_key {
                self.bind_targets(fid, tk, &[], effect, None)?;
            }
            return Ok(());
        }
        let mut recs: Vec<DestroyedAmuletRecord> = self.state.destroyed_amulets.to_vec();
        recs.sort_by_key(|r| r.death_sequence);
        recs.retain(|r| {
            r.owner == controller
                && effect.history_filter.as_ref().is_none_or(|f| {
                    let mut f = f.clone();
                    f.card_type = None;
                    hand_filter_matches_def(&f, r.definition, r.effective_cost())
                })
        });
        if effect.highest_base_cost_only && !recs.is_empty() {
            let hc = recs.iter().map(|r| r.effective_cost()).max().unwrap();
            recs.retain(|r| r.effective_cost() == hc);
        }
        if recs.is_empty() {
            if let Some(tk) = &effect.target_key {
                self.bind_targets(fid, tk, &[], effect, None)?;
            }
            return Ok(());
        }
        let k = (effect.amount.max(0) as usize).min(slots as usize).min(recs.len());
        let selected = if effect.distinct_card_names {
            sample_distinct_history(&mut self.rng, recs, k, |r| r.definition.name.as_ref())
        } else {
            self.rng.sample(&recs, k)
        };
        let mut ids = vec![];
        for r in selected {
            let def = r.definition;
            let origin = origin_for_summoned_copy(def);
            let eid = self.state.allocate_entity_id();
            let mut a = Amulet::new(def, eid, origin).with_oid(self.new_oid());
            a.countdown = r.summon_countdown;
            a.play_mode_id = r.play_mode_id.clone();
            a.entered_turn = self.turn();
            a.source_origin = Some(r.source_origin.unwrap_or(r.origin));
            self.pm(controller).board.push(BoardCard::Amulet(a));
            ids.push(eid);
            let snap = Val::Board(ObjRef::of(self.find_board_entity(Some(eid))?));
            let mut ev = GameEvent::new(EventType::AmuletEntered, controller);
            ev.source_id = Some(eid);
            ev.metadata = dict! {
                "source" => snap,
                "card_id" => def.card_id,
                "origin" => origin.as_str(),
                "derived" => true,
                "token" => def.is_token() || origin == CardOrigin::Token,
                "via" => "destroyed_amulet_history",
                "copied_from_death_sequence" => r.death_sequence,
            };
            self.emit(ev);
            self.initialize_earth_sigil(eid, controller)?;
        }
        if let Some(tk) = &effect.target_key {
            self.bind_targets(fid, tk, &ids, effect, None)?;
        }
        Ok(())
    }

    pub(super) fn execute_copy_destroyed_followers_to_hand(&mut self, effect: &OpRef, fid: u64) -> RuleResult {
        let controller = self.fr(fid)?.controller;
        let mut recs: Vec<DestroyedFollowerRecord> = self.state.destroyed_followers.to_vec();
        recs.sort_by_key(|r| r.death_sequence);
        recs.retain(|r| {
            r.owner == controller
                && effect.history_filter.as_ref().is_none_or(|f| hand_filter_matches_card(f, r.definition))
        });
        if recs.is_empty() {
            return Ok(());
        }
        let k = (effect.amount.max(0) as usize).min(recs.len());
        // Preserve the distinct-name public candidate set used for hidden
        // world reconstruction, independently of the actual physical draw.
        let mut candidates: Vec<Card> = Vec::new();
        for r in &recs {
            if !effect.distinct_card_names || !candidates.iter().any(|c| c.name == r.definition.name) {
                candidates.push(r.definition);
            }
        }
        let selected = if effect.distinct_card_names {
            sample_distinct_history(&mut self.rng, recs, k, |r| r.definition.name.as_ref())
        } else {
            self.rng.sample(&recs, k)
        };
        let selection =
            if selected.len() > 1 { CopySelection::Group(self.state.next_entity_id) } else { CopySelection::Independent };
        for r in selected {
            let def = r.definition;
            let origin = origin_for_added_card(def);
            if self.p(controller).hand.len() >= self.cfg.max_hand {
                self.hand_full_to_graveyard(controller, def);
                continue;
            }
            let hid = self.append_hand_card(controller, DeckEntry::plain(def), origin, None);
            let hi = self.find_hand_card_req(controller, Some(hid))?;
            self.mark_copy_selection(controller, hi, candidates.clone(), None, selection);
            let hc = self.p(controller).hand[hi].clone();
            let mut ev = GameEvent::new(EventType::CardAddedToHand, controller);
            ev.source_id = Some(hid);
            ev.metadata = dict! {
                "card_id" => def.card_id,
                "card" => Val::Card(def),
                "source" => Val::Hand(Box::new(hc.clone())),
                "origin" => origin.as_str(),
                "derived" => true,
                "token" => def.is_token() || origin == CardOrigin::Token,
                "copied_from_death_sequence" => r.death_sequence,
                "revealed" => false,
                "cost_after" => hc.current_cost(),
            };
            self.emit(ev);
        }
        Ok(())
    }
}
