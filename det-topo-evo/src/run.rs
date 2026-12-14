//! One evolution run: what it is, how it advances, and how others watch it.
//!
//! A run is fully described by its `Params` and a generation number. Speed, pauses and viewers
//! are kept outside `Run`, so they cannot influence what it computes.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use det_topo_evo::{
    evolve_generation, prefers_candidate, score_ceiling, score_topology, TieBreakMode,
    TopologyError, TopologyGenome,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    pub seed: u64,
    pub nodes: usize,
    pub candidates: usize,
}

/// The single edge that an accepted generation added, reweighted or removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub generation: u64,
    pub from: usize,
    pub to: usize,
    pub before: Option<i32>,
    pub after: Option<i32>,
    /// Of the graph with this change applied.
    pub score: i64,
    pub hash: u64,
}

/// Every change of the run, oldest first, so any earlier moment can be rebuilt. A run is cloned
/// every generation; full chunks are shared between the clones instead of being copied.
#[derive(Clone, Debug, Default)]
pub struct ChangeLog {
    chunks: Vec<Arc<Vec<Change>>>,
}

impl ChangeLog {
    const CHUNK: usize = 256;

    fn push(&mut self, change: Change) {
        if self.len() % Self::CHUNK == 0 {
            self.chunks.push(Arc::new(Vec::with_capacity(Self::CHUNK)));
        }
        if let Some(tail) = self.chunks.last_mut() {
            Arc::make_mut(tail).push(change);
        }
    }

    pub fn len(&self) -> usize {
        self.chunks.last().map_or(0, |tail| (self.chunks.len() - 1) * Self::CHUNK + tail.len())
    }

    pub fn last(&self) -> Option<&Change> {
        self.chunks.last()?.last()
    }

    pub fn newest_first(&self) -> impl Iterator<Item = &Change> {
        self.chunks.iter().rev().flat_map(|chunk| chunk.iter().rev())
    }

    /// The changes from number `start` on. Skips whole chunks, so a late start costs nothing.
    pub fn starting_at(&self, start: usize) -> impl Iterator<Item = &Change> {
        let chunks = self.chunks.iter().skip(start / Self::CHUNK);
        chunks.flat_map(|chunk| chunk.iter()).skip(start % Self::CHUNK)
    }
}

/// Scores of the whole run in bounded space. When full, it drops every other point.
#[derive(Clone, Debug)]
pub struct History {
    /// Generations between two points. Point `i` is generation `i * stride`.
    pub stride: u64,
    pub points: Vec<i64>,
}

impl History {
    const CAPACITY: usize = 512;

    fn new() -> Self {
        Self { stride: 1, points: Vec::new() }
    }

    fn record(&mut self, generation: u64, score: i64) {
        if generation % self.stride != 0 {
            return;
        }
        self.points.push(score);
        if self.points.len() > Self::CAPACITY {
            self.points = self.points.iter().copied().step_by(2).collect();
            self.stride *= 2;
        }
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub params: Params,
    pub genome: TopologyGenome,
    /// Generations finished so far.
    pub generation: u64,
    pub score: i64,
    pub ceiling: i64,
    pub hash: u64,
    pub accepted: u64,
    pub nodes_reached: usize,
    pub history: History,
    pub changes: ChangeLog,
    pub tie_break: TieBreakMode,
}

impl Run {
    pub fn new(params: Params) -> Result<Self, TopologyError> {
        let genome = TopologyGenome::new(params.nodes)?;
        let score = score_topology(&genome);
        let mut history = History::new();
        history.record(0, score);
        Ok(Self {
            params,
            generation: 0,
            score,
            ceiling: score_ceiling(params.nodes),
            hash: genome.structural_hash(),
            accepted: 0,
            nodes_reached: 0,
            history,
            changes: ChangeLog::default(),
            genome,
            tie_break: TieBreakMode::ScoreOnly,
        })
    }

    /// The run as it was after `generation` generations.
    pub fn replay(params: Params, generation: u64) -> Result<Self, TopologyError> {
        let mut run = Self::new(params)?;
        while run.generation < generation && !run.is_finished() {
            run.step()?;
        }
        Ok(run)
    }

    /// Only one graph scores the maximum, so nothing can change once it is reached.
    pub fn is_finished(&self) -> bool {
        self.score >= self.ceiling
    }

