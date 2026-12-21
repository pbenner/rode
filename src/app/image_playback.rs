//! Viewer-local playback clock and a single-frame prefetch. Rendering owns time;
//! workers only decode requests, so hidden tabs do not run animation timers.
use super::*;
use crate::images::animation::{Frame, Source, Worker};
use std::sync::mpsc::TryRecvError;

struct Clock {
    playing: bool,
    deadline: Option<f64>,
    remaining: f64,
}
impl Clock {
    fn new(delay: Duration) -> Self {
        Self {
            playing: true,
            deadline: None,
            remaining: delay.as_secs_f64(),
        }
    }
    fn start(&mut self, now: f64) {
        if self.playing && self.deadline.is_none() {
            self.deadline = Some(now + self.remaining);
        }
    }
    fn due(&self, now: f64) -> bool {
        self.playing && self.deadline.is_some_and(|deadline| now >= deadline)
    }
    fn toggle(&mut self, now: f64) {
        if self.playing {
            self.remaining = self
                .deadline
                .map_or(self.remaining, |deadline| (deadline - now).max(0.));
            self.deadline = None;
        } else {
            self.deadline = Some(now + self.remaining);
        }
        self.playing = !self.playing;
    }
    fn advance(&mut self, now: f64, delay: Duration) {
        self.remaining = delay.as_secs_f64();
        let next = self.deadline.unwrap_or(now) + self.remaining;
        // Preserve timing through ordinary scheduling jitter. After a hidden
        // tab or slow decode, resume without decoding a backlog of missed loops.
        self.deadline = Some(if next > now {
            next
        } else {
            now + self.remaining
        });
    }
}

