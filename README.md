# FloridaMan

FloridaMan runs Xbox Series X|S games on a Windows PC. It runs the game's own x86-64 code directly, with no CPU emulation:

- the game's console system calls are answered by FloridaMan;
- its console graphics calls are turned into PC Direct3D 12;
- its console shaders are translated for PC GPUs the first time they are used, then cached.

On top of that it adds NVIDIA DLSS / DLAA, DLSS frame generation and Reflex, keyboard and mouse or controller play, an in-game settings menu (F10), and the GatorMenu mod menu (F4).

No game files are included. You need your own unpacked copy of the game.

## Requirements

- Windows 10 or 11, 64-bit
- An NVIDIA RTX graphics card (12 GB+ VRAM recommended) with the latest NVIDIA driver
- 32 GB of RAM recommended
- Your own unpacked Xbox Series X|S game folder

> **Update your NVIDIA driver first.** Older drivers cause ghosting, smearing and other graphical problems. Install the latest Game Ready driver from NVIDIA (or the NVIDIA app) before playing, then run the shader heap fix below again.

## Install

1. Download `FloridaMan-<version>-windows-nvidia.zip` from [Releases](../../releases/latest) (not "Source code") and extract it to a folder of its own.
2. Run **`1-Select-Game.bat`** and pick your game's main `.exe`.
3. Right-click **`2-Fix-NVIDIA-Shader-Heap (Run as admin).bat`** → *Run as administrator*. This prevents GPU crashes (`0x887A0005`) a few minutes into play. Run it again after every NVIDIA driver update.

## Play

- Start **`Play-Series-X.bat`** (or **`Play-Series-S.bat`** for less VRAM use).
- The first start translates every shader and takes a while; later starts reuse the cache.
- Logs go to `logs\play.log`.

| Key | What it does |
|---|---|
| F10 | Settings: upscaler (DLSS / DLAA), frame generation, controls, display |
| F4 | GatorMenu (mods and trainer) |
| F9 | Performance overlay |
| Alt+Enter | Fullscreen |

Frame generation needs the upscaler set to DLSS in F10. Settings are saved and kept between starts. To change keybinds, copy `controls.example.ini` to `controls.ini` beside the launchers and edit it.

## Build from source

```powershell
cargo build --release --locked -p larp
```

The program is `target\release\FloridaMan.exe`.

## License

GPL-3.0-or-later (see [LICENSE](LICENSE)).
