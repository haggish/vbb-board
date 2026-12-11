//! VBB GTFS-Realtime feed: fetch, decode, reduce to delay per station. No GPUI in here.
//!
//! The feed (https://production.gtfsrt.vbb.de/data, CC-BY 4.0) is ~10 MB of protobuf,
//! ~2.3 MB gzipped, refreshed about every 30 s. It holds only TripUpdates: no vehicle
//! positions and no alerts. About half the trips carry predicted times but no `delay`
//! (timetable only, like transport.rest's `delay: null`); those count as "no realtime".
//!
//! The messages below are the subset of gtfs-realtime.proto we read. prost skips the
//! fields we don't declare, so no protoc or generated bindings are needed.

use std::collections::HashMap;

use prost::Message;

use crate::api::agent;

pub(crate) const FEED_URL: &str = "https://production.gtfsrt.vbb.de/data";
/// the decompressed feed is ~10 MB, ureq's default body limit
const MAX_FEED_BYTES: u64 = 64 * 1024 * 1024;
/// delays outside this window are feed glitches, not trains (live range is roughly −4 min..+2 h)
const PLAUSIBLE_DELAY_SECS: std::ops::RangeInclusive<i32> = -600..=3 * 3600;

const TRIP_CANCELED: i32 = 3;
const STOP_SKIPPED: i32 = 1;
const STOP_NO_DATA: i32 = 2;

