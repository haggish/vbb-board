//! VBB static GTFS: station names and coordinates from `stops.txt`. No GPUI in here.
//!
//! The zip (https://www.vbb.de/gtfs, CC-BY 4.0) is ~87 MB, mostly `stop_times.txt` and
//! `shapes.txt`, and the server ignores Range requests, so we download it whole, keep only
//! `stops.txt` (~7 MB) in the user's cache directory and refresh it after MAX_AGE.
//!
//! Most stops are bare platforms (`location_type` 0) without a station row, so a station's
//! position is its station row when there is one, otherwise the mean of its platforms.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::Deserialize;

use crate::{api::agent, gtfs_rt::station_id};

pub(crate) const GTFS_URL: &str = "https://www.vbb.de/gtfs";
/// VBB republishes the timetable every few days; stations rarely move
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// the shared agent's 30 s timeout is far too short for 87 MB
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Station {
    pub(crate) name: String,
    pub(crate) lat: f64,
    pub(crate) lon: f64,
}

pub(crate) struct Loaded {
    /// keyed by station id as transport.rest and `gtfs_rt::NetworkDelays` use it, e.g. `900100003`
    pub(crate) stations: HashMap<String, Station>,
    /// set when the refresh failed and an older cached copy was used instead
    pub(crate) stale: Option<anyhow::Error>,
}

#[derive(Deserialize)]
struct StopRow {
    stop_id: String,
    stop_name: String,
    stop_lat: Option<f64>,
    stop_lon: Option<f64>,
    /// 0/empty = platform, 1 = station, 2 = entrance, 3 = generic node, 4 = boarding area
    location_type: Option<u8>,
}

/// Loads stations from the cache, downloading `stops.txt` first if it is missing or old.
/// Blocking and possibly slow (one 87 MB download); run it off the UI thread.
pub(crate) fn load_stations() -> anyhow::Result<Loaded> {
    let path = cache_dir()?.join("stops.txt");
    let fresh = fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age < MAX_AGE));
    let stale = match fresh {
        true => None,
        false => match download_stops(&path) {
            Ok(()) => None,
            Err(e) if path.exists() => Some(e),
            Err(e) => return Err(e),
        },
    };
    Ok(Loaded { stations: parse_stations(File::open(&path)?)?, stale })
}

