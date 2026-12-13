//! Macros: what was sent to a terminal, with the pauses between, recorded once and sent again later. They can hold
//! passwords, so they're kept in the vault (`Vault::save_macro`) and their text is never printed.

use std::fmt;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The longest pause kept: a moment's thought while recording isn't waited for again.
pub const LONGEST_PAUSE: Duration = Duration::from_secs(2);
/// Bytes sent this soon after the last belong to the same step (a key repeat, a paste in pieces).
const TOGETHER: Duration = Duration::from_millis(15);

/// Text sent after a pause.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    #[serde(rename = "wait")]
    pub wait_ms: u64,
    pub text: String,
}

impl fmt::Debug for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Step {{ wait_ms: {}, text: <hidden> }}", self.wait_ms)
    }
}

/// Collects what is sent to one terminal.
#[derive(Debug, Default)]
pub struct Recorder {
    steps: Vec<Step>,
    last: Option<Instant>,
    /// The end of a UTF-8 character still to come.
    rest: Vec<u8>,
}

impl Recorder {
    pub fn add(&mut self, bytes: &[u8], now: Instant) {
        self.rest.extend_from_slice(bytes);
        let whole = match std::str::from_utf8(&self.rest) {
            Ok(_) => self.rest.len(),
            // Cut short at the end: the rest of the character comes with the next bytes.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => self.rest.len(),
        };
        if whole == 0 {
            return;
        }
        let text: Vec<u8> = self.rest.drain(..whole).collect();
        let text = String::from_utf8_lossy(&text).into_owned();
        // The first step starts at once: the time before it isn't part of the macro.
        let pause = self.last.map_or(Duration::ZERO, |last| now.saturating_duration_since(last)).min(LONGEST_PAUSE);
        self.last = Some(now);
        match self.steps.last_mut() {
            Some(step) if pause < TOGETHER => step.text.push_str(&text),
            _ => self.steps.push(Step { wait_ms: pause.as_millis() as u64, text }),
        }
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
}

/// The macro as the vault keeps it.
pub fn to_text(steps: &[Step]) -> String {
    serde_json::to_string(steps).unwrap_or_default()
}

/// A saved macro's steps, with pauses no longer than recording allows; `None` when it can't be read.
pub fn from_text(text: &str) -> Option<Vec<Step>> {
    let mut steps: Vec<Step> = serde_json::from_str(text).ok()?;
    for step in &mut steps {
        step.wait_ms = step.wait_ms.min(LONGEST_PAUSE.as_millis() as u64);
    }
    Some(steps)
}

/// "3 lines, 4 seconds": how much a macro types and how long playing it takes.
pub fn summary(steps: &[Step]) -> String {
    let lines = steps.iter().map(|s| s.text.matches('\r').count()).sum::<usize>();
    let typed = if lines == 0 {
        let characters = steps.iter().map(|s| s.text.chars().count()).sum::<usize>();
        format!("{characters} character{}", if characters == 1 { "" } else { "s" })
    } else {
        format!("{lines} line{}", if lines == 1 { "" } else { "s" })
    };
    let seconds = (steps.iter().map(|s| s.wait_ms).sum::<u64>() as f64 / 1000.0).round() as u64;
    if seconds == 0 { typed } else { format!("{typed}, {seconds} second{}", if seconds == 1 { "" } else { "s" }) }
}

/// A macro being played: gives out what is due.
#[derive(Debug)]
pub struct Player {
    steps: std::collections::VecDeque<Step>,
    due: Instant,
}

impl Player {
    pub fn new(steps: Vec<Step>, now: Instant) -> Player {
        let mut steps: std::collections::VecDeque<Step> = steps.into();
        if let Some(first) = steps.front_mut() {
            first.wait_ms = 0;
        }
        Player { steps, due: now }
    }

    /// The text to send now, if its time has come. One step at a time: a step's pause is counted from when the one
    /// before was sent, so a slow frame never runs two together.
    pub fn next(&mut self, now: Instant) -> Option<String> {
        if now < self.due {
            return None;
        }
        let step = self.steps.pop_front()?;
        if let Some(after) = self.steps.front() {
            self.due = now + Duration::from_millis(after.wait_ms);
        }
        Some(step.text)
    }

    pub fn is_done(&self) -> bool {
        self.steps.is_empty()
    }

    /// How long until the next step.
    pub fn wait(&self, now: Instant) -> Duration {
        self.due.saturating_duration_since(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn recording_keeps_the_text_and_its_pauses() {
        let start = Instant::now();
        let mut r = Recorder::default();
        r.add(b"l", after(start, 5000));
        r.add(b"s", after(start, 5100));
        r.add(b"\r", after(start, 5110));
        r.add(b"exit\r", after(start, 65_000));
        let seen: Vec<(u64, &str)> = r.steps().iter().map(|s| (s.wait_ms, s.text.as_str())).collect();
        assert_eq!(seen, [(0, "l"), (100, "s\r"), (2000, "exit\r")]);
    }

    #[test]
    fn a_character_cut_in_two_is_kept_whole() {
        let now = Instant::now();
        let mut r = Recorder::default();
        let bytes = "é".as_bytes();
        r.add(&bytes[..1], now);
        assert!(r.steps().is_empty());
        r.add(&bytes[1..], now);
        r.add(&[0xff, b'x'], now);
        assert_eq!(r.steps()[0].text, "é\u{fffd}x");
    }

    #[test]
    fn playing_gives_each_step_in_its_time() {
        let start = Instant::now();
        let steps = vec![Step { wait_ms: 500, text: "a".into() }, Step { wait_ms: 300, text: "b".into() }];
        let mut p = Player::new(steps, start);
        assert_eq!(p.next(start).as_deref(), Some("a"), "the first starts at once");
        assert_eq!(p.next(after(start, 299)), None);
        assert_eq!(p.wait(after(start, 100)), Duration::from_millis(200));
        assert!(!p.is_done());
        assert_eq!(p.next(after(start, 300)).as_deref(), Some("b"));
        assert!(p.is_done());
        assert_eq!(p.next(after(start, 900)), None);
    }

    #[test]
    fn saved_text_reads_back_and_pauses_stay_short() {
        let steps = vec![Step { wait_ms: 0, text: "printf '\"\\n'\r".into() }, Step { wait_ms: 40, text: "é".into() }];
        assert_eq!(from_text(&to_text(&steps)), Some(steps));
        assert_eq!(from_text("[{\"wait\":999999,\"text\":\"x\"}]").unwrap()[0].wait_ms, 2000);
        assert_eq!(from_text("not a macro"), None);
    }

    #[test]
    fn the_summary_counts_lines_or_characters() {
        let step = |wait_ms, text: &str| Step { wait_ms, text: text.into() };
        assert_eq!(summary(&[step(0, "ls\r"), step(1600, "cd\r")]), "2 lines, 2 seconds");
        assert_eq!(summary(&[step(0, "y")]), "1 character");
        assert_eq!(summary(&[step(0, "ab\r"), step(600, "c")]), "1 line, 1 second");
    }

    #[test]
    fn its_text_is_never_printed() {
        assert!(!format!("{:?}", Step { wait_ms: 1, text: "hunter2".into() }).contains("hunter2"));
    }
}
