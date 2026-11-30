//! The lists of submissions sent ahead go to the card from a thread of their
//! own (`VICTORY_SEND_THREAD=1`; unset or `0`: the submitting thread makes
//! those calls itself, as before).
//!
//! Profile prof-main (2026-11-30, the boat, release build, RTX 5070): the
//! submitting thread was busy in every one of its samples, and a tenth of its
//! time was inside `ExecuteCommandLists` and `Signal` (the runtime and the
//! driver) for the 37 submissions of a frame, while the card stood idle about
//! 15 ms a frame waiting for it. Those calls only put work on the queue: the
//! next submission's write-watch asking, refreshes and sends do not need them
//! made. With the switch the submitting thread hands the lists and the fence
//! value behind them to this thread and goes on with the next submission.
//!
//! What keeps the queue's order, which is all that changes:
//!
//! - Everything else that goes to the queue goes through [`Sender::held`]
//!   (`Host::queue`): it takes the sending lock and first makes, on the
//!   caller's thread, every call handed over before it. A call made through
//!   it lands behind everything handed over before it and ahead of
//!   everything handed over after, as when the submitting thread made the
//!   calls itself. The queue is reached no other way (`Host` holds it only
//!   inside the sender).
//! - The host fence's values are taken under the submission lock and handed
//!   over in that order; a signal made through [`Sender::held`] comes behind
//!   the ones handed over before it. They reach the queue rising.
//! - What is handed over is made in the order given, by whoever holds the
//!   sending lock: this thread, or a caller of [`Sender::held`].
//! - Whoever waits for a value handed over waits for the fence, which this
//!   thread reaches by itself: it takes only the sending lock and its own
//!   line, and runs nothing of anyone else's while holding them.
//! - The lists stay alive in what is handed over until they are on the
//!   queue; their host lists, upload memory and tables are kept by their
//!   flight until it lands, which needs the fence, so after.
//!
//! The present goes through [`Sender::held`] too (`Host::present` empties the
//! line before the swap chain's `Present`), so frame generation and the
//! overlay, which go to the queue inside it, stay behind the frame's lists.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, OnceLock};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue};

use super::Host;

/// Whether submissions sent ahead go to the queue from the sending thread
/// (`VICTORY_SEND_THREAD=1`; read here, once).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_SEND_THREAD").is_some_and(|v| v == "1"))
}

/// The lists of one submission sent ahead and the value of the host fence
/// signalled behind them.
pub(super) struct Lists {
    pub(super) lists: Vec<Option<ID3D12CommandList>>,
    /// Where another call on the queue begins (the parts of a submission go
    /// to the queue in calls of their own, `Host::submit`).
    pub(super) cuts: Vec<usize>,
    pub(super) value: u64,
    /// The kind of the title's queue it came from (`crate::queue`: 0 the
    /// graphics queue, 2 a compute queue), [`OURS`] for a list of ours (the
    /// present's copy), for [`times`].
    pub(super) kind: u32,
}

/// [`Lists::kind`] of a submission of ours.
pub(super) const OURS: u32 = u32::MAX;

thread_local! {
    /// The kind of the title's queue whose submission this thread is
    /// sending (`crate::queue::behind` sets it around its call), for
    /// [`times`].
    static KIND: std::cell::Cell<u32> = const { std::cell::Cell::new(OURS) };
}

/// Runs `f` with the submissions it sends counted as coming from a queue
/// of kind `kind`.
pub(crate) fn as_kind<T>(kind: u32, f: impl FnOnce() -> T) -> T {
    let before = KIND.with(|k| k.replace(kind));
    let out = f();
    KIND.with(|k| k.set(before));
    out
}

/// The kind [`as_kind`] set on this thread.
pub(super) fn kind() -> u32 {
    KIND.with(std::cell::Cell::get)
}

// SAFETY: closed D3D12 command lists are free-threaded for execution; these
// are closed, and only executed, by one thread at a time (under the sending
// lock).
unsafe impl Send for Lists {}

