//! Runs the real program and checks its answers independently.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ht-qoracle-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ht-qoracle"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    fn solve(&self, problem: &str) -> Output {
        fs::write(self.0.join("p.ising"), problem).unwrap();
        self.run(&["p.ising"])
    }

    /// The reported energy and the spins.
    fn answer(&self) -> (f64, Vec<f64>) {
        let text = fs::read_to_string(self.0.join(".qoracle.ground")).unwrap();
        let (head, rest) = text.split_once('\n').unwrap();
        let spins = rest
            .lines()
            .map(|l| l.split('\t').nth(1).unwrap().parse().unwrap());
        let energy = head
            .split("energy=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        (energy.parse().unwrap(), spins.collect())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_small_frustrated_problem_is_solved_exactly() {
    let edges: Vec<(usize, usize, f64)> = (0..12)
        .flat_map(|i| {
            [
                (i, (i + 1) % 12, 1.0),
                (i, (i + 3) % 12, -1.0),
                (i, (i + 5) % 12, if i % 3 == 0 { -2.0 } else { 1.0 }),
            ]
        })
        .collect();
    let energy =
        |s: &[f64]| -0.5 * s[0] - edges.iter().map(|&(i, j, w)| w * s[i] * s[j]).sum::<f64>();
    let exact = (0..1u32 << 12)
        .map(|bits| {
            energy(
                &(0..12)
                    .map(|i| if bits >> i & 1 == 1 { 1.0 } else { -1.0 })
                    .collect::<Vec<_>>(),
            )
        })
        .fold(f64::INFINITY, f64::min);

    let folder = Folder::new("exact");
    let text: String = edges
        .iter()
        .map(|(i, j, w)| format!("e {i} {j} {w}\n"))
        .collect();
    assert!(folder
        .solve(&format!("# fields\nh 0 0.5\n{text}"))
        .status
        .success());
    let (reported, spins) = folder.answer();
    assert!((reported - energy(&spins)).abs() < 1e-6);
    assert!((reported - exact).abs() < 1e-6, "{reported} is not {exact}");
}

#[test]
fn bad_problems_are_refused() {
    let folder = Folder::new("bad");
    for problem in [
        "",
        "e 0 1\n",
        "e 0 1 nan\n",
        "h 0 inf\n",
        "e 0 999999999999 1\n",
        "e -1 0 1\n",
    ] {
        assert_eq!(folder.solve(problem).status.code(), Some(1), "{problem:?}");
    }
    assert_eq!(folder.run(&["missing.ising"]).status.code(), Some(1));
    assert_eq!(folder.run(&["16", "x"]).status.code(), Some(1));
}

fn parse_energy(prefix: &str) -> f64 {
    let part = prefix
        .split(" | energy=")
        .nth(1)
        .unwrap_or_else(|| panic!("missing energy field in {prefix:?}"));
    let val: f64 = part.trim().parse().unwrap_or_else(|e| panic!("bad energy {part:?}: {e}"));
    assert!(val.is_finite(), "non-finite energy: {val}");
    val
}

#[test]
fn a_random_problem_can_be_made_again() {
    let folder = Folder::new("seed");
    let problem = || {
        let text = fs::read_to_string(folder.0.join(".qoracle.ground")).unwrap();
        // Everything before the coherence, which differs from run to run.
        text.split(" | coherence").next().unwrap().to_owned()
    };
    assert!(folder.run(&["16", "7"]).status.success());
    let first = problem();
    assert!(first.contains("problem=16 7 "));
    let e1 = parse_energy(&first);

    assert!(folder.run(&["16", "7"]).status.success());
    let second = problem();
    assert!(second.contains("problem=16 7 "));
    let e2 = parse_energy(&second);

    // Solver RNG uses silicon entropy, so allow small annealing variance on random instances.
    assert!(
        (e1 - e2).abs() < 1.0,
        "energies drifted too far for problem=16 7: e1={e1}, e2={e2}"
    );
}
