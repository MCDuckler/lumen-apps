//! Frame-time budget (P3K_FRAME_LOG=1): a frame whose build takes longer than 16 ms is logged
//! to stderr with where the time went, e.g.
//! `slow frame 23.4 ms: borders 14.1 ms ×12, grid 6.0 ms, view 2.2 ms`.
//! Off (the default) a span costs one thread-local read.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const BUDGET: Duration = Duration::from_millis(16);

thread_local! {
    static FRAME: RefCell<Option<(Instant, Vec<(&'static str, Duration, u32)>)>> = const { RefCell::new(None) };
}

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("P3K_FRAME_LOG").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// Starts a frame's bookkeeping.
pub fn begin_frame() {
    if enabled() {
        FRAME.with(|f| *f.borrow_mut() = Some((Instant::now(), Vec::new())));
    }
}

/// Ends it: logs the frame if it went over budget.
pub fn end_frame() {
    if !enabled() {
        return;
    }
    let Some((t0, spans)) = FRAME.with(|f| f.borrow_mut().take()) else { return };
    let total = t0.elapsed();
    if total > BUDGET {
        eprintln!("{}", report(total, spans));
    }
}

fn report(total: Duration, mut spans: Vec<(&'static str, Duration, u32)>) -> String {
    spans.sort_by(|a, b| b.1.cmp(&a.1));
    let parts: Vec<String> = spans
        .iter()
        .filter(|s| s.1 >= Duration::from_micros(200))
        .map(|(n, d, c)| if *c > 1 { format!("{n} {:.1} ms ×{c}", ms(*d)) } else { format!("{n} {:.1} ms", ms(*d)) })
        .collect();
    format!("slow frame {:.1} ms: {}", ms(total), if parts.is_empty() { "(nothing measured)".to_string() } else { parts.join(", ") })
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Times its own scope; adds up per name within a frame.
pub struct Span {
    name: &'static str,
    t0: Option<Instant>,
}

pub fn span(name: &'static str) -> Span {
    Span { name, t0: enabled().then(Instant::now) }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(t0) = self.t0 else { return };
        let d = t0.elapsed();
        FRAME.with(|f| {
            if let Some((_, spans)) = f.borrow_mut().as_mut() {
                match spans.iter_mut().find(|s| s.0 == self.name) {
                    Some(s) => {
                        s.1 += d;
                        s.2 += 1;
                    }
                    None => spans.push((self.name, d, 1)),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_names_the_biggest_first() {
        let r = super::report(
            std::time::Duration::from_millis(30),
            vec![("grid", std::time::Duration::from_millis(5), 1), ("borders", std::time::Duration::from_millis(20), 4), ("tiny", std::time::Duration::from_micros(10), 1)],
        );
        assert_eq!(r, "slow frame 30.0 ms: borders 20.0 ms ×4, grid 5.0 ms");
    }
}