pub(super) struct Player {
    source: Arc<Source>,
    worker: Option<Worker>,
    waiting: bool,
    reset_in_flight: bool,
    pending: Option<Frame>,
    exhausted: bool,
    ended: bool,
    restarting: bool,
    clock: Clock,
    frame: u64,
    pub error: Option<String>,
}
impl Player {
    pub fn new(source: Arc<Source>) -> Self {
        Self {
            clock: Clock::new(source.first_delay),
            source,
            worker: None,
            waiting: false,
            reset_in_flight: false,
            pending: None,
            exhausted: false,
            ended: false,
            restarting: false,
            frame: 0,
            error: None,
        }
    }
    fn restart(&mut self) {
        // Reset the existing decoder instead of overlapping two compositing
        // workspaces. Any old prefetch is discarded before requesting frame one.
        self.pending = None;
        if self.worker.is_none() {
            self.waiting = false;
        }
        self.exhausted = false;
        self.ended = false;
        self.restarting = true;
        self.error = None;
        self.clock = Clock::new(self.source.first_delay);
    }
    pub fn controls(&mut self, ui: &mut egui::Ui, probe: &str) {
        let now = ui.input(|input| input.time);
        let width = layout::button_width(ui, "Pause").max(layout::button_width(ui, "Play"));
        let toggle = ui.add_sized(
            egui::vec2(width, layout::control_height(ui)),
            crate::keyboard::Button::new(if self.clock.playing { "Pause" } else { "Play" }),
        );
        ui_probe::button(ui, &format!("{probe}-toggle"), &toggle);
        ui_probe::button(
            ui,
            &format!(
                "{probe}-{}",
                if self.clock.playing {
                    "playing"
                } else {
                    "paused"
                }
            ),
            &toggle,
        );
        if toggle.clicked() {
            if self.ended || self.error.is_some() {
                self.restart();
            } else {
                self.clock.toggle(now);
            }
        }
        let restart = crate::keyboard::button(ui, "Restart");
        ui_probe::button(ui, &format!("{probe}-restart"), &restart);
        if restart.clicked() {
            self.restart();
        }
        ui_probe::value(
            ui,
            &format!("{probe}-frame"),
            &restart,
            &(self.frame + 1).to_string(),
        );
    }
    fn request(&mut self) -> Result<(), String> {
        if !self.waiting && self.pending.is_none() && !self.exhausted {
            self.worker
                .as_ref()
                .unwrap()
                .request(self.restarting)
                .map_err(|e| e.to_string())?;
            self.waiting = true;
            self.reset_in_flight = self.restarting;
        }
        Ok(())
    }
    fn update(&mut self, ctx: &egui::Context, now: f64) -> Result<Option<Frame>, String> {
        if self.worker.is_none() && !self.exhausted && self.clock.playing {
            let wake = ctx.clone();
            self.worker = Some(
                self.source
                    .start(Arc::new(move || wake.request_repaint()))
                    .map_err(|e| e.to_string())?,
            );
        }
        if self.worker.is_some() && self.clock.playing {
            self.request()?;
        }
        if !self.restarting {
            self.clock.start(now);
        }
        if self.waiting {
            match self.worker.as_ref().unwrap().replies.try_recv() {
                Ok(result) => {
                    self.waiting = false;
                    if self.restarting && !self.reset_in_flight {
                        if matches!(result, Ok(Some(_))) {
                            self.request()?;
                        } else {
                            self.worker = None;
                            ctx.request_repaint();
                        }
                        return Ok(None);
                    }
                    match result? {
                        Some(frame) => self.pending = Some(frame),
                        None => {
                            self.exhausted = true;
                            self.worker = None;
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    return Err("GIF decoder stopped unexpectedly".into());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.clock.playing && (self.restarting || self.clock.due(now)) {
            if let Some(frame) = self.pending.take() {
                if self.restarting {
                    self.clock.deadline = None;
                }
                self.restarting = false;
                self.frame = frame.index;
                self.clock.advance(now, frame.delay);
                self.request()?;
                return Ok(Some(frame));
            }
            if self.exhausted {
                self.ended = true;
                self.clock.playing = false;
                self.clock.deadline = None;
            }
        }
        Ok(None)
    }
    pub fn tick(&mut self, ctx: &egui::Context) -> Option<Frame> {
        let was_playing = self.clock.playing;
        let now = ctx.input(|input| input.time);
        let frame = if self.error.is_none() {
            match self.update(ctx, now) {
                Ok(frame) => frame,
                Err(error) => {
                    self.error = Some(error);
                    self.clock.playing = false;
                    self.worker = None;
                    self.pending = None;
                    None
                }
            }
        } else {
            None
        };
        if self.clock.playing
            && let Some(deadline) = self.clock.deadline
            && deadline > now
        {
            ctx.request_repaint_after(Duration::from_secs_f64(deadline - now));
        }
        if self.clock.playing != was_playing {
            // Some consumers paint their toolbar before the image. Publish a
            // finished/error state without leaving a stale Pause button behind.
            ctx.request_repaint();
        }
        // Once due, a slow worker wakes us when its result is ready. Never poll
        // it with a fixed delay or keep repainting a paused/finished animation.
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_uses_frame_delays_and_preserves_remaining_time_when_paused() {
        let mut clock = Clock::new(Duration::from_millis(100));
        clock.start(1.);
        assert!(!clock.due(1.099));
        assert!(clock.due(1.1));
        clock.advance(1.101, Duration::from_millis(300));
        assert!((clock.deadline.unwrap() - 1.4).abs() < 1e-9);
        clock.toggle(1.2);
        assert!(!clock.due(100.));
        clock.toggle(100.);
        assert!(!clock.due(100.199));
        assert!(clock.due(100.201));
        clock.advance(100.201, Duration::from_millis(50));
        assert!(!clock.due(100.249));
        assert!(clock.due(100.251));
    }
    #[test]
    fn returning_to_a_hidden_animation_does_not_schedule_a_backlog() {
        let mut clock = Clock::new(Duration::from_millis(100));
        clock.start(0.);
        clock.advance(1000., Duration::from_millis(200));
        assert_eq!(clock.deadline, Some(1000.2));
        assert!(!clock.due(1000.1));
    }
}
