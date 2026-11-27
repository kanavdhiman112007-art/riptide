//! Pre-launch shader & host pipeline pre-compilation layer (`VICTORY_PRECOMPILE`).
//!
//! Records compact blueprints (`early-blueprints.bin` beside `host-pipelines.bin`)
//! for every title pipeline started early or drawn/dispatched with, then on
//! launch compiles any missing translated shaders and D3D12 host PSOs across
//! high-throughput worker threads *before* the title starts executing.
//!
//! - On a warm cache (no translator or driver changes): checks all blueprints
//!   against `host-pipelines.bin` in ~1–2 seconds and boots straight into the
//!   game with zero dropped pipelines.
//! - On a cold or invalidated cache (translator update, driver update): compiles
//!   everything up front with a live console progress bar, saves the pipeline
//!   library once, and eliminates multi-minute black screens during gameplay.
//!
//! Enabled by default; set `VICTORY_PRECOMPILE=0` to skip, or
//! `VICTORY_PRECOMPILE_WORKERS=<n>` to override worker count.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};
use super::make::Pending;

const BLUEPRINTS_FILE: &str = "early-blueprints.bin";
const MAGIC: &[u8; 4] = b"VBP1";
const MAX_BLUEPRINTS: usize = 32_768;

const STAGES: [&str; 8] = [
    "vertex",
    "pixel",
    "domain",
    "hull",
    "geometry",
    "compute",
    "amplification",
    "mesh",
];

fn stage_code(stage: &str) -> Option<u8> {
    STAGES.iter().position(|&s| s == stage).map(|i| i as u8)
}

fn stage_name(code: u8) -> Option<&'static str> {
    STAGES.get(usize::from(code)).copied()
}

struct Entry {
    shaders: Vec<Arc<Shader>>,
    graphics: Option<Vec<u8>>,
}

struct Store {
    loaded_disk: bool,
    entries: HashMap<String, Entry>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
static CHANGED: AtomicBool = AtomicBool::new(false);

fn entry_key(shaders: &[Arc<Shader>], graphics: Option<&GraphicsState>) -> String {
    let mut key = blake3::Hasher::new();
    for s in shaders {
        key.update(s.stage.as_bytes());
        key.update(s.hash.as_bytes());
    }
    key.update(graphics.map(|g| g.describe()).unwrap_or_default().as_bytes());
    key.finalize().to_hex()[..32].to_owned()
}

/// Records `p`'s shaders and graphics state so future launches can pre-compile
/// it before starting the title.
pub(crate) fn note(p: &Pending) {
    if p.shaders.is_empty() {
        return;
    }
    if !p.shaders.iter().all(|s| stage_code(s.stage).is_some()) {
        return;
    }
    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let store = guard.get_or_insert_with(|| Store {
        loaded_disk: false,
        entries: HashMap::new(),
    });
    if store.entries.len() >= MAX_BLUEPRINTS || store.entries.contains_key(&p.key) {
        return;
    }
    let graphics = p.graphics.as_deref().map(GraphicsState::encode);
    store.entries.insert(
        p.key.clone(),
        Entry {
            shaders: p.shaders.clone(),
            graphics,
        },
    );
    CHANGED.store(true, Ordering::Relaxed);
}

fn encode_entries(entries: &HashMap<String, Entry>) -> Vec<u8> {
    // Deduplicate shader containers by `(stage_code, full blake3 hash)`.
    let mut shader_ids: HashMap<(u8, [u8; 32]), u32> = HashMap::new();
    let mut shaders: Vec<(u8, &[u8])> = Vec::new();
    let mut records: Vec<(Vec<u32>, Option<&[u8]>)> = Vec::with_capacity(entries.len());

    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort_unstable();

    for key in keys {
        let entry = &entries[key];
        let mut indices = Vec::with_capacity(entry.shaders.len());
        let mut valid = true;
        for s in &entry.shaders {
            let Some(code) = stage_code(s.stage) else {
                valid = false;
                break;
            };
            let hash = *blake3::hash(&s.container).as_bytes();
            let id = *shader_ids.entry((code, hash)).or_insert_with(|| {
                let next = shaders.len() as u32;
                shaders.push((code, &s.container));
                next
            });
            indices.push(id);
        }
        if valid && !indices.is_empty() {
            records.push((indices, entry.graphics.as_deref()));
        }
    }

    let mut out = Vec::with_capacity(16 + shaders.len() * 4096 + records.len() * 512);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(shaders.len() as u32).to_le_bytes());
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for (code, bytes) in shaders {
        out.push(code);
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    for (indices, graphics) in records {
        out.push(indices.len() as u8);
        for id in indices {
            out.extend_from_slice(&id.to_le_bytes());
        }
        match graphics {
            Some(g) => {
                out.push(1);
                out.extend_from_slice(&(g.len() as u32).to_le_bytes());
                out.extend_from_slice(g);
            }
            None => out.push(0),
        }
    }
    out
}

struct DecodedBlueprint {
    key: String,
    shaders: Vec<Arc<Shader>>,
    graphics_raw: Option<Vec<u8>>,
}

fn decode_entries(bytes: &[u8]) -> Option<Vec<DecodedBlueprint>> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn byte(&mut self) -> Option<u8> {
            Some(self.take(1)?[0])
        }
        fn u32(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
    }
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC {
        return None;
    }
    let shader_count = r.u32()? as usize;
    let record_count = r.u32()? as usize;
    if shader_count > 65_536 || record_count > MAX_BLUEPRINTS {
        return None;
    }
    let mut shaders = Vec::with_capacity(shader_count);
    for _ in 0..shader_count {
        let stage = stage_name(r.byte()?)?;
        let len = r.u32()? as usize;
        let container = r.take(len)?;
        shaders.push(super::shader(stage, container));
    }
    let mut out = Vec::with_capacity(record_count);
    for _ in 0..record_count {
        let count = usize::from(r.byte()?);
        if count == 0 || count > 8 {
            return None;
        }
        let mut p_shaders = Vec::with_capacity(count);
        for _ in 0..count {
            let id = r.u32()? as usize;
            p_shaders.push(shaders.get(id)?.clone());
        }
        let has_graphics = r.byte()?;
        let (graphics, graphics_raw) = match has_graphics {
            0 => (None, None),
            1 => {
                let len = r.u32()? as usize;
                let raw = r.take(len)?;
                let decoded = GraphicsState::decode(raw)?;
                (Some(decoded), Some(raw.to_vec()))
            }
            _ => return None,
        };
        let key = entry_key(&p_shaders, graphics.as_ref());
        out.push(DecodedBlueprint {
            key,
            shaders: p_shaders,
            graphics_raw,
        });
    }
    Some(out)
}

