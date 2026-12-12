//! `conditions.py` + filter `matches` methods from `effects.py` / `listeners.py`.

use crate::bundle::Card;
use crate::kw::normalize_name;
use crate::state::*;
use crate::types::*;
use crate::val::Val;

pub const OVERFLOW_MAX_MANA_THRESHOLD: i64 = 7;

#[derive(Clone)]
pub struct EvalContext<'a> {
    pub controller: i64,
    pub players: &'a [PlayerState],
    pub source_entity_id: Option<i64>,
    pub target_entity_id: Option<i64>,
    pub attack_target_entity_id: Option<i64>,
    pub source_card_id: Option<i64>,
    pub source_fusion_count: i64,
    pub source_fusion_distinct_name_count: i64,
    pub source_spellboost_count: i64,
    pub source_cost: i64,
    pub distributed_value: i64,
    pub listener_activation_count: i64,
    pub event_source_entity_id: Option<i64>,
    pub event_source_base_cost: Option<i64>,
    pub source_snapshot: Option<&'a SourceStateSnapshot>,
    pub target_snapshot: Option<&'a BoundTargetSnapshot>,
    pub bound_target_snapshots: Option<&'a [(Str, Vec<BoundTargetSnapshot>)]>,
    pub controller_super_evolution_unlocked: bool,
    pub opponent_super_evolution_unlocked: bool,
    pub turn: i64,
    pub destroyed_followers: &'a [DestroyedFollowerRecord],
    pub follower_entries: &'a [FollowerEntryRecord],
    /// `combo_override`: combo snapshot carried by `turn_ended` listeners.
    pub combo_override: Option<i64>,
    /// From `EffectFrame::rally_override`: pre-play Rally snapshot used by a
    /// played follower's fanfare (excludes both the follower and copies summoned
    /// during the same fanfare).
    pub rally_override: Option<i64>,
}

impl<'a> EvalContext<'a> {
    pub fn new(controller: i64, players: &'a [PlayerState]) -> Self {
        EvalContext {
            controller,
            players,
            source_entity_id: None,
            target_entity_id: None,
            attack_target_entity_id: None,
            source_card_id: None,
            source_fusion_count: 0,
            source_fusion_distinct_name_count: 0,
            source_spellboost_count: 0,
            source_cost: 0,
            distributed_value: 0,
            listener_activation_count: 0,
            event_source_entity_id: None,
            event_source_base_cost: None,
            source_snapshot: None,
            target_snapshot: None,
            bound_target_snapshots: None,
            controller_super_evolution_unlocked: false,
            opponent_super_evolution_unlocked: false,
            turn: 0,
            destroyed_followers: &[],
            follower_entries: &[],
            combo_override: None,
            rally_override: None,
        }
    }
    pub fn player(&self) -> &'a PlayerState {
        &self.players[self.controller as usize]
    }
    pub fn opponent(&self) -> &'a PlayerState {
        &self.players[(1 - self.controller) as usize]
    }
    /// Controller's Rally (协作) count as seen by this context.
    pub fn controller_cooperation(&self) -> i64 {
        self.rally_override.unwrap_or_else(|| self.player().cooperation)
    }
    pub fn find_board_entity(&self, entity_id: Option<i64>) -> Option<&'a BoardCard> {
        let id = entity_id?;
        for p in self.players {
            for e in &p.board {
                if e.entity_id() == id {
                    return Some(e);
                }
            }
        }
        None
    }
    pub fn source_entity(&self) -> Option<&'a BoardCard> {
        self.find_board_entity(self.source_entity_id)
    }
    pub fn target_entity(&self) -> Option<&'a BoardCard> {
        self.find_board_entity(self.target_entity_id)
    }
    fn bound(&self, key: &Option<Str>) -> &'a [BoundTargetSnapshot] {
        let k: &str = key.as_deref().unwrap_or("");
        match self.bound_target_snapshots {
            None => &[],
            Some(b) => b.iter().find(|(kk, _)| &**kk == k).map_or(&[], |(_, v)| v.as_slice()),
        }
    }
}

// ---------------------------------------------------------------- filters

