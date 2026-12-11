//! VBB REST client and data model (FPTF JSON). No GPUI in here.

use std::{sync::OnceLock, time::Duration};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, de::DeserializeOwned};

#[derive(Debug, Deserialize)]
pub(crate) struct DeparturesResponse {
    pub(crate) departures: Vec<Departure>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Departure {
    pub(crate) trip_id: String,
    pub(crate) direction: Option<String>,
    pub(crate) line: Option<Line>,
    pub(crate) when: Option<DateTime<FixedOffset>>,
    pub(crate) planned_when: Option<DateTime<FixedOffset>>,
    /// seconds; null = no realtime data
    pub(crate) delay: Option<i64>,
    pub(crate) platform: Option<String>,
    #[serde(default)]
    pub(crate) cancelled: bool,
    /// the platform-level stop this departure leaves from (one side of the street)
    pub(crate) stop: Option<StopRef>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct StopRef {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Line {
    pub(crate) name: Option<String>,
    pub(crate) product: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Stop {
    name: String,
}

#[derive(Debug, Deserialize)]
struct TripResponse {
    trip: Trip,
}

#[derive(Debug, Deserialize)]
struct Trip {
    stopovers: Vec<Stopover>,
}

/// One stop along a trip. `arrival`/`departure` are realtime when available.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Stopover {
    pub(crate) stop: Option<StopName>,
    pub(crate) arrival: Option<DateTime<FixedOffset>>,
    pub(crate) planned_arrival: Option<DateTime<FixedOffset>>,
    pub(crate) departure: Option<DateTime<FixedOffset>>,
    pub(crate) planned_departure: Option<DateTime<FixedOffset>>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct StopName {
    /// platform-level id, same as a departure's `stop.id`
    pub(crate) id: Option<String>,
    pub(crate) name: String,
}

/// One shared HTTP agent (connection pooling + 30 s timeout; the public API can take 15-30 s under load).
/// The GTFS-RT server answers 403 to generic user agents, so we name ourselves.
pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!(
                "vbb-board/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/haggish/vbb-board)"
            ))
            .build()
            .into()
    })
}

fn get_json<T: DeserializeOwned>(url: &str) -> anyhow::Result<T> {
    Ok(agent().get(url).call()?.body_mut().read_json::<T>()?)
}

pub(crate) fn fetch_departures(stop: &str) -> anyhow::Result<Vec<Departure>> {
    let url = format!(
        "https://v6.vbb.transport.rest/stops/{stop}/departures?duration=60&results=40&remarks=false&pretty=false"
    );
    Ok(get_json::<DeparturesResponse>(&url)?.departures)
}

pub(crate) fn fetch_stop_name(stop: &str) -> anyhow::Result<String> {
    let url = format!("https://v6.vbb.transport.rest/stops/{stop}?pretty=false");
    Ok(get_json::<Stop>(&url)?.name)
}

/// All stops of one trip, with realtime times. Trip ids contain `|`, so they are percent-encoded.
pub(crate) fn fetch_trip_stopovers(trip_id: &str) -> anyhow::Result<Vec<Stopover>> {
    let url = format!(
        "https://v6.vbb.transport.rest/trips/{}?stopovers=true&polyline=false&remarks=false&pretty=false",
        encode_path_segment(trip_id)
    );
    Ok(get_json::<TripResponse>(&url)?.trip.stopovers)
}

fn encode_path_segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
