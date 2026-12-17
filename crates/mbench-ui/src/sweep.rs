// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings sweep: a queue of setups (console, resolution, upscaler) the same
//! pack is run at, one after the other, and the results table that fills as they
//! finish. Pure logic; the window starts each run through the normal spawn path.

use crate::profile::{self, Setup};
use crate::report::Report;
use crate::theme::SWEEP_MAX;

/// Why an entry was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueErr {
    Full,
    Duplicate,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Queue {
    pub items: Vec<Setup>,
}

/// Console, resolution and upscaler in plain words ("Series X 1440p (2K), Quality").
pub fn label(s: Setup) -> String {
    format!("{}, {}", s.profile.label(), s.upscaler.label())
}

/// W4: the order a queue is run in when each setup is measured more than once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// A A B B: every setup's repeats back to back.
    #[default]
    InOrder,
    /// A B A B: the whole queue again for each round, so slow drift (heat, background load) hits every setup alike.
    Abab,
}

impl Order {
    pub fn label(self) -> &'static str {
        match self {
            Order::InOrder => "Each setup in a row (A A B B)",
            Order::Abab => "Alternate (A B A B)",
        }
    }
    pub fn toggled(self) -> Order {
        match self {
            Order::InOrder => Order::Abab,
            Order::Abab => Order::InOrder,
        }
    }
}

/// The sweep's repeat choices, cycled by one button: (rounds, order, label).
pub const REPEATS: [(usize, Order, &str); 3] = [(1, Order::InOrder, "Run once"), (2, Order::InOrder, "Twice, A A B B"), (2, Order::Abab, "Twice, A B A B")];

/// The launch list for `rounds` measurements of every queued setup (at least one).
pub fn run_order(queue: &[Setup], rounds: usize, order: Order) -> Vec<Setup> {
    let rounds = rounds.max(1);
    match order {
        Order::InOrder => queue.iter().flat_map(|s| std::iter::repeat_n(*s, rounds)).collect(),
        Order::Abab => (0..rounds).flat_map(|_| queue.iter().copied()).collect(),
    }
}

impl Queue {
    pub fn add(&mut self, s: Setup) -> Result<(), QueueErr> {
        if self.items.contains(&s) {
            return Err(QueueErr::Duplicate);
        }
        if self.items.len() >= SWEEP_MAX {
            return Err(QueueErr::Full);
        }
        self.items.push(s);
        Ok(())
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.items.len() {
            self.items.remove(i);
        }
    }

    /// Every upscaler mode at `base`'s console and resolution.
    pub fn fill_upscalers(&mut self, base: Setup) {
        for u in profile::UPSCALERS {
            let _ = self.add(Setup { upscaler: u, my_settings: false, ..base });
        }
    }

    /// Every resolution the console has, at `base`'s upscaler.
    pub fn fill_resolutions(&mut self, base: Setup) {
        for r in profile::RESOLUTIONS {
            if let Some(p) = profile::Profile::new(base.profile.console, r) {
                let _ = self.add(Setup { profile: p, my_settings: false, ..base });
            }
        }
    }
}

/// One finished entry of the sweep.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub setup: Setup,
    pub fps: Option<f64>,
    pub low1_fps: Option<f64>,
    pub stutters_per_min: Option<f64>,
    pub score: Option<f64>,
}

fn mean(v: impl Iterator<Item = f64>) -> Option<f64> {
    let (s, n) = v.fold((0.0, 0), |a, x| (a.0 + x, a.1 + 1));
    (n > 0).then(|| s / f64::from(n))
}

/// One row from the parts of a finished run: mean fps and stutters per minute, worst 1 % low.
pub fn row_of(setup: Setup, parts: &[&Report]) -> Row {
    let stutters = mean(parts.iter().flat_map(|r| r.scenes.iter().filter_map(|s| s.hitches_per_min)));
    Row {
        setup,
        fps: mean(parts.iter().filter_map(|r| r.overall_fps)),
        low1_fps: parts.iter().filter_map(|r| r.low1_fps).reduce(f64::min),
        stutters_per_min: stutters,
        score: mean(parts.iter().filter_map(|r| r.score)),
    }
}

/// Index of the best row of a table: highest 1 % low, else highest fps; rows without fps never win.
pub fn best_of(rows: &[Row]) -> Option<usize> {
    let key = |r: &Row| r.low1_fps.or(r.fps).unwrap_or(f64::MIN);
    rows.iter().enumerate().filter(|(_, r)| r.fps.is_some()).max_by(|a, b| key(a.1).total_cmp(&key(b.1))).map(|(i, _)| i)
}

