//! Port of `swb/engine/resolution.py::GameEngine`.
//!
//! Methods keep upstream names (minus the leading underscore) so a reviewer
//! can diff both implementations side by side. Errors are raised as panics
//! with an [`EngineError`] payload and caught at the API boundary, mirroring
//! Python exceptions that abort a transition.

pub mod core;
pub mod play;
pub mod effects;
pub mod exec;
pub mod exec2;
pub mod combat;
pub mod turns;
pub mod triggers;
pub mod death;
pub mod events;
pub mod zones;
pub mod exec3;
pub mod exec4;
pub mod exec5;
pub mod exec6;
pub mod exec7;
pub mod exec8;
pub mod exec9;
pub mod exec10;

use serde::Serialize;

use crate::bundle::{bundle, Bundle, Card};
use crate::mt::Mt19937;
use crate::state::*;
use crate::types::*;
use crate::val::Dict;
pub use play::StartOpts;
pub use combat::DamageType;

#[derive(Clone, Debug, PartialEq)]
pub enum EngineError {
    Illegal(String),
    Unsupported(String),
    Loop(String),
    Internal(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Illegal(s) => write!(f, "IllegalCommand: {s}"),
            EngineError::Unsupported(s) => write!(f, "Unsupported: {s}"),
            EngineError::Loop(s) => write!(f, "ResolutionLoopError: {s}"),
            EngineError::Internal(s) => write!(f, "Internal: {s}"),
        }
    }
}

#[macro_export]
macro_rules! illegal {
    ($($t:tt)*) => { std::panic::panic_any($crate::engine::EngineError::Illegal(format!($($t)*))) };
}
#[macro_export]
macro_rules! unsupported {
    ($($t:tt)*) => { std::panic::panic_any($crate::engine::EngineError::Unsupported(format!($($t)*))) };
}
#[macro_export]
macro_rules! internal {
    ($($t:tt)*) => { std::panic::panic_any($crate::engine::EngineError::Internal(format!($($t)*))) };
}

pub const MAX_RESOLUTION_STEPS: i64 = 20_000;
pub const EARTH_SIGIL_TOKEN_CARD_ID: i64 = 90031210;

pub fn leader_target_id(player_index: i64) -> i64 {
    -1 - player_index
}
pub fn is_leader_target_id(t: Option<i64>) -> bool {
    matches!(t, Some(x) if x < 0)
}
pub fn leader_index_from_target_id(t: i64) -> i64 {
    -1 - t
}

pub const CLASS_NAMES: [&str; 8] = ["中立", "精灵", "皇家护卫", "巫师", "龙族", "梦魇", "主教", "超越者"];

#[derive(Clone, Debug)]
pub struct GameConfig {
    pub max_hand: usize,
    pub max_board: usize,
    pub max_mana: i64,
    pub starting_hand: usize,
    pub starting_evolution_points: i64,
    pub evolution_unlock_turn: i64,
    pub second_player_evolution_unlock_turn: i64,
    pub starting_super_evolution_points: i64,
    pub first_player_super_evolution_unlock_turn: i64,
    pub second_player_super_evolution_unlock_turn: i64,
    pub starting_health: i64,
    pub starting_player: Option<i64>,
    pub enable_mulligan: bool,
    pub extra_pp_refresh_turn: i64,
    pub leader_area_limit: usize,
}

