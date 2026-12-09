//! Persistent worker pool stepping N games in place.
//!
//! Each worker owns a contiguous chunk of games for the pool's lifetime, so a
//! step is one message per worker plus one completion each: no thread
//! creation and no allocation. Outputs are written straight into
//! caller-provided buffers (numpy arrays, later pinned host memory).

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::bundle::Card;
use crate::engine::EngineError;
use crate::env::{Env, ACTION_SIZE};
use crate::obs::{self, OBS_SIZE, OBS_V3_SIZE, ORACLE_OBS_SIZE};
use crate::state::Phase;

/// `visited` keys are already full-width XXH64 state hashes; hashing them a
/// second time with SipHash is pure overhead in the step hot loop.
#[derive(Default)]
struct IdentityHasher(u64);

impl Hasher for IdentityHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ b as u64;
        }
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = i;
    }
}

type VisitedMap = HashMap<u64, [u64; 2], BuildHasherDefault<IdentityHasher>>;

pub struct Slot {
    pub env: Env,
    pub seed: u64,
    pub episodes: u64,
    pub error: u8,
    pub turn_key: (i64, i64, i64),
    visited: VisitedMap,
    pub last_hash: u64,
    deck_bags: [obs::DeckBagCache; 2],
}

impl Slot {
    pub fn new(env: Env, seed: u64) -> Self {
        Slot {
            env,
            seed,
            episodes: 0,
            error: 0,
            turn_key: (-1, -1, -1),
            visited: VisitedMap::default(),
            last_hash: 0,
            deck_bags: [obs::DeckBagCache::new(), obs::DeckBagCache::new()],
        }
    }

    fn clear_turn_mem(&mut self) {
        self.turn_key = (-1, -1, -1);
        self.visited.clear();
        self.last_hash = 0;
    }
}

/// Raw output/input pointers for one call. The caller keeps the buffers alive
/// and blocks until every worker reports completion; chunks are disjoint.
#[derive(Clone, Copy)]
pub struct Bufs {
    pub obs: usize,
    pub oracle: usize,
    pub mask: usize,
    pub rew: usize,
    pub done: usize,
    pub dp: usize,
    pub acts: usize,
    pub obs_stride: usize,
    pub start: usize,
    pub end: usize,
    pub anti_loop: bool,
}

const XXH64_P1: u64 = 0x9e3779b185ebca87;
const XXH64_P2: u64 = 0xc2b2ae3d27d4eb4f;
const XXH64_P3: u64 = 0x165667b19e3779f9;
const XXH64_P4: u64 = 0x85ebca77c2b2ae63;
const XXH64_P5: u64 = 0x27d4eb2f165667c5;

#[inline]
fn xxh64_round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(XXH64_P2)).rotate_left(31).wrapping_mul(XXH64_P1)
}

#[inline]
fn xxh64_merge_round(acc: u64, val: u64) -> u64 {
    (acc ^ xxh64_round(0, val)).wrapping_mul(XXH64_P1).wrapping_add(XXH64_P4)
}

#[inline]
fn u64le(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().unwrap())
}