/// `DeckFilter.keyword`: an ability keyword of the card definition.
fn deck_keyword_ok(f: &DeckFilter, card: Card) -> bool {
    f.keyword.as_ref().map_or(true, |k| {
        crate::kw::AbilityKeyword::from_str_opt(k).map_or(false, |a| card.has_ability(a))
    })
}

pub fn deck_filter_matches(f: &DeckFilter, card: Card) -> bool {
    deck_keyword_ok(f, card)
        && f.card_type.as_ref().map_or(true, |t| **t == *card.card_type)
        && f.class_id.map_or(true, |c| c == card.class_id)
        && f.class_name.as_ref().map_or(true, |c| **c == *card.class_name)
        && f.cost_min.map_or(true, |c| card.cost >= c)
        && f.cost_max.map_or(true, |c| card.cost <= c)
        && (f.costs.is_empty() || f.costs.contains(&card.cost))
        && f.card_id.map_or(true, |c| c == card.card_id)
        && (f.card_ids.is_empty() || f.card_ids.contains(&card.card_id))
        && f.card_name.as_ref().map_or(true, |n| **n == *card.name)
        && f.tribe_id.map_or(true, |t| t == card.tribe_id)
        && f.tribe_name.as_ref().map_or(true, |t| **t == *card.tribe_name)
        && f.life_min.map_or(true, |m| card.life.map_or(false, |l| l >= m))
        && f.life_max.map_or(true, |m| card.life.map_or(false, |l| l <= m))
}

/// `DeckFilter.matches(entry)` for a deck entry (a `DeckCard` reports its
/// runtime `cost` / `life`).
pub fn deck_filter_matches_entry(f: &DeckFilter, e: &DeckEntry) -> bool {
    let card = e.card;
    // `cost_basis: "base"` matches costs on the printed cost.
    let cost = if f.base_cost { card.cost } else { e.cost() };
    let life = e.life();
    deck_keyword_ok(f, card)
        && f.card_type.as_ref().map_or(true, |t| **t == *card.card_type)
        && f.class_id.map_or(true, |c| c == card.class_id)
        && f.class_name.as_ref().map_or(true, |c| **c == *card.class_name)
        && f.cost_min.map_or(true, |c| cost >= c)
        && f.cost_max.map_or(true, |c| cost <= c)
        && (f.costs.is_empty() || f.costs.contains(&cost))
        && f.card_id.map_or(true, |c| c == card.card_id)
        && (f.card_ids.is_empty() || f.card_ids.contains(&card.card_id))
        && f.card_name.as_ref().map_or(true, |n| **n == *card.name)
        && f.tribe_id.map_or(true, |t| t == card.tribe_id)
        && f.tribe_name.as_ref().map_or(true, |t| **t == *card.tribe_name)
        && f.life_min.map_or(true, |m| life.map_or(false, |l| l >= m))
        && f.life_max.map_or(true, |m| life.map_or(false, |l| l <= m))
}

/// `HandFilter.matches(card)` where `cost` is `current_cost` for hand cards.
pub fn hand_filter_matches_def(f: &HandFilter, def: Card, cost: i64) -> bool {
    f.card_type.as_ref().map_or(true, |t| **t == *def.card_type)
        && f.class_id.map_or(true, |c| c == def.class_id)
        && f.class_name.as_ref().map_or(true, |c| **c == *def.class_name)
        && f.cost_min.map_or(true, |c| cost >= c)
        && f.cost_max.map_or(true, |c| cost <= c)
        && f.card_id.map_or(true, |c| c == def.card_id)
        && !f.exclude_card_ids.contains(&def.card_id)
        && f.card_name.as_ref().map_or(true, |n| **n == *def.name)
        && f.tribe_id.map_or(true, |t| t == def.tribe_id)
        && f.tribe_name.as_ref().map_or(true, |t| **t == *def.tribe_name)
        && f.keyword.as_ref().map_or(true, |k| ability_value_in(def, k))
}

pub fn hand_filter_matches_card(f: &HandFilter, def: Card) -> bool {
    hand_filter_matches_def(f, def, def.cost)
}

