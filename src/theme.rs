//! Colors.

pub(crate) const BG: u32 = 0x0f1115;
pub(crate) const PANEL: u32 = 0x181b22;
pub(crate) const MUTED: u32 = 0x8a90a0;
pub(crate) const TEXT: u32 = 0xe8eaf0;
pub(crate) const GOOD: u32 = 0x3ccf7a;
pub(crate) const WARN: u32 = 0xf2b33d;
pub(crate) const BAD: u32 = 0xff5a5a;
/// route view: segments already driven, and still to drive
pub(crate) const ROUTE_PAST: u32 = 0x262a33;
pub(crate) const ROUTE_AHEAD: u32 = 0x485062;

pub(crate) fn product_color(product: Option<&str>) -> u32 {
    match product {
        Some("suburban") => 0x008d4f, // S-Bahn green
        Some("subway") => 0x115d91,   // U-Bahn blue
        Some("tram") => 0xbe1414,
        Some("bus") => 0xa5027d,
        Some("ferry") => 0x0080ba,
        Some("regional") | Some("express") => 0xec192e,
        _ => 0x555b66,
    }
}

pub(crate) fn delay_color(delay_s: Option<i64>, cancelled: bool) -> u32 {
    match (cancelled, delay_s) {
        (true, _) => BAD,
        (_, None) => MUTED,
        (_, Some(d)) if d < 60 => GOOD,
        (_, Some(d)) if d < 300 => WARN,
        _ => BAD,
    }
}
