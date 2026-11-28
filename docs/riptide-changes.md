# What Riptide adds

Riptide starts from [Vice-Tay](https://github.com/TaynanGT/Vice-Tay) at
`0ef44bc3` and adds the changes below, made and tested on an RTX 5070 with a
Ryzen 7 5700X and 32 GB of RAM (see [performance](performance.md)). The commit
messages say more, and name the original commit and author of everything that
was ported.

## Launcher and auto-configuration

- **Riptide launcher** (`apps/victory-launcher`, `riptide-launcher.exe`;
  `8427f38e`, `221feef6`, `ca183310`). A Windows program to choose the game
  files, change every setting, and start the game. It saves as you go, shows
  the start-up progress (shaders compiled, loading, menus, the frame rate in
  game) and the run's error if it stops. See the [README](../README.md#play).
- **Auto-configuration** (`apps/victory-autoconfig`, `riptide-autoconfig.exe`).
  Reads the CPU, GPU, memory and display and writes the settings for them. The
  launcher's **Configure for this PC** does the same.
- **Shared settings** (`crates/victory-settings`). The settings file, the
  recommendations and how they become `victory.exe`'s command line and
  `VICTORY_*` environment, for both programs.
- **Frame generation off by default.** With DLSS frame generation on, sunlit
  skin can show a flat white patch. The cause is not found yet.

## Speed

- **No buffer-creation storm on NVIDIA** (`116f92a8`). Scratch memory and
  read-back buffers are pooled. Creating them on the list threads took the
  driver's device lock, which held up submissions.
- **A cheaper submission thread** (`e62463c6`). Untouched card copies are not
  scanned again, command lists that were never recorded into are not reset, and
  a stray second Reflex sleep after each present is removed.
  `VICTORY_WIDE_THREADS` sets the wide-copy threads (1-12).
- **Profiling in release builds** (`e62463c6`). `VICTORY_PROFILE` works without
  the diagnostics feature. The stack walker no longer crashes on a frame whose
  frame register points outside the stack (`116f92a8`).
- **Residency without a CPU wait** (`aba30b93`, `e4ebef3f`). Upload memory is
  made resident without waiting (`VICTORY_WAIT_RESIDENT_UPLOAD=1` waits as
  before). Card and shared buffers can do the same with
  `VICTORY_WAIT_RESIDENT_CARD=0`; by default they wait.
- **Rumble on a thread of its own** (`b9dcff5a`). Pad motors are set only when
  their levels change (`VICTORY_RUMBLE_ASIDE=0` sets them on the game's thread
  as before).

## NVIDIA graphics

Brought over by Gemini (in Antigravity) in seven waves, from the work on the
`fx/cool-fox-rtx` branch and from other forks:

- **DLSS 4 Super Resolution, frame generation and Reflex** through Streamline,
  with the HUD kept out of generated frames and fixes for losing and regaining
  focus (`1ed341a8`).
- **DLSS 4.5 Dynamic Multi Frame Generation** (`9940c799`,
  `VICTORY_DLSS_FG_DYNAMIC=1`, target rate `VICTORY_DLSS_FG_TARGET_FPS`).
- **NVIDIA picture and video-memory fixes** and engine speed-ups (`a0d477cf`).
- **A shader and pipeline compiler that runs before the game starts**, with
  workers that compile in bursts during play (`bbc88824`, `VICTORY_PRECOMPILE`).
- **Waves 1-7** (`cb0b2aa9` to `7cb92026`): memory pools, a lock-free fast path
  for shadows, a faster merge on Zen 3, lighting fixes for global illumination,
  SSGI and ambient occlusion, cached null descriptors, and an opt-in texture
  size cap (`VICTORY_TEXTURE_MAX_SIDE`).

## Shaders and water

- **Upstream translator fixes** (`508c17fd` to `ba249935`). Sixteen fixes from
  [VIctory](https://github.com/Marvisak/VIctory), each named with its upstream
  commit: discards, half-precision rounding, denormals, `med3` and signed zeros,
  64-bit compares, wave64 permutes and swizzles, LDS bounds, pixel and mesh
  I/O, and stale scalar registers. Four upstream tests came with them.
- **Water tiles** (`9a375477`). Per-lane water tile allocation from fxceless
  `cd935520` (`VICTORY_WATER_TILE_SLOTS=1`): no dark patches on open water.
- **Water edges** (`95c60361`). From Steenax6/VIctory-NVID `ea2ba27c` and
  `2f16bc85` (`VICTORY_LDS_FIRST_INIT`). A tile's depth range, set up in shared
  memory by its first thread, is now written even when that thread has nothing
  to shade. This removes the dark blocks where water meets people, boats and
  trees.

The translator version is 40, so a build of this tree translates shaders into a
cache of its own.