pub fn hand_filter_matches_hand(f: &HandFilter, card: &HandCard) -> bool {
    hand_filter_matches_def(f, card.definition, card.current_cost())
}

/// `keyword in {ability.value for ability in definition.abilities}`
pub fn ability_value_in(def: Card, keyword: &str) -> bool {
    match crate::kw::AbilityKeyword::from_str_opt(keyword) {
        Some(k) => def.has_ability(k),
        None => false,
    }
}

fn board_filter_def(f: &BoardFilter, card: Card) -> bool {
    f.card_type.as_ref().map_or(true, |t| **t == *card.card_type)
        && f.class_id.map_or(true, |c| c == card.class_id)
        && f.class_name.as_ref().map_or(true, |c| **c == *card.class_name)
        && f.cost_min.map_or(true, |c| card.cost >= c)
        && f.cost_max.map_or(true, |c| card.cost <= c)
        && f.card_id.map_or(true, |c| c == card.card_id)
        && f.card_name.as_ref().map_or(true, |n| **n == *card.name)
        && f.tribe_id.map_or(true, |t| t == card.tribe_id)
        && f.tribe_name.as_ref().map_or(true, |t| **t == *card.tribe_name)
        && f.exclude_tribe_name.as_ref().map_or(true, |t| **t != *card.tribe_name)
}

pub fn board_filter_matches_card(f: &BoardFilter, card: Card) -> bool {
    board_filter_def(f, card) && f.keyword.as_ref().map_or(true, |k| ability_value_in(card, k))
}

pub fn board_filter_matches_entity(f: &BoardFilter, e: &BoardCard) -> bool {
    if !board_filter_def(f, e.definition()) {
        return false;
    }
    let unit = e.as_unit();
    if let Some(k) = &f.keyword {
        match unit {
            Some(u) if u.has_keyword(k) => {}
            _ => return false,
        }
    }
    let evolved = unit.map_or(false, |u| u.evolved);
    if let Some(v) = f.evolved {
        if evolved != v {
            return false;
        }
    }
    let sevolved = unit.map_or(false, |u| u.super_evolved);
    if let Some(v) = f.super_evolved {
        if sevolved != v {
            return false;
        }
    }
    if let Some(v) = f.damaged {
        match unit {
            None => return false,
            Some(u) => {
                if (u.health < u.max_health) != v {
                    return false;
                }
            }
        }
    }
    if let Some(v) = f.attacked_this_turn {
        match unit {
            None => return false,
            Some(u) => {
                if (u.attacks_remaining < u.attacks_per_turn()) != v {
                    return false;
                }
            }
        }
    }
    true
}

/// `EventCardFilter.matches(definition, event_source, event_keywords, ...)`.
/// `source_cost`: `getattr(event_source, "current_cost", definition.cost)`;
/// `source_kw`: `has_keyword` of the event source if it has one.
pub struct EventSourceView<'a> {
    pub current_cost: Option<i64>,
    pub has_keyword: Option<&'a dyn Fn(&str) -> bool>,
    /// Card type of the event source when it differs from the printed one
    /// (a crystallized follower is an amulet on the board).
    pub card_type: Option<&'a str>,
}

pub fn event_filter_matches(
    f: &EventCardFilter,
    def: Option<Card>,
    source: &EventSourceView,
    event_keywords: Option<&[Str]>,
    enhanced: bool,
    cost_changed: bool,
) -> bool {
    let def = match def {
        None => return false,
        Some(d) => d,
    };
    let current_cost = source.current_cost.unwrap_or(def.cost);
    if !(f.card_type.as_ref().map_or(true, |t| **t == *source.card_type.unwrap_or(&def.card_type))
        && f.class_id.map_or(true, |c| c == def.class_id)
        && f.class_name.as_ref().map_or(true, |c| **c == *def.class_name)
        && f.tribe_id.map_or(true, |t| t == def.tribe_id)
        && f.tribe_name.as_ref().map_or(true, |t| **t == *def.tribe_name)
        && f.cost_min.map_or(true, |c| def.cost >= c)
        && f.cost_max.map_or(true, |c| def.cost <= c)
        && (f.current_costs.is_empty() || f.current_costs.contains(&current_cost))
        && f.card_id.map_or(true, |c| c == def.card_id)
        && f.card_name.as_ref().map_or(true, |n| **n == *def.name)
        && f.enhanced.map_or(true, |e| e == enhanced)
        && f.cost_changed.map_or(true, |c| c == cost_changed))
    {
        return false;
    }
    let kw = match &f.keyword {
        None => return true,
        Some(k) => k,
    };
    let canonical = normalize_name(kw);
    if let Some(ks) = event_keywords {
        return ks.iter().any(|k| normalize_name(k) == canonical);
    }
    if let Some(h) = source.has_keyword {
        return h(canonical);
    }
    def.keywords.iter().any(|k| normalize_name(k) == canonical)
}

