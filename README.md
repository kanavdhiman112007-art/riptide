# Riptide

Riptide runs an Xbox Series title natively on Windows, from files you supply,
through [VIctory](https://github.com/Marvisak/VIctory), a compatibility layer:
it loads the console executable, answers its system calls and translates its
GPU work to Direct3D 12. It comes with a launcher that sets everything up for
your PC. This tree is tuned on a mid-range PC (an RTX 5070 with 12 GB, a Ryzen 7
5700X and 32 GB of RAM) toward one goal: the open world at 30 frames a second,
with the picture right.

**No game files, code or assets are in this repository.** You need your own
copy of the game. Riptide is not affiliated with or endorsed by the game's
developer or publisher.

## Status

- **It plays.** On the Series S profile the prologue runs from the prison
  through the boat section, played by hand.
- **It is not fast enough yet.** 20.5-21.4 fps at the median over the test
  route and 24.0-24.6 fps in the boat section, short of the 30 fps goal.
  Details and what limits it: [performance](docs/performance.md).
- **It needs memory.** About 23 GB of RAM and 7.6 GB of video memory.
- **Frame generation is off by default.** It lights faces wrong for now (see
  [known problems](#known-problems)).

## Requirements

To play:

- Windows 10 or 11, 64-bit.
- A CPU with AVX2. Tested on 8 cores and 16 threads.
- A Direct3D 12 GPU with shader model 6.6 and mesh shaders. Tested on an NVIDIA
  GeForce RTX 5070 (12 GB).
- 32 GB of RAM and a page file of at least 32 GB.
- Your own dump of the title.
- For DLSS: an NVIDIA RTX card and the DLLs of the
  [NVIDIA Streamline SDK](https://github.com/NVIDIAGameWorks/Streamline)
  (`sl.interposer.dll` and the DLSS plug-ins). DLSS 4.5 Dynamic frame
  generation needs Streamline 2.14 or later and an RTX 50 series card.

To build:

- [Rust](https://rustup.rs) for **MSVC** (`x86_64-pc-windows-msvc`). The version
  is pinned in `rust-toolchain.toml` and installed on the first build.
- The Visual Studio Build Tools with **Desktop development with C++** (the MSVC
  compiler and a Windows SDK).

## Build

From a clone of this repository:

```powershell
cargo build --release --locked -p victory -p victory-launcher -p victory-autoconfig
```

This writes `victory.exe`, `riptide-launcher.exe` and `riptide-autoconfig.exe`
to `target\release`. If the build fails with `dlltool.exe: program not found`,
Rust is set up for the GNU toolchain: [troubleshooting](docs/troubleshooting.md#building)
shows how to switch to MSVC.

## Play

1. Start `target\release\riptide-launcher.exe` (or `Play-VIctory.cmd` in the
   repository root).
2. On **Home**, choose **Configure for this PC**. It sets threads, video memory
   and DLSS from your CPU, GPU, memory and display.
3. Under **Game files**, choose your copy's executable. For DLSS, choose the
   folder with the Streamline DLLs (by default, a `streamline` folder beside
   `victory.exe`). To reuse shaders you already translated, choose their cache.
4. Choose **Play**.

The first start translates every shader and compiles every pipeline before the
game opens. That takes a few minutes, once per translator version and driver.
**Home** shows the progress, then loading, menus, and the frame rate in game.
If the game stops with an error, **Home** shows it, and the whole log is in
`logs\last-run.log` beside the launcher.

Settings save as you change them, to `launcher-settings.toml` beside the
launcher. The pages:

| Page | What it sets |
|---|---|
| **Graphics** | Console profile, borderless full screen, the performance overlay, DLSS Super Resolution, frame generation, ray-traced indirect lighting, ambient light |
| **Performance** | Frame rate cap (the game's 30 or its 40 fps mode), run-ahead, compiling shaders before the start, CPU threads and priority, pipeline workers, video memory budgets |
| **Game files** | The game, `victory.exe`, Streamline, the shader cache, saved games, the run log |
| **Advanced** | The water fixes, Reflex sleep, the DLSS model preset, the wave64 shader list, the game's console window, and any `VICTORY_*` override |

While the game runs, **F11** or **Alt+Enter** switches between full screen and a
window.

### Options

| Command | What it does |
|---|---|
| `riptide-launcher.exe --play` | Start the game as soon as the launcher opens |
| `riptide-launcher.exe --page graphics` | Open on another page (`performance`, `files`, `advanced`) |
| `riptide-autoconfig.exe --preview` | Show what auto-configuration would set, without saving |
| `riptide-autoconfig.exe` | Write the settings for this PC (keeps file locations and overrides) |
| `--settings FILE` | Use another settings file (both programs) |

### Without the launcher

`victory.exe` can be run directly. Copy `victory.example.toml` to
`victory.toml` and set your paths in it (outside the repository), then:

```powershell
.\target\release\victory.exe shaders                 # translate every shader once
.\target\release\victory.exe warm --used             # compile the pipelines earlier runs used
.\target\release\victory.exe run <game executable> --console series-s --execute
```

`victory.exe --help` lists every command. The launcher's defaults are only a set
of `VICTORY_*` variables; each is described in a comment where the code reads
it. `scripts\play.ps1` is the older script from Vice-Tay, for diagnostics
builds (`cargo build --locked --profile diag -p victory --features diagnostics`)
with the performance panel (**F3**).

## Known problems

- **Frame rate.** 17.8 fps in heavy scenes, 26.6 in light ones. The game waits
  for its GPU results to be copied back into its memory before it goes on, and
  the thread that prepares the GPU's work is busy for most of each frame. Which
  of the two gates the frame is being measured
  ([performance](docs/performance.md)).
- **Frame generation.** With it on, sunlit skin shows a flat white patch, and it
  only runs while the game window has focus. It is off by default.
- **Sky.** Square blocks show in parts of the sky.
- **Missing effects.** A draw whose pipeline is not compiled yet is skipped (the
  log's `dropped ... without a host pipeline`), so an effect can be missing until
  its pipeline is ready. Compiling before the start keeps this rare.
- **Ray tracing.** Ray-traced indirect lighting is off by default. On, it takes
  the test PC from about 21 to 12-14 fps.
- **Memory.** About 23 GB of RAM. With less free memory, Windows pages part of
  it out and frames stall. Cards with 8 GB of video memory are not tested.
- **Picture.** The Series S profile renders for a 1080p screen and DLSS scales
  it up, so it is softer than native resolution on a larger display.

More: [troubleshooting](docs/troubleshooting.md).

## Documentation

| Page | What it covers |
|---|---|
| [docs/performance.md](docs/performance.md) | Measured frame rates, what limits them, what was tried |
| [docs/troubleshooting.md](docs/troubleshooting.md) | Build errors, start-up, picture and frame-rate problems |
| [docs/riptide-changes.md](docs/riptide-changes.md) | What Riptide adds to Vice-Tay, commit by commit |
| [docs/architecture.md](docs/architecture.md) | How the layer works |
| [docs/replay.md](docs/replay.md) | Recording one frame and running it again |
| [docs/asset-policy.md](docs/asset-policy.md) | What may and may not be committed |
| [docs/credits.md](docs/credits.md) | Everyone with a commit in this history |
| [docs/history/](docs/history/README.md) | Records inherited from earlier trees (other PCs, other builds) |

## How this tree is built

Riptide builds on [Vice-Tay](https://github.com/TaynanGT/Vice-Tay) and carries
its history. Vice-Tay started from codec-d/cool_fox (now taken down), which is
[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)
with work for NVIDIA cards on top, itself built on
[fxceless/victory-fork](https://github.com/fxceless/victory-fork) and
[VIctory](https://github.com/Marvisak/VIctory). On top of Vice-Tay, Riptide adds
the launcher and auto-configuration, NVIDIA DLSS and Reflex through Streamline,
speed work on the submission thread, upstream translator fixes and the water
fixes: [docs/riptide-changes.md](docs/riptide-changes.md).

The checks are `cargo test`, Clippy and the repository policy check
(`cargo xtask`; `cargo xtask install-hooks` runs it before every commit). Changes
that touch the game are also played on the test PC, with the frame rate read
from the game's own frame lines.

## Credits

This is other people's work with more on top. The history is kept, and commits
taken from elsewhere name the original commit and its author. Everyone with a
commit here is listed in [docs/credits.md](docs/credits.md).

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its
  contributors: the loader, the runtime services, the Direct3D 12 back end and
  the shader recompiler, and the translator fixes ported here.
- **[Vice-Tay](https://github.com/TaynanGT/Vice-Tay)** by Taynan Piza: the tree
  Riptide starts from, with its fixes, tests and play script.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)** and the
  people whose pull requests it carries, including the per-lane water tiles.
- **[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)**:
  list calls recorded on the title's threads and translated by workers,
  submissions prepared on threads of their own, cheaper write guards, textures on
  a copy queue, frame record and replay.
- **codec-d/cool_fox** (taken down by its author): two-plane composition, fallback
  heaps, table plans, the residency guard, fence wakes on `WaitOnAddress`, wave32
  lowering for NVIDIA, movie-plane uploads and XMA audio fixes.
- **[Steenax6/VIctory-NVID](https://github.com/Steenax6/VIctory-NVID)**: the water
  edge fix.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**: ray tracing fixes,
  cube gradients, sparse textures.
- **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**:
  the performance panel, the ambient light idea, pipeline workers, and work by
  romainhedouin.
- **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**.
- **[myokex/victory-amd](https://github.com/myokex/victory-amd)**: the guard over
  every view of a page (with Spexivus, joroyt and tightfall), and Joshua Odom's
  reads into title memory.
- **Geckomacabre** and **cxy0072019-sketch**: the texture read-back.
- Pull requests to Vice-Tay by **meshahid973** (relocation checks),
  **nullexxx** (file logging; an empty pipeline library on vkd3d-proton),
  **cxy0072019-sketch** (saved pipeline scheduling left out on request) and
  **welisonzika14-jpg** (placed-filler bookkeeping kept out of default builds).
- **[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) was read for how the same
  title behaves under another layer; no code of it is here.

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE); the one file it does not
cover is named in [docs/asset-policy.md](docs/asset-policy.md).
