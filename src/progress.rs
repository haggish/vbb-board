//! Where a vehicle is along its trip (its next stop), estimated from the stop times alone.
//! No GPUI and no I/O, so it can be recomputed on every render tick.

use chrono::{DateTime, FixedOffset, Utc};

use crate::api::Stopover;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Progress {
    /// the trip hasn't left its first stop yet
    NotStarted { first: String },
    /// standing at a stop (between its arrival and departure)
    AtStop { stop: String },
    /// driving towards `next`
    Approaching { next: String },
    /// past the last stop
    Finished,
}

fn name(s: &Stopover) -> String {
    let n = s.stop.as_ref().map(|s| s.name.as_str()).unwrap_or("?");
    n.strip_suffix(" (Berlin)").unwrap_or(n).to_string()
}

fn arr(s: &Stopover) -> Option<DateTime<FixedOffset>> {
    s.arrival.or(s.planned_arrival).or(s.departure).or(s.planned_departure)
}

fn dep(s: &Stopover) -> Option<DateTime<FixedOffset>> {
    s.departure.or(s.planned_departure).or(s.arrival).or(s.planned_arrival)
}

/// Where the vehicle is, plus how many stops it still has to reach `target`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Estimate {
    pub(crate) progress: Progress,
    /// 0 = at the target stop, 1 = the target is the next stop; None if unknown or already passed
    pub(crate) stops_left: Option<usize>,
}

/// Placed by comparing now with the live departure/arrival times of consecutive stops.
/// `target` is the platform id of the board's stop (a departure's `stop.id`).
pub(crate) fn estimate(stopovers: &[Stopover], target: Option<&str>, now: DateTime<Utc>) -> Option<Estimate> {
    // stops without any time (e.g. cancelled) can't be placed
    let stops: Vec<&Stopover> = stopovers.iter().filter(|s| dep(s).is_some()).collect();
    let (progress, reached) = locate(&stops, now)?;
    let target_idx = target.and_then(|t| {
        stops
            .iter()
            .position(|s| s.stop.as_ref().and_then(|s| s.id.as_deref()) == Some(t))
    });
    let stops_left = target_idx.and_then(|t| t.checked_sub(reached));
    Some(Estimate { progress, stops_left })
}

/// The progress and the index of the last stop the vehicle has reached (or left).
fn locate(stops: &[&Stopover], now: DateTime<Utc>) -> Option<(Progress, usize)> {
    let first = stops.first()?;
    if now < dep(first)? {
        return Some((Progress::NotStarted { first: name(first) }, 0));
    }
    for (i, pair) in stops.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let (leave, reach) = (dep(a)?, arr(b)?);
        if now < leave {
            return Some((Progress::AtStop { stop: name(a) }, i));
        }
        if now < reach {
            return Some((Progress::Approaching { next: name(b) }, i));
        }
    }
    let last_idx = stops.len() - 1;
    if now < dep(stops[last_idx])? {
        return Some((Progress::AtStop { stop: name(stops[last_idx]) }, last_idx));
    }
    Some((Progress::Finished, last_idx))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SegmentState {
    Past,
    /// the vehicle is driving this segment (or waiting at its start)
    Current,
    Ahead,
}

/// The stretch between two consecutive stops of a trip.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Segment {
    pub(crate) from: String,
    pub(crate) to: String,
    /// arrival at `from` to arrival at `to`, so dwell time is included and segments add up
    pub(crate) minutes: f32,
    pub(crate) state: SegmentState,
}

