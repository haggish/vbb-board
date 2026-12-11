//! Board entity: view state plus the background poll and tick loops.

use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use chrono::{DateTime, Utc};
use gpui::{Context, SharedString};

use crate::api::{Departure, Stopover, fetch_departures, fetch_stop_name, fetch_trip_stopovers};

pub(crate) const POLL_SECS: u64 = 15; // 4 req/min, far below the 100/min limit
const HISTORY_LEN: usize = 80; // ~20 min of history at 15 s
/// how many upcoming departures get trip details (one request each); the route view shows this many
const TRACKED_TRIPS: usize = 5;
const TRIP_POLL_SECS: u64 = 30; // 5 trips / 30 s = 10 req/min on top of the 4 above

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum View {
    /// text rows with countdown and next stop
    List,
    /// one bar per vehicle, split into segments between its stops
    Route,
}

pub(crate) struct Board {
    pub(crate) view: View,
    pub(crate) stop_id: String,
    /// keep only departures from this platform id (e.g. one direction of a bus stop)
    pub(crate) platform: Option<String>,
    pub(crate) stop_name: SharedString,
    /// false until a real name arrives (from the stop lookup or a departure)
    name_known: bool,
    pub(crate) departures: Vec<Departure>,
    /// average delay (minutes) of departures with realtime data, one per poll
    pub(crate) delay_history: VecDeque<f32>,
    pub(crate) last_update: Option<DateTime<Utc>>,
    pub(crate) error: Option<SharedString>,
    /// stopovers of the next few trips, keyed by trip id; progress is computed at render time
    pub(crate) trips: HashMap<String, Vec<Stopover>>,
}

