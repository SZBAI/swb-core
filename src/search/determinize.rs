//! Information-set determinization: redraw everything the viewer cannot see.
//!
//! * the opponent's hand cards that came from their deck unrevealed
//!   (`origin == Deck`, `source_origin == None`) and the opponent's deck are
//!   redrawn from a `Belief`;
//! * the viewer's own deck order is shuffled (unknown to the viewer);
//! * the engine RNG is reseeded.
//!
//! Public cards (tokens, returned, reanimated, transformed cards in hand) keep
//! their identity. A hand card that fused is public (the client names the
//! fusing card); its sacrificed materials are hidden unless they were public
//! themselves, so those are redrawn with the hand and deck. `Belief::Cheat` skips all of this and keeps the true state
//! including the true RNG — the information upper bound.

use std::collections::HashMap;
use std::sync::Arc;

use crate::bundle::Card;
use crate::env::Env;
use crate::state::*;

use super::rng::Rng;

pub const DECK_SIZE: f64 = 40.0;

#[derive(Clone)]
pub struct ArchEntry {
    pub counts: HashMap<i64, u32>,
    pub cards: Vec<(Card, u32)>,
    pub log_prior: f64,
    /// Archetype mean copies, used to top up when the entry runs short.
    pub filler: Vec<(Card, f64)>,
}

#[derive(Clone)]
pub struct ArchPosterior {
    pub entries: Vec<ArchEntry>,
    pub alpha: f64,
    pub vocab: usize,
    pub class_pool: Vec<(Card, f64)>,
}

impl ArchPosterior {
    pub fn new(entries: Vec<ArchEntry>, alpha: f64) -> Self {
        let mut pool: HashMap<i64, (Card, f64)> = HashMap::new();
        for e in &entries {
            for (c, n) in &e.cards {
                pool.entry(c.card_id).or_insert((*c, 0.0)).1 += *n as f64;
            }
        }
        let mut class_pool: Vec<(Card, f64)> = pool.into_values().collect();
        class_pool.sort_by_key(|(c, _)| c.card_id);
        ArchPosterior { vocab: class_pool.len(), entries, alpha, class_pool }
    }

    pub fn posterior(&self, revealed: &HashMap<i64, u32>) -> Vec<f64> {
        let denom = (DECK_SIZE + self.alpha * self.vocab as f64).ln();
        let logs: Vec<f64> = self
            .entries
            .iter()
            .map(|e| {
                let mut ll = e.log_prior;
                for (card, k) in revealed {
                    let n = *e.counts.get(card).unwrap_or(&0) as f64;
                    ll += *k as f64 * ((n + self.alpha).ln() - denom);
                }
                ll
            })
            .collect();
        let m = logs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let w: Vec<f64> = logs.iter().map(|x| (x - m).exp()).collect();
        let z: f64 = w.iter().sum();
        w.into_iter().map(|x| x / z).collect()
    }

    pub fn sample_remaining(&self, revealed: &HashMap<i64, u32>, count: usize, rng: &mut Rng) -> Vec<Card> {
        let w = self.posterior(revealed);
        let e = &self.entries[rng.weighted(&w)];
        let mut out = Vec::with_capacity(count + 8);
        for (c, n) in &e.cards {
            let k = n.saturating_sub(*revealed.get(&c.card_id).unwrap_or(&0));
            for _ in 0..k {
                out.push(*c);
            }
        }
        rng.shuffle(&mut out);
        out.truncate(count);
        let filler: &Vec<(Card, f64)> = if e.filler.is_empty() { &self.class_pool } else { &e.filler };
        let fw: Vec<f64> = filler.iter().map(|(_, x)| *x).collect();
        while out.len() < count && !filler.is_empty() {
            out.push(filler[rng.weighted(&fw)].0);
        }
        out
    }
}

pub enum Belief {
    /// True hidden state, true RNG (information upper bound).
    Cheat,
    /// True remaining multiset of the opponent, order and hand split resampled.
    Oracle,
    /// Class-only: uniform over the class + neutral pool (3 copies each).
    Pool(HashMap<i64, Vec<Card>>),
    /// Library posterior given the opponent's revealed cards.
    Arch(HashMap<i64, ArchPosterior>),
}

pub type SharedBelief = Arc<Belief>;

pub fn hidden_hand_indices(env: &Env, owner: i64) -> Vec<usize> {
    env.core
        .p(owner)
        .hand
        .iter()
        .enumerate()
        .filter(|(_, c)| c.origin == CardOrigin::Deck && c.source_origin.is_none() && c.fused_material_ids.is_empty())
        .map(|(i, _)| i)
        .collect()
}

