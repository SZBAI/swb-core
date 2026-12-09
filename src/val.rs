//! Dynamic values for the dict-typed parts of upstream state (event metadata,
//! suspended-action state, trigger batches). Object references to live game
//! entities are stored as snapshots plus entity id; readers resolve them
//! against the live board first (see `Engine::live_board`).

use crate::bundle::Card;
use crate::state::*;
use crate::types::{OpRef, Ops, Str};

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    None,
    Bool(bool),
    Int(i64),
    Str(Str),
    /// Python tuple/list.
    List(Vec<Val>),
    /// Python set/frozenset (fingerprint sorts by repr).
    Set(Vec<Val>),
    Dict(Dict),
    /// dict with int keys (fingerprint sorts by repr(int)).
    IntDict(Vec<(i64, Val)>),
    Card(Card),
    Op(OpRef),
    Ops(Ops),
    /// Reference to a live (or departed) board object.
    Board(ObjRef),
    Hand(Box<HandCard>),
    Event(Box<GameEvent>),
    Frame(Box<EffectFrame>),
    Death(Box<DeathRecord>),
    Batch(Box<DeathBatch>),
    Choice(Box<ChoiceRequest>),
    Option(Box<ChoiceOption>),
    Bound(Box<BoundTargetSnapshot>),
    Source(Box<SourceStateSnapshot>),
    Graveyard(Box<GraveyardCard>),
    Origin(CardOrigin),
    ChooseOpt(Box<crate::types::ChooseOneOption>),
    /// Any other str-valued Enum (`.value` is used by the fingerprint).
    Enum(&'static str),
}

impl Val {
    pub fn is_none(&self) -> bool {
        matches!(self, Val::None)
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Val::Int(i) => Some(*i),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
    /// Python truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            Val::None => false,
            Val::Bool(b) => *b,
            Val::Int(i) => *i != 0,
            Val::Str(s) => !s.is_empty(),
            Val::List(v) | Val::Set(v) => !v.is_empty(),
            Val::Dict(d) => !d.0.is_empty(),
            Val::IntDict(d) => !d.is_empty(),
            Val::Ops(o) => !o.is_empty(),
            _ => true,
        }
    }
    pub fn opt_int(v: Option<i64>) -> Val {
        match v {
            Some(i) => Val::Int(i),
            None => Val::None,
        }
    }
    pub fn s(s: &str) -> Val {
        Val::Str(Str::owned(s))
    }
    pub fn ints(v: &[i64]) -> Val {
        Val::List(v.iter().map(|&i| Val::Int(i)).collect())
    }
    /// `definition` of a card-bearing value (`getattr(x, "definition")` or the
    /// value itself when it is a `CardDefinition`).
    pub fn card_definition(&self) -> Option<Card> {
        match self {
            Val::Card(c) => Some(c),
            Val::Board(b) => Some(b.card),
            Val::Hand(h) => Some(h.definition),
            Val::Graveyard(g) => Some(g.definition),
            Val::Death(d) => Some(d.definition),
            Val::Bound(b) => Some(b.definition),
            _ => None,
        }
    }
    pub fn entity_id(&self) -> Option<i64> {
        match self {
            Val::Board(b) => Some(b.eid),
            Val::Hand(h) => Some(h.entity_id),
            Val::Graveyard(g) => Some(g.entity_id),
            Val::Death(d) => Some(d.entity_id),
            Val::Bound(b) => Some(b.entity_id),
            Val::Source(s) => Some(s.entity_id),
            _ => None,
        }
    }
}

impl From<i64> for Val {
    fn from(i: i64) -> Self {
        Val::Int(i)
    }
}
impl From<bool> for Val {
    fn from(b: bool) -> Self {
        Val::Bool(b)
    }
}
impl From<&'static str> for Val {
    fn from(s: &'static str) -> Self {
        Val::Str(Str::S(s))
    }
}
impl From<Str> for Val {
    fn from(s: Str) -> Self {
        Val::Str(s)
    }
}
impl From<Option<i64>> for Val {
    fn from(v: Option<i64>) -> Self {
        Val::opt_int(v)
    }
}
impl From<Card> for Val {
    fn from(c: Card) -> Self {
        Val::Card(c)
    }
}

/// Identity of a Python board object: resolved through `Engine::resolve_object`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjRef {
    pub oid: u64,
    pub eid: i64,
    pub card: Card,
}

impl ObjRef {
    pub fn of(b: &BoardCard) -> Self {
        ObjRef { oid: b.oid(), eid: b.entity_id(), card: b.definition() }
    }
    pub fn of_unit(u: &Unit) -> Self {
        ObjRef { oid: u.oid, eid: u.entity_id, card: u.definition }
    }
}

/// Insertion-ordered str-keyed dict.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dict(pub Vec<(&'static str, Val)>);

impl Dict {
    pub fn new() -> Self {
        Dict(Vec::new())
    }
    pub fn get(&self, key: &str) -> Option<&Val> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Val> {
        self.0.iter_mut().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
    /// `d.get(key)` with Python None for a missing key.
    pub fn getv(&self, key: &str) -> &Val {
        static NONE: Val = Val::None;
        self.get(key).unwrap_or(&NONE)
    }
    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    pub fn set(&mut self, key: &'static str, val: impl Into<Val>) {
        let val = val.into();
        if let Some(slot) = self.get_mut(key) {
            *slot = val;
        } else {
            self.0.push((key, val));
        }
    }
    pub fn with(mut self, key: &'static str, val: impl Into<Val>) -> Self {
        self.set(key, val);
        self
    }
    pub fn remove(&mut self, key: &str) -> Option<Val> {
        let i = self.0.iter().position(|(k, _)| *k == key)?;
        Some(self.0.remove(i).1)
    }
    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(|v| v.as_int())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[macro_export]
macro_rules! dict {
    () => { $crate::val::Dict::new() };
    ($($k:literal => $v:expr),+ $(,)?) => {{
        let mut d = $crate::val::Dict(Vec::with_capacity([$($k),*].len()));
        $( d.set($k, $v); )+
        d
    }};
}
