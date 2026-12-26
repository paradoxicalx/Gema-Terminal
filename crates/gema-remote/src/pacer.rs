//! Decides when to ask a VNC server for more pixels.
//!
//! RFB is client driven: the server only sends what was asked for. Asking too
//! often queues work on a slow server, and on some servers a newer "only what
//! changed" request replaces the first full one, leaving the screen black
//! wherever nothing changes. So we wait for the answer before asking again, and
//! keep track of which pixels were never painted.

use std::time::{Duration, Instant};

use crate::{framebuffer::Rect, RemoteEvent};

/// Shortest time between two requests (about 30 updates per second).
const MIN_INTERVAL: Duration = Duration::from_millis(33);
/// An update is considered finished when no pixels arrived for this long.
const SETTLED: Duration = Duration::from_millis(10);
/// Same, while the first full picture is still arriving in pieces.
const SETTLED_PARTIAL: Duration = Duration::from_millis(100);
/// Asks again when nothing came back: an empty update is invisible to us.
const HEARTBEAT: Duration = Duration::from_millis(500);
/// Wait before asking for the full picture again; doubles on each attempt.
const FULL_RETRY: Duration = Duration::from_secs(5);
const MAX_FULL_RETRIES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    /// The whole picture, changed or not.
    Full,
    /// Only what changed since the last update.
    Changes,
}

/// Which pixels have never been painted since the last size change.
struct Unpainted {
    painted: Vec<bool>,
    remaining: usize,
}

pub(crate) struct Pacer {
    size: (u16, u16),
    unpainted: Option<Unpainted>,
    /// The size changed: what we have is undefined, ask for everything.
    full_needed: bool,
    full_retries: u32,
    /// Last time an unpainted pixel got painted, or everything was requested.
    last_progress: Instant,
    last_request: Instant,
    /// Set once pixels arrived after the last request.
    last_data: Option<Instant>,
}

