# Troubleshooting

## Building

**`error calling dlltool.exe: program not found`** (or other `dlltool`, `gcc` or
`ld` errors). Rust is set up for the GNU toolchain. Riptide builds only with
MSVC. In a new terminal:

```powershell
rustup set default-host x86_64-pc-windows-msvc
rustup toolchain install 1.98.1-x86_64-pc-windows-msvc
cargo clean
cargo build --release --locked -p victory -p victory-launcher -p victory-autoconfig
```

You also need the Visual Studio Build Tools with **Desktop development with
C++** (it brings the MSVC compiler and a Windows SDK). `rustup show` should list
`1.98.1-x86_64-pc-windows-msvc` as the active toolchain inside the repository.

**`Access is denied` when cargo writes `riptide-launcher.exe` or
`victory.exe`.** The program is still running. Close it (and the game), then
build again.

**Building makes the game stutter.** A build uses every core. Do not build
while you play or measure.

## Starting

**The launcher says `victory.exe` was not found.** It looks for `victory.exe`
beside its own settings file. Choose the right one under **Game files**, or
copy `riptide-launcher.exe` next to `victory.exe`.

**The first start takes a long time.** Every shader is translated and every
pipeline compiled before the game starts. **Home** shows how far it is. This
happens once per translator version and driver: later starts read the shader
cache. A line such as `3943 cached | 0 compiled` means everything came from the
cache. That is normal, not an error.

**The game closes and Home shows an error.** The whole log of the run is in
`logs\last-run.log` beside the launcher (or the file set under **Game files** >
**Run log**). Its last `ERROR` lines say what went wrong. Include the log when
you report a problem. Turn on **Advanced** > **Show the game's console window** to
watch the output live instead.

## In game

**Faces show a flat white patch in sunlight.** Frame generation is on. Turn it
off under **Graphics** > **Frame generation**. It is off by default. Frame
generation also only runs while the game window has focus.

**The picture is soft.** The Series S profile renders for a 1080p screen, and
DLSS scales that up to your display. Frame generation softens it a little more.
The Series X profile renders more, at a cost in frame rate.

**It feels less smooth than the frame rate says.** Turn off **Performance** >
**Run ahead one frame**. Running ahead gives about 4% more frames but adds one
frame of input delay. Close programs that use the CPU in the background.

**The frame rate drops to about 10 fps.** Something else is taking the CPU or
the video memory. Look for a build or another game running. The NVIDIA overlay
with Instant Replay held 4.2 GB of video memory on the 12 GB test card: turn
Instant Replay off.

**Frames stall for a second or more, and memory is full.** The game holds about
23 GB of RAM on the Series S profile. Close other programs, and give Windows a
page file of at least 32 GB.

**Dark blocks on water, at its edges, or in the sky.** Check that **Water tile
fix** and **Water edge fix** are on under **Advanced**. The square blocks in
the sky are a known problem that is not fixed yet.