impl Board {
    pub(crate) fn new(stop_id: String, platform: Option<String>, cx: &mut Context<Self>) -> Self {
        // 1) Poll loop: blocking HTTP runs on GPUI's background thread pool,
        //    then we hop back to the main thread to mutate state.
        let poll_stop = stop_id.clone();
        cx.spawn(async move |this, cx| {
            let stop = poll_stop.clone();
            let name = cx
                .background_executor()
                .spawn(async move { fetch_stop_name(&stop) })
                .await;
            if this
                .update(cx, |board, cx| {
                    if let Ok(n) = name {
                        board.stop_name = n.into();
                        board.name_known = true;
                    }
                    cx.notify();
                })
                .is_err()
            {
                return; // window closed
            }

            loop {
                let stop = poll_stop.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { fetch_departures(&stop) })
                    .await;

                let alive = this.update(cx, |board, cx| {
                    board.apply(result);
                    cx.notify(); // one redraw per poll, not per departure
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(POLL_SECS))
                    .await;
            }
        })
        .detach();

        // 2) Trip loop: fetch the stop list of the next few departures, one request each.
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(ids) = this.update(cx, |board, _| board.upcoming_trip_ids(Utc::now())) else {
                    break;
                };
                // departures not loaded yet: check again soon instead of after a full interval
                let wait = if ids.is_empty() { 5 } else { TRIP_POLL_SECS };
                // start all requests at once; the API can take 15-30 s per request
                let tasks: Vec<_> = ids
                    .into_iter()
                    .map(|id| {
                        let trip_id = id.clone();
                        let task = cx
                            .background_executor()
                            .spawn(async move { fetch_trip_stopovers(&trip_id) });
                        (id, task)
                    })
                    .collect();
                for (id, task) in tasks {
                    let result = task.await;
                    // a failed trip keeps its last stop list; the departures poll reports errors
                    if this
                        .update(cx, |board, cx| {
                            if let Ok(stopovers) = result {
                                board.trips.insert(id, stopovers);
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(wait)).await;
            }
        })
        .detach();

        // 3) Tick loop: countdowns ("in 3 min") change without new data.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            view: View::List,
            stop_name: format!("Stop {stop_id}").into(),
            name_known: false,
            stop_id,
            platform,
            departures: Vec::new(),
            delay_history: VecDeque::with_capacity(HISTORY_LEN),
            last_update: None,
            error: None,
            trips: HashMap::new(),
        }
    }

    /// The departures still to come, with a 30 s grace so "now" rows linger briefly.
    pub(crate) fn upcoming(&self, now: DateTime<Utc>) -> impl Iterator<Item = &Departure> {
        self.departures.iter().filter(move |d| {
            d.when
                .or(d.planned_when)
                .is_some_and(|t| t.with_timezone(&Utc) > now - chrono::Duration::seconds(30))
        })
    }

    /// The next departures that get trip details: upcoming, not cancelled, at most TRACKED_TRIPS.
    pub(crate) fn tracked(&self, now: DateTime<Utc>) -> impl Iterator<Item = &Departure> {
        self.upcoming(now).filter(|d| !d.cancelled).take(TRACKED_TRIPS)
    }

    fn upcoming_trip_ids(&self, now: DateTime<Utc>) -> Vec<String> {
        self.tracked(now).map(|d| d.trip_id.clone()).collect()
    }

    fn apply(&mut self, result: anyhow::Result<Vec<Departure>>) {
        match result {
            Ok(mut deps) => {
                if let Some(p) = &self.platform {
                    deps.retain(|d| d.stop.as_ref().is_some_and(|s| &s.id == p));
                }
                deps.sort_by_key(|d| d.when.or(d.planned_when));
                deps.dedup_by(|a, b| a.trip_id == b.trip_id);

                let delays: Vec<f32> = deps
                    .iter()
                    .filter(|d| !d.cancelled)
                    .filter_map(|d| d.delay)
                    .map(|s| s as f32 / 60.0)
                    .collect();
                if !delays.is_empty() {
                    let avg = delays.iter().sum::<f32>() / delays.len() as f32;
                    if self.delay_history.len() == HISTORY_LEN {
                        self.delay_history.pop_front();
                    }
                    self.delay_history.push_back(avg.max(0.0));
                }

                // the startup name lookup may have timed out; departures carry the name too
                if !self.name_known
                    && let Some(n) = deps.iter().find_map(|d| d.stop.as_ref()?.name.clone())
                {
                    self.stop_name = n.into();
                    self.name_known = true;
                }
                self.departures = deps;
                // forget trips that have left the board
                let ids: Vec<&str> = self.departures.iter().map(|d| d.trip_id.as_str()).collect();
                self.trips.retain(|id, _| ids.contains(&id.as_str()));
                self.last_update = Some(Utc::now());
                self.error = None;
            }
            Err(e) => self.error = Some(format!("fetch failed: {e}").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::DeparturesResponse;

    #[test]
    fn parses_sample_and_builds_history() {
        let json = r#"{"departures":[
          {"tripId":"a","direction":"S Spandau","line":{"name":"S5","product":"suburban"},
           "when":"2026-12-11T11:20:00+01:00","plannedWhen":"2026-12-11T11:18:00+01:00","delay":120,"platform":"2"},
          {"tripId":"b","direction":"U Pankow","line":{"name":"U2","product":"subway"},
           "when":null,"plannedWhen":"2026-12-11T11:21:00+01:00","delay":null,"platform":null,"cancelled":true}
        ]}"#;
        let r: DeparturesResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.departures.len(), 2);
        assert!(r.departures[1].cancelled);

        let mut b = Board {
            view: View::List,
            stop_id: "x".into(),
            platform: None,
            stop_name: "x".into(),
            name_known: true,
            departures: vec![],
            delay_history: VecDeque::new(),
            last_update: None,
            error: None,
            trips: HashMap::new(),
        };
        b.apply(Ok(r.departures));
        assert_eq!(b.delay_history.back().copied(), Some(2.0));
    }

    #[test]
    fn platform_filter_keeps_one_direction() {
        let json = r#"{"departures":[
          {"tripId":"a","delay":60,"stop":{"id":"302351001"}},
          {"tripId":"b","delay":300,"stop":{"id":"302351002"}}
        ]}"#;
        let r: DeparturesResponse = serde_json::from_str(json).unwrap();
        let mut b = Board {
            view: View::List,
            stop_id: "900054151".into(),
            platform: Some("302351001".into()),
            stop_name: "x".into(),
            name_known: true,
            departures: vec![],
            delay_history: VecDeque::new(),
            last_update: None,
            error: None,
            trips: HashMap::new(),
        };
        b.apply(Ok(r.departures));
        assert_eq!(b.departures.len(), 1);
        assert_eq!(b.departures[0].trip_id, "a");
        assert_eq!(b.delay_history.back().copied(), Some(1.0));
    }
}