    pub fn replay_with_mode(
        params: Params,
        generation: u64,
        tie_break: TieBreakMode,
    ) -> Result<Self, TopologyError> {
        let mut run = Self::new(params)?;
        run.tie_break = tie_break;
        while run.generation < generation && !run.is_finished() {
            run.step_with_mode(tie_break)?;
        }
        Ok(run)
    }

    pub fn step(&mut self) -> Result<(), TopologyError> {
        self.step_with_mode(self.tie_break)
    }

    pub fn step_with_mode(&mut self, mode: TieBreakMode) -> Result<(), TopologyError> {
        let Params { seed, candidates, .. } = self.params;
        let mut winner = evolve_generation(&self.genome, seed, candidates, self.generation)?;
        if matches!(mode, TieBreakMode::TotalWeightFirst) {
            let base_score = score_topology(&self.genome);
            let mut best_score = base_score;
            let mut leader = self.genome.clone();
            if let Some(ref w) = winner {
                let ws = score_topology(w);
                if prefers_candidate(w, ws, &leader, best_score, mode) {
                    leader = w.clone();
                    best_score = ws;
                }
            }
            for probe in 1..=4u64 {
                let probe_seed = seed.wrapping_add(probe.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                if let Some(cand) = evolve_generation(&self.genome, probe_seed, candidates, self.generation)? {
                    let cs = score_topology(&cand);
                    if prefers_candidate(&cand, cs, &leader, best_score, mode) {
                        leader = cand;
                        best_score = cs;
                    }
                }
            }
            winner = (leader != self.genome).then_some(leader);
        }
        self.generation += 1;
        if let Some(winner) = winner {
            self.accept(winner);
        }
        self.history.record(self.generation, self.score);
        Ok(())
    }

    fn accept(&mut self, winner: TopologyGenome) {
        self.accepted += 1;
        self.score = score_topology(&winner);
        self.hash = winner.structural_hash();
        let before = self.genome.edges.difference(&winner.edges).next();
        let after = winner.edges.difference(&self.genome.edges).next();
        if let Some(edge) = after.or(before) {
            self.changes.push(Change {
                generation: self.generation,
                from: edge.from,
                to: edge.to,
                before: before.map(|e| e.weight_milli),
                after: after.map(|e| e.weight_milli),
                score: self.score,
                hash: self.hash,
            });
        }
        let reached: BTreeSet<usize> = winner.edges.iter().flat_map(|e| [e.from, e.to]).collect();
        self.nodes_reached = reached.len();
        self.genome = winner;
    }

    pub fn edge_limit(&self) -> usize {
        self.params.nodes * (self.params.nodes - 1)
    }

    /// Rounded down, so it reads 100 only when the maximum is really reached.
    pub fn percent_of_ceiling(&self) -> f64 {
        (self.score * 1000 / self.ceiling.max(1)) as f64 / 10.0
    }

    pub fn since_last_change(&self) -> u64 {
        self.generation - self.changes.last().map_or(0, |c| c.generation)
    }

    /// The receipt: this command recomputes the state and fails if the hash differs.
    pub fn replay_command(&self) -> String {
        let Params { seed, nodes, candidates } = self.params;
        format!(
            "det-topo-evo --seed {seed:#x} --nodes {nodes} --candidates {candidates} --replay {} --expect {:#018x}",
            self.generation, self.hash
        )
    }
}

// ---------------------------------------------------------------------------
// Watching a run while it advances
// ---------------------------------------------------------------------------

/// Generations per second. `+` and `-` move along this ladder.
const SPEEDS: [u32; 10] = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000];
pub const MAX_SPEED: u32 = SPEEDS[SPEEDS.len() - 1];

#[derive(Clone, Copy, Debug)]
struct Control {
    speed: u32,
    paused: bool,
    single_steps: u32,
    quit: bool,
}

/// A consistent picture of one moment, as both dashboards see it.
pub struct View {
    pub run: Arc<Run>,
    pub paused: bool,
    pub speed: u32,
    /// Generations per second over the last second, once known.
    pub measured_speed: Option<f64>,
    pub http_requests: u64,
}

impl View {
    pub fn phase(&self) -> &'static str {
        if self.run.is_finished() {
            "finished"
        } else if self.paused {
            "paused"
        } else {
            "running"
        }
    }
}

struct Published {
    run: Arc<Run>,
    measured_speed: Option<f64>,
}

/// Where the engine publishes and everyone else looks.
pub struct Stage {
    control: Mutex<Control>,
    control_changed: Condvar,
    published: Mutex<Published>,
    http_requests: AtomicU64,
}