// ---------------------------------------------------------------- conditions

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Partial {
    True,
    False,
    DependsOnTarget,
}

fn target_dependent(t: ConditionType) -> bool {
    use ConditionType::*;
    matches!(
        t,
        TargetHasLastWords
            | TargetAttackAtMost
            | TargetAttackAtLeast
            | TargetHealthAtMost
            | TargetHealthAtLeast
            | TargetHasKeyword
            | TargetIsOwn
            | TargetCardTypeIs
    )
}

pub fn evaluate_conditions_without_target(conds: &[Condition], ctx: &EvalContext) -> Partial {
    let results: Vec<Partial> = conds.iter().map(|c| evaluate_without_target(c, ctx)).collect();
    if results.contains(&Partial::False) {
        return Partial::False;
    }
    if results.contains(&Partial::DependsOnTarget) {
        return Partial::DependsOnTarget;
    }
    Partial::True
}

fn evaluate_without_target(cond: &Condition, ctx: &EvalContext) -> Partial {
    if target_dependent(cond.ctype) {
        return Partial::DependsOnTarget;
    }
    match cond.ctype {
        ConditionType::All => {
            let r: Vec<Partial> = cond.conditions.iter().map(|c| evaluate_without_target(c, ctx)).collect();
            if r.contains(&Partial::False) {
                Partial::False
            } else if r.contains(&Partial::DependsOnTarget) {
                Partial::DependsOnTarget
            } else {
                Partial::True
            }
        }
        ConditionType::Any => {
            let r: Vec<Partial> = cond.conditions.iter().map(|c| evaluate_without_target(c, ctx)).collect();
            if r.contains(&Partial::True) {
                Partial::True
            } else if r.contains(&Partial::DependsOnTarget) {
                Partial::DependsOnTarget
            } else {
                Partial::False
            }
        }
        ConditionType::Not => match evaluate_without_target(&cond.conditions[0], ctx) {
            Partial::True => Partial::False,
            Partial::False => Partial::True,
            Partial::DependsOnTarget => Partial::DependsOnTarget,
        },
        _ => {
            if evaluate_condition(cond, Some(ctx)) {
                Partial::True
            } else {
                Partial::False
            }
        }
    }
}

fn matching_board_count(board: &[BoardCard], cond: &Condition) -> i64 {
    match &cond.board_filter {
        None => board.len() as i64,
        Some(f) => board.iter().filter(|e| board_filter_matches_entity(f, e)).count() as i64,
    }
}

pub fn evaluate_conditions(conds: &[Condition], ctx: &EvalContext) -> bool {
    conds.iter().all(|c| evaluate_condition(c, Some(ctx)))
}

