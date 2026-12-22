//! How the position behaves over time: static, moving, drifting, or
//! jumping. Owner: the motion slice.
//!
//! The receiver measures its position and its velocity in two ways: the
//! position from the code (or carrier) ranges, and the velocity from the
//! Doppler shift. A receiver that moves shows it in both. A position that
//! moves while the velocity says "still" is an error of the position, such
//! as multipath, a bad set of satellites, or spoofing. The store compares
//! the two over the last seconds at each epoch and keeps the answer with
//! the position, so a view can also show when it changed.

use super::FrameCx;
use super::series::SERIES_HISTORY;
use crate::msg::{FixType, Message, NavHpPosLlh, NavPvt};
use crate::ring::Ring;
use crate::time::StreamTime;

/// A drift is slow, so the positions of this time decide it.
const WINDOW_S: f64 = 10.;
/// The velocity of this time decides if the receiver moves. It is short, so
/// that a stop shows soon.
const VELOCITY_WINDOW_S: f64 = 3.;
/// Less time than this after the first fix is too short to decide.
const MIN_WINDOW_S: f64 = 3.;
/// 10 s at 25 Hz, the highest rate of a ZED-F9P.
const WINDOW_EPOCHS: usize = 256;

/// A mean speed below this is noise, also with a good speed accuracy.
const MIN_SPEED_MPS: f64 = 0.05;
/// A position that moves less than this in the window is still. The value is
/// 3 times the accuracy, but in this range: the error of a position without
/// RTK is meters, but it changes slowly, so 1 m in 10 s is not noise.
const STILL_RANGE_M: (f64, f64) = (0.05, 1.);
/// The height is less accurate than the horizontal position.
const VERTICAL_FACTOR: f64 = 2.;
/// One step of this many times the still range is a jump.
const JUMP_FACTOR: f64 = 5.;
/// A state holds until its value falls below this part of its limit, so
/// that a value near the limit does not change the state at each epoch.
const HOLD_FACTOR: f64 = 0.5;

/// A distance or a velocity in the local east, north, up directions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Enu {
    pub east: f64,
    pub north: f64,
    pub up: f64,
}

impl Enu {
    pub fn horizontal(self) -> f64 {
        // Much faster than `hypot`, which guards against sizes that no
        // position has.
        (self.east * self.east + self.north * self.north).sqrt()
    }

    pub fn length(self) -> f64 {
        self.horizontal().hypot(self.up)
    }

    /// The horizontal direction, from 0 to 360°: 0 is north, 90 is east.
    pub fn heading_deg(self) -> f64 {
        self.east.atan2(self.north).to_degrees().rem_euclid(360.)
    }

    pub fn scaled(self, factor: f64) -> Self {
        Self {
            east: self.east * factor,
            north: self.north * factor,
            up: self.up * factor,
        }
    }

    pub fn plus(self, other: Self) -> Self {
        Self {
            east: self.east + other.east,
            north: self.north + other.north,
            up: self.up + other.up,
        }
    }

    pub fn minus(self, other: Self) -> Self {
        self.plus(other.scaled(-1.))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub lat_deg: f64,
    pub lon_deg: f64,
    /// Height above the ellipsoid.
    pub height_m: f64,
}

impl Place {
    /// The way from `self` to `other`, in meters.
    pub fn to(self, other: Self) -> Enu {
        Origin::new(self).to(other)
    }
}

/// A place to measure many ways from. It computes the shape of the earth
/// there once. It uses the curvature of the WGS84 ellipsoid, which is right
/// to 1 mm for 100 m and good enough for a plot at 100 km.
#[derive(Clone, Copy, Debug)]
pub struct Origin {
    place: Place,
    east_m_per_deg: f64,
    north_m_per_deg: f64,
}

impl Origin {
    pub fn new(place: Place) -> Self {
        const A: f64 = 6_378_137.;
        const E2: f64 = 6.694_379_990_14e-3;
        let (sin, cos) = place.lat_deg.to_radians().sin_cos();
        let w2 = 1. - E2 * sin * sin;
        let prime_vertical = A / w2.sqrt();
        let meridian = prime_vertical * (1. - E2) / w2;
        Self {
            place,
            east_m_per_deg: ((prime_vertical + place.height_m) * cos).to_radians(),
            north_m_per_deg: (meridian + place.height_m).to_radians(),
        }
    }