#[derive(Clone, PartialEq, Message)]
pub(crate) struct FeedMessage {
    #[prost(message, optional, tag = "1")]
    pub(crate) header: Option<FeedHeader>,
    #[prost(message, repeated, tag = "2")]
    pub(crate) entity: Vec<FeedEntity>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct FeedHeader {
    /// POSIX seconds of the snapshot
    #[prost(uint64, optional, tag = "3")]
    pub(crate) timestamp: Option<u64>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct FeedEntity {
    #[prost(message, optional, tag = "3")]
    pub(crate) trip_update: Option<TripUpdate>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct TripUpdate {
    #[prost(message, optional, tag = "1")]
    pub(crate) trip: Option<TripDescriptor>,
    #[prost(message, repeated, tag = "2")]
    pub(crate) stop_time_update: Vec<StopTimeUpdate>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct TripDescriptor {
    #[prost(string, optional, tag = "1")]
    pub(crate) trip_id: Option<String>,
    /// SCHEDULED = 0, CANCELED = 3, …
    #[prost(int32, optional, tag = "4")]
    pub(crate) schedule_relationship: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct StopTimeUpdate {
    #[prost(message, optional, tag = "2")]
    pub(crate) arrival: Option<StopTimeEvent>,
    #[prost(message, optional, tag = "3")]
    pub(crate) departure: Option<StopTimeEvent>,
    /// platform-level, e.g. `de:12053:900360097::2`
    #[prost(string, optional, tag = "4")]
    pub(crate) stop_id: Option<String>,
    /// SCHEDULED = 0, SKIPPED = 1, NO_DATA = 2
    #[prost(int32, optional, tag = "5")]
    pub(crate) schedule_relationship: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct StopTimeEvent {
    /// seconds; absent when the trip has no realtime data
    #[prost(int32, optional, tag = "1")]
    pub(crate) delay: Option<i32>,
    /// POSIX seconds, predicted
    #[prost(int64, optional, tag = "2")]
    pub(crate) time: Option<i64>,
}

pub(crate) enum Fetched {
    /// the server's ETag matched; keep the last result
    NotModified,
    Feed { etag: Option<String>, feed: FeedMessage },
}

/// Fetches the feed, or `NotModified` when `etag` is still current. Blocking; run it off the UI thread.
pub(crate) fn fetch_feed(etag: Option<&str>) -> anyhow::Result<Fetched> {
    let mut req = agent().get(FEED_URL);
    if let Some(etag) = etag {
        req = req.header("If-None-Match", etag);
    }
    let mut resp = req.call()?;
    if resp.status() == 304 {
        return Ok(Fetched::NotModified);
    }
    let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
    let bytes = resp.body_mut().with_config().limit(MAX_FEED_BYTES).read_to_vec()?;
    Ok(Fetched::Feed { etag, feed: FeedMessage::decode(bytes.as_slice())? })
}

/// Delay at one station: every trip whose next stop is there counts once.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct StationDelay {
    pub(crate) trips: u32,
    pub(crate) sum_secs: i64,
    pub(crate) max_secs: i32,
}

impl StationDelay {
    pub(crate) fn mean_secs(&self) -> f64 {
        self.sum_secs as f64 / self.trips.max(1) as f64
    }
}

#[derive(Debug, Default)]
pub(crate) struct NetworkDelays {
    /// the feed's snapshot time, POSIX seconds
    pub(crate) feed_time: i64,
    /// keyed by station id as transport.rest uses it, e.g. `900100003`
    pub(crate) stations: HashMap<String, StationDelay>,
    pub(crate) trips_total: u32,
    pub(crate) trips_realtime: u32,
    pub(crate) trips_cancelled: u32,
}

impl NetworkDelays {
    /// Reduces the feed to one delay per trip, taken at its next stop after `now`, grouped by station.
    pub(crate) fn from_feed(feed: &FeedMessage, now: i64) -> Self {
        let mut out = NetworkDelays { feed_time: now, ..Default::default() };
        for tu in feed.entity.iter().filter_map(|e| e.trip_update.as_ref()) {
            out.trips_total += 1;
            if tu.trip.as_ref().and_then(|t| t.schedule_relationship) == Some(TRIP_CANCELED) {
                out.trips_cancelled += 1;
                continue;
            }
            let Some((stop_id, delay)) = next_stop_delay(tu, now) else { continue };
            if !PLAUSIBLE_DELAY_SECS.contains(&delay) {
                continue;
            }
            out.trips_realtime += 1;
            let s = out.stations.entry(station_id(stop_id).to_string()).or_default();
            s.max_secs = if s.trips == 0 { delay } else { s.max_secs.max(delay) };
            s.trips += 1;
            s.sum_secs += i64::from(delay);
        }
        out
    }

    /// Uses the feed's own timestamp as "now", so a snapshot is judged at the moment it was taken.
    pub(crate) fn from_feed_now(feed: &FeedMessage) -> Self {
        let now = feed.header.as_ref().and_then(|h| h.timestamp).map(|t| t as i64);
        Self::from_feed(feed, now.unwrap_or_else(|| chrono::Utc::now().timestamp()))
    }
}

/// The first served stop at or after `now`, with its delay. None when the trip has ended or has no realtime data.
fn next_stop_delay(tu: &TripUpdate, now: i64) -> Option<(&str, i32)> {
    let next = tu.stop_time_update.iter().find(|u| {
        !matches!(u.schedule_relationship, Some(STOP_SKIPPED | STOP_NO_DATA))
            && u.departure.as_ref().or(u.arrival.as_ref()).and_then(|e| e.time).is_some_and(|t| t >= now)
    })?;
    let delay = next.departure.as_ref().and_then(|e| e.delay).or(next.arrival.as_ref().and_then(|e| e.delay))?;
    Some((next.stop_id.as_deref()?, delay))
}

/// `de:12053:900360097::2` → `900360097`, the id transport.rest uses; other shapes are kept as they are.
pub(crate) fn station_id(stop_id: &str) -> &str {
    match stop_id.split(':').nth(2) {
        Some(id) if stop_id.starts_with("de:") && !id.is_empty() => id,
        _ => stop_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 11 real trips cut unchanged from the live feed (CC-BY 4.0, VBB) on 2026-12-11.
    const SAMPLE: &[u8] = include_bytes!("fixtures/vbb-gtfsrt-sample.pb");

    fn event(delay: Option<i32>, time: i64) -> Option<StopTimeEvent> {
        Some(StopTimeEvent { delay, time: Some(time) })
    }

    fn stop(id: &str, delay: Option<i32>, time: i64) -> StopTimeUpdate {
        StopTimeUpdate {
            arrival: event(delay, time),
            departure: event(delay, time),
            stop_id: Some(id.into()),
            schedule_relationship: None,
        }
    }

    fn trip(relationship: Option<i32>, stops: Vec<StopTimeUpdate>) -> FeedEntity {
        FeedEntity {
            trip_update: Some(TripUpdate {
                trip: Some(TripDescriptor { trip_id: Some("t".into()), schedule_relationship: relationship }),
                stop_time_update: stops,
            }),
        }
    }

    #[test]
    fn decodes_real_feed_sample() {
        let feed = FeedMessage::decode(SAMPLE).unwrap();
        let n = NetworkDelays::from_feed_now(&feed);
        assert_eq!(n.feed_time, 1_796_999_993);
        assert_eq!((n.trips_total, n.trips_realtime, n.trips_cancelled), (11, 7, 1));
        assert_eq!(n.stations.len(), 7);
        assert_eq!(n.stations["900311036"].max_secs, 1680);
        assert_eq!(n.stations["900445155"].mean_secs(), 252.0);
        assert_eq!(n.stations["900230209"].mean_secs(), 0.0);
    }

    #[test]
    fn takes_delay_at_next_stop_and_groups_platforms() {
        let feed = FeedMessage {
            header: None,
            entity: vec![
                // passed A at +600, next is platform 1 of B at +120
                trip(None, vec![stop("de:11000:900000001::1", Some(600), 90), stop("de:11000:900000002::1", Some(120), 110)]),
                // platform 2 of the same station B at +240
                trip(None, vec![stop("de:11000:900000002::2", Some(240), 105)]),
            ],
        };
        let n = NetworkDelays::from_feed(&feed, 100);
        assert_eq!(n.stations.len(), 1);
        let b = &n.stations["900000002"];
        assert_eq!((b.trips, b.max_secs, b.mean_secs()), (2, 240, 180.0));
    }

    #[test]
    fn skips_cancelled_timetable_only_and_implausible_trips() {
        let mut skipped = stop("de:11000:900000003::1", Some(60), 150);
        skipped.schedule_relationship = Some(STOP_SKIPPED);
        let feed = FeedMessage {
            header: None,
            entity: vec![
                trip(Some(TRIP_CANCELED), vec![stop("de:11000:900000001::1", Some(60), 150)]),
                trip(None, vec![stop("de:11000:900000001::1", None, 150)]),
                trip(None, vec![stop("de:11000:900000001::1", Some(-5796), 150)]),
                trip(None, vec![stop("de:11000:900000001::1", Some(60), 50)]), // already ended
                trip(None, vec![skipped, stop("de:11000:900000004::1", Some(30), 160)]),
            ],
        };
        let n = NetworkDelays::from_feed(&feed, 100);
        assert_eq!((n.trips_total, n.trips_realtime, n.trips_cancelled), (5, 1, 1));
        assert_eq!(n.stations.keys().collect::<Vec<_>>(), ["900000004"]);
    }

    /// `cargo test -- --ignored`: hits the real feed, then checks that the ETag round-trips.
    #[test]
    #[ignore = "network"]
    fn fetches_live_feed() {
        let Fetched::Feed { etag, feed } = fetch_feed(None).unwrap() else { panic!("no feed") };
        let n = NetworkDelays::from_feed_now(&feed);
        println!("{} trips, {} realtime, {} stations", n.trips_total, n.trips_realtime, n.stations.len());
        assert!(n.trips_realtime > 100);
        assert!(matches!(fetch_feed(etag.as_deref()).unwrap(), Fetched::NotModified));
    }

    #[test]
    fn station_id_strips_area_and_platform() {
        assert_eq!(station_id("de:12053:900360097::2"), "900360097");
        assert_eq!(station_id("de:11000:900100001:3:55"), "900100001");
        assert_eq!(station_id("de:14713:8010205"), "8010205");
        assert_eq!(station_id("900810003"), "900810003");
    }
}
