//! How much context a run may carry before its earlier steps are folded into a summary.
//!
//! A fold costs a new session and whatever the model has to read again, so it must buy a good
//! stretch of work. A fixed limit cannot promise that: on 31 Dec 2026 a video edit whose files
//! and script needed more than the fixed 150k tokens was folded 19 times in 22 minutes, read the
//! same files again each time and rendered nothing. So the limit belongs to the run: it starts
//! where carrying old steps costs about as much as a summary, and grows whenever a fold came too
//! soon, up to what the model can really hold. It never ends a run.
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

/// Where a measured session starts, in tokens.
const START: u64 = 300_000;
/// Rounds of work a fold must buy; sooner means the job needs more room.
const WORTH: usize = 25;
/// Characters per token of what a run adds (code, logs, chat): on the low side, to be safe.
const CHARS_X10: u64 = 17;

fn learned() -> &'static Mutex<HashMap<String, u64>> {
    static WINDOWS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    WINDOWS.get_or_init(Default::default)
}

/// The window the program itself reported for a model (a session's result names it).
pub fn learn(model: &str, window: u64) {
    if window >= 8_000 {
        learned().lock().unwrap().insert(model.to_lowercase(), window);
    }
}

/// The reported window of the model a bot calls by a short name (`claude/opus`).
pub fn reported(model: &str) -> Option<u64> {
    let name = model.strip_prefix("claude/")?.to_lowercase();
    learned().lock().unwrap().iter().filter(|(k, _)| k.contains(&name)).map(|(_, w)| *w).max()
}

pub struct Room {
    /// Token limit now, and the most the model can take with space left for its answer.
    soft: u64,
    hard: u64,
    /// The same in characters, for models that do not tell what they read.
    chars: usize,
    hard_chars: usize,
    /// The owner set the size: it stays.
    fixed: bool,
    /// Size of the last request in characters, and the tokens the model read for it.
    measured: Option<(usize, u64)>,
    rounds: usize,
}

impl Room {
    pub fn new(window: u64, chars: usize, fixed: bool) -> Self {
        let hard = window * 78 / 100;
        Room { soft: START.min(hard), hard, chars, hard_chars: chars.max((window * 7 / 10 * 22 / 10) as usize), fixed, measured: None, rounds: 0 }
    }

    /// After each round: the request's size and what the model read (0 when it does not say).
    pub fn read(&mut self, sent: usize, tokens: u64) {
        self.rounds += 1;
        self.measured = (tokens > 0).then_some((sent, tokens));
    }

    /// The history size, in characters, past which earlier steps are folded.
    pub fn budget(&self) -> usize {
        match self.measured {
            _ if self.fixed => self.chars,
            Some((sent, tokens)) if tokens < self.soft => sent + ((self.soft - tokens) * CHARS_X10 / 10) as usize,
            Some((sent, tokens)) => (sent as u64 * self.soft / tokens) as usize,
            None => self.chars,
        }
    }

    /// After a fold. Returns whether the limit grew.
    pub fn folded(&mut self) -> bool {
        let soon = std::mem::take(&mut self.rounds) < WORTH && !self.fixed;
        let before = (self.soft, self.chars);
        if soon {
            self.soft = (self.soft * 3 / 2).min(self.hard);
            self.chars = (self.chars * 3 / 2).min(self.hard_chars);
        }
        before != (self.soft, self.chars)
    }

    /// The model refused the request as too long: it holds less than believed.
    pub fn too_long(&mut self) {
        self.soft = (self.measured.map_or(self.soft, |(_, t)| t.min(self.soft)) / 2).max(20_000);
        self.hard = self.soft;
        self.chars = (self.chars / 2).max(40_000);
        self.hard_chars = self.chars;
        self.fixed = false;
        self.measured = None;
    }
}

/// Whether an error says that the request did not fit the model's window.
pub fn refused_as_too_long(error: &str) -> bool {
    let e = error.to_lowercase();
    ["prompt is too long", "context length", "context window", "maximum context", "context_length_exceeded", "input is too long"].iter().any(|w| e.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The video edit of 31 Dec 2026: 42,684 tokens of system and tools, about 90k tokens of
    /// script and code needed at once, 1.8 characters a token, and a summary after which the
    /// session began at about 85k tokens without those files.
    fn edit(limit: impl Fn(&Room) -> usize, keeps_files: bool, rounds: usize) -> (usize, usize) {
        let mut room = Room::new(1_000_000, 700_000, false);
        let tokens = |size: usize| 42_684 + size as u64 * 10 / 18;
        let base = 76_000;
        let files = 215_000;
        let (mut size, mut have, mut folds, mut worked) = (base, 0, 0, 0);
        for _ in 0..rounds {
            if size > limit(&room) {
                folds += 1;
                room.folded();
                have = if keeps_files { files } else { 0 };
                size = base + have;
            }
            room.read(size, tokens(size));
            if have < files {
                have += files / 4; // reading in, four rounds
                size += files / 4;
            } else {
                worked += 1;
                size += 14_000;
            }
        }
        (folds, worked)
    }

    #[test]
    fn a_big_job_is_not_folded_again_and_again() {
        let old = |r: &Room| match r.measured {
            Some((s, t)) if t > 150_000 => (s as u64 * 150_000 / t) as usize,
            _ => 700_000,
        };
        let (folds, worked) = edit(old, false, 90);
        assert!(folds >= 12 && worked < 40, "the old limit: {folds} folds, {worked} working rounds");
        let (folds, worked) = edit(Room::budget, true, 90);
        assert!(folds <= 3 && worked >= 85, "{folds} folds, {worked} working rounds");
        let (folds, worked) = edit(Room::budget, true, 5_000);
        assert!(folds <= 5_000 / WORTH && worked > 4_900, "ten hours and more: {folds} folds, {worked} working rounds");
    }

    #[test]
    fn the_limit_grows_only_when_a_fold_came_too_soon_and_stops_at_the_window() {
        let mut room = Room::new(1_000_000, 700_000, false);
        for _ in 0..WORTH {
            room.read(100_000, 90_000);
        }
        assert!(!room.folded() && room.soft == START);
        for _ in 0..10 {
            room.folded();
        }
        assert_eq!(room.soft, 780_000);
        let mut small = Room::new(200_000, 490_000, false);
        small.read(200_000, 110_000);
        assert_eq!(small.budget(), 200_000 + 46_000 * 17 / 10);
        small.too_long();
        assert_eq!((small.soft, small.budget()), (55_000, 245_000));
        assert_eq!(Room::new(1_000_000, 250_000, true).budget(), 250_000);
    }

    #[test]
    fn a_window_the_program_reports_wins() {
        assert_eq!(reported("claude/testmodel"), None);
        learn("claude-testmodel-5[1m]", 1_000_000);
        assert_eq!(reported("claude/testmodel"), Some(1_000_000));
        assert_eq!(reported("other/testmodel"), None);
        assert!(refused_as_too_long("Claude request failed. Prompt is too long"));
        assert!(!refused_as_too_long("Model API returned HTTP 500"));
    }
}