    pub fn to(&self, other: Place) -> Enu {
        Enu {
            east: short_way(other.lon_deg - self.place.lon_deg) * self.east_m_per_deg,
            north: (other.lat_deg - self.place.lat_deg) * self.north_m_per_deg,
            up: other.height_m - self.place.height_m,
        }
    }
}

/// A difference of two longitudes, the short way across 180°.
fn short_way(deg: f64) -> f64 {
    if deg > 180. {
        deg - 360.
    } else if deg < -180. {
        deg + 360.
    } else {
        deg
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionKind {
    /// No position that the receiver trusts.
    #[default]
    NoFix,
    /// A fix, but not yet for long enough to decide.
    Settling,
    Static,
    /// The Doppler velocity says that the receiver moves.
    Moving,
    /// The position moves, and the Doppler velocity says that the receiver
    /// does not.
    Drifting,
    /// The position made one large step that the velocity does not explain.
    Jumped,
}

impl MotionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoFix => "No fix",
            Self::Settling => "Settling",
            Self::Static => "Static",
            Self::Moving => "Moving",
            Self::Drifting => "Drifting",
            Self::Jumped => "Jumped",
        }
    }
}

/// The motion of the last seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub kind: MotionKind,
    /// The mean ground speed. It is more than the horizontal part of
    /// `velocity` when the direction changes.
    pub speed_mps: f64,
    /// The mean of the NAV-PVT velocity, which comes from Doppler.
    pub velocity: Enu,
    /// How fast the position moved in the last 10 s.
    pub position_rate: Enu,
}

/// One epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackPoint {
    pub time: StreamTime,
    /// None for a gap: the receiver lost its fix here.
    pub place: Option<Place>,
    pub h_acc_m: f64,
    /// The ground speed of this epoch, from Doppler.
    pub speed_mps: f64,
    /// The step from the last position, less the way that the velocity
    /// explains. Zero after a gap longer than the window.
    pub step: Enu,
    pub motion: Motion,
}

/// What the rules need of one epoch with a fix.
#[derive(Clone, Copy, Debug)]
struct Epoch {
    time: StreamTime,
    itow_ms: u32,
    place: Place,
    h_acc_m: f64,
    v_acc_m: f64,
    velocity: Enu,
    speed_mps: f64,
    speed_acc_mps: f64,
}

#[derive(Clone, Debug)]
pub struct MotionStore {
    /// One point for each NAV-PVT with a fix, and one for each loss of the
    /// fix. Oldest first.
    pub track: Ring<TrackPoint>,
    window: Ring<Epoch>,
    /// The kind of the epoch before the newest one with a fix.
    before: MotionKind,
    high_precision: Option<NavHpPosLlh>,
}

impl Default for MotionStore {
    fn default() -> Self {
        Self {
            track: Ring::new(SERIES_HISTORY),
            window: Ring::new(WINDOW_EPOCHS),
            before: MotionKind::NoFix,
            high_precision: None,
        }
    }
}

impl MotionStore {
    pub fn apply(&mut self, cx: &FrameCx) {
        match cx.msg {
            Message::NavPvt(pvt) => self.apply_pvt(cx.time, pvt),
            Message::NavHpPosLlh(hp) => self.apply_high_precision(hp),
            _ => {}
        }
    }

    fn apply_pvt(&mut self, time: StreamTime, pvt: &NavPvt) {
        if !has_position(pvt) {
            if self.track.last().is_some_and(|last| last.place.is_some()) {
                self.track.push(TrackPoint {
                    time,
                    place: None,
                    h_acc_m: f64::NAN,
                    speed_mps: f64::NAN,
                    step: Enu::default(),
                    motion: Motion::default(),
                });
            }
            return;
        }
        let mut epoch = Epoch {
            time,
            itow_ms: pvt.itow_ms,
            place: Place {
                lat_deg: pvt.lat_deg,
                lon_deg: pvt.lon_deg,
                height_m: pvt.height_m,
            },
            h_acc_m: pvt.h_acc_m,
            v_acc_m: pvt.v_acc_m,
            velocity: Enu {
                east: pvt.vel_e_mps,
                north: pvt.vel_n_mps,
                up: -pvt.vel_d_mps,
            },
            speed_mps: pvt.ground_speed_mps,
            speed_acc_mps: pvt.speed_acc_mps,
        };
        if let Some(hp) = &self.high_precision {
            epoch.refine(hp);
        }
        // The kind before a short loss of the fix still counts.
        let newest = self.track.iter().rev().find(|point| point.place.is_some());
        self.before = newest.map_or(MotionKind::NoFix, |point| point.motion.kind);
        self.window.push(epoch);
        self.track.push(self.newest_point(&epoch));
    }