/// The host's queue and what was handed over for it and not yet sent.
pub(crate) struct Sender {
    queue: ID3D12CommandQueue,
    /// Handed over, in order, not yet on the queue.
    line: Mutex<VecDeque<Lists>>,
    /// Told when something joins [`Sender::line`].
    more: Condvar,
    /// Held while calls are made on the queue.
    sending: Mutex<()>,
    started: Once,
    /// Whether the sending thread was made.
    runs: AtomicBool,
    /// With [`times`]: the stamps, used under the sending lock.
    stamps: Mutex<Option<Stamps>>,
}

/// The queue, with everything handed over before already on it, and the
/// sending lock held until this is dropped: nothing else goes to the queue
/// meanwhile.
pub(crate) struct Held<'a> {
    _sending: MutexGuard<'a, ()>,
    queue: &'a ID3D12CommandQueue,
}

impl std::ops::Deref for Held<'_> {
    type Target = ID3D12CommandQueue;
    fn deref(&self) -> &ID3D12CommandQueue {
        self.queue
    }
}

impl Sender {
    pub(super) fn new(queue: ID3D12CommandQueue) -> Self {
        Self {
            queue,
            line: Mutex::new(VecDeque::new()),
            more: Condvar::new(),
            sending: Mutex::new(()),
            started: Once::new(),
            runs: AtomicBool::new(false),
            stamps: Mutex::new(None),
        }
    }

    /// The queue for a call of the caller's own: what was handed over goes
    /// first, then the caller's call, and nothing else comes between while
    /// the answer is held. Not to be held across a wait for the card, nor
    /// asked for again while held (the lock is not taken twice).
    pub(super) fn held<'a>(&'a self, host: &Host) -> Held<'a> {
        let sending = self.sending.lock().unwrap_or_else(|e| e.into_inner());
        self.empty(host);
        Held { _sending: sending, queue: &self.queue }
    }

    /// Puts `lists` on the queue: from the sending thread with the switch,
    /// at once without it. Called under the submission lock, so what is
    /// handed over is in the order of the fence's values.
    pub(super) fn send(&self, host: &Host, lists: Lists) {
        // The sending thread serves the host of the process (`host()`); any
        // other (none is made today) sends at once.
        let ours = super::host().is_some_and(|h| std::ptr::eq(&h.sender, self));
        if !on() || !ours || !self.start() {
            let _sending = self.held(host);
            self.make(host, lists);
            return;
        }
        self.line.lock().unwrap_or_else(|e| e.into_inner()).push_back(lists);
        self.more.notify_one();
    }

    /// Everything handed over goes to the queue, in order. The caller holds
    /// the sending lock.
    fn empty(&self, host: &Host) {
        loop {
            let next = self.line.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
            match next {
                Some(lists) => self.make(host, lists),
                None => break,
            }
        }
    }

    /// Starts the sending thread once; whether it runs.
    fn start(&self) -> bool {
        self.started.call_once(|| {
            let made = std::thread::Builder::new().name("victory-send".into()).spawn(|| {
                // (What it sends is what the card waits for, as the
                // submitting thread's work is.)
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
                // SAFETY: our own thread.
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
                crate::cores::keep_on_fast_cores("victory-send");
                // The host is made before anything is sent ahead.
                if let Some(host) = super::host() {
                    host.sender.serve(host);
                }
            });
            match made {
                Ok(_) => self.runs.store(true, Ordering::Release),
                Err(e) => tracing::warn!(error = %e, "no sending thread (VICTORY_SEND_THREAD=1): the submitting thread sends"),
            }
        });
        self.runs.load(Ordering::Acquire)
    }

    /// The sending thread: whatever is handed over goes to the queue, in
    /// order, as soon as the sending lock can be had.
    fn serve(&self, host: &Host) {
        loop {
            {
                let mut line = self.line.lock().unwrap_or_else(|e| e.into_inner());
                while line.is_empty() {
                    line = self.more.wait(line).unwrap_or_else(|e| e.into_inner());
                }
            }
            // A caller of `held` may have sent it meanwhile: then `empty`
            // finds nothing.
            let _sending = self.sending.lock().unwrap_or_else(|e| e.into_inner());
            self.empty(host);
        }
    }
}