/// Fusion materials the opponent never saw: drawn from the deck unrevealed and
/// sacrificed. Artifact fusion materials are tokens and stay public.
pub fn hidden_material_indices(env: &Env, owner: i64) -> Vec<usize> {
    env.core
        .p(owner)
        .fusion_materials
        .iter()
        .enumerate()
        .filter(|(_, m)| m.origin == CardOrigin::Deck && m.source_origin.is_none() && m.inherited_material_ids.is_empty())
        .map(|(i, _)| i)
        .collect()
}

fn hidden_multiset(env: &Env, owner: i64) -> HashMap<i64, u32> {
    let mut m: HashMap<i64, u32> = HashMap::new();
    let p = env.core.p(owner);
    for d in &p.deck {
        *m.entry(d.card.card_id).or_default() += 1;
    }
    for i in hidden_hand_indices(env, owner) {
        *m.entry(p.hand[i].definition.card_id).or_default() += 1;
    }
    for i in hidden_material_indices(env, owner) {
        *m.entry(p.fusion_materials[i].definition.card_id).or_default() += 1;
    }
    m
}

/// Cards that left `owner`'s hidden zone: initial list minus hidden now.
pub fn revealed(env: &Env, owner: i64) -> HashMap<i64, u32> {
    let mut init: HashMap<i64, u32> = HashMap::new();
    for c in env.core.deck_lists[owner as usize].iter() {
        *init.entry(c.card_id).or_default() += 1;
    }
    let hidden = hidden_multiset(env, owner);
    init.into_iter()
        .filter_map(|(c, n)| {
            let k = n.saturating_sub(*hidden.get(&c).unwrap_or(&0));
            (k > 0).then_some((c, k))
        })
        .collect()
}

pub fn determinize(env: &Env, viewer: i64, belief: &Belief, rng: &mut Rng) -> Env {
    let mut w = env.clone();
    if matches!(belief, Belief::Cheat) {
        return w;
    }
    let opp = 1 - viewer;
    let hidden = hidden_hand_indices(&w, opp);
    let hidden_mats = hidden_material_indices(&w, opp);
    let n_hand = hidden.len();
    let n_deck = w.core.p(opp).deck.len();
    let count = n_hand + n_deck + hidden_mats.len();
    let class_id = w.core.player_classes[opp as usize];
    let pool: Vec<Card> = match belief {
        Belief::Cheat => unreachable!(),
        Belief::Oracle => {
            let p = w.core.p(opp);
            let mut v: Vec<Card> = hidden.iter().map(|&i| p.hand[i].definition).collect();
            v.extend(p.deck.iter().map(|d| d.card));
            v.extend(hidden_mats.iter().map(|&i| p.fusion_materials[i].definition));
            rng.shuffle(&mut v);
            v
        }
        Belief::Pool(by_class) => match by_class.get(&class_id) {
            Some(cards) if !cards.is_empty() => {
                let mut v = cards.clone();
                rng.shuffle(&mut v);
                while v.len() < count {
                    v.push(cards[rng.below(cards.len())]);
                }
                v.truncate(count);
                v
            }
            _ => return oracle_fallback(env, viewer, rng),
        },
        Belief::Arch(by_class) => match by_class.get(&class_id) {
            Some(post) if !post.entries.is_empty() => post.sample_remaining(&revealed(&w, opp), count, rng),
            _ => return oracle_fallback(env, viewer, rng),
        },
    };
    if pool.len() < count {
        return oracle_fallback(env, viewer, rng);
    }
    {
        let p = w.core.pm(opp);
        for (k, &i) in hidden.iter().enumerate() {
            p.hand[i].definition = pool[k];
        }
        for (j, d) in p.deck.iter_mut().enumerate() {
            d.card = pool[n_hand + j];
        }
        for (k, &i) in hidden_mats.iter().enumerate() {
            p.fusion_materials[i].definition = pool[n_hand + n_deck + k];
        }
    }
    rng.shuffle(&mut w.core.pm(viewer).deck);
    w.core.rng.seed(rng.next_u64());
    // Hidden definitions were replaced without an engine command; force the
    // next entity pass to refresh rulebook-derived hand fields.
    w.core.entity_check_version = -1;
    w
}

fn oracle_fallback(env: &Env, viewer: i64, rng: &mut Rng) -> Env {
    determinize(env, viewer, &Belief::Oracle, rng)
}