/// Saves newly recorded blueprints to `dir/early-blueprints.bin`, preserving
/// any blueprints already on disk from earlier runs.
pub(crate) fn save(dir: &Path) {
    if !CHANGED.swap(false, Ordering::Relaxed) {
        return;
    }
    let path = dir.join(BLUEPRINTS_FILE);
    let existing = {
        let guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
        let loaded = guard.as_ref().is_some_and(|s| s.loaded_disk);
        if !loaded {
            std::fs::read(&path).ok().and_then(|b| decode_entries(&b))
        } else {
            None
        }
    };
    let bytes = {
        let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
        let store = guard.get_or_insert_with(|| Store {
            loaded_disk: false,
            entries: HashMap::new(),
        });
        if let Some(prev) = existing {
            for bp in prev {
                if store.entries.len() >= MAX_BLUEPRINTS {
                    break;
                }
                store.entries.entry(bp.key).or_insert(Entry {
                    shaders: bp.shaders,
                    graphics: bp.graphics_raw,
                });
            }
            store.loaded_disk = true;
        }
        if store.entries.is_empty() {
            return;
        }
        encode_entries(&store.entries)
    };
    let size = bytes.len();
    match super::library::write_atomically(&path, &bytes) {
        Ok(()) => tracing::info!(bytes = size, "pipeline blueprints saved"),
        Err(e) => {
            CHANGED.store(true, Ordering::Relaxed);
            tracing::warn!(error = %e, "pipeline blueprints not saved");
        }
    }
}

fn enabled() -> bool {
    std::env::var_os("VICTORY_PRECOMPILE").is_none_or(|v| v != "0")
}

fn worker_count() -> usize {
    std::env::var("VICTORY_PRECOMPILE_WORKERS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, 64))
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(4, |n| n.get().saturating_sub(2).clamp(2, 14))
        })
}