/// The sweep in progress: what is queued, where it is, what has finished.
#[derive(Debug, Clone, PartialEq)]
pub struct Sweep {
    pub queue: Vec<Setup>,
    pub next: usize,
    pub rows: Vec<Row>,
}

impl Sweep {
    pub fn new(queue: Vec<Setup>) -> Sweep {
        Sweep { queue, next: 0, rows: Vec::new() }
    }

    /// The setup being measured now (the one a result belongs to).
    pub fn current(&self) -> Option<Setup> {
        self.queue.get(self.next).copied()
    }

    /// Record the current entry's result and move on; the next setup, if any.
    pub fn finish_current(&mut self, row: Row) -> Option<Setup> {
        self.rows.push(row);
        self.next += 1;
        self.current()
    }

    /// Index of the best row: highest 1 % low, else highest fps.
    pub fn best(&self) -> Option<usize> {
        best_of(&self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Console, Res, Upscaler};

    fn rep(fps: f64, low: Option<f64>) -> Report {
        Report { overall_fps: Some(fps), low1_fps: low, score: Some(fps), ..Report::empty() }
    }

    #[test]
    fn queue_refuses_duplicates_and_stops_at_the_cap() {
        let mut q = Queue::default();
        let s = Setup::default();
        assert_eq!(q.add(s), Ok(()));
        assert_eq!(q.add(s), Err(QueueErr::Duplicate));
        q.fill_upscalers(s);
        assert_eq!(q.items.len(), 4, "balanced was already queued");
        q.fill_resolutions(s);
        assert_eq!(q.items.len(), 6);
        for r in [Res::P1080, Res::P1440] {
            for u in profile::UPSCALERS {
                let _ = q.add(Setup { profile: profile::Profile::new(Console::SeriesS, r).unwrap(), upscaler: u, my_settings: false });
            }
        }
        assert_eq!(q.items.len(), SWEEP_MAX);
        assert_eq!(q.add(Setup { profile: profile::Profile::new(Console::SeriesX, Res::P2160).unwrap(), upscaler: Upscaler::Native, my_settings: false }), Err(QueueErr::Full));
        q.remove(0);
        assert_eq!(q.items.len(), SWEEP_MAX - 1);
        q.remove(99);
    }

    /// W4: ABAB interleaves the rounds; the default keeps each setup's repeats together.
    #[test]
    fn abab_alternates_and_in_order_groups() {
        let a = Setup::default();
        let b = Setup { upscaler: Upscaler::Performance, ..a };
        assert_eq!(run_order(&[a, b], 2, Order::Abab), vec![a, b, a, b]);
        assert_eq!(run_order(&[a, b], 2, Order::InOrder), vec![a, a, b, b]);
        assert_eq!(run_order(&[a, b], 1, Order::Abab), vec![a, b]);
        assert_eq!(run_order(&[a, b], 0, Order::InOrder), vec![a, b], "never fewer than one round");
        assert_eq!(Order::default().toggled(), Order::Abab);
        assert!(Order::Abab.label().contains("A B A B"));
        assert_eq!(REPEATS[2], (2, Order::Abab, "Twice, A B A B"));
    }

    #[test]
    fn series_s_resolutions_skip_4k() {
        let mut q = Queue::default();
        q.fill_resolutions(Setup::default().with_console(Console::SeriesS));
        assert_eq!(q.items.len(), 2);
    }

    #[test]
    fn rows_average_the_parts_and_the_sweep_walks_the_queue() {
        let (a, b) = (rep(60.0, Some(40.0)), rep(80.0, Some(50.0)));
        let s0 = Setup::default();
        let s1 = Setup { upscaler: Upscaler::Performance, ..s0 };
        let row = row_of(s0, &[&a, &b]);
        assert_eq!((row.fps, row.low1_fps, row.stutters_per_min), (Some(70.0), Some(40.0), None));
        let mut sw = Sweep::new(vec![s0, s1]);
        assert_eq!(sw.current(), Some(s0));
        assert_eq!(sw.finish_current(row), Some(s1));
        assert_eq!(sw.finish_current(row_of(s1, &[&b])), None);
        assert_eq!(sw.best(), Some(1));
        assert!(label(s1).ends_with("Performance"));
    }
}