pub fn evaluate_condition(cond: &Condition, ctx: Option<&EvalContext>) -> bool {
    use ConditionType as C;
    let t = cond.ctype;
    match t {
        C::Always => return true,
        C::All => return cond.conditions.iter().all(|c| evaluate_condition(c, ctx)),
        C::Any => return cond.conditions.iter().any(|c| evaluate_condition(c, ctx)),
        C::Not => {
            return if cond.conditions.is_empty() { true } else { !evaluate_condition(&cond.conditions[0], ctx) };
        }
        _ => {}
    }
    let ctx = match ctx {
        None => return false,
        Some(c) => c,
    };
    let player = ctx.player();
    let opponent = ctx.opponent();
    let target = ctx.target_entity();
    let source = ctx.source_entity();
    let target_unit = target.and_then(|t| t.as_unit());
    let source_unit = source.and_then(|s| s.as_unit());
    match t {
        C::TargetIsOwn => {
            if let Some(s) = ctx.target_snapshot {
                return s.controller == ctx.controller;
            }
            match target {
                None => false,
                Some(tg) => ctx.players[ctx.controller as usize].board.iter().any(|e| e.entity_id() == tg.entity_id()),
            }
        }
        C::TargetCardTypeIs => {
            if let Some(s) = ctx.target_snapshot {
                return Some(&s.card_type) == cond.card_type.as_ref();
            }
            match target {
                None => false,
                Some(tg) => cond.card_type.as_deref() == Some(tg.effective_card_type()),
            }
        }
        C::ControllerHealthAtMost => player.health <= cond.value,
        C::ControllerHealthAtLeast => player.health >= cond.value,
        C::ControllerHealthGreaterThanOpponent => player.health > opponent.health,
        C::OpponentHealthAtMost => opponent.health <= cond.value,
        C::OpponentHealthAtLeast => opponent.health >= cond.value,
        C::ControllerBoardCountAtLeast => player.board.len() as i64 >= cond.value,
        C::OpponentBoardCountAtLeast => opponent.board.len() as i64 >= cond.value,
        C::ControllerBoardHas => {
            let th = if cond.value > 0 { cond.value } else { 1 };
            matching_board_count(&player.board, cond) >= th
        }
        C::OpponentBoardHas => {
            let th = if cond.value > 0 { cond.value } else { 1 };
            matching_board_count(&opponent.board, cond) >= th
        }
        C::ControllerHandCountAtLeast => {
            player
                .hand
                .iter()
                .filter(|c| cond.card_filter.as_ref().map_or(true, |f| hand_filter_matches_card(f, c.definition)))
                .count() as i64
                >= cond.value
        }
        C::ControllerHandTopBaseCostSumGreaterThanOpponent => {
            let mut a: Vec<i64> = player.hand.iter().map(|c| c.definition.cost).collect();
            let mut b: Vec<i64> = opponent.hand.iter().map(|c| c.definition.cost).collect();
            a.sort_by(|x, y| y.cmp(x));
            b.sort_by(|x, y| y.cmp(x));
            let n = cond.value.max(0) as usize;
            let sa: i64 = a.iter().take(n).sum();
            let sb: i64 = b.iter().take(n).sum();
            sa > sb
        }
        C::ControllerHandSameCurrentCostCountAtLeast => {
            let mut counts: Vec<(i64, i64)> = vec![];
            for c in &player.hand {
                let cc = c.current_cost();
                if let Some(e) = counts.iter_mut().find(|(k, _)| *k == cc) {
                    e.1 += 1;
                } else {
                    counts.push((cc, 1));
                }
            }
            counts.iter().map(|(_, v)| *v).max().unwrap_or(0) >= cond.value
        }
        C::ControllerMaxManaAtLeast => player.max_mana >= cond.value,
        C::OpponentMaxManaAtLeast => opponent.max_mana >= cond.value,
        C::ControllerDeckHasNoDuplicates => {
            let mut ids: Vec<i64> = player.deck.iter().map(|c| c.card.card_id).collect();
            let n = ids.len();
            ids.sort();
            ids.dedup();
            ids.len() == n
        }
        C::ControllerShadowsAtLeast => player.shadows >= cond.value,
        C::OpponentShadowsAtLeast => opponent.shadows >= cond.value,
        C::ControllerCooperationAtLeast => ctx.controller_cooperation() >= cond.value,
        C::OpponentCooperationAtLeast => opponent.cooperation >= cond.value,
        C::ControllerOverflow => player.max_mana >= OVERFLOW_MAX_MANA_THRESHOLD,
        C::OpponentOverflow => opponent.max_mana >= OVERFLOW_MAX_MANA_THRESHOLD,
        C::ControllerComboAtLeast => ctx.combo_override.unwrap_or(player.cards_played_this_turn) >= cond.value,
        C::OpponentComboAtLeast => opponent.cards_played_this_turn >= cond.value,
        C::ControllerFollowerAttacksThisTurnAtMost => player.follower_attacks_this_turn <= cond.value,
        C::ControllerEarthSigilsAtLeast => player.earth_sigils() >= cond.value,
        C::OpponentEarthSigilsAtLeast => opponent.earth_sigils() >= cond.value,
        C::ControllerEvolutionsThisMatchAtLeast => player.followers_evolved_this_match >= cond.value,
        C::OpponentEvolutionsThisMatchAtLeast => opponent.followers_evolved_this_match >= cond.value,
        C::ControllerSuperEvolutionUnlocked => ctx.controller_super_evolution_unlocked,
        C::OpponentSuperEvolutionUnlocked => ctx.opponent_super_evolution_unlocked,
        C::SourceFusionCountAtLeast => ctx.source_fusion_count >= cond.value,
        C::SourceSpellboostCountAtLeast => ctx.source_spellboost_count >= cond.value,
        C::SourceCostEquals => ctx.source_cost == cond.value,
        C::AttackTargetExists => ctx.find_board_entity(ctx.attack_target_entity_id).map_or(false, |e| e.is_unit()),
        C::ControllerEnteredFollowerDistinctCountAtLeast => {
            distinct_entered_follower_count(ctx, cond.card_filter.as_ref()) >= cond.value
        }
        C::ControllerEnteredFollowerCountAtLeast => entered_follower_count(ctx, cond.card_filter.as_ref()) >= cond.value,
        C::BoardHasOtherCardWithEventSourceBaseCost => match ctx.event_source_base_cost {
            None => false,
            Some(c) => ctx.players.iter().any(|p| {
                p.board.iter().any(|e| Some(e.entity_id()) != ctx.event_source_entity_id && e.effective_base_cost() == c)
            }),
        },
        C::TargetHasLastWords => target.map_or(false, entity_has_last_words),
        C::Compare => {
            let left = evaluate_expression(cond.left.as_deref(), Some(ctx));
            let right = evaluate_expression(cond.right.as_deref(), Some(ctx));
            match cond.operator.as_deref().unwrap_or(">=") {
                "<" => left < right,
                "<=" => left <= right,
                "==" => left == right,
                "!=" => left != right,
                ">=" => left >= right,
                ">" => left > right,
                op => crate::internal!("compare: invalid operator {op}"),
            }
        }
        C::ListenerActivationCountEquals => ctx.listener_activation_count == cond.value,
        C::TargetAttackAtMost => target_unit.map_or(false, |u| u.attack <= cond.value),
        C::TargetAttackAtLeast => target_unit.map_or(false, |u| u.attack >= cond.value),
        C::TargetHealthAtMost => target_unit.map_or(false, |u| u.health <= cond.value),
        C::TargetHealthAtLeast => target_unit.map_or(false, |u| u.health >= cond.value),
        C::SourceEvolved => match source_unit {
            Some(u) => u.evolved,
            None => ctx.source_snapshot.map_or(false, |s| s.evolved),
        },
        C::SourceSuperEvolved => match source_unit {
            Some(u) => u.super_evolved,
            None => ctx.source_snapshot.map_or(false, |s| s.super_evolved),
        },
        C::SourceCardTypeIs => match source {
            Some(s) => cond.card_type.as_deref() == Some(s.effective_card_type()),
            None => ctx.source_snapshot.map_or(false, |s| Some(&s.card_type) == cond.card_type.as_ref()),
        },
        C::SourceHealthAtMost | C::SourceHealthAtLeast => {
            let h = match source_unit {
                Some(u) => Some(u.health),
                None => ctx.source_snapshot.and_then(|s| s.health),
            };
            match h {
                None => false,
                Some(h) => {
                    if t == C::SourceHealthAtMost {
                        h <= cond.value
                    } else {
                        h >= cond.value
                    }
                }
            }
        }
        C::SourceHasKeyword => {
            let k: &str = cond.keyword.as_deref().unwrap_or("");
            match source_unit {
                Some(u) => u.has_keyword(k),
                None => ctx.source_snapshot.map_or(false, |s| s.effective_keywords.iter().any(|x| *x == k)),
            }
        }
        C::TargetHasKeyword => target_unit.map_or(false, |u| u.has_keyword(cond.keyword.as_deref().unwrap_or(""))),
        C::Always | C::All | C::Any | C::Not => unreachable!(),
    }
}