enum Turn {
    Step { speed: u32, after_pause: bool },
    Quit,
}

/// Every value behind these locks is replaced whole, so it stays valid even if a holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Stage {
    pub fn new(run: &Run, speed: u32) -> Self {
        Self {
            control: Mutex::new(Control { speed, paused: false, single_steps: 0, quit: false }),
            control_changed: Condvar::new(),
            published: Mutex::new(Published { run: Arc::new(run.clone()), measured_speed: None }),
            http_requests: AtomicU64::new(0),
        }
    }

    pub fn view(&self) -> View {
        let Control { paused, speed, .. } = *lock(&self.control);
        let published = lock(&self.published);
        View {
            run: Arc::clone(&published.run),
            paused,
            speed,
            measured_speed: published.measured_speed,
            http_requests: self.http_requests.load(Ordering::Relaxed),
        }
    }

    pub fn count_http_request(&self) {
        self.http_requests.fetch_add(1, Ordering::Relaxed);
    }

    fn change_control(&self, change: impl FnOnce(&mut Control)) {
        change(&mut lock(&self.control));
        self.control_changed.notify_all();
    }

    pub fn toggle_pause(&self) {
        self.change_control(|c| {
            c.paused = !c.paused;
            c.single_steps = 0;
        });
    }

    /// Pauses if needed, then runs exactly one generation.
    pub fn single_step(&self) {
        self.change_control(|c| {
            c.paused = true;
            c.single_steps += 1;
        });
    }

    pub fn faster(&self) {
        self.change_control(|c| {
            c.speed = SPEEDS.into_iter().find(|&s| s > c.speed).unwrap_or(MAX_SPEED);
        });
    }

    pub fn slower(&self) {
        self.change_control(|c| {
            c.speed = SPEEDS.into_iter().rev().find(|&s| s < c.speed).unwrap_or(SPEEDS[0]);
        });
    }

    pub fn quit(&self) {
        self.change_control(|c| c.quit = true);
    }

    /// Blocks until the next generation is due or a key changes the plan.
    fn await_turn(&self, due: Instant) -> Turn {
        let mut control = lock(&self.control);
        let mut after_pause = false;
        loop {
            if control.quit {
                return Turn::Quit;
            }
            if control.paused {
                after_pause = true;
                if control.single_steps > 0 {
                    control.single_steps -= 1;
                    return Turn::Step { speed: control.speed, after_pause };
                }
                control = self
                    .control_changed
                    .wait(control)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let wait = due.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return Turn::Step { speed: control.speed, after_pause };
            }
            control = self
                .control_changed
                .wait_timeout(control, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Advances `run` until it is finished or told to quit, publishing every generation.
    pub fn drive(&self, mut run: Run) -> Result<(), TopologyError> {
        const MAX_LAG: Duration = Duration::from_millis(100);
        let mut due = Instant::now();
        let mut window = (due, run.generation);
        let mut measured_speed = None;

        while !run.is_finished() {
            let Turn::Step { speed, after_pause } = self.await_turn(due) else {
                break;
            };
            run.step()?;

            let now = Instant::now();
            let elapsed = now - window.0;
            if after_pause {
                (window, measured_speed) = ((now, run.generation), None);
            } else if elapsed >= Duration::from_secs(1) {
                measured_speed = Some((run.generation - window.1) as f64 / elapsed.as_secs_f64());
                window = (now, run.generation);
            }
            // Catch up after a short delay, but never with a long burst.
            due = (due + Duration::from_secs(1) / speed).max(now.checked_sub(MAX_LAG).unwrap_or(now));

            *lock(&self.published) = Published { run: Arc::new(run.clone()), measured_speed };
        }
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use det_topo_evo::evolve_topology;

    pub const PARAMS: Params = Params { seed: 0x5EED_2026, nodes: 12, candidates: 8 };

    fn eventually(what: &str, check: impl Fn() -> bool) {
        for _ in 0..500 {
            if check() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out: {what}");
    }

    #[test]
    fn a_run_equals_the_library_and_its_bookkeeping_holds() {
        let mut run = Run::new(PARAMS).unwrap();
        for _ in 0..500 {
            let (score, accepted, parent) = (run.score, run.accepted, run.genome.clone());
            run.step().unwrap();
            assert!(run.score >= score && run.score <= run.ceiling);
            assert_eq!(run.accepted > accepted, run.genome != parent);
            if let (true, Some(c)) = (run.accepted > accepted, run.changes.last()) {
                let weight = |g: &TopologyGenome| {
                    g.edges.iter().find(|e| (e.from, e.to) == (c.from, c.to)).map(|e| e.weight_milli)
                };
                assert_eq!((c.before, c.after), (weight(&parent), weight(&run.genome)));
                assert_eq!((c.generation, c.score, c.hash), (run.generation, run.score, run.hash));
            }
        }
        let start = TopologyGenome::new(PARAMS.nodes).unwrap();
        let library = evolve_topology(start, PARAMS.seed, PARAMS.candidates, 500).unwrap();
        assert_eq!(run.genome, library);
        assert_eq!(run.hash, library.structural_hash());
        assert_eq!(Run::replay(PARAMS, 500).unwrap().genome, library);
    }

    #[test]
    fn the_change_log_rebuilds_every_moment() {
        let run = Run::replay(PARAMS, 1500).unwrap();
        assert_eq!(run.changes.len() as u64, run.accepted);
        assert!(run.changes.len() > ChangeLog::CHUNK * 2);
        let mut graph = TopologyGenome::new(PARAMS.nodes).unwrap();
        for change in run.changes.starting_at(0) {
            match change.after {
                Some(weight) => assert!(graph.add_edge(change.from, change.to, weight).unwrap()),
                None => assert!(graph.remove_edge(change.from, change.to)),
            }
            assert_eq!((graph.structural_hash(), score_topology(&graph)), (change.hash, change.score));
        }
        assert_eq!(graph, run.genome);

        let all: Vec<_> = run.changes.starting_at(0).copied().collect();
        for start in [1, 255, 256, 257, all.len() - 1, all.len(), all.len() + 999, usize::MAX] {
            let tail: Vec<_> = run.changes.starting_at(start).copied().collect();
            assert_eq!(tail, all.get(start..).unwrap_or_default());
        }
        assert!(run.changes.newest_first().eq(all.iter().rev()));
    }

    #[test]
    fn a_run_stops_at_the_ceiling() {
        let run = Run::replay(Params { seed: 1, nodes: 2, candidates: 4 }, 3000).unwrap();
        assert!(run.is_finished());
        assert!(run.generation < 3000);
        assert_eq!(run.percent_of_ceiling(), 100.0);
    }

    #[test]
    fn percent_is_never_rounded_up_to_100() {
        let mut run = Run::new(PARAMS).unwrap();
        run.score = run.ceiling - 1;
        assert_eq!(run.percent_of_ceiling(), 99.9);
    }

    #[test]
    fn history_covers_the_whole_run_in_bounded_space() {
        let mut h = History::new();
        for generation in 0..100_000u64 {
            h.record(generation, generation as i64);
            assert!(h.points.len() <= History::CAPACITY);
        }
        assert!(h.points.iter().enumerate().all(|(i, &p)| p as u64 == i as u64 * h.stride));
        assert!((h.points.len() as u64 + 1) * h.stride >= 100_000);
    }

    #[test]
    fn pausing_stepping_and_speed_do_not_change_the_trajectory() {
        let run = Run::new(PARAMS).unwrap();
        let stage = Stage::new(&run, 200);
        std::thread::scope(|s| {
            let engine = s.spawn(|| stage.drive(run));
            eventually("it starts", || stage.view().run.generation > 5);
            stage.toggle_pause();
            std::thread::sleep(Duration::from_millis(50));
            let paused_at = stage.view().run.generation;
            (0..3).for_each(|_| stage.single_step());
            eventually("three steps", || stage.view().run.generation == paused_at + 3);
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(stage.view().run.generation, paused_at + 3);
            assert_eq!(stage.view().phase(), "paused");
            (0..5).for_each(|_| stage.faster());
            assert_eq!(stage.view().speed, MAX_SPEED);
            stage.toggle_pause();
            eventually("it resumes", || stage.view().run.generation > paused_at + 100);
            stage.quit();
            engine.join().unwrap().unwrap();
        });
        let live = stage.view().run;
        assert_eq!(Run::replay(PARAMS, live.generation).unwrap().hash, live.hash);
    }

    #[test]
    fn speed_stays_on_the_ladder() {
        let stage = Stage::new(&Run::new(PARAMS).unwrap(), 30);
        stage.faster();
        assert_eq!(stage.view().speed, 50);
        (0..20).for_each(|_| stage.slower());
        assert_eq!(stage.view().speed, 1);
    }
}