impl Sender {
    /// The calls for one submission sent ahead, as `Host::submit` made
    /// them: its parts in calls of their own, the fence's signal behind
    /// them. The caller holds the sending lock.
    fn make(&self, host: &Host, lists: Lists) {
        let queue = &self.queue;
        let Lists { lists, cuts, value, kind } = lists;
        // With [`times`]: a stamp ahead of the lists and one behind them.
        let stamp = if times() {
            let mut stamps = self.stamps.lock().unwrap_or_else(|e| e.into_inner());
            if stamps.is_none() {
                *stamps = Stamps::new(host, queue);
            }
            stamps.as_mut().and_then(|stamps| {
                stamps.landed(host);
                stamps.take(value, kind)
            })
        } else {
            None
        };
        // SAFETY: closed lists; the fence is ours.
        let signalled = unsafe {
            if let Some((ahead, _)) = &stamp {
                queue.ExecuteCommandLists(&[Some(ahead.clone())]);
            }
            let mut from = 0;
            for to in cuts.into_iter().chain([lists.len()]) {
                queue.ExecuteCommandLists(&lists[from..to]);
                from = to;
            }
            if let Some((_, behind)) = &stamp {
                queue.ExecuteCommandLists(&[Some(behind.clone())]);
            }
            queue.Signal(&host.fence, value)
        };
        host.sent_on(queue);
        if let Err(e) = signalled {
            super::fail(format_args!("a submission sent ahead could not be followed by a signal ({e})"));
        }
    }
}

/// Whether the card's time is measured by the title's queue the submissions
/// came from (`VICTORY_GPU_QUEUE_TIMES=1`; off by default; read here,
/// once): a timestamp on the card ahead of each submission sent ahead and
/// one behind it, read back once its fence is reached, summed by kind and
/// said on the relay's lines. On one queue the submissions run one after
/// another, so each one's time is its own: what moving the compute queues'
/// work beside the graphics queue's could take off the frame.
fn times() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_GPU_QUEUE_TIMES"))
}

/// Pairs of stamps in the ring.
const PAIRS: usize = 512;