    /// The receiver can send NAV-HPPOSLLH before or after the NAV-PVT of the
    /// same epoch. After it, the newest point gets the better position.
    fn apply_high_precision(&mut self, hp: &NavHpPosLlh) {
        self.high_precision = Some(hp.clone());
        let is_newest = self.track.last().is_some_and(|p| p.place.is_some());
        let Some(mut epoch) = self.window.last().copied().filter(|_| is_newest) else {
            return;
        };
        if !epoch.refine(hp) {
            return;
        }
        if let Some(last) = self.window.last_mut() {
            *last = epoch;
        }
        let point = self.newest_point(&epoch);
        if let Some(last) = self.track.last_mut() {
            *last = point;
        }
    }

    /// The track point of `epoch`, which is the last one of the window.
    fn newest_point(&self, epoch: &Epoch) -> TrackPoint {
        let (motion, step) = self.motion_of(epoch);
        TrackPoint {
            time: epoch.time,
            place: Some(epoch.place),
            h_acc_m: epoch.h_acc_m,
            speed_mps: epoch.speed_mps,
            step,
            motion,
        }
    }

    /// The motion at `epoch`, and its step from the epoch before.
    fn motion_of(&self, epoch: &Epoch) -> (Motion, Enu) {
        // From the newest epoch back to the start of the window.
        let window = |seconds: f64| {
            let in_window =
                move |e: &&Epoch| (0. ..=seconds).contains(&epoch.time.seconds_since(e.time));
            self.window.iter().rev().take_while(in_window)
        };
        let (mut seconds, mut newest_step) = (0., None);
        let (mut oldest, mut unexplained) = (epoch, Enu::default());
        let (mut step_m, mut step_up_m) = (0_f64, 0_f64);
        for (after, before) in window(WINDOW_S).zip(window(WINDOW_S).skip(1)) {
            let dt = seconds_between(before, after);
            seconds += dt;
            let by_velocity = before.velocity.plus(after.velocity).scaled(dt / 2.);
            let step = before.place.to(after.place).minus(by_velocity);
            newest_step.get_or_insert(step);
            unexplained = unexplained.plus(step);
            oldest = before;
            step_m = step_m.max(step.horizontal());
            step_up_m = step_up_m.max(step.up.abs());
        }
        let newest_step = newest_step.unwrap_or_default();

        let (mut count, mut velocity, mut speed, mut speed_acc) = (0., Enu::default(), 0., 0.);
        for e in window(VELOCITY_WINDOW_S) {
            count += 1.;
            velocity = velocity.plus(e.velocity);
            speed += e.speed_mps;
            speed_acc += e.speed_acc_mps;
        }
        let mut motion = Motion {
            kind: MotionKind::Settling,
            speed_mps: speed / count,
            velocity: velocity.scaled(1. / count),
            position_rate: Enu::default(),
        };
        if seconds < MIN_WINDOW_S {
            return (motion, newest_step);
        }
        let moved = oldest.place.to(epoch.place);
        motion.position_rate = moved.scaled(1. / seconds);

        let hold = |kind| if self.before == kind { HOLD_FACTOR } else { 1. };
        let still = |acc_m: f64| (3. * acc_m).clamp(STILL_RANGE_M.0, STILL_RANGE_M.1);
        let still_m = still(epoch.h_acc_m);
        let still_up_m = VERTICAL_FACTOR * still(epoch.v_acc_m);
        let still_mps = hold(MotionKind::Moving) * MIN_SPEED_MPS.max(speed_acc / count);
        // Right after a stop, the window still holds the way of the receiver,
        // but the velocity explains it. A velocity that is a little wrong
        // adds up to a way, but the position did not move.
        let drift = hold(MotionKind::Drifting);
        let drifts = moved.horizontal().min(unexplained.horizontal()) > drift * still_m
            || moved.up.abs().min(unexplained.up.abs()) > drift * still_up_m;
        motion.kind = if step_m > JUMP_FACTOR * still_m || step_up_m > JUMP_FACTOR * still_up_m {
            MotionKind::Jumped
        } else if motion.velocity.length() > still_mps || motion.speed_mps > 2. * still_mps {
            // The mean speed finds a receiver that goes round in a circle,
            // where the mean velocity is zero. It is never below the noise.
            MotionKind::Moving
        } else if drifts {
            MotionKind::Drifting
        } else {
            MotionKind::Static
        };
        (motion, newest_step)
    }