/// The trip's segments from its first stop up to `target`, oldest first.
/// None if `target` isn't on the trip or the vehicle has already left it.
pub(crate) fn route(stopovers: &[Stopover], target: &str, now: DateTime<Utc>) -> Option<Vec<Segment>> {
    let stops: Vec<&Stopover> = stopovers.iter().filter(|s| dep(s).is_some()).collect();
    let target_idx = stops
        .iter()
        .position(|s| s.stop.as_ref().and_then(|s| s.id.as_deref()) == Some(target))?;
    let (progress, reached) = locate(&stops, now)?;
    // index of the segment the vehicle is on; segment k runs from stops[k] to stops[k + 1]
    let current = match progress {
        Progress::NotStarted { .. } => None,
        Progress::Approaching { .. } if reached < target_idx => Some(reached),
        Progress::AtStop { .. } if reached < target_idx => Some(reached),
        // standing at the target itself: still show it on the last segment
        Progress::AtStop { .. } | Progress::Finished if reached == target_idx => Some(target_idx.checked_sub(1)?),
        _ => return None,
    };
    let segments = stops[..=target_idx]
        .windows(2)
        .enumerate()
        .map(|(k, pair)| {
            let (a, b) = (pair[0], pair[1]);
            let minutes = match (arr(a), arr(b)) {
                (Some(ta), Some(tb)) => (tb - ta).num_seconds().max(0) as f32 / 60.0,
                _ => 0.0,
            };
            let state = match current {
                Some(c) if k < c => SegmentState::Past,
                Some(c) if k == c => SegmentState::Current,
                _ => SegmentState::Ahead,
            };
            Segment { from: name(a), to: name(b), minutes, state }
        })
        .collect();
    Some(segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::StopName;

    fn stop(n: &str, arr: Option<&str>, dep: Option<&str>) -> Stopover {
        let t = |s: &str| DateTime::parse_from_rfc3339(&format!("2026-12-11T{s}:00+01:00")).unwrap();
        Stopover {
            stop: Some(StopName { id: Some(n.into()), name: format!("{n} (Berlin)") }),
            arrival: arr.map(t),
            planned_arrival: None,
            departure: dep.map(t),
            planned_departure: None,
        }
    }

    fn at(hm_s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(&format!("2026-12-11T{hm_s}+01:00")).unwrap().with_timezone(&Utc)
    }

    fn trip() -> Vec<Stopover> {
        vec![
            stop("Morusstr.", None, Some("14:13")),
            stop("Herrfurthstr.", Some("14:14"), Some("14:14")),
            stop("U Boddinstr.", Some("14:15"), Some("14:16")),
            stop("Fontanestr.", Some("14:17"), None),
        ]
    }

    fn progress(now: &str) -> Option<Progress> {
        estimate(&trip(), None, at(now)).map(|e| e.progress)
    }

    fn left(target: &str, now: &str) -> Option<usize> {
        estimate(&trip(), Some(target), at(now)).and_then(|e| e.stops_left)
    }

    #[test]
    fn next_stop_while_driving() {
        assert_eq!(progress("14:14:24"), Some(Progress::Approaching { next: "U Boddinstr.".into() }));
    }

    #[test]
    fn dwelling_before_start_and_after_end() {
        assert_eq!(progress("14:15:30"), Some(Progress::AtStop { stop: "U Boddinstr.".into() }));
        assert_eq!(progress("14:12:00"), Some(Progress::NotStarted { first: "Morusstr.".into() }));
        assert_eq!(progress("14:20:00"), Some(Progress::Finished));
    }

    #[test]
    fn counts_stops_left_to_target() {
        assert_eq!(left("Fontanestr.", "14:12:00"), Some(3)); // not started
        assert_eq!(left("Fontanestr.", "14:14:24"), Some(2)); // Herrfurthstr. → U Boddinstr.
        assert_eq!(left("U Boddinstr.", "14:14:24"), Some(1)); // next stop
        assert_eq!(left("U Boddinstr.", "14:15:30"), Some(0)); // standing there
        assert_eq!(left("Herrfurthstr.", "14:15:30"), None); // already passed
        assert_eq!(left("Nowhere", "14:14:24"), None);
    }

    #[test]
    fn route_ends_at_target_and_marks_current() {
        use SegmentState::*;
        let r = route(&trip(), "U Boddinstr.", at("14:14:24")).unwrap();
        let summary: Vec<_> = r.iter().map(|s| (s.to.as_str(), s.minutes, s.state)).collect();
        assert_eq!(summary, vec![("Herrfurthstr.", 1.0, Past), ("U Boddinstr.", 1.0, Current)]);

        let r = route(&trip(), "Fontanestr.", at("14:12:00")).unwrap();
        assert!(r.iter().all(|s| s.state == Ahead)); // not started
        assert_eq!(r.last().unwrap().minutes, 2.0); // 14:15 → 14:17, dwell included

        // standing at the target: the last segment stays current
        let r = route(&trip(), "U Boddinstr.", at("14:15:30")).unwrap();
        assert_eq!(r.last().unwrap().state, Current);

        assert_eq!(route(&trip(), "Herrfurthstr.", at("14:15:30")), None); // passed
    }
}