/// [`times`]: the query heap, its read-back buffer, and for each pair of
/// slots two closed lists that stamp them (recorded once, sent again each
/// time the pair comes round, after the card has run it).
struct Stamps {
    _heap: windows::Win32::Graphics::Direct3D12::ID3D12QueryHeap,
    _back: windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    _allocators: Vec<windows::Win32::Graphics::Direct3D12::ID3D12CommandAllocator>,
    /// The mapping of `back`: two ticks a pair.
    data: *const u64,
    lists: Vec<(ID3D12CommandList, ID3D12CommandList)>,
    /// Pairs sent and not read yet: the pair, the fence value behind it,
    /// the kind.
    pending: VecDeque<(usize, u64, u32)>,
    busy: Vec<bool>,
    next: usize,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a mapping of `back`,
// read under the sending lock only.
unsafe impl Send for Stamps {}

/// [`times`] since the last line: ticks and submissions for the graphics
/// queue, the compute queues and ours; submissions not stamped (the ring
/// was full).
static TIMES: [std::sync::atomic::AtomicU64; 7] = [const { std::sync::atomic::AtomicU64::new(0) }; 7];
/// The card's timestamp ticks a second.
static FREQUENCY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Stamps {
    fn new(host: &Host, queue: &ID3D12CommandQueue) -> Option<Self> {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::core::Interface;
        let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let made = (|| -> windows::core::Result<Self> {
            // SAFETY: plain creations on our device; the mapping is of a
            // read-back buffer kept with it.
            unsafe {
                FREQUENCY.store(queue.GetTimestampFrequency()?, Ordering::Relaxed);
                let mut heap: Option<ID3D12QueryHeap> = None;
                host.device.CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: (2 * PAIRS) as u32, NodeMask: 0 },
                    &mut heap,
                )?;
                let heap = heap.ok_or_else(fail)?;
                let mut back: Option<ID3D12Resource> = None;
                host.device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: (16 * PAIRS) as u64,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut back,
                )?;
                let back = back.ok_or_else(fail)?;
                let mut data = std::ptr::null_mut();
                back.Map(0, None, Some(&mut data))?;
                let mut allocators = Vec::with_capacity(PAIRS);
                let mut lists = Vec::with_capacity(PAIRS);
                for k in 0..PAIRS {
                    let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let ahead: ID3D12GraphicsCommandList =
                        host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                    ahead.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * k) as u32);
                    ahead.Close()?;
                    let behind: ID3D12GraphicsCommandList =
                        host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                    behind.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * k + 1) as u32);
                    behind.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * k) as u32, 2, &back, (16 * k) as u64);
                    behind.Close()?;
                    allocators.push(allocator);
                    lists.push((ahead.cast()?, behind.cast()?));
                }
                Ok(Stamps {
                    _heap: heap,
                    _back: back,
                    _allocators: allocators,
                    data: data.cast::<u64>(),
                    lists,
                    pending: VecDeque::new(),
                    busy: vec![false; PAIRS],
                    next: 0,
                })
            }
        })();
        match made {
            Ok(stamps) => Some(stamps),
            Err(e) => {
                tracing::warn!(error = %e, "no stamps for the card's time by queue (VICTORY_GPU_QUEUE_TIMES)");
                None
            }
        }
    }

    /// Reads the pairs whose submissions the card has run.
    fn landed(&mut self, host: &Host) {
        // SAFETY: a plain query.
        let completed = unsafe { host.fence.GetCompletedValue() };
        while let Some(&(k, value, kind)) = self.pending.front() {
            if value > completed {
                break;
            }
            self.pending.pop_front();
            self.busy[k] = false;
            // SAFETY: the mapping holds two ticks for each pair; the card
            // resolved this pair before the fence's value behind it.
            let (began, ended) = unsafe { (self.data.add(2 * k).read_volatile(), self.data.add(2 * k + 1).read_volatile()) };
            let at = match kind {
                0 => 0,
                OURS => 4,
                _ => 2,
            };
            TIMES[at].fetch_add(ended.saturating_sub(began), Ordering::Relaxed);
            TIMES[at + 1].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A free pair for a submission whose fence value is `value`.
    fn take(&mut self, value: u64, kind: u32) -> Option<(ID3D12CommandList, ID3D12CommandList)> {
        let k = self.next;
        if self.busy[k] {
            TIMES[6].fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.next = (k + 1) % PAIRS;
        self.busy[k] = true;
        self.pending.push_back((k, value, kind));
        Some(self.lists[k].clone())
    }
}

/// For the relay's lines: [`times`] since the last one.
pub(super) fn line(frames: f64) {
    if !times() || frames <= 0.0 {
        return;
    }
    let t: Vec<u64> = TIMES.iter().map(|t| t.swap(0, Ordering::Relaxed)).collect();
    let per_ms = FREQUENCY.load(Ordering::Relaxed) as f64 / 1000.0;
    if per_ms <= 0.0 {
        return;
    }
    let ms = |i: usize| t[i] as f64 / per_ms / frames;
    let n = |i: usize| t[i] as f64 / frames;
    tracing::info!(
        "the card's time per frame by the title's queue (VICTORY_GPU_QUEUE_TIMES): graphics {:.1} ms in {:.1} submissions, \
         compute {:.1} ms in {:.1}, ours {:.1} ms in {:.1}; {:.1} not stamped",
        ms(0),
        n(1),
        ms(2),
        n(3),
        ms(4),
        n(5),
        n(6)
    );
}