    /// The index of the first point at or after `time`.
    pub fn first_at_or_after(&self, time: StreamTime) -> usize {
        self.track.partition_point(|point| point.time < time)
    }

    /// The mean position from `from` to now.
    pub fn mean_place(&self, from: StreamTime) -> Option<Place> {
        let mut places = self.places(from).map(|(_, place)| place);
        // The sum of small offsets keeps all digits, also across 180°.
        let first = places.next()?;
        let (mut count, mut sum) = (1., Place::default());
        for place in places {
            count += 1.;
            sum.lat_deg += place.lat_deg - first.lat_deg;
            sum.lon_deg += short_way(place.lon_deg - first.lon_deg);
            sum.height_m += place.height_m - first.height_m;
        }
        Some(Place {
            lat_deg: first.lat_deg + sum.lat_deg / count,
            lon_deg: first.lon_deg + sum.lon_deg / count,
            height_m: first.height_m + sum.height_m / count,
        })
    }

    /// The numbers of the time from `from` to now, seen from `reference`.
    /// None when that time has no fix.
    pub fn wander(&self, from: StreamTime, reference: Place) -> Option<Wander> {
        let origin = Origin::new(reference);
        let mut distances = Vec::new();
        let (mut first, mut last) = (None, reference);
        let mut largest_step: Option<(StreamTime, Enu)> = None;
        for (point, place) in self.places(from) {
            distances.push(origin.to(place).horizontal());
            last = place;
            // The step of the first point starts before this time.
            if first.is_none() {
                first = Some(place);
            } else {
                let larger = |(_, step): (_, Enu)| point.step.horizontal() > step.horizontal();
                if largest_step.is_none_or(larger) {
                    largest_step = Some((point.time, point.step));
                }
            }
        }
        let first = first?;
        // The smallest distance that holds at least this part of the points.
        let mut within = |part: f64| {
            let rank = (distances.len() as f64 * part).ceil() as usize - 1;
            *distances.select_nth_unstable_by(rank, f64::total_cmp).1
        };
        Some(Wander {
            newest: origin.to(last),
            within_50_m: within(0.5),
            within_95_m: within(0.95),
            net: first.to(last),
            largest_step,
        })
    }

    /// The largest step of the window that decides the newest kind.
    pub fn newest_jump(&self) -> Option<Enu> {
        let newest = self.track.last()?.time;
        // The step of the oldest epoch of the window starts before it.
        let after = StreamTime(newest.millis() - (WINDOW_S * 1000.) as i64 + 1);
        let steps = self.places(after).map(|(point, _)| point.step);
        steps.max_by(|a, b| a.length().total_cmp(&b.length()))
    }

    fn places(&self, from: StreamTime) -> impl Iterator<Item = (&TrackPoint, Place)> {
        let first = self.first_at_or_after(from);
        (first..self.track.len())
            .filter_map(|ix| self.track.get(ix))
            .filter_map(|point| Some((point, point.place?)))
    }

    /// When the newest kind started.
    pub fn since(&self) -> Option<StreamTime> {
        let kind = self.track.last()?.motion.kind;
        let same = self
            .track
            .iter()
            .rev()
            .take_while(|p| p.motion.kind == kind);
        same.last().map(|point| point.time)
    }
}

/// How far the position went in a time, seen from a reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wander {
    /// From the reference to the newest position.
    pub newest: Enu,
    /// Half of the positions are within this horizontal distance of the
    /// reference.
    pub within_50_m: f64,
    pub within_95_m: f64,
    /// From the first to the newest position.
    pub net: Enu,
    /// The largest horizontal step that the velocity does not explain.
    pub largest_step: Option<(StreamTime, Enu)>,
}