fn distinct_entered_follower_count(ctx: &EvalContext, f: Option<&HandFilter>) -> i64 {
    let mut names: Vec<&str> = ctx
        .follower_entries
        .iter()
        .filter(|r| r.owner == ctx.controller && f.map_or(true, |f| hand_filter_matches_card(f, r.definition)))
        .map(|r| &*r.definition.name)
        .collect();
    names.sort();
    names.dedup();
    names.len() as i64
}

fn entered_follower_count(ctx: &EvalContext, f: Option<&HandFilter>) -> i64 {
    ctx.follower_entries
        .iter()
        .filter(|r| r.owner == ctx.controller && f.map_or(true, |f| hand_filter_matches_card(f, r.definition)))
        .count() as i64
}

// ---------------------------------------------------------------- expressions

pub fn evaluate_expression(expr: Option<&ValueExpression>, ctx: Option<&EvalContext>) -> i64 {
    use ExprType as E;
    let expr = match expr {
        None => return 0,
        Some(e) => e,
    };
    let t = expr.etype;
    match t {
        E::Constant => return expr.value,
        E::Add => return expr.values.iter().map(|v| evaluate_expression(Some(v), ctx)).sum(),
        E::Subtract => {
            let vals: Vec<i64> = expr.values.iter().map(|v| evaluate_expression(Some(v), ctx)).collect();
            if vals.is_empty() {
                return 0;
            }
            let mut r = vals[0];
            for v in &vals[1..] {
                r -= v;
            }
            return r.max(0);
        }
        E::Negate => return -evaluate_expression(Some(&expr.values[0]), ctx),
        E::Multiply => {
            let mut r = 1i64;
            for v in &expr.values {
                r *= evaluate_expression(Some(v), ctx);
            }
            return r;
        }
        E::Min => return expr.values.iter().map(|v| evaluate_expression(Some(v), ctx)).min().unwrap_or(0),
        E::Max => return expr.values.iter().map(|v| evaluate_expression(Some(v), ctx)).max().unwrap_or(0),
        _ => {}
    }
    let ctx = match ctx {
        Some(c) => c,
        None => {
            // Every remaining branch yields 0 without a context.
            return 0;
        }
    };
    let player = ctx.player();
    let opponent = ctx.opponent();
    let target = ctx.target_entity().and_then(|e| e.as_unit());
    let source = ctx.source_entity().and_then(|e| e.as_unit());
    let bf = |e: &BoardCard| expr.board_filter.as_ref().map_or(true, |f| board_filter_matches_entity(f, e));
    match t {
        E::ControllerBoardCount => player.board.iter().filter(|e| bf(e)).count() as i64,
        E::OpponentBoardCount => opponent.board.iter().filter(|e| bf(e)).count() as i64,
        E::ControllerHandCount => player
            .hand
            .iter()
            .filter(|c| expr.card_filter.as_ref().map_or(true, |f| hand_filter_matches_card(f, c.definition)))
            .count() as i64,
        E::ControllerEmblemCount => player.emblems.len() as i64,
        E::SourceFusionDistinctNameCount => ctx.source_fusion_distinct_name_count,
        E::SourceSpellboostCount => ctx.source_spellboost_count,
        E::SourceCost => ctx.source_cost,
        E::BoundCardCost => {
            let s = ctx.bound(&expr.binding_key);
            if s.len() == 1 {
                s[0].cost
            } else {
                0
            }
        }
        E::BoundCardAttack => {
            let s = ctx.bound(&expr.binding_key);
            if s.len() == 1 {
                s[0].attack.unwrap_or(0)
            } else {
                0
            }
        }
        E::BoundTargetHealth => {
            let s = ctx.bound(&expr.binding_key);
            if s.len() != 1 {
                return 0;
            }
            ctx.find_board_entity(Some(s[0].entity_id)).and_then(|e| e.as_unit()).map_or(0, |u| u.health)
        }
        E::BoundTargetCount => ctx.bound(&expr.binding_key).len() as i64,
        E::SourceAttack => match source {
            Some(u) => u.attack,
            None => ctx.source_snapshot.and_then(|s| s.attack).unwrap_or(0),
        },
        E::SourceHealth => match source {
            Some(u) => u.health,
            None => ctx.source_snapshot.and_then(|s| s.health).unwrap_or(0),
        },
        E::SourceMissingHealth => source.map_or(0, |u| (u.max_health - u.health).max(0)),
        E::TargetAttack => target.map_or(0, |u| u.attack),
        E::TargetHealth => target.map_or(0, |u| u.health),
        E::ControllerShadows => player.shadows,
        E::OpponentShadows => opponent.shadows,
        E::ControllerCooperation => ctx.controller_cooperation(),
        E::OpponentCooperation => opponent.cooperation,
        E::ControllerOverflow => (player.max_mana >= OVERFLOW_MAX_MANA_THRESHOLD) as i64,
        E::OpponentOverflow => (opponent.max_mana >= OVERFLOW_MAX_MANA_THRESHOLD) as i64,
        E::ControllerCombo => player.cards_played_this_turn,
        E::OpponentCombo => opponent.cards_played_this_turn,
        E::ControllerEarthSigils => player.earth_sigils(),
        E::ControllerClues => player.clues(),
        E::OpponentClues => opponent.clues(),
        E::ControllerPlayedDistinctBaseCostCount => {
            let mut costs: Vec<i64> = player
                .played_cards
                .iter()
                .filter(|d| expr.card_filter.as_ref().map_or(true, |f| hand_filter_matches_card(f, d)))
                .map(|d| d.cost)
                .collect();
            costs.sort_unstable();
            costs.dedup();
            costs.len() as i64
        }
        E::ControllerFollowerLeaderAttacksLastTurn => player.follower_leader_attacks_last_turn,
        E::OpponentLeaderMissingHealth => (opponent.max_health - opponent.health).max(0),
        E::ControllerAmuletsActivatedThisTurn => player
            .amulets_activated_this_turn
            .iter()
            .filter(|d| expr.card_filter.as_ref().map_or(true, |f| hand_filter_matches_card(f, d)))
            .count() as i64,
        E::OpponentEarthSigils => opponent.earth_sigils(),
        E::ControllerDestroyedFollowerBaseAttackSumThisTurn | E::ControllerDestroyedFollowerBaseHealthSumThisTurn => {
            let recs = ctx.destroyed_followers.iter().filter(|r| {
                r.owner == ctx.controller
                    && r.destroyed_turn == ctx.turn
                    && expr.card_filter.as_ref().map_or(true, |f| hand_filter_matches_card(f, r.definition))
            });
            if t == E::ControllerDestroyedFollowerBaseAttackSumThisTurn {
                recs.map(|r| r.definition.attack.unwrap_or(0)).sum()
            } else {
                recs.map(|r| r.definition.life.unwrap_or(0)).sum()
            }
        }
        E::ControllerEnteredFollowerDistinctCount => distinct_entered_follower_count(ctx, expr.card_filter.as_ref()),
        E::ControllerEnteredFollowerCount => entered_follower_count(ctx, expr.card_filter.as_ref()),
        E::DistributedValue => ctx.distributed_value,
        _ => unreachable!(),
    }
}

/// Unused helper kept for symmetry with `Val` metadata readers.
pub fn val_is_card(v: &Val) -> bool {
    matches!(v, Val::Card(_))
}

/// `GameEngine._entity_has_last_words` (the `last_words_probe` every engine
/// `EvalContext` carries): printed Last Words rules, or granted ones on a
/// follower that has not lost its abilities / Last Words.
pub fn entity_has_last_words(entity: &BoardCard) -> bool {
    let printed = !crate::bundle::bundle()
        .operations_for(entity.definition().card_id, Trigger::LastWords)
        .is_empty();
    match entity {
        BoardCard::Unit(u) => {
            if u.printed_abilities_removed || u.last_words_removed {
                return false;
            }
            printed || !u.granted_last_words.is_empty()
        }
        BoardCard::Amulet(_) => printed,
    }
}