/// XXH64 over the observation bytes. The anti-loop table only needs a stable
/// state key; unlike byte-at-a-time FNV this processes the mostly-zero 896-byte
/// observation in four parallel 64-bit lanes.
fn obs_hash(bytes: &[u8]) -> u64 {
    let len = bytes.len() as u64;
    let mut h;
    let mut rest = bytes;
    if bytes.len() >= 32 {
        let mut v1 = XXH64_P1.wrapping_add(XXH64_P2);
        let mut v2 = XXH64_P2;
        let mut v3 = 0;
        let mut v4 = 0u64.wrapping_sub(XXH64_P1);
        let mut chunks = bytes.chunks_exact(32);
        for c in &mut chunks {
            v1 = xxh64_round(v1, u64le(&c[0..]));
            v2 = xxh64_round(v2, u64le(&c[8..]));
            v3 = xxh64_round(v3, u64le(&c[16..]));
            v4 = xxh64_round(v4, u64le(&c[24..]));
        }
        h = v1.rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        h = xxh64_merge_round(h, v1);
        h = xxh64_merge_round(h, v2);
        h = xxh64_merge_round(h, v3);
        h = xxh64_merge_round(h, v4);
        rest = chunks.remainder();
    } else {
        h = XXH64_P5;
    }
    h = h.wrapping_add(len);
    while rest.len() >= 8 {
        h ^= xxh64_round(0, u64le(rest));
        h = h.rotate_left(27).wrapping_mul(XXH64_P1).wrapping_add(XXH64_P4);
        rest = &rest[8..];
    }
    if rest.len() >= 4 {
        h ^= (u32::from_le_bytes(rest[..4].try_into().unwrap()) as u64).wrapping_mul(XXH64_P1);
        h = h.rotate_left(23).wrapping_mul(XXH64_P2).wrapping_add(XXH64_P3);
        rest = &rest[4..];
    }
    for &b in rest {
        h ^= (b as u64).wrapping_mul(XXH64_P5);
        h = h.rotate_left(11).wrapping_mul(XXH64_P1);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(XXH64_P2);
    h ^= h >> 29;
    h = h.wrapping_mul(XXH64_P3);
    h ^ (h >> 32)
}

#[cfg(test)]
mod obs_hash_tests {
    #[test]
    fn xxh64_empty_vector_and_zero_run_sensitivity() {
        assert_eq!(super::obs_hash(b""), 0xef46db3751d8e999);
        let mut a = vec![0u8; 1024];
        let mut b = vec![0u8; 1024];
        b[17] = 1;
        assert_ne!(super::obs_hash(&a), super::obs_hash(&b));
        a[895] = 2;
        b[895] = 2;
        assert_ne!(super::obs_hash(&a), super::obs_hash(&b));
        assert_eq!(super::obs_hash(&a), super::obs_hash(&a.clone()));
    }
}

#[inline]
fn bit_get(bits: &[u64; 2], idx: usize) -> bool {
    if idx < 64 {
        (bits[0] >> idx) & 1 != 0
    } else if idx < 128 {
        (bits[1] >> (idx - 64)) & 1 != 0
    } else {
        false
    }
}

#[inline]
fn bit_set(bits: &mut [u64; 2], idx: usize) {
    if idx < 64 {
        bits[0] |= 1u64 << idx;
    } else if idx < 128 {
        bits[1] |= 1u64 << (idx - 64);
    }
}

enum Job {
    Reset(Bufs),
    Step(Bufs),
    Stop,
}

pub fn err_code(e: &EngineError) -> u8 {
    match e {
        EngineError::Illegal(_) => 1,
        EngineError::Unsupported(_) => 2,
        _ => 3,
    }
}

fn write_obs_mask(s: &mut Slot, obs_out: &mut [u8], oracle_out: Option<&mut [u8]>, mask_out: &mut [u8], anti_loop: bool) -> u8 {
    match s.env.action_mask() {
        Ok(m) => {
            let mut legal_cnt = 0usize;
            for (o, b) in mask_out.iter_mut().zip(m.iter()) {
                let v = *b as u8;
                *o = v;
                legal_cnt += v as usize;
            }
            let dp = s.env.decision_player();
            let encode_v3 = obs_out.len() >= OBS_V3_SIZE;
            let has_oracle = oracle_out.is_some();
            if encode_v3 || has_oracle {
                for pi in 0..2 {
                    s.deck_bags[pi].update(&s.env.core.state.players[pi].deck);
                }
            }
            if encode_v3 {
                let bag = &s.deck_bags[dp as usize];
                obs::encode_v3_with_bag(&s.env.core, dp, obs_out, Some(bag));
            } else {
                obs::encode(&s.env.core, dp, obs_out);
            }
            if let Some(or_buf) = oracle_out {
                let bag = &s.deck_bags[(1 - dp) as usize];
                obs::encode_oracle_with_bag(&s.env.core, dp, or_buf, Some(bag));
            }
            if anti_loop && s.env.core.state.phase != Phase::Mulligan {
                let tk = (s.env.core.turn(), s.env.core.state.active_player, dp);
                if s.turn_key != tk {
                    s.turn_key = tk;
                    s.visited.clear();
                }
                let h = obs_hash(&obs_out[..OBS_SIZE]);
                s.last_hash = h;
                if let Some(tried) = s.visited.get(&h) {
                    let mut remaining = 0usize;
                    for a in 0..ACTION_SIZE {
                        if mask_out[a] != 0 && !bit_get(tried, a) {
                            remaining += 1;
                        }
                    }
                    if remaining > 0 && remaining < legal_cnt {
                        for a in 0..ACTION_SIZE {
                            if bit_get(tried, a) {
                                mask_out[a] = 0;
                            }
                        }
                    }
                }
            } else {
                s.last_hash = 0;
            }
            0
        }
        Err(_) => {
            mask_out.fill(0);
            obs_out.fill(0);
            if let Some(or_buf) = oracle_out {
                or_buf.fill(0);
            }
            3
        }
    }
}

/// # Safety
/// `b` must point to buffers sized for `[b.start..b.end)` and `gi` must lie in
/// `[b.start..b.end)` inside this worker's disjoint chunk.
unsafe fn slices(b: &Bufs, gi: usize) -> (&'static mut [u8], Option<&'static mut [u8]>, &'static mut [u8]) {
    let li = gi - b.start;
    let o = std::slice::from_raw_parts_mut((b.obs as *mut u8).add(li * b.obs_stride), b.obs_stride);
    let or = if b.oracle != 0 {
        Some(std::slice::from_raw_parts_mut((b.oracle as *mut u8).add(li * ORACLE_OBS_SIZE), ORACLE_OBS_SIZE))
    } else {
        None
    };
    let m = std::slice::from_raw_parts_mut((b.mask as *mut u8).add(li * ACTION_SIZE), ACTION_SIZE);
    (o, or, m)
}

fn run_worker(chunk: Arc<Mutex<Vec<Slot>>>, offset: usize, stride: u64, rx: Receiver<Job>, done: Sender<()>) {
    while let Ok(job) = rx.recv() {
        match job {
            Job::Stop => break,
            Job::Reset(b) => {
                let mut g = chunk.lock().unwrap();
                let lo = b.start.saturating_sub(offset).min(g.len());
                let hi = b.end.saturating_sub(offset).min(g.len());
                for k in lo..hi {
                    let s = &mut g[k];
                    let seed = s.seed;
                    s.clear_turn_mem();
                    let (o, or, m) = unsafe { slices(&b, offset + k) };
                    s.error = match s.env.reset(seed) {
                        Ok(()) => write_obs_mask(s, o, or, m, b.anti_loop),
                        Err(e) => err_code(&e),
                    };
                    if b.dp != 0 {
                        let li = (offset + k) - b.start;
                        unsafe {
                            *(b.dp as *mut u8).add(li) = s.env.decision_player() as u8;
                        }
                    }
                }
            }
            Job::Step(b) => {
                let mut g = chunk.lock().unwrap();
                let lo = b.start.saturating_sub(offset).min(g.len());
                let hi = b.end.saturating_sub(offset).min(g.len());
                for k in lo..hi {
                    let s = &mut g[k];
                    let gi = offset + k;
                    let li = gi - b.start;
                    let act = unsafe { *(b.acts as *const i64).add(li) };
                    let rew = unsafe { &mut *(b.rew as *mut f32).add(li) };
                    let dn = unsafe { &mut *(b.done as *mut u8).add(li) };
                    let dp = unsafe { &mut *(b.dp as *mut u8).add(li) };
                    *rew = 0.0;
                    *dn = 0;
                    if b.anti_loop && s.last_hash != 0 && act >= 0 {
                        let entry = s.visited.entry(s.last_hash).or_insert([0u64; 2]);
                        bit_set(entry, act as usize);
                    }
                    let finished = match s.env.step(act.max(0) as usize) {
                        Ok(out) => {
                            *rew = out.reward;
                            s.error = 0;
                            out.terminated || out.truncated
                        }
                        Err(e) => {
                            s.error = err_code(&e);
                            true
                        }
                    };
                    if finished {
                        *dn = 1;
                        s.episodes += 1;
                        s.seed = s.seed.wrapping_add(stride);
                        s.clear_turn_mem();
                        let seed = s.seed;
                        if let Err(e) = s.env.reset(seed) {
                            s.error = err_code(&e);
                        }
                    }
                    let (o, or, m) = unsafe { slices(&b, gi) };
                    let w = write_obs_mask(s, o, or, m, b.anti_loop);
                    if w != 0 {
                        s.error = w;
                    }
                    *dp = s.env.decision_player() as u8;
                }
            }
        }
        if done.send(()).is_err() {
            break;
        }
    }
}

pub struct Pool {
    pub n: usize,
    chunks: Vec<Arc<Mutex<Vec<Slot>>>>,
    offsets: Vec<usize>,
    txs: Vec<Sender<Job>>,
    /// Also serializes calls: one batch operation at a time.
    done_rx: Mutex<Receiver<()>>,
    handles: Vec<JoinHandle<()>>,
}

impl Pool {
    pub fn new(slots: Vec<Slot>, threads: usize) -> Pool {
        let n = slots.len();
        let threads = threads.max(1).min(n.max(1));
        let per = n.div_ceil(threads).max(1);
        let (done_tx, done_rx) = channel();
        let mut chunks = vec![];
        let mut offsets = vec![];
        let mut txs = vec![];
        let mut handles = vec![];
        let mut it = slots.into_iter();
        let mut offset = 0;
        while offset < n {
            let chunk: Vec<Slot> = it.by_ref().take(per).collect();
            let len = chunk.len();
            let arc = Arc::new(Mutex::new(chunk));
            let (tx, rx) = channel();
            let (a2, dtx) = (arc.clone(), done_tx.clone());
            let off = offset;
            handles.push(
                std::thread::Builder::new()
                    .name(format!("swb-core-{}", handles.len()))
                    .spawn(move || run_worker(a2, off, n as u64, rx, dtx))
                    .expect("spawn worker"),
            );
            chunks.push(arc);
            offsets.push(offset);
            txs.push(tx);
            offset += len;
        }
        Pool { n, chunks, offsets, txs, done_rx: Mutex::new(done_rx), handles }
    }

    fn run(&self, make: impl Fn() -> Job) {
        let done = self.done_rx.lock().unwrap();
        for tx in &self.txs {
            tx.send(make()).expect("worker alive");
        }
        for _ in 0..self.txs.len() {
            done.recv().expect("worker alive");
        }
    }

    /// # Safety
    /// Buffers must hold `n * OBS_SIZE` / `n * ACTION_SIZE` bytes and stay
    /// alive until this returns.
    pub unsafe fn reset(&self, b: Bufs) {
        self.run(|| Job::Reset(b));
    }

    /// # Safety
    /// As [`Pool::reset`], plus `acts`, `rew`, `done`, `dp` of length `n`.
    pub unsafe fn step(&self, b: Bufs) {
        self.run(|| Job::Step(b));
    }

    pub fn with_slot<T>(&self, i: usize, f: impl FnOnce(&Slot) -> T) -> Option<T> {
        let c = self.offsets.iter().rposition(|&o| o <= i)?;
        let g = self.chunks[c].lock().unwrap();
        g.get(i - self.offsets[c]).map(f)
    }

    /// Replace decks, classes, and seed of a single slot in place without
    /// rebuilding the worker thread pool.
    pub fn reconfigure_slot(&self, i: usize, deck_a: Vec<Card>, class_a: i64, deck_b: Vec<Card>, class_b: i64, seed: u64) -> bool {
        let Some(c) = self.offsets.iter().rposition(|&o| o <= i) else {
            return false;
        };
        let mut g = self.chunks[c].lock().unwrap();
        let Some(s) = g.get_mut(i - self.offsets[c]) else {
            return false;
        };
        s.env = Env::new(deck_a, class_a, deck_b, class_b, seed);
        s.seed = seed;
        s.error = 0;
        s.clear_turn_mem();
        true
    }

    pub fn each_slot(&self, mut f: impl FnMut(&Slot)) {
        for c in &self.chunks {
            for s in c.lock().unwrap().iter() {
                f(s);
            }
        }
    }

    pub fn threads(&self) -> usize {
        self.txs.len()
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for tx in &self.txs {
            let _ = tx.send(Job::Stop);
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}