impl GameConfig {
    /// `ShadowverseEnv(match_setup="official")` configuration.
    pub fn official() -> Self {
        GameConfig {
            max_hand: 9,
            max_board: 5,
            max_mana: 10,
            starting_hand: 4,
            starting_evolution_points: 2,
            evolution_unlock_turn: 5,
            second_player_evolution_unlock_turn: 4,
            starting_super_evolution_points: 2,
            first_player_super_evolution_unlock_turn: 7,
            second_player_super_evolution_unlock_turn: 6,
            starting_health: 20,
            starting_player: None,
            enable_mulligan: true,
            extra_pp_refresh_turn: 6,
            leader_area_limit: 5,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuperEvolutionAttackContext {
    pub controller: i64,
    pub attacker_id: i64,
    pub target_id: i64,
    pub attacker_card_id: i64,
    pub attacker_name: Str,
    pub bonus_resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecordedEvent {
    pub seq: u64,
    pub turn: i64,
    pub kind: &'static str,
    pub seat: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_id: Option<i64>,
    pub card_public: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_seat: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_zone: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_card_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

#[derive(Clone)]
pub struct Engine {
    pub cfg: GameConfig,
    pub deck_lists: [std::sync::Arc<[Card]>; 2],
    pub player_classes: [i64; 2],
    pub rng: Mt19937,
    pub state: GameState,
    pub state_version: i64,
    pub stabilizing: bool,
    pub death_causes: Vec<(i64, DeathCause)>,
    pub suspended_batch: Option<DeathBatch>,
    pub suspended_record: Option<DeathRecord>,
    pub suspended_lw_records: Vec<DeathRecord>,
    pub defer_last_words: bool,
    pub deferred_death_batches: Vec<(DeathBatch, Vec<DeathRecord>)>,
    pub next_modifier_id: i64,
    pub next_choice_request_id: i64,
    pub suspended_action: Option<&'static str>,
    pub suspended_action_state: Option<Dict>,
    pub suspended_event_stack: Vec<Dict>,
    pub active_super_evolution_attack: Option<SuperEvolutionAttackContext>,
    pub spellboost_pending: Option<i64>,
    pub pending_spellboost_player: i64,
    pub pending_spellboost_source_card_id: i64,
    pub pending_spellboost_source_entity_id: Option<i64>,
    pub emblem_batches: Vec<(i64, Dict)>,
    pub next_emblem_batch_id: i64,
    pub listener_batches: Vec<(i64, Dict)>,
    pub next_listener_batch_id: i64,
    pub emblem_expiration_batches: Vec<(i64, Dict)>,
    pub next_emblem_expiration_batch_id: i64,
    /// Number of events emitted (proxy for upstream event_history length).
    pub events_emitted: u64,
    pub next_fid: u64,
    /// `_ensure_entity_ids` repairs performed (should stay 0).
    pub ensure_fixes: u64,
    /// `state_version` covered by the latest successful entity-id pass.
    pub entity_check_version: i64,
    /// Final state of board objects that left play, by object id (Python
    /// references in event metadata keep observing these objects).
    pub departed: Vec<BoardCard>,
    /// Python object identity counter for board objects (per engine).
    pub next_oid: u64,
    /// Recently popped frames still addressable by fid (Python keeps the
    /// object alive while a caller holds a reference).
    pub detached: Vec<EffectFrame>,
    /// Public card history for observations (see [`PubCard`]).
    pub public_log: Hist<PubCard>,
    /// `_turn_end_invocation_turn` (pack 9/10 turn-end Invocation guard).
    pub turn_end_invocation_turn: Option<i64>,
    /// Opt-in structured event recording for protocol / replay consumers.
    /// Off by default so RL training pays zero allocation overhead.
    pub record_events: bool,
    pub next_event_seq: u64,
    pub recorded_events: Vec<RecordedEvent>,
}

#[inline]
pub fn rb() -> &'static Bundle {
    bundle()
}

impl Engine {
    pub fn new(deck_a: Vec<Card>, deck_b: Vec<Card>, class_a: i64, class_b: i64, seed: u64, cfg: GameConfig) -> Self {
        Engine {
            cfg,
            deck_lists: [deck_a.into(), deck_b.into()],
            player_classes: [class_a, class_b],
            rng: Mt19937::new(seed),
            state: GameState::empty(),
            state_version: 0,
            stabilizing: false,
            death_causes: vec![],
            suspended_batch: None,
            suspended_record: None,
            suspended_lw_records: vec![],
            defer_last_words: false,
            deferred_death_batches: vec![],
            next_modifier_id: 1,
            next_choice_request_id: 1,
            suspended_action: None,
            suspended_action_state: None,
            suspended_event_stack: vec![],
            active_super_evolution_attack: None,
            spellboost_pending: None,
            pending_spellboost_player: 0,
            pending_spellboost_source_card_id: 0,
            pending_spellboost_source_entity_id: None,
            emblem_batches: vec![],
            next_emblem_batch_id: 1,
            listener_batches: vec![],
            next_listener_batch_id: 1,
            emblem_expiration_batches: vec![],
            next_emblem_expiration_batch_id: 1,
            events_emitted: 0,
            next_fid: 1,
            ensure_fixes: 0,
            entity_check_version: -1,
            departed: vec![],
            next_oid: 1,
            detached: vec![],
            public_log: Default::default(),
            turn_end_invocation_turn: None,
            record_events: false,
            next_event_seq: 0,
            recorded_events: vec![],
        }
    }

    #[inline]
    pub fn current_player(&self) -> i64 {
        self.state.active_player
    }
    #[inline]
    pub fn turn(&self) -> i64 {
        self.state.turn
    }
    #[inline]
    pub fn terminated(&self) -> bool {
        self.state.terminated()
    }
    #[inline]
    pub fn p(&self, i: i64) -> &PlayerState {
        &self.state.players[i as usize]
    }
    #[inline]
    pub fn pm(&mut self, i: i64) -> &mut PlayerState {
        &mut self.state.players[i as usize]
    }

    pub fn allocate_choice_request_id(&mut self) -> i64 {
        let id = self.next_choice_request_id;
        self.next_choice_request_id += 1;
        id
    }
    #[inline]
    pub fn new_oid(&mut self) -> u64 {
        let o = self.next_oid;
        self.next_oid += 1;
        o
    }
    pub fn allocate_modifier_id(&mut self) -> i64 {
        let id = self.next_modifier_id;
        self.next_modifier_id += 1;
        id
    }

    pub fn fr(&self, fid: u64) -> &EffectFrame {
        if let Some(f) = self.state.effect_stack.iter().rev().find(|f| f.fid == fid) {
            return f;
        }
        match self.detached.iter().rev().find(|f| f.fid == fid) {
            Some(f) => f,
            None => internal!("frame {fid} vanished"),
        }
    }
    pub fn frm(&mut self, fid: u64) -> &mut EffectFrame {
        if let Some(i) = self.state.effect_stack.iter().rposition(|f| f.fid == fid) {
            return &mut self.state.effect_stack[i];
        }
        match self.detached.iter_mut().rev().find(|f| f.fid == fid) {
            Some(f) => f,
            None => internal!("frame {fid} vanished"),
        }
    }
    pub fn frame_alive(&self, fid: u64) -> bool {
        self.state.effect_stack.iter().any(|f| f.fid == fid)
    }
    pub fn pop_frame(&mut self) -> EffectFrame {
        let f = self.state.effect_stack.pop().unwrap();
        if self.detached.len() >= 64 {
            self.detached.remove(0);
        }
        self.detached.push(f.clone());
        f
    }

    pub fn dict_get<'a>(v: &'a [(i64, Dict)], k: i64) -> Option<&'a Dict> {
        v.iter().find(|(kk, _)| *kk == k).map(|(_, d)| d)
    }
    pub fn dict_get_mut(v: &mut [(i64, Dict)], k: i64) -> Option<&mut Dict> {
        v.iter_mut().find(|(kk, _)| *kk == k).map(|(_, d)| d)
    }
    pub fn dict_pop(v: &mut Vec<(i64, Dict)>, k: i64) -> Option<Dict> {
        let i = v.iter().position(|(kk, _)| *kk == k)?;
        Some(v.remove(i).1)
    }
}
