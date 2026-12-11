//! Live VBB departure board — a GPUI 0.3 starter.
//!
//! Data: v6.vbb.transport.rest (free, no key, 100 req/min). We poll one stop
//! every POLL_SECS seconds and the next few trips every TRIP_POLL_SECS; the UI
//! re-renders once per second for countdowns.
//!
//! Architecture (the important bit):
//!   fetch task  ── background thread ──► parse JSON ──► Board entity (state)
//!   trip task   ── background threads ─► stop lists ──► Board.trips
//!   tick task   ── every 1 s ──────────► cx.notify()   (cheap: just redraw)
//!   render()    ── reads Board state, never does I/O
//!
//! Modules:
//!   api    — HTTP + JSON model, no GPUI
//!   gtfs_rt — VBB's network-wide GTFS-Realtime feed, reduced to delay per station
//!   gtfs_static — station names and coordinates from VBB's static GTFS, cached on disk
//!   board  — Board state, poll and tick loops
//!   progress — where a vehicle is between two stops, from stop times
//!   ui     — `impl Render for Board` and row/chart helpers
//!   route_view — the graphical view: one segmented bar per vehicle
//!   theme  — colors
//!
//! Usage:  cargo run --release -- [stop_id] [platform_id]
//!         default stop: S+U Alexanderplatz (900100003)
//!         platform_id keeps one side of the stop, e.g. 900054151 302351001
//!         = Albertstr., towards Steglitz (ids: departures' `stop.id` field)
//!         find ids:  curl 'https://v6.vbb.transport.rest/locations?query=yorckstr&results=3'

mod api;
mod board;
#[allow(dead_code)] // decoder only so far; the network view will use it
mod gtfs_rt;
#[allow(dead_code)] // loader only so far; the network view will use it
mod gtfs_static;
mod progress;
mod route_view;
mod theme;
mod ui;

use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

use board::Board;

const DEFAULT_STOP: &str = "900100003"; // S+U Alexanderplatz

fn main() {
    let mut args = std::env::args().skip(1);
    let stop_id = args.next().unwrap_or_else(|| DEFAULT_STOP.to_string());
    let platform = args.next();

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(820.0), px(900.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| Board::new(stop_id.clone(), platform.clone(), cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
