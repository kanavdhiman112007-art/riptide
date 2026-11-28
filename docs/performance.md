# Performance

Where Riptide's frame rate stands, what limits it and what was tried. Every
figure here is from one PC (below), the Series S profile, ray tracing off,
frame generation off, a release build started from the launcher with its
default settings, unless a line says otherwise.

## The PC

| Part | Configuration |
|---|---|
| CPU | AMD Ryzen 7 5700X, 8 cores and 16 threads |
| GPU | NVIDIA GeForce RTX 5070, 12 GB, driver 610.88 |
| RAM | 32 GB, with a 32 GB page file |
| Display | 2560 × 1440, 200 Hz |
| OS | Windows 11 Pro, build 26300 |

## Frame rate

Measured from the game's once-a-second frame lines while in the world (more
than 200 draws a frame), on build `e62463c6` (2026-11-28).

| Where | Median fps |
|---|---|
| The test route (prison yard, the ride out, the boat) | 20.5-21.4 |
| The boat section on its own | 24.0-24.6 |
| Light scenes | 26.6 |
| Middle scenes | 23.3 |
| Heavy scenes | 17.8 |

The game holds about 23 GB of RAM and about 7.6 GB of video memory on this
profile. With less free RAM than that, Windows pages part of it out and frames
stall.

## What limits it

A release profile (`VICTORY_PROFILE`, see below) of the same build:

- The process keeps about 9 of the 16 logical CPUs busy. The submission thread,
  which prepares the GPU's work in order, is the busiest: 36 ms of work a frame
  in light scenes, 40 ms in middle ones and 47 ms in heavy ones.
- About 31 ms of every frame is a fixed cost, whatever the scene.
- The card is 62-73% busy. The game waits for its GPU results to land: the
  card runs the work, a copy queue fetches what it wrote (`VICTORY_RELAY=2`
  with `VICTORY_RELAY_COPY=1`, both on by default), and the CPU merges it back
  into game memory. Only then do the game's waits on that work end.

Taking work off the submission thread no longer raises the frame rate on its
own: `VICTORY_WIDE_THREADS=7` cut its work from 38.6 to 35.7 ms a frame with no
change in fps. So something else gates the frame, most likely that round trip.
The next step is measuring where a frame's time goes between the submission
thread, the card and the round trip, and then changing what gates it. Not
tried on this PC yet: uploading changed memory on a copy queue of its own
(`VICTORY_UP_QUEUE=1`).

## What was changed for speed

In the order it landed (details in [Riptide changes](riptide-changes.md)):

1. **No buffer-creation storm** (`116f92a8`). Scratch memory and read-back
   buffers are pooled instead of created on the list threads. Creating them took
   the NVIDIA driver's device lock, which the submission thread then waited for.
   In a profile, upload-buffer creation fell from 8,473 samples to 291 and
   read-back creation from 5,562 to 3.
2. **A cheaper submission thread** (`e62463c6`). Card copies that nothing
   touched since the last scan are skipped. Command lists that were never
   recorded into are not reset. A second, ungated Reflex sleep after each
   present is gone.
3. **Run-ahead and threads.** The launcher's defaults: one frame of run-ahead
   (`VICTORY_SUBMIT_FRAMES=2`, about 4% more frames for one frame of input
   delay), 4 land threads, 3 pipeline workers.

## Tried and dropped

Measured on this PC and not kept, because the frame rate did not move or the
picture broke:

- mimalloc as the allocator.
- Spreading asks over more threads, spinning the wide-copy threads, other join
  sizes (32 and 256).
- Not waiting for card memory to be made resident
  (`VICTORY_WAIT_RESIDENT_CARD=0`).
- Texture size caps (`VICTORY_TEXTURE_MAX_SIDE`): no change in video memory on a
  12 GB card, and a softer picture.
- A longer list of shaders run in their 64-lane form: white blotches and slower.
- A frame rate cap of 20 fps (`VICTORY_FRAME_INTERVAL_MS=50`) that an old
  launcher script set.

## Measuring

The launcher's **Home** page shows the frame rate and draws a frame while a run
is going, read from the run log (`logs\last-run.log` beside the launcher by
default). Each line of the form

```
INFO victory_gpu::host: 22.3 fps, 44.8 ms/frame (38.9 preparing: ...), 1116 draws/frame, dropped 9 without a host pipeline ...
```

(shortened) is one second of play. For a median, take the lines with more than 200 draws a
frame (fewer means menus or loading).

`VICTORY_PROFILE=<from>,<to>,<ms>,<file>` samples the stacks of the busiest
threads every `<ms>` milliseconds between second `<from>` and second `<to>` of
the run, and writes them, counted, to `<file>` (the format is described at the
top of `crates/victory-loader/src/profile.rs`). It works in release builds.
Profile release builds: the diagnostics build counts every allocation, which
inflates the allocator's share.
