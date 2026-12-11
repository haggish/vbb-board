//! Route view: one bar per tracked vehicle, split into segments between its stops.
//! The bar ends at this board's stop; segment widths share one minutes-to-pixels scale.

use chrono::{DateTime, Utc};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px, rgb};

use crate::api::Departure;
use crate::board::Board;
use crate::progress::{Segment, SegmentState, route};
use crate::theme::{BG, MUTED, PANEL, ROUTE_AHEAD, ROUTE_PAST, TEXT, delay_color, product_color};
use crate::ui::{countdown, delay_text, line_badge};

const GAP: f32 = 2.0; // the gap between two segments is the stop
const MIN_SEG: f32 = 4.0; // keeps 0-minute hops visible
const CURRENT_MIN: f32 = 44.0; // room for the line name
const END_MARK: f32 = 3.0; // tick for this board's stop at the right edge
/// the scale fits the farthest vehicle into this many minutes, within these bounds
const WINDOW_MIN: (f32, f32) = (10.0, 60.0);

impl Board {
    /// `track_w`: pixels available for one bar.
    pub(crate) fn render_route(&self, track_w: f32, now: DateTime<Utc>) -> impl IntoElement {
        let rows: Vec<(&Departure, Option<Vec<Segment>>)> = self
            .tracked(now)
            .map(|d| {
                let target = d.stop.as_ref().map(|s| s.id.as_str()).unwrap_or_default();
                let segs = self.trips.get(&d.trip_id).and_then(|st| route(st, target, now));
                (d, segs)
            })
            .collect();

        // minutes from the start of each vehicle's current segment to this stop; the farthest sets the scale
        let window = rows
            .iter()
            .filter_map(|(_, segs)| segs.as_ref())
            .map(|segs| minutes_from_current(segs))
            .fold(WINDOW_MIN.0, f32::max)
            .min(WINDOW_MIN.1)
            * 1.15; // a little earlier route stays visible on the left
        let ppm = track_w / window;

        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(rows.into_iter().map(|(d, segs)| route_row(d, segs, track_w, ppm, now)))
    }
}

/// Hover text for a segment: "Herrfurthstr. → U Boddinstr. · 1 min".
struct SegmentTooltip(SharedString);

impl Render for SegmentTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(MUTED))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

fn minutes_from_current(segs: &[Segment]) -> f32 {
    let start = segs
        .iter()
        .position(|s| s.state == SegmentState::Current)
        .unwrap_or(0); // not started: the whole route
    segs[start..].iter().map(|s| s.minutes).sum()
}

fn route_row(d: &Departure, segs: Option<Vec<Segment>>, track_w: f32, ppm: f32, now: DateTime<Utc>) -> AnyElement {
    let line_name = d.line.as_ref().and_then(|l| l.name.clone()).unwrap_or_else(|| "?".into());
    let product = d.line.as_ref().and_then(|l| l.product.as_deref());

    // walk back from this stop, keeping segments while they fit
    let mut bar: Vec<AnyElement> = Vec::new();
    let mut used = END_MARK;
    let mut current_shown = false;
    for (k, seg) in segs.as_deref().unwrap_or_default().iter().enumerate().rev() {
        let w = match seg.state {
            SegmentState::Current => (seg.minutes * ppm).max(CURRENT_MIN),
            _ => (seg.minutes * ppm).max(MIN_SEG),
        };
        if used + GAP + w > track_w {
            break;
        }
        used += GAP + w;
        let tip: SharedString = format!("{} → {} · {:.0} min", seg.from, seg.to, seg.minutes).into();
        let el = div()
            .id(SharedString::from(format!("{}#{k}", d.trip_id)))
            .w(px(w))
            .h(px(22.0))
            .flex_none()
            .rounded_sm()
            .tooltip(move |_, cx| cx.new(|_| SegmentTooltip(tip.clone())).into());
        bar.push(match seg.state {
            SegmentState::Current => {
                current_shown = true;
                el.flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(product_color(product)))
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(line_name.clone())
                    .into_any_element()
            }
            SegmentState::Past => el.bg(rgb(ROUTE_PAST)).into_any_element(),
            SegmentState::Ahead => el.bg(rgb(ROUTE_AHEAD)).into_any_element(),
        });
    }
    bar.reverse();
    bar.push(div().w(px(END_MARK)).h(px(30.0)).flex_none().rounded_sm().bg(rgb(TEXT)).into_any_element());

    // when the vehicle isn't drawn on the bar, the line name goes in the info line instead
    let note = match &segs {
        None => Some("loading route…"),
        Some(_) if !current_shown && segs.iter().flatten().all(|s| s.state == SegmentState::Ahead) => {
            Some("not started yet")
        }
        Some(_) if !current_shown => Some("farther away than shown"),
        Some(_) => None,
    };

    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(rgb(PANEL))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .children((!current_shown).then(|| line_badge(line_name.clone(), product)))
                .child(div().flex_1().truncate().child(d.direction.clone().unwrap_or_default()))
                .children(note.map(|n| div().text_xs().text_color(rgb(MUTED)).child(n)))
                .child(
                    div()
                        .w(px(80.0))
                        .text_sm()
                        .text_color(rgb(delay_color(d.delay, d.cancelled)))
                        .child(delay_text(d)),
                )
                .child(
                    div()
                        .w(px(70.0))
                        .flex()
                        .justify_end()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(countdown(d, now)),
                ),
        )
        .child(div().flex().items_center().justify_end().gap(px(GAP)).children(bar))
        .into_any_element()
}
