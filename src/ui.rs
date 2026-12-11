//! Rendering. Reads Board state, never does I/O.

use chrono::{DateTime, Utc};
use gpui::{Context, Hsla, SharedString, Window, div, prelude::*, px, rgb};

use crate::api::Departure;
use crate::board::{Board, POLL_SECS, View};
use crate::progress::{Estimate, Progress, estimate};
use crate::theme::{BAD, BG, GOOD, MUTED, PANEL, TEXT, WARN, delay_color, product_color};

const MAX_ROWS: usize = 18;

pub(crate) fn countdown(d: &Departure, now: DateTime<Utc>) -> String {
    match d.when.or(d.planned_when) {
        Some(t) => {
            let secs = (t.with_timezone(&Utc) - now).num_seconds();
            if secs <= 30 {
                "now".into()
            } else {
                format!("{} min", (secs + 30) / 60)
            }
        }
        None => "–".into(),
    }
}

pub(crate) fn delay_text(d: &Departure) -> String {
    match (d.cancelled, d.delay) {
        (true, _) => "cancelled".into(),
        (_, None) => "".into(),
        (_, Some(s)) if s.abs() < 60 => "on time".into(),
        (_, Some(s)) => format!("{:+} min", s / 60),
    }
}

pub(crate) fn line_badge(name: String, product: Option<&str>) -> impl IntoElement {
    div()
        .w(px(64.0))
        .flex_none()
        .flex()
        .justify_center()
        .rounded_sm()
        .bg(rgb(product_color(product)))
        .font_weight(gpui::FontWeight::BOLD)
        .child(name)
}

/// Header tab for switching views.
fn tab(label: &'static str, view: View, active: View, cx: &mut Context<Board>) -> impl IntoElement {
    div()
        .id(label)
        .px_2()
        .rounded_sm()
        .cursor_pointer()
        .text_sm()
        .when(view == active, |d| d.bg(rgb(PANEL)).text_color(rgb(TEXT)))
        .when(view != active, |d| d.text_color(rgb(MUTED)))
        .on_click(cx.listener(move |board, _, _, cx| {
            board.view = view;
            cx.notify();
        }))
        .child(label)
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Utc::now();

        let status: SharedString = match (&self.error, self.last_update) {
            (Some(e), _) => e.clone(),
            (None, Some(t)) => format!(
                "updated {}s ago · {} departures · every {POLL_SECS}s",
                (now - t).num_seconds(),
                self.departures.len()
            )
            .into(),
            (None, None) => "loading…".into(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            // header
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_end()
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_4()
                            .child(div().text_2xl().font_weight(gpui::FontWeight::BOLD).child(self.stop_name.clone()))
                            .child(tab("List", View::List, self.view, cx))
                            .child(tab("Route", View::Route, self.view, cx)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(if self.error.is_some() { BAD } else { MUTED }))
                            .child(status),
                    ),
            )
            // delay sparkline
            .child(self.render_history())
            // departures
            .child(match self.view {
                View::List => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(self.upcoming(now).take(MAX_ROWS).map(|d| {
                        // only the next TRACKED_TRIPS trips are fetched, so other rows have no entry
                        let progress = self
                            .trips
                            .get(&d.trip_id)
                            .and_then(|stops| estimate(stops, d.stop.as_ref().map(|s| s.id.as_str()), now));
                        departure_row(d, progress, now)
                    }))
                    .into_any_element(),
                // viewport minus the page padding (p_4) and the row padding (px_3)
                View::Route => self
                    .render_route(window.viewport_size().width.as_f32() - 2.0 * 16.0 - 2.0 * 12.0, now)
                    .into_any_element(),
            })
            .child(
                div()
                    .mt_auto()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(match &self.platform {
                        Some(p) => format!(
                            "stop {} · platform {p} · data: VBB via v6.vbb.transport.rest",
                            self.stop_id
                        ),
                        None => format!("stop {} · data: VBB via v6.vbb.transport.rest", self.stop_id),
                    }),
            )
    }
}

impl Board {
    /// Rolling average delay as a bar chart built from plain divs.
    /// For thousands of points you'd switch to `canvas()` + `PathBuilder`.
    fn render_history(&self) -> impl IntoElement {
        const H: f32 = 70.0;
        let max = self
            .delay_history
            .iter()
            .copied()
            .fold(2.0_f32, f32::max); // at least a 2-min scale
        let latest = self.delay_history.back().copied();

        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("avg delay at this stop")
                    .child(match latest {
                        Some(v) => format!("now {v:.1} min · scale {max:.0} min"),
                        None => "collecting…".into(),
                    }),
            )
            .child(
                div()
                    .h(px(H))
                    .flex()
                    .items_end()
                    .gap(px(2.0))
                    .children(self.delay_history.iter().map(|&v| {
                        let color = if v < 1.0 {
                            GOOD
                        } else if v < 5.0 {
                            WARN
                        } else {
                            BAD
                        };
                        div()
                            .w(px(6.0))
                            .h(px((v / max * H).max(2.0)))
                            .rounded_sm()
                            .bg(rgb(color))
                    })),
            )
    }
}

fn departure_row(d: &Departure, progress: Option<Estimate>, now: DateTime<Utc>) -> impl IntoElement {
    let line_name = d
        .line
        .as_ref()
        .and_then(|l| l.name.clone())
        .unwrap_or_else(|| "?".into());
    let product = d.line.as_ref().and_then(|l| l.product.as_deref());
    let delay_txt = delay_text(d);
    let dim: Hsla = if d.cancelled { rgb(MUTED).into() } else { rgb(TEXT).into() };

    let main = div()
        .flex()
        .items_center()
        .gap_3()
        .child(line_badge(line_name, product))
        .child(
            div()
                .flex_1()
                .text_color(dim)
                .truncate()
                .child(d.direction.clone().unwrap_or_default()),
        )
        .child(
            div()
                .w(px(60.0))
                .text_sm()
                .text_color(rgb(MUTED))
                .child(d.platform.as_ref().map(|p| format!("Gl. {p}")).unwrap_or_default()),
        )
        .child(
            div()
                .w(px(80.0))
                .text_sm()
                .text_color(rgb(delay_color(d.delay, d.cancelled)))
                .child(delay_txt),
        )
        .child(
            div()
                .w(px(70.0))
                .flex()
                .justify_end()
                .font_weight(gpui::FontWeight::BOLD)
                .child(countdown(d, now)),
        );

    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(PANEL))
        .child(main)
        .children(progress.map(progress_line))
}

/// "next stop: U Boddinstr. · 5 stops to go", indented under the line badge.
fn progress_line(e: Estimate) -> impl IntoElement {
    let label = match (e.progress, e.stops_left) {
        // the vehicle is heading for or standing at this board's stop: the count alone says it
        (Progress::Approaching { .. }, Some(1)) => "next stop".into(),
        (Progress::AtStop { .. }, Some(0)) => "at this stop".into(),
        (progress, left) => {
            let mut label = match progress {
                Progress::NotStarted { first } => format!("not started yet · leaves {first}"),
                Progress::AtStop { stop } => format!("at {stop}"),
                Progress::Approaching { next } => format!("next stop: {next}"),
                Progress::Finished => "arrived at the last stop".into(),
            };
            match left {
                Some(0) => label.push_str(" · at this stop"),
                Some(1) => label.push_str(" · next stop"),
                Some(n) => label.push_str(&format!(" · {n} stops to go")),
                None => {}
            }
            label
        }
    };

    div()
        .ml(px(64.0 + 12.0)) // badge width + gap_3
        .text_xs()
        .text_color(rgb(MUTED))
        .child(label)
}