impl Epoch {
    /// Takes the position of `hp` when it is from this epoch.
    fn refine(&mut self, hp: &NavHpPosLlh) -> bool {
        if hp.invalid_llh || hp.itow_ms != self.itow_ms {
            return false;
        }
        self.place = Place {
            lat_deg: hp.lat_deg,
            lon_deg: hp.lon_deg,
            height_m: hp.height_m,
        };
        self.h_acc_m = hp.h_acc_m;
        self.v_acc_m = hp.v_acc_m;
        true
    }
}

/// The receiver's clock gives the time between two epochs without the
/// delays of the link: at 30 m/s, a USB delay of 0.2 s is 6 m. The stream
/// clock takes over when the two do not agree, such as when an attack moves
/// the receiver's time.
fn seconds_between(before: &Epoch, after: &Epoch) -> f64 {
    let stream = after.time.seconds_since(before.time);
    let receiver = (f64::from(after.itow_ms) - f64::from(before.itow_ms)) / 1000.;
    if receiver > 0. && (receiver - stream).abs() < 1. {
        receiver
    } else {
        stream
    }
}

fn has_position(pvt: &NavPvt) -> bool {
    pvt.gnss_fix_ok
        && !pvt.invalid_llh
        && !matches!(pvt.fix_type, FixType::NoFix | FixType::TimeOnly)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, FrameReader, Protocol};
    use crate::msg;

    const START: Place = Place {
        lat_deg: 21.,
        lon_deg: 105.,
        height_m: 10.,
    };

    /// NAV-PVT messages of a receiver, one each `step_ms`.
    struct Sim {
        store: MotionStore,
        ms: i64,
        step_ms: i64,
        at: Enu,
    }

    impl Sim {
        fn new(step_ms: i64) -> Self {
            Self {
                store: MotionStore::default(),
                ms: 0,
                step_ms,
                at: Enu::default(),
            }
        }

        fn send(&mut self, time: i64, msg: Message) {
            let frame = Frame {
                protocol: Protocol::Nmea,
                offset: 0,
                bytes: Vec::new().into(),
            };
            self.store.apply(&FrameCx {
                time: StreamTime(time),
                frame: &frame,
                msg: &msg,
            });
        }

        fn pvt(&self, velocity: Enu) -> NavPvt {
            // 1e-7 deg of latitude at 21° is 11.07 mm.
            NavPvt {
                itow_ms: self.ms as u32,
                gnss_fix_ok: true,
                fix_type: FixType::Fix3D,
                lat_deg: START.lat_deg + self.at.north / 110_717.,
                lon_deg: START.lon_deg + self.at.east / 103_970.,
                height_m: START.height_m + self.at.up,
                h_acc_m: 2.5,
                v_acc_m: 3.5,
                vel_n_mps: velocity.north,
                vel_e_mps: velocity.east,
                vel_d_mps: -velocity.up,
                ground_speed_mps: velocity.horizontal(),
                speed_acc_mps: 0.2,
                ..NavPvt::default()
            }
        }

        /// `position` is how the position moves, and `velocity` is what the
        /// receiver reports, both in m/s.
        fn run(&mut self, seconds: i64, position: Enu, velocity: Enu) -> MotionKind {
            for _ in 0..seconds * 1000 / self.step_ms {
                self.ms += self.step_ms;
                self.at = self.at.plus(position.scaled(self.step_ms as f64 / 1000.));
                self.send(self.ms, Message::NavPvt(self.pvt(velocity)));
            }
            self.kind()
        }

        fn kind(&self) -> MotionKind {
            self.store.track.last().unwrap().motion.kind
        }
    }

    fn enu(east: f64, north: f64, up: f64) -> Enu {
        Enu { east, north, up }
    }

    const STILL: Enu = Enu {
        east: 0.,
        north: 0.,
        up: 0.,
    };

    fn near(a: f64, b: f64, by: f64) -> bool {
        (a - b).abs() < by
    }

    #[test]
    fn measures_the_way_between_two_places() {
        // From GeographicLib: 0.001° north and east of 21° N.
        let way = START.to(Place {
            lat_deg: 21.001,
            lon_deg: 105.001,
            height_m: 7.,
        });
        assert!(near(way.north, 110.717, 0.001), "{way:?}");
        assert!(near(way.east, 103.970, 0.001), "{way:?}");
        assert_eq!(way.up, -3.);
        assert!(near(enu(-1., -1., 0.).heading_deg(), 225., 1e-9));

        let west = Place {
            lat_deg: 0.,
            lon_deg: 179.999,
            height_m: 0.,
        };
        let east = Place {
            lon_deg: -179.999,
            ..west
        };
        assert!(near(west.to(east).east, 222.639, 0.001));
        assert!(near(east.to(west).east, -222.639, 0.001));
    }

    #[test]
    fn velocity_decides_between_moving_and_drifting() {
        for step_ms in [1000, 100] {
            let mut sim = Sim::new(step_ms);
            assert_eq!(sim.run(3, STILL, STILL), MotionKind::Settling);
            assert_eq!(sim.run(12, STILL, STILL), MotionKind::Static);

            // Both agree on 1 m/s to the west.
            let west = enu(-1., 0., 0.);
            assert_eq!(sim.run(12, west, west), MotionKind::Moving);
            let motion = sim.store.track.last().unwrap().motion;
            assert!(near(motion.velocity.heading_deg(), 270., 0.01));
            assert!(near(motion.position_rate.horizontal(), 1., 0.01));
            // A stop shows after 3 s, and does not look like a drift.
            assert_eq!(sim.run(2, STILL, STILL), MotionKind::Moving);
            for _ in 0..12 {
                assert_eq!(sim.run(2, STILL, STILL), MotionKind::Static);
            }

            // The same way with a velocity of zero is an error.
            assert_eq!(sim.run(12, west, STILL), MotionKind::Drifting);
            assert_eq!(sim.run(12, STILL, STILL), MotionKind::Static);

            // Straight up counts too.
            let up = enu(0., 0., 1.);
            assert_eq!(sim.run(12, up, up), MotionKind::Moving);
        }
    }

    #[test]
    fn a_circle_is_moving_although_the_mean_velocity_is_zero() {
        let mut sim = Sim::new(1000);
        for n in 0..30 {
            let (sin, cos) = (f64::from(n) * 90_f64.to_radians()).sin_cos();
            let velocity = enu(cos, sin, 0.);
            sim.run(1, velocity, velocity);
        }
        let motion = sim.store.track.last().unwrap().motion;
        assert_eq!(motion.kind, MotionKind::Moving);
        assert!(motion.velocity.horizontal() < 0.01);
        assert!(near(motion.speed_mps, 1., 0.01));
    }

    #[test]
    fn a_late_message_of_a_fast_receiver_is_not_a_jump() {
        let north = enu(0., 30., 0.);
        let mut sim = Sim::new(1000);
        sim.run(12, north, north);
        // The next epoch arrives 0.4 s late: 12 m at 30 m/s.
        sim.ms += 1000;
        sim.at = sim.at.plus(north);
        let pvt = sim.pvt(north);
        sim.send(sim.ms + 400, Message::NavPvt(pvt));
        assert_eq!(sim.kind(), MotionKind::Moving);
    }

    #[test]
    fn a_jump_shows_for_the_window_and_keeps_its_size() {
        let mut sim = Sim::new(1000);
        sim.run(12, STILL, STILL);
        sim.at = enu(0., -40., 0.);
        assert_eq!(sim.run(10, STILL, STILL), MotionKind::Jumped);
        assert!(near(sim.store.newest_jump().unwrap().north, -40., 0.01));
        assert_eq!(sim.run(1, STILL, STILL), MotionKind::Static);

        let store = &sim.store;
        let wander = store.wander(StreamTime(0), START).unwrap();
        let (time, step) = wander.largest_step.unwrap();
        assert_eq!(time, StreamTime(13_000));
        assert!(near(step.horizontal(), 40., 0.01));
        assert!(near(step.heading_deg(), 180., 0.01));
        assert!(near(wander.net.north, -40., 0.01));
        // 12 points at the start and 11 at 40 m.
        assert!(near(wander.within_50_m, 0., 0.01));
        assert!(near(wander.within_95_m, 40., 0.01));
        assert_eq!(store.since(), Some(StreamTime(23_000)));
        let mean = START.to(store.mean_place(StreamTime(0)).unwrap());
        assert!(near(mean.north, -40. * 11. / 23., 0.01));

        // A smaller jump up, with the first one still in the history.
        sim.at.up += 30.;
        assert_eq!(sim.run(1, STILL, STILL), MotionKind::Jumped);
        assert!(near(sim.store.newest_jump().unwrap().up, 30., 0.01));
    }

    #[test]
    fn a_loss_of_the_fix_is_one_gap() {
        let mut sim = Sim::new(1000);
        assert!(sim.store.mean_place(StreamTime(0)).is_none());
        sim.run(12, STILL, STILL);
        for _ in 0..3 {
            sim.ms += 1000;
            let pvt = NavPvt {
                gnss_fix_ok: false,
                ..sim.pvt(STILL)
            };
            sim.send(sim.ms, Message::NavPvt(pvt));
        }
        assert_eq!(sim.store.track.len(), 13);
        assert_eq!(sim.kind(), MotionKind::NoFix);
        // The window still holds enough of the time before a short loss.
        assert_eq!(sim.run(1, STILL, STILL), MotionKind::Static);
        sim.ms += 20_000;
        assert_eq!(sim.run(1, STILL, STILL), MotionKind::Settling);
    }

    #[test]
    fn takes_the_high_precision_position_before_and_after_nav_pvt() {
        let hp = |itow_ms: u32, lat_deg: f64| {
            Message::NavHpPosLlh(NavHpPosLlh {
                itow_ms,
                lat_deg,
                lon_deg: START.lon_deg,
                h_acc_m: 0.014,
                ..NavHpPosLlh::default()
            })
        };
        let mut sim = Sim::new(1000);
        let newest = |sim: &Sim| {
            let point = *sim.store.track.last().unwrap();
            (sim.store.track.len(), point.place.unwrap().lat_deg)
        };
        sim.run(1, STILL, STILL);
        sim.send(1000, hp(1000, 21.000_000_004));
        assert_eq!(newest(&sim), (1, 21.000_000_004));

        sim.send(2000, hp(2000, 21.000_000_005));
        assert_eq!(newest(&sim), (1, 21.000_000_004));
        sim.run(1, STILL, STILL);
        assert_eq!(newest(&sim), (2, 21.000_000_005));

        // An old one does not replace the NAV-PVT position.
        sim.run(1, STILL, STILL);
        assert_eq!(newest(&sim), (3, START.lat_deg));
    }

    // Expected values come from a separate Python version of the rules and
    // the decoder.
    #[test]
    fn tells_drift_from_motion_in_run1() {
        let replay = |bytes: &[u8]| {
            let mut store = MotionStore::default();
            let mut epoch = -1;
            FrameReader::default().push(bytes, |frame| {
                let msg = msg::decode(&frame);
                epoch += i64::from(matches!(msg, Message::NavPvt(_)));
                store.apply(&FrameCx {
                    time: StreamTime(epoch * 1000),
                    frame: &frame,
                    msg: &msg,
                });
            });
            store
        };
        let kind_at = |store: &MotionStore, second: i64| {
            let ix = store.first_at_or_after(StreamTime(second * 1000));
            store.track.get(ix).unwrap().motion.kind
        };

        // rx1 has a velocity of 2 to 4 m/s to the south.
        let rx1 = replay(include_bytes!(
            "../../../../testdata/run1/rx1_usbmodem11301.ubx"
        ));
        assert_eq!(kind_at(&rx1, 80), MotionKind::Static);
        assert_eq!(kind_at(&rx1, 150), MotionKind::Moving);
        assert_eq!(kind_at(&rx1, 300), MotionKind::Moving);

        // rx2 jumps 84 m, comes back in 2 minutes, and its velocity stays
        // at 0.01 m/s all the time.
        let rx2 = replay(include_bytes!(
            "../../../../testdata/run1/rx2_usbmodem21301.ubx"
        ));
        assert_eq!(kind_at(&rx2, 80), MotionKind::Static);
        assert_eq!(kind_at(&rx2, 126), MotionKind::Jumped);
        assert_eq!(kind_at(&rx2, 145), MotionKind::Drifting);
        assert_eq!(kind_at(&rx2, 300), MotionKind::Static);
        let reference = rx2.mean_place(StreamTime(0)).unwrap();
        let wander = rx2.wander(StreamTime(0), reference).unwrap();
        let (_, step) = wander.largest_step.unwrap();
        assert!(near(step.horizontal(), 83.7, 0.5), "{step:?}");
    }
}
