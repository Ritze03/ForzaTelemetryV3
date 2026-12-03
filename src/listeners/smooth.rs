//! Per-packet values that need the packets before them, for an HTML theme (the packet alone
//! cannot give them): the **smoothed rpm** ([`RpmFilter`]) and the **held gear** ([`GearHold`]).
//!
//! Both live in `HudTracker` (it sees every packet and has the packet time) and ride on the
//! `HudSnapshot` as `Smoothed`, so the live overlay, the theme test mode and `--screenshot` all
//! get the same numbers. Pure: time comes in as a parameter.

/// One Euro filter, lowest cutoff (Hz): how hard a nearly steady rpm is smoothed. Lower = a
/// calmer needle at idle / steady cruise but a slower glide after a small change.
pub const RPM_MIN_CUTOFF_HZ: f32 = 0.12;
/// How fast the cutoff rises with the rpm's speed of change (Hz per rpm/s). Higher = less lag
/// on a rev or a shift, but more jitter let through while the rpm moves slowly. Nothing caps it:
/// the cutoff keeps opening with the speed, so the lag of a fast rev stays small and flat.
pub const RPM_BETA: f32 = 0.007;
/// Soft knee (rpm/s) on the speed that opens the cutoff: it counts as `v * v / (v + knee)`, which
/// is far below `v` while `v` is small (the jitter's own rate of change, a few hundred rpm/s, no
/// longer opens the filter on a slow ramp) and about `v - knee` once the rpm really moves, so a
/// fast rev or a shift is hardly slower. Why not a hard dead zone: the filter would stick on a
/// slow rev just below it.
pub const RPM_SPEED_KNEE: f32 = 600.0;
/// Cutoff (Hz) of the low-pass that smooths the rpm's *speed of change* itself, so one noisy
/// packet does not open the filter.
pub const RPM_DERIVATIVE_CUTOFF_HZ: f32 = 0.4;
/// No packet for longer than this (s) = a pause, a reconnect or a loading screen: the next
/// value is taken as it is instead of gliding there from a stale one.
pub const RPM_GAP_SECS: f64 = 0.25;
/// Shortest step used for the filter maths (s), so two packets stamped alike cannot divide by 0.
const MIN_DT: f64 = 1e-3;

/// Adaptive low-pass (a One Euro filter): heavy smoothing while the value is nearly steady, almost
/// none while it moves fast. Why this and not a fixed average: a fixed one that is calm enough at
/// a steady rpm lags visibly on a rev or a shift; a fixed one that follows a shift jitters at
/// idle. The strength follows the speed instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct RpmFilter {
    /// Last raw value, last output, filtered speed of change (rpm/s) and the time of the last
    /// packet; `None` before the first value (and after a [`reset`](Self::reset)).
    last: Option<Last>,
}

#[derive(Debug, Clone, Copy)]
struct Last {
    raw: f32,
    out: f32,
    speed: f32,
    at: f64,
}

/// Low-pass weight of the new value for a cutoff (Hz) and a step (s).
fn alpha(cutoff_hz: f32, dt: f32) -> f32 {
    let tau = 1.0 / (std::f32::consts::TAU * cutoff_hz);
    1.0 / (1.0 + tau / dt)
}

impl RpmFilter {
    /// The car changed: the next value is taken as it is.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Filter `raw` (rpm) received at `now` (s). The result is finite and `>= 0`. The first
    /// value, a gap longer than [`RPM_GAP_SECS`] and time running backwards give `raw` itself. A
    /// non-finite `raw` changes nothing and returns the last output (0 before one).
    pub fn update(&mut self, raw: f32, now: f64) -> f32 {
        if !raw.is_finite() {
            return self.last.map_or(0.0, |l| l.out);
        }
        let raw = raw.max(0.0);
        let dt = self.last.map_or(f64::INFINITY, |l| now - l.at);
        let Some(l) = self.last.filter(|_| (0.0..=RPM_GAP_SECS).contains(&dt)) else {
            self.last = Some(Last { raw, out: raw, speed: 0.0, at: now });
            return raw;
        };
        let dt = dt.max(MIN_DT) as f32;
        let speed = l.speed + alpha(RPM_DERIVATIVE_CUTOFF_HZ, dt) * ((raw - l.raw) / dt - l.speed);
        let v = speed.abs();
        let cutoff = RPM_MIN_CUTOFF_HZ + RPM_BETA * v * v / (v + RPM_SPEED_KNEE);
        let out = (l.out + alpha(cutoff, dt) * (raw - l.out)).max(0.0);
        self.last = Some(Last { raw, out, speed, at: now });
        out
    }
}