/// Runs the pre-launch shader & host pipeline compilation pass before the
/// title's entry point starts.
pub(crate) fn run() {
    if !enabled() {
        return;
    }
    let Some(dir) = super::library::cache_dir() else {
        return;
    };
    let path = dir.join(BLUEPRINTS_FILE);
    let Ok(raw) = std::fs::read(&path) else {
        println!(
            "precompile     no saved blueprints yet (capturing this run for instant pre-launch compilation next time)"
        );
        return;
    };
    let Some(blueprints) = decode_entries(&raw) else {
        tracing::warn!(path = %path.display(), "pipeline blueprints unreadable; skipping precompile");
        return;
    };
    if blueprints.is_empty() {
        return;
    }
    // Seed the in-memory store so an early exit never loses existing blueprints.
    {
        let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
        let store = guard.get_or_insert_with(|| Store {
            loaded_disk: true,
            entries: HashMap::new(),
        });
        store.loaded_disk = true;
        for bp in &blueprints {
            if store.entries.len() >= MAX_BLUEPRINTS {
                break;
            }
            store.entries.entry(bp.key.clone()).or_insert_with(|| Entry {
                shaders: bp.shaders.clone(),
                graphics: bp.graphics_raw.clone(),
            });
        }
    }

    // Initialise the host device and view-limit probe so shader cache keys
    // match live gameplay bit-for-bit.
    if crate::host::host().is_none() {
        return;
    }
    crate::descriptor::host::probe_view_limit();

    let total = blueprints.len();
    let threads = worker_count().min(total).max(1);
    let loaded0 = super::library::LOADED.load(Ordering::Relaxed);
    let made0 = super::library::MADE.load(Ordering::Relaxed);

    println!(
        "precompile     checking {total} shaders & pipelines on {threads} threads..."
    );
    let began = Instant::now();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);

    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(bp) = blueprints.get(i) else {
                        break;
                    };
                    let graphics = bp
                        .graphics_raw
                        .as_deref()
                        .and_then(GraphicsState::decode);
                    if HostPipeline::new(&bp.shaders, graphics.as_ref()).is_none() {
                        skipped.fetch_add(1, Ordering::Relaxed);
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        // Live console progress bar while workers compile.
        loop {
            let finished = done.load(Ordering::Relaxed);
            let cached = super::library::LOADED.load(Ordering::Relaxed).saturating_sub(loaded0);
            let compiled = super::library::MADE.load(Ordering::Relaxed).saturating_sub(made0);
            let elapsed = began.elapsed().as_secs_f64();
            let pct = (finished * 100) / total;
            let bars = (finished * 20) / total;
            let rate = if elapsed > 0.25 {
                finished as f64 / elapsed
            } else {
                0.0
            };
            let eta = if rate > 0.1 && finished < total {
                format!("{:.0}s", (total - finished) as f64 / rate)
            } else {
                "--".to_owned()
            };
            print!(
                "\rprecompile     [{}{}] {finished}/{total} ({pct:3}%) | {cached} cached | {compiled} compiled | {rate:.1}/s | ETA {eta}   ",
                "#".repeat(bars),
                "-".repeat(20 - bars),
            );
            let _ = std::io::stdout().flush();
            if finished >= total {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });

    let elapsed = began.elapsed().as_secs_f64();
    let cached = super::library::LOADED.load(Ordering::Relaxed).saturating_sub(loaded0);
    let compiled = super::library::MADE.load(Ordering::Relaxed).saturating_sub(made0);
    let skipped_n = skipped.load(Ordering::Relaxed);
    println!(
        "\rprecompile     {total}/{total} ready ({cached} cached, {compiled} compiled, {skipped_n} skipped) in {elapsed:.1}s                    "
    );
    tracing::info!(
        total,
        cached,
        compiled,
        skipped = skipped_n,
        seconds = elapsed,
        threads,
        "pre-launch shader & pipeline compilation finished"
    );
    if compiled > 0 {
        println!("precompile     saving compiled pipeline library...");
        super::library::save(true);
        println!("precompile     pipeline library saved — launching game!");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    #[test]
    fn blueprints_round_trip_with_deduped_shaders_and_exact_graphics_state() {
        let vs = super::super::shader("vertex", b"fake-vs-container-bytes-0001");
        let ps1 = super::super::shader("pixel", b"fake-ps-container-bytes-0002");
        let ps2 = super::super::shader("pixel", b"fake-ps-container-bytes-0003");
        let cs = super::super::shader("compute", b"fake-cs-container-bytes-0004");

        let mut g = GraphicsState::default();
        g.targets.NumRenderTargets = 1;
        g.targets.RTFormats[0] = DXGI_FORMAT_R16G16B16A16_FLOAT;
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        let expected_desc = g.describe();

        let p1 = Pending::new(vec![vs.clone(), ps1.clone()], Some(Box::new(g)));
        let mut g2 = GraphicsState::default();
        g2.targets.NumRenderTargets = 1;
        g2.targets.RTFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
        g2.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        let expected_desc2 = g2.describe();
        let p2 = Pending::new(vec![vs.clone(), ps2.clone()], Some(Box::new(g2)));
        let p3 = Pending::new(vec![cs.clone()], None);

        let mut map = HashMap::new();
        for p in [&p1, &p2, &p3] {
            map.insert(
                p.key.clone(),
                Entry {
                    shaders: p.shaders.clone(),
                    graphics: p.graphics.as_deref().map(GraphicsState::encode),
                },
            );
        }
        let encoded = encode_entries(&map);
        // 4 unique shaders (vs shared by p1 & p2), 3 pipeline records.
        assert_eq!(&encoded[0..4], MAGIC);
        assert_eq!(u32::from_le_bytes(encoded[4..8].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(encoded[8..12].try_into().unwrap()), 3);

        let decoded = decode_entries(&encoded).expect("valid blueprint blob");
        assert_eq!(decoded.len(), 3);
        let by_key: HashMap<String, DecodedBlueprint> =
            decoded.into_iter().map(|d| (d.key.clone(), d)).collect();
        assert_eq!(
            GraphicsState::decode(by_key[&p1.key].graphics_raw.as_deref().unwrap())
                .unwrap()
                .describe(),
            expected_desc
        );
        assert_eq!(
            GraphicsState::decode(by_key[&p2.key].graphics_raw.as_deref().unwrap())
                .unwrap()
                .describe(),
            expected_desc2
        );
        assert!(by_key[&p3.key].graphics_raw.is_none());
        assert_eq!(by_key[&p3.key].shaders[0].stage, "compute");
        assert_eq!(by_key[&p3.key].shaders[0].container, b"fake-cs-container-bytes-0004");
    }
}
