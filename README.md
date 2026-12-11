# vbb-board

A live VBB departure board built with GPUI 0.3. It shows departures counting down, delays in colour, and a rolling chart of the average delay at one stop.

## Run

```sh
rustup update stable          # GPUI 0.3 needs the newest stable Rust (1.97 is too old)
cargo run --release -- 900100003            # S+U Alexanderplatz (default)
cargo run --release -- 900054151 302351001  # Albertstr., only the Steglitz-bound side
cargo test                                   # parsing, platform filter, vehicle progress, GTFS-RT decoding
cargo test -- --ignored                      # also hit the live feeds (first run downloads 87 MB)
```

The optional second argument is a platform id. The board then shows only departures from that side of the stop. Platform ids are in the `stop.id` field of the departures response.

To find a stop id:

```sh
curl 'https://v6.vbb.transport.rest/locations?query=yorckstr&results=3'
```

Platform requirements:
- **Windows:** the MSVC toolchain (`stable-x86_64-pc-windows-msvc`) plus Visual Studio Build Tools with the "Desktop development with C++" workload, which includes the Windows SDK.
- **Linux:** the X11/Wayland development libraries (xcb, xkbcommon, wayland, vulkan).
- **macOS:** nothing extra.

## How it works

```
fetch task (every 15 s) ─► background thread: departures ─► Board.apply() ──► cx.notify()
trip task  (every 30 s) ─► background threads: 5 trips  ─► Board.trips ────► cx.notify() per trip
tick task  (every 1 s)  ─────────────────────────────────────────────────────► cx.notify()
render()                ─► reads Board state only, never does I/O
```

- **Data:** v6.vbb.transport.rest. It needs no key, allows 100 requests a minute, and returns realtime data whenever VBB's own app API has it. This is polling, not a push stream. Departures every 15 s (4 requests a minute) plus 5 trips every 30 s (10 a minute) make about 14 requests a minute.
- **GTFS-RT decoding:** `prost` derive macros on a hand-written subset of `gtfs-realtime.proto`. No `protoc` and no binding crate. The feed server answers 403 to generic user agents, so the shared `ureq` agent sends `vbb-board/<version>`. Requests are gzipped and use `If-None-Match`.
- **Static GTFS:** the 87 MB zip can't be fetched in parts, because the server ignores Range requests. So it's downloaded whole, only `stops.txt` (about 7 MB) is kept in the user cache directory (`%LOCALAPPDATA%bb-board`, `~/.cache/vbb-board`, `~/Library/Caches/vbb-board`), and it's refreshed weekly. If a refresh fails, the old copy is used.
- **Blocking HTTP without tokio:** `ureq` runs on `cx.background_executor().spawn(...)`, so there's no async runtime to bridge.
- **List view** (the default): one row per departure with line, direction, platform, delay and countdown.
- **Vehicle progress:** every 30 s the app fetches `/trips/{id}` for the next 5 departures that aren't cancelled. The requests run in parallel, because the API can take 15-30 s to answer. Each render compares the clock with the live stop times to show the vehicle's next stop and how many stops it has left before this one, e.g. "next stop: U Boddinstr. · 17 stops to go".
- **Route view** (the *Route* tab in the header): one bar per tracked vehicle, ending at this stop. The bar is split into segments between the vehicle's stops, and each segment's width is proportional to its travel time on a scale shared by all rows. The segment the vehicle is on is drawn in the line's colour with its name. Hovering a segment shows its stops and travel time, e.g. "Herrfurthstr. → U Boddinstr. · 1 min".
- **One redraw per departures poll:** state changes are batched, and `cx.notify()` is called once. Trip results redraw as each one arrives, so a slow trip doesn't hold up the others.

## Next steps

1. **Network-wide view.** VBB's official GTFS-Realtime feed (`https://production.gtfsrt.vbb.de/data`, CC-BY 4.0) covers the whole network. `src/gtfs_rt.rs` already fetches and decodes it and reduces it to a delay per station. The feed has trip updates only, with no vehicle positions, so the heatmap is per stop. `src/gtfs_static.rs` loads station names and coordinates from the static GTFS `stops.txt`, which locates about 98% of feed stations. What's left: poll both from a `Network` entity and draw the stations on a map.
2. **Thousands of points:** replace the div bar chart with `canvas()` + `PathBuilder`.
3. **Several stops:** use one `Board` entity per stop in a grid. Keep an eye on the rate limit.
4. **Widgets:** add `gpui-component` for tables, a stop-search input and themes.