/// The last gear that was not neutral. The game reports neutral (packet gear 11) for a moment
/// during every shift, so the gear itself flickers to "N"; this one never does.
#[derive(Debug, Clone, Copy, Default)]
pub struct GearHold {
    gear: Option<u8>,
}

impl GearHold {
    /// The car changed: forget the gear.
    pub fn reset(&mut self) {
        self.gear = None;
    }

    /// Feed a packet's gear (0 = reverse, 1..=10 = forward, anything else = neutral); returns
    /// the held one: reverse or 1..=10, `1` before any was seen.
    pub fn update(&mut self, gear: u8) -> u8 {
        if gear <= 10 {
            self.gear = Some(gear);
        }
        self.gear.unwrap_or(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 60.0;

    /// Deterministic noise in [-1, 1].
    fn noise(i: u32) -> f32 {
        let x = i.wrapping_mul(2_654_435_761).wrapping_add(12_345) >> 8;
        (x % 2001) as f32 / 1000.0 - 1.0
    }

    #[test]
    fn steady_jitter_is_damped() {
        let mut f = RpmFilter::default();
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for i in 0..600u32 {
            let out = f.update(3000.0 + 20.0 * noise(i), i as f64 * DT);
            if i >= 120 {
                (lo, hi) = (lo.min(out), hi.max(out));
            }
        }
        // The raw swings 40 rpm peak to peak; the output has to be about eight times calmer.
        println!("steady jitter: raw 40 rpm p-p -> out {:.2} rpm p-p", hi - lo);
        assert!(hi - lo < 5.0, "output swings {} rpm", hi - lo);
        assert!((f.update(3000.0, 10.0) - 3000.0).abs() < 10.0);
    }

    #[test]
    fn a_blip_and_a_ramp_are_followed_closely() {
        // 2000 -> 7000 in one packet: within 2 packets the output is (nearly) there.
        let mut f = RpmFilter::default();
        for i in 0..120 {
            f.update(2000.0, i as f64 * DT);
        }
        let t0 = 120.0 * DT;
        let a = f.update(7000.0, t0);
        let b = f.update(7000.0, t0 + DT);
        println!("blip 2000->7000: after 1 packet {a:.0}, after 2 {b:.0}");
        assert!(a > 6250.0 && b > 6850.0, "{a} {b}");
        // A shift-style drop 7000 -> 4500 in 3 packets: at most 300 rpm above the new level after the last.
        let mut f = RpmFilter::default();
        for i in 0..120 {
            f.update(7000.0, i as f64 * DT);
        }
        let mut out = 0.0;
        for (k, raw) in [6200.0, 5300.0, 4500.0].into_iter().enumerate() {
            out = f.update(raw, (120 + k) as f64 * DT);
        }
        println!("shift 7000->4500: after 3 packets {out:.0}");
        assert!(out < 4800.0, "{out}");
        // A steady rev of 4000 rpm/s (the raw moves 67 rpm per packet): lag stays small.
        let mut f = RpmFilter::default();
        let mut worst = 0.0f32;
        for i in 0..120u32 {
            let raw = 2000.0 + 4000.0 * i as f32 / 60.0;
            let out = f.update(raw, i as f64 * DT);
            if i > 20 {
                worst = worst.max(raw - out);
            }
        }
        println!("ramp 4000 rpm/s: worst lag {worst:.1} rpm (= {:.2} packets)", worst / (4000.0 / 60.0));
        assert!(worst < 4000.0 / 60.0, "lags {worst} rpm");
    }

    #[test]
    fn fast_ramps_do_not_lag_more_and_more() {
        // The cutoff has no upper limit, so the lag of a long, fast rev stays under one packet's
        // travel and does not grow while the ramp goes on (0.5 s warm-up, then 1 s measured).
        for rate in [4000.0f32, 8000.0, 15000.0] {
            let mut f = RpmFilter::default();
            let (mut first, mut worst) = (None, 0.0f32);
            for i in 0..90u32 {
                let raw = 1000.0 + rate * i as f32 / 60.0;
                let lag = raw - f.update(raw, i as f64 * DT);
                if i >= 30 {
                    first.get_or_insert(lag);
                    worst = worst.max(lag);
                }
            }
            println!("ramp {rate} rpm/s: first lag {:.1}, worst {worst:.1} rpm", first.unwrap());
            assert!(worst < rate / 60.0, "{rate} rpm/s lags {worst} rpm");
            assert!(worst < first.unwrap() + 5.0, "{rate} rpm/s lag grows: {worst}");
        }
    }

    #[test]
    fn noise_on_a_slow_ramp_is_calm() {
        // 300 rpm/s (cruising acceleration) + 20 rpm jitter: rms of the output step minus the ramp's own 5 rpm per packet.
        let mut f = RpmFilter::default();
        let (mut prev, mut sum, mut n) = (0.0f32, 0.0f32, 0u32);
        for i in 0..600u32 {
            let out = f.update(3000.0 + 5.0 * i as f32 + 20.0 * noise(i), i as f64 * DT);
            if i >= 120 {
                sum += (out - prev - 5.0).powi(2);
                n += 1;
            }
            prev = out;
        }
        let rms = (sum / n as f32).sqrt();
        println!("slow ramp noise: rms step jitter {rms:.2} rpm (was 2.49 with the old constants)");
        assert!(rms < 2.0, "rms step {rms}");
    }

    #[test]
    fn bad_input_and_gaps_do_not_break_it() {
        let mut f = RpmFilter::default();
        assert_eq!(f.update(f32::NAN, 0.0), 0.0, "nothing known yet");
        assert_eq!(f.update(5000.0, 0.1), 5000.0, "the first value is taken as it is");
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let out = f.update(bad, 0.12);
            assert!(out.is_finite() && out == 5000.0, "{out}");
        }
        let after = f.update(5100.0, 0.14);
        assert!(after.is_finite() && after > 5000.0 && after <= 5100.0, "state not poisoned: {after}");
        assert!(f.update(-300.0, 0.16) >= 0.0 && f.update(-300.0, 0.18) >= 0.0, "never below 0");
        // A gap: no glide, the value is taken as it is. Time running backwards too.
        assert_eq!(f.update(900.0, 0.18 + RPM_GAP_SECS + 0.01), 900.0);
        assert_eq!(f.update(6000.0, 0.0), 6000.0);
        // The same timestamp twice is fine.
        let out = f.update(6100.0, 0.0);
        assert!(out.is_finite() && out >= 6000.0 && out <= 6100.0);
        // A car change snaps.
        f.reset();
        assert_eq!(f.update(1234.0, 0.01), 1234.0);
    }

    #[test]
    fn the_gear_holds_across_neutral() {
        let mut g = GearHold::default();
        assert_eq!(g.update(11), 1, "neutral before any gear: 1");
        assert_eq!(g.update(3), 3);
        assert_eq!(g.update(11), 3, "the shift's neutral keeps the gear");
        assert_eq!(g.update(11), 3);
        assert_eq!(g.update(4), 4);
        assert_eq!(g.update(0), 0, "reverse is a gear");
        assert_eq!(g.update(11), 0);
        g.reset();
        assert_eq!(g.update(11), 1);
    }
}
