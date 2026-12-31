use crate::platform;
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyReadout {
    pub count: u32,
    pub hold_ms: u64,
    pub held: bool,
}

#[derive(Default)]
struct TapTracker {
    previous: Option<[bool; 2]>,
    started: [Option<Instant>; 2],
    stats: [KeyReadout; 2],
}

impl TapTracker {
    fn observe(&mut self, now: Instant, down: [bool; 2]) {
        if let Some(previous) = self.previous {
            for i in 0..2 {
                if down[i] && !previous[i] {
                    self.stats[i].count = self.stats[i].count.saturating_add(1);
                    self.started[i] = Some(now);
                } else if !down[i] && previous[i] {
                    if let Some(start) = self.started[i].take() {
                        self.stats[i].hold_ms =
                            now.saturating_duration_since(start).as_millis() as u64;
                    }
                }
            }
        }
        self.previous = Some(down);
    }

    fn suspend(&mut self, now: Instant) {
        self.observe(now, [false; 2]);
        self.previous = None;
    }

    fn snapshot(&self, now: Instant) -> [KeyReadout; 2] {
        std::array::from_fn(|i| KeyReadout {
            count: self.stats[i].count,
            held: self.started[i].is_some(),
            hold_ms: self.started[i]
                .map(|start| now.saturating_duration_since(start).as_millis() as u64)
                .unwrap_or(self.stats[i].hold_ms),
        })
    }
}

#[derive(Default)]
struct State {
    target: Option<(usize, [u32; 2])>,
    pp: Option<crate::pp_meter::Feed>,
    tracker: TapTracker,
    stopped: bool,
}

pub struct TapMeter {
    state: Arc<Mutex<State>>,
}

impl TapMeter {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let worker = state.clone();
        thread::spawn(move || loop {
            let active = {
                let Ok(mut state) = worker.lock() else {
                    break;
                };
                if state.stopped {
                    break;
                }
                if let Some((hwnd, keys)) = state.target {
                    let now = Instant::now();
                    if platform::is_foreground(hwnd) {
                        let down = keys.map(platform::held);
                        if let (Some(feed), Some(previous)) = (&state.pp, state.tracker.previous) {
                            for i in 0..2 {
                                if down[i] && !previous[i] {
                                    feed.press(now, platform::cursor());
                                }
                            }
                        }
                        state.tracker.observe(now, down);
                        true
                    } else {
                        state.tracker.suspend(now);
                        false
                    }
                } else {
                    false
                }
            };
            thread::sleep(Duration::from_millis(if active { 2 } else { 20 }));
        });
        Self { state }
    }

    pub fn update(
        &self,
        target: Option<(usize, [u32; 2])>,
        reset: bool,
        pp: Option<&crate::pp_meter::Feed>,
    ) -> [KeyReadout; 2] {
        let Ok(mut state) = self.state.lock() else {
            return [KeyReadout::default(); 2];
        };
        let now = Instant::now();
        state.pp = pp.cloned();
        if reset {
            state.tracker = TapTracker::default();
        }
        if state.target != target {
            state.tracker.suspend(now);
            state.target = target;
        }
        state.tracker.snapshot(now)
    }
}

impl Drop for TapMeter {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.stopped = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_press_edges_and_measures_each_key_independently() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut tracker = TapTracker::default();
        tracker.observe(at(0), [false, false]);
        tracker.observe(at(10), [true, false]);
        tracker.observe(at(20), [true, true]);
        assert_eq!(
            tracker.snapshot(at(35)),
            [
                KeyReadout {
                    count: 1,
                    hold_ms: 25,
                    held: true
                },
                KeyReadout {
                    count: 1,
                    hold_ms: 15,
                    held: true
                }
            ]
        );
        tracker.observe(at(40), [false, true]);
        tracker.observe(at(50), [true, false]);
        tracker.suspend(at(70));
        assert_eq!(
            tracker.snapshot(at(100)),
            [
                KeyReadout {
                    count: 2,
                    hold_ms: 20,
                    held: false
                },
                KeyReadout {
                    count: 1,
                    hold_ms: 30,
                    held: false
                }
            ]
        );
        tracker.observe(at(100), [true, false]);
        assert_eq!(tracker.snapshot(at(120))[0].count, 2);
    }
}