impl Pacer {
    /// The library itself asks for the full picture during the handshake.
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            size: (0, 0),
            unpainted: None,
            full_needed: false,
            full_retries: 0,
            last_progress: now,
            last_request: now,
            last_data: None,
        }
    }

    pub(crate) fn on_event(&mut self, event: &RemoteEvent, now: Instant) {
        match event {
            RemoteEvent::Resize { width, height } if self.size != (*width, *height) => {
                // The first size comes with the handshake's own full request.
                self.full_needed = self.size != (0, 0);
                self.size = (*width, *height);
                let pixels = usize::from(*width) * usize::from(*height);
                self.unpainted = (pixels <= crate::framebuffer::MAX_PIXELS).then(|| Unpainted {
                    painted: vec![false; pixels],
                    remaining: pixels,
                });
                self.full_retries = 0;
                self.last_progress = now;
            }
            RemoteEvent::Frame { rect, .. } | RemoteEvent::Copy { dst: rect, .. } => {
                self.last_data = Some(now);
                if self.paint(*rect) {
                    self.last_progress = now;
                }
            }
            // Answers a request without any pixels. Not while the first picture
            // is due: asking for changes now could replace that request.
            RemoteEvent::Cursor(_) if self.unpainted.is_none() => self.last_data = Some(now),
            _ => {}
        }
    }

    /// Marks `rect` as painted; true when that filled a gap.
    fn paint(&mut self, rect: Rect) -> bool {
        let Some(area) = &mut self.unpainted else {
            return false;
        };
        let width = usize::from(self.size.0);
        let x0 = usize::from(rect.x).min(width);
        let x1 = (usize::from(rect.x) + usize::from(rect.width)).min(width);
        let y0 = usize::from(rect.y);
        let y1 = (y0 + usize::from(rect.height)).min(usize::from(self.size.1));
        let before = area.remaining;
        for y in y0..y1 {
            for painted in &mut area.painted[y * width + x0..y * width + x1] {
                if !*painted {
                    *painted = true;
                    area.remaining -= 1;
                }
            }
        }
        let progressed = area.remaining < before;
        if area.remaining == 0 {
            self.unpainted = None;
        }
        progressed
    }

    /// What to ask for now, if anything. The caller must send it.
    pub(crate) fn due(&mut self, now: Instant) -> Option<Request> {
        let request = self.next_request(now)?;
        self.last_request = now;
        self.last_data = None;
        if request == Request::Full {
            self.last_progress = now;
        }
        Some(request)
    }

    fn next_request(&mut self, now: Instant) -> Option<Request> {
        let since = |then: Instant| now.saturating_duration_since(then);
        if std::mem::take(&mut self.full_needed) {
            return Some(Request::Full);
        }
        let waiting_for_picture = self.unpainted.is_some();
        if waiting_for_picture && since(self.last_progress) >= FULL_RETRY * (1 << self.full_retries)
        {
            self.full_retries += 1;
            if self.full_retries >= MAX_FULL_RETRIES {
                // The server will not paint the rest; settle for its changes.
                self.unpainted = None;
            }
            return Some(Request::Full);
        }
        let settled = if waiting_for_picture {
            SETTLED_PARTIAL
        } else {
            SETTLED
        };
        let due = match self.last_data {
            Some(at) => since(at) >= settled && since(self.last_request) >= MIN_INTERVAL,
            // Never overtake an unanswered request for the full picture.
            None => !waiting_for_picture && since(self.last_request) >= HEARTBEAT,
        };
        due.then_some(Request::Changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: u16, y: u16, width: u16, height: u16) -> RemoteEvent {
        RemoteEvent::Frame {
            rect: Rect {
                x,
                y,
                width,
                height,
            },
            rgba: Vec::new(),
        }
    }

    fn sized(start: Instant) -> Pacer {
        let mut pacer = Pacer::new(start);
        let size = RemoteEvent::Resize {
            width: 100,
            height: 50,
        };
        pacer.on_event(&size, start);
        pacer
    }

    #[test]
    fn asks_for_changes_only_after_the_picture_arrived() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut pacer = sized(t);
        assert_eq!(pacer.due(ms(1000)), None);
        pacer.on_event(&frame(0, 0, 100, 50), ms(1000));
        assert_eq!(
            pacer.due(ms(1001)),
            None,
            "the update may still be arriving"
        );
        assert_eq!(pacer.due(ms(1020)), Some(Request::Changes));
        assert_eq!(pacer.due(ms(1100)), None, "one request at a time");
        assert_eq!(pacer.due(ms(1520)), Some(Request::Changes), "heartbeat");
    }

    #[test]
    fn a_cursor_only_answer_does_not_stall_the_picture() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut pacer = sized(t);
        // Must not count as the first full picture.
        pacer.on_event(&RemoteEvent::Cursor(None), ms(10));
        assert_eq!(pacer.due(ms(300)), None);
        pacer.on_event(&frame(0, 0, 100, 50), ms(1000));
        assert_eq!(pacer.due(ms(1020)), Some(Request::Changes));
        pacer.on_event(&RemoteEvent::Cursor(None), ms(1025));
        assert_eq!(pacer.due(ms(1060)), Some(Request::Changes));
    }

    #[test]
    fn missing_parts_are_requested_again_even_while_other_parts_keep_changing() {
        let t = Instant::now();
        let mut pacer = sized(t);
        let mut fulls = 0;
        for n in 1..=400u64 {
            let now = t + Duration::from_millis(n * 100);
            pacer.on_event(&frame(10, 10, 5, 5), now - Duration::from_millis(100));
            fulls += u32::from(pacer.due(now) == Some(Request::Full));
        }
        // Retried a few times with growing pauses, then left alone.
        assert_eq!(fulls, MAX_FULL_RETRIES);
    }

    #[test]
    fn out_of_range_rects_are_harmless() {
        let t = Instant::now();
        let mut pacer = sized(t);
        pacer.on_event(&frame(65_000, 65_000, 65_535, 65_535), t);
        pacer.on_event(&frame(90, 40, 65_535, 65_535), t);
        assert!(pacer.unpainted.is_some());
    }
}
