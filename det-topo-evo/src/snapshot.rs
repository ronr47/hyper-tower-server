//! The latest state of a run as a fixed block of shared memory. The emitter and every reader use
//! this module, so they cannot disagree about the layout. It does no I/O: callers map the memory.
//!
//! Every field is a native-endian 64-bit word, so there is no padding and no narrowing:
//!
//! | word | field        | word | field                               |
//! |------|--------------|------|-------------------------------------|
//! | 0    | magic        | 7    | graph hash                          |
//! | 1    | lock         | 8    | seed                                |
//! | 2    | heartbeat ms | 9    | nodes                               |
//! | 3    | run id       | 10   | edges                               |
//! | 4    | generation   | 11   | most edges possible                 |
//! | 5    | score (i64)  | 12   | candidates per generation           |
//! | 6    | ceiling (i64)| 13   | state                               |
//! | 14   | ruleset      |      |                                     |
//!
//! The lock is odd while the fields change, and grows by 2 per snapshot. There is one slot and no
//! queue: a reader gets the newest snapshot or none, and can never hold up the emitter.

use std::sync::atomic::{fence, AtomicU64, Ordering};

pub const SHM_NAME: &str = "/det_topo_evo_snapshot_v2";
/// "DTESNAP2". A different layout needs a different magic and name.
pub const MAGIC: u64 = u64::from_be_bytes(*b"DTESNAP2");
pub const WORDS: usize = 15;
pub const BYTES: usize = WORDS * 8;

const LOCK: usize = 1;
const HEARTBEAT: usize = 2;
const FIELDS: usize = 3;

/// The shared block. Atomics make concurrent access defined behaviour on both sides.
pub type Block = [AtomicU64; WORDS];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Running = 1,
    Paused = 2,
    /// The maximum score was reached.
    Completed = 3,
    /// The emitter exited before that.
    Stopped = 4,
}

impl RunState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Stopped => "stopped",
        }
    }

    fn from_word(word: u64) -> Option<Self> {
        [Self::Running, Self::Paused, Self::Completed, Self::Stopped]
            .into_iter()
            .find(|&s| s as u64 == word)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// Differs between two emitters, so a restart is not mistaken for progress.
    pub run_id: u64,
    pub generation: u64,
    pub score: i64,
    pub ceiling: i64,
    pub graph_hash: u64,
    pub seed: u64,
    pub nodes: u64,
    pub edges: u64,
    pub max_edges: u64,
    pub candidates: u64,
    pub state: RunState,
    /// How equal scores are decided. Needed to replay the run.
    pub rules: u64,
}

/// Prepares the block for its only writer. Keeps the sequence of an earlier emitter going.
pub fn initialise(block: &Block) {
    if block[0].load(Ordering::Acquire) != MAGIC {
        block.iter().for_each(|word| word.store(0, Ordering::Relaxed));
        block[0].store(MAGIC, Ordering::Release);
    }
}

/// There must be only one writer at a time.
pub fn write(block: &Block, s: &Snapshot, now_ms: u64) {
    // Also recovers from a writer that died halfway and left the lock odd.
    let odd = block[LOCK].load(Ordering::Relaxed) | 1;
    block[LOCK].store(odd, Ordering::Relaxed);
    fence(Ordering::Release);
    let fields = [
        s.run_id, s.generation, s.score as u64, s.ceiling as u64, s.graph_hash, s.seed,
        s.nodes, s.edges, s.max_edges, s.candidates, s.state as u64, s.rules,
    ];
    for (word, value) in block[FIELDS..].iter().zip(fields) {
        word.store(value, Ordering::Relaxed);
    }
    block[LOCK].store(odd.wrapping_add(1), Ordering::Release);
    beat(block, now_ms);
}

/// Says that the emitter is alive even though nothing changed.
pub fn beat(block: &Block, now_ms: u64) {
    block[HEARTBEAT].store(now_ms, Ordering::Relaxed);
}

pub fn heartbeat_ms(block: &Block) -> u64 {
    block[HEARTBEAT].load(Ordering::Relaxed)
}

/// The newest snapshot and its sequence number, or `None` if there is none or it is changing
/// right now. Never waits.
pub fn read(block: &Block) -> Option<(u64, Snapshot)> {
    if block[0].load(Ordering::Acquire) != MAGIC {
        return None;
    }
    let lock = block[LOCK].load(Ordering::Acquire);
    if lock == 0 || lock % 2 == 1 {
        return None;
    }
    let field = |i: usize| block[FIELDS + i].load(Ordering::Relaxed);
    let words: [u64; WORDS - FIELDS] = std::array::from_fn(field);
    fence(Ordering::Acquire);
    if block[LOCK].load(Ordering::Relaxed) != lock {
        return None;
    }
    let snapshot = Snapshot {
        run_id: words[0],
        generation: words[1],
        score: words[2] as i64,
        ceiling: words[3] as i64,
        graph_hash: words[4],
        seed: words[5],
        nodes: words[6],
        edges: words[7],
        max_edges: words[8],
        candidates: words[9],
        state: RunState::from_word(words[10])?,
        rules: words[11],
    };
    Some((lock / 2, snapshot))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> Block {
        std::array::from_fn(|_| AtomicU64::new(0))
    }

    /// Every field depends on `n`, so a mix of two snapshots is noticed.
    fn sample(n: u64) -> Snapshot {
        Snapshot {
            run_id: n ^ 1, generation: n, score: -(n as i64), ceiling: n as i64 + 2,
            graph_hash: !n, seed: n ^ 3, nodes: n + 4, edges: n + 5, max_edges: n + 6,
            candidates: n + 7, state: if n.is_multiple_of(2) { RunState::Running } else { RunState::Paused },
            rules: n + 8,
        }
    }

    #[test]
    fn layout_is_fixed() {
        assert_eq!((BYTES, std::mem::size_of::<Block>(), std::mem::align_of::<Block>()), (120, 120, 8));
        let b = block();
        initialise(&b);
        write(&b, &sample(40), 99);
        let words: Vec<u64> = b.iter().map(|w| w.load(Ordering::Relaxed)).collect();
        assert_eq!(words, [MAGIC, 2, 99, 41, 40, (-40i64) as u64, 42, !40, 43, 44, 45, 46, 47, 1, 48]);
    }

    #[test]
    fn nothing_is_read_before_the_first_write_or_during_one() {
        let b = block();
        assert_eq!(read(&b), None);
        initialise(&b);
        assert_eq!(read(&b), None);
        write(&b, &sample(1), 5);
        assert_eq!(read(&b), Some((1, sample(1))));
        beat(&b, 6);
        assert_eq!((read(&b), heartbeat_ms(&b)), (Some((1, sample(1))), 6));
        b[LOCK].store(3, Ordering::Relaxed);
        assert_eq!(read(&b), None);
        // The next emitter carries on from a writer that died halfway.
        initialise(&b);
        write(&b, &sample(2), 7);
        assert_eq!(read(&b), Some((2, sample(2))));
    }

    #[test]
    fn concurrent_readers_never_see_a_mix() {
        const LAST: u64 = 200_000;
        let b = block();
        initialise(&b);
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    let mut newest = 0;
                    while newest < LAST {
                        if let Some((seq, snapshot)) = read(&b) {
                            assert_eq!(snapshot, sample(seq));
                            assert!(seq >= newest);
                            newest = seq;
                        }
                    }
                });
            }
            (1..=LAST).for_each(|n| write(&b, &sample(n), n));
        });
    }
}
