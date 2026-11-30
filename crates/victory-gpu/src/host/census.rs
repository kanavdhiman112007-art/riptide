//! Which host copies the relay brings back into title memory, and how much
//! (`VICTORY_LAND_CENSUS=1`; off by default): per copy, since the last
//! frame-rate line, the bytes fetched from the card's memory (copies there)
//! or looked through in the PC's (the others), the pieces, and the landings
//! they came in. Said on the relay's lines: the costliest copies, by bytes a
//! frame.
//!
//! What it is for: the title waits for what flights write until it has been
//! landed (fetched, merged, then the values that tell it the card is done).
//! A copy whose bytes come back every frame and are few could instead be
//! title memory the card writes itself (`crate::inplace`: the console's one
//! memory), with no landing in between; a large one could not (the card
//! would reach it over the bus). This says which copies are which.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Whether the census is taken (`VICTORY_LAND_CENSUS=1`, read here, once).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_LAND_CENSUS"))
}

#[derive(Default)]
struct Seen {
    start: u64,
    len: u64,
    card: bool,
    bytes: u64,
    pieces: u64,
    landings: u64,
}

static SEEN: Mutex<Option<HashMap<u64, Seen>>> = Mutex::new(None);

/// A landing brought `bytes` in `pieces` back for `shadow` (`card`: fetched
/// from its copy in the card's memory; otherwise looked through in the PC's).
pub(super) fn landed(shadow: &crate::shadow::Shadow, card: bool, bytes: u64, pieces: u64) {
    if !on() {
        return;
    }
    let mut all = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = all.get_or_insert_with(HashMap::new).entry(shadow.id()).or_insert_with(|| {
        let (start, len) = shadow.span();
        Seen { start, len, card, ..Seen::default() }
    });
    seen.bytes += bytes;
    seen.pieces += pieces;
    seen.landings += 1;
}

/// For the relay's lines: what the census found since the last one.
pub(super) fn line(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    let all = SEEN.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    if all.is_empty() {
        return;
    }
    let total: u64 = all.values().map(|s| s.bytes).sum();
    let copies = all.len();
    let mut seen: Vec<Seen> = all.into_values().collect();
    seen.sort_unstable_by_key(|s| std::cmp::Reverse(s.bytes));
    let top: Vec<String> = seen
        .iter()
        .take(16)
        .map(|s| {
            format!(
                "{:#x}+{} KB{}: {:.0} KB in {:.1} pieces, {:.1} landings",
                s.start,
                s.len >> 10,
                if s.card { " (card)" } else { "" },
                s.bytes as f64 / 1024.0 / frames,
                s.pieces as f64 / frames,
                s.landings as f64 / frames
            )
        })
        .collect();
    let small = seen.iter().filter(|s| s.len <= 1 << 20).map(|s| s.bytes).sum::<u64>();
    tracing::info!(
        "landed into title memory per frame (VICTORY_LAND_CENSUS): {:.2} MB from {copies} copies, {:.2} MB of it from copies of 1 MB or less; the most: {}",
        total as f64 / 1048576.0 / frames,
        small as f64 / 1048576.0 / frames,
        top.join("; ")
    );
}
