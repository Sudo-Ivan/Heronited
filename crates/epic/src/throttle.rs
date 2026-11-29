//! Download speed display helpers and a byte budget throttle for HTTP
//! downloads Heronited performs itself (not legendary, gogdl or nile).

use std::time::{Duration, Instant};

/// Whether live speeds are shown as bytes per second (MiB/s) or bits (Mbit/s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpeedUnit {
    /// Mebibytes per second (`bytes / 1_048_576`).
    #[default]
    Bytes,
    /// Megabits per second (`bytes * 8 / 1_000_000`).
    Bits,
}

impl SpeedUnit {
    pub fn from_config(s: &str) -> Self {
        if s.eq_ignore_ascii_case("bits") { Self::Bits } else { Self::Bytes }
    }

    pub fn as_config(self) -> &'static str {
        match self {
            Self::Bytes => "bytes",
            Self::Bits => "bits",
        }
    }
}

/// Turns a rate in bytes per second into the number shown in the UI.
///
/// Bytes mode returns MiB/s (`bytes_per_sec / 1_048_576`).
/// Bits mode returns Mbit/s (`bytes_per_sec * 8 / 1_000_000`).
pub fn speed_value(bytes_per_sec: f64, unit: SpeedUnit) -> f64 {
    match unit {
        SpeedUnit::Bytes => bytes_per_sec / 1_048_576.,
        SpeedUnit::Bits => bytes_per_sec * 8. / 1_000_000.,
    }
}

/// MiB/s as reported by [`crate::progress::Progress`] into UI units.
pub fn speed_value_from_mib(mib_per_sec: f64, unit: SpeedUnit) -> f64 {
    speed_value(mib_per_sec * 1_048_576., unit)
}

pub trait Clock: Send {
    fn now(&self) -> Instant;
    fn sleep(&self, d: Duration);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, d: Duration) {
        if d > Duration::ZERO {
            std::thread::sleep(d);
        }
    }
}

/// Keeps the average throughput near `max_bytes_per_sec` when it is not zero.
#[derive(Debug)]
pub struct Throttle<C: Clock = SystemClock> {
    max_bytes_per_sec: u64,
    budget: f64,
    clock: C,
    last: Instant,
}

impl Throttle<SystemClock> {
    pub fn new(max_bytes_per_sec: u64) -> Self {
        Self::with_clock(max_bytes_per_sec, SystemClock)
    }
}

impl<C: Clock> Throttle<C> {
    pub fn with_clock(max_bytes_per_sec: u64, clock: C) -> Self {
        let last = clock.now();
        let budget = max_bytes_per_sec as f64;
        Self { max_bytes_per_sec, budget, clock, last }
    }

    pub fn max_bytes_per_sec(&self) -> u64 {
        self.max_bytes_per_sec
    }

    /// Waits when needed so `n_bytes` does not push the average above the cap.
    pub fn wait_for(&mut self, n_bytes: u64) {
        if self.max_bytes_per_sec == 0 || n_bytes == 0 {
            return;
        }
        let cap = self.max_bytes_per_sec as f64;
        let now = self.clock.now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        if elapsed > 0. {
            self.budget = (self.budget + elapsed * cap).min(cap);
            self.last = now;
        }
        self.budget -= n_bytes as f64;
        if self.budget >= 0. {
            return;
        }
        let wait = Duration::from_secs_f64((-self.budget) / cap);
        self.clock.sleep(wait);
        self.budget = 0.;
        self.last = self.clock.now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    struct FakeClockInner {
        start: Instant,
        offset_ns: AtomicU64,
        sleeps: Mutex<Vec<Duration>>,
    }

    #[derive(Clone)]
    struct FakeClock {
        inner: Arc<FakeClockInner>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                inner: Arc::new(FakeClockInner {
                    start: Instant::now(),
                    offset_ns: AtomicU64::new(0),
                    sleeps: Mutex::new(Vec::new()),
                }),
            }
        }

        fn advance(&self, d: Duration) {
            self.inner.offset_ns.fetch_add(d.as_nanos() as u64, Ordering::Relaxed);
        }

        fn sleeps(&self) -> Vec<Duration> {
            self.inner.sleeps.lock().unwrap().clone()
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            let extra = Duration::from_nanos(self.inner.offset_ns.load(Ordering::Relaxed));
            self.inner.start + extra
        }
        fn sleep(&self, d: Duration) {
            self.inner.sleeps.lock().unwrap().push(d);
            self.advance(d);
        }
    }

    #[test]
    fn speed_value_uses_documented_denominators() {
        let mib = 1_048_576.;
        assert!((speed_value(mib, SpeedUnit::Bytes) - 1.).abs() < 1e-9);
        assert!((speed_value(mib, SpeedUnit::Bits) - 8.388608).abs() < 1e-6);
        assert!((speed_value_from_mib(2., SpeedUnit::Bytes) - 2.).abs() < 1e-9);
    }

    #[test]
    fn throttle_is_a_no_op_when_the_cap_is_zero() {
        let clock = FakeClock::new();
        let mut t = Throttle::with_clock(0, clock.clone());
        t.wait_for(10_000_000);
        assert!(clock.sleeps().is_empty());
    }

    #[test]
    fn throttle_sleeps_when_the_budget_runs_out() {
        let clock = FakeClock::new();
        let mut t = Throttle::with_clock(1_000, clock.clone());
        t.wait_for(1_500);
        let sleeps = clock.sleeps();
        assert_eq!(sleeps.len(), 1);
        assert!((sleeps[0].as_secs_f64() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn throttle_refills_budget_over_time() {
        let clock = FakeClock::new();
        let mut t = Throttle::with_clock(1_000, clock.clone());
        t.wait_for(500);
        assert!(clock.sleeps().is_empty());
        clock.advance(Duration::from_secs(1));
        t.wait_for(500);
        assert!(clock.sleeps().is_empty());
    }
}