fn cache_dir() -> anyhow::Result<PathBuf> {
    let dir = dirs::cache_dir()
        .ok_or_else(|| anyhow::anyhow!("no cache directory on this platform"))?
        .join("vbb-board");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Downloads the zip next to `dest`, extracts `stops.txt` over it and deletes the zip.
/// Writes go to `.part` files first, so a failed refresh leaves the old copy intact.
fn download_stops(dest: &Path) -> anyhow::Result<()> {
    let zip_path = dest.with_extension("zip.part");
    let txt_path = dest.with_extension("txt.part");
    let result = (|| {
        let mut resp = agent().get(GTFS_URL).config().timeout_global(Some(DOWNLOAD_TIMEOUT)).build().call()?;
        io::copy(&mut resp.body_mut().as_reader(), &mut File::create(&zip_path)?)?;
        let mut zip = zip::ZipArchive::new(File::open(&zip_path)?)?;
        io::copy(&mut zip.by_name("stops.txt")?, &mut File::create(&txt_path)?)?;
        fs::rename(&txt_path, dest)?;
        Ok(())
    })();
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_file(&txt_path);
    result
}

/// Parses `stops.txt` into one entry per station.
pub(crate) fn parse_stations(r: impl Read) -> anyhow::Result<HashMap<String, Station>> {
    let mut stations = HashMap::new();
    // running coordinate sums of platforms, for stations without a station row
    let mut platforms: HashMap<String, (Station, u32)> = HashMap::new();
    for row in csv::Reader::from_reader(r).deserialize::<StopRow>() {
        let row = row?;
        let (Some(lat), Some(lon)) = (row.stop_lat, row.stop_lon) else { continue };
        let key = station_id(&row.stop_id).to_string();
        match row.location_type.unwrap_or(0) {
            1 => {
                stations.insert(key, Station { name: row.stop_name, lat, lon });
            }
            0 => {
                let (sum, n) = platforms
                    .entry(key)
                    .or_insert_with(|| (Station { name: row.stop_name, lat: 0.0, lon: 0.0 }, 0));
                sum.lat += lat;
                sum.lon += lon;
                *n += 1;
            }
            _ => {}
        }
    }
    for (key, (sum, n)) in platforms {
        stations.entry(key).or_insert_with(|| Station {
            lat: sum.lat / f64::from(n),
            lon: sum.lon / f64::from(n),
            ..sum
        });
    }
    Ok(stations)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// shaped like VBB's file, BOM included; coordinates shortened
    const STOPS: &str = "\u{feff}stop_id,stop_code,stop_name,stop_desc,stop_lat,stop_lon,location_type,parent_station,wheelchair_boarding,platform_code,zone_id,level_id
de:11000:900100003,,S+U Alexanderplatz Bhf (Berlin),,52.5215,13.4110,1,,0,,,
de:11000:900100003::1,,S+U Alexanderplatz Bhf (Berlin),Bussteig,52.5230,13.4150,0,de:11000:900100003,0,,,
de:11000:900100003::E1,,S+U Alexanderplatz Bhf (Berlin),Eingang,52.5200,13.4100,2,de:11000:900100003,0,,,
de:11000:900007104::1,,S Nordbahnhof (Berlin),Steig A,52.5310,13.3880,0,,0,,,
de:11000:900007104::2,5,S Nordbahnhof (Berlin),Steig B,52.5320,13.3890,,,0,Pos. 5,,
de:12070:900215110:1:50,,\"Bad Wilsnack, Bahnhof\",Gleis 2,52.9601,11.9494,0,de:12070:900215110,1,2,,
de:11000:900000001::9,,Node without coordinates,,,,3,,0,,,
";

    #[test]
    fn station_row_wins_over_platforms_and_entrances() {
        let s = parse_stations(STOPS.as_bytes()).unwrap();
        let alex = &s["900100003"];
        assert_eq!((alex.name.as_str(), alex.lat, alex.lon), ("S+U Alexanderplatz Bhf (Berlin)", 52.5215, 13.4110));
    }

    #[test]
    fn platform_only_stations_take_the_mean_position() {
        let s = parse_stations(STOPS.as_bytes()).unwrap();
        let nord = &s["900007104"];
        assert_eq!(nord.name, "S Nordbahnhof (Berlin)");
        assert!((nord.lat - 52.5315).abs() < 1e-9 && (nord.lon - 13.3885).abs() < 1e-9);
        assert_eq!(s["900215110"].name, "Bad Wilsnack, Bahnhof");
        assert_eq!(s.len(), 3);
    }

    /// `cargo test -- --ignored`: downloads (or reuses the cached) stops.txt and checks it
    /// covers the stations of the live realtime feed.
    #[test]
    #[ignore = "network"]
    fn loads_real_stops_and_covers_live_feed() {
        use crate::gtfs_rt::{Fetched, NetworkDelays, fetch_feed};

        let loaded = load_stations().unwrap();
        assert!(loaded.stale.is_none());
        let alex = &loaded.stations["900100003"];
        assert!(alex.name.contains("Alexanderplatz") && (alex.lat - 52.52).abs() < 0.01);

        let Fetched::Feed { feed, .. } = fetch_feed(None).unwrap() else { panic!("no feed") };
        let n = NetworkDelays::from_feed_now(&feed);
        let known = n.stations.keys().filter(|k| loaded.stations.contains_key(*k)).count();
        println!("{} stations, {known}/{} feed stations located", loaded.stations.len(), n.stations.len());
        assert!(known * 100 >= n.stations.len() * 95);
    }
}
