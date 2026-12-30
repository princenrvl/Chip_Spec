<p align="center">
  <img src="assets/icon.png" width="128" alt="Chip_Spec icon">
</p>

<h1 align="center">Chip_Spec</h1>

<p align="center">
  <b>Everything your computer will tell you, in one small, fast app.</b><br>
  Specs, hardware, temperatures, fans and health for Mac and Windows.<br>
  Free and open source. Your data stays on your computer.
</p>

<p align="center">
  <a href="https://github.com/princenrvl/Chip_Spec/releases/latest"><img alt="Download" src="https://img.shields.io/github/v/release/princenrvl/Chip_Spec?label=download&color=12a594"></a>
  <img alt="macOS 12 or newer" src="https://img.shields.io/badge/macOS-12%2B-111111">
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%2F%2011-111111">
  <img alt="Apple silicon and Intel" src="https://img.shields.io/badge/Mac-Apple%20silicon%20%2B%20Intel-111111">
  <img alt="Windows x64 and ARM" src="https://img.shields.io/badge/PC-x64%20%2B%20ARM-111111">
</p>
<p align="center">
  <a href="https://github.com/princenrvl/Chip_Spec/actions/workflows/build.yml"><img alt="Build status" src="https://img.shields.io/github/actions/workflow/status/princenrvl/Chip_Spec/build.yml?branch=main&label=build"></a>
  <img alt="Written in Rust" src="https://img.shields.io/badge/written%20in-Rust-111111">
  <img alt="Signed updates" src="https://img.shields.io/badge/updates-signed-111111">
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-12a594"></a>
</p>

<p align="center"><sub>An NRVL Product. Created by NRVL in NRVL Labs.</sub></p>

<p align="center">
  <img src="docs/overview.png" width="820" alt="Overview tab, shown with demo data">
</p>

## What it shows

| Tab | What is in it |
|-----|---------------|
| Overview | Model, operating system, CPU, GPU, NPU, memory, storage, displays |
| Hardware | Every device the system reports, and the current Wi-Fi link, with search |
| Sensors | Temperatures, fans, CPU load, memory and network, with live graphs |
| Health | Plain verdicts, security status, battery, charger and drive health, upgrade advice, local AI readiness, change detection |
| Test | Screen, keyboard, mouse, speaker and microphone checks |
| About | Version and update check |

Things you may not find elsewhere:

- **Used computer check:** try the screen, keyboard, pointer, speakers and microphone before you buy, and keep the results in the report. Nothing is recorded.
- **Charger warning:** says when the battery drains although the computer is plugged in, which means a weak charger or a charge limit.
- **Local AI readiness:** a rough guide to the largest language model your memory or GPU can hold.
- **What changed:** save a snapshot, compare later, and spot swapped or missing parts.
- **Safe to share:** reports hide serial numbers, addresses and device owner names by default.

| Sensors | Health |
|---------|--------|
| ![Sensors tab with demo data](docs/sensors.png) | ![Health tab with demo data](docs/health.png) |

Screenshots use made-up demo data.

## Install

Download from [the latest release](https://github.com/princenrvl/Chip_Spec/releases/latest).

**Mac:** download `Chip_Spec-macos-arm64.zip` (Apple silicon) or `Chip_Spec-macos-x64.zip` (Intel). `Chip_Spec-macos.zip` runs on both and is larger. Unzip it and move `Chip_Spec.app` to Applications. The app is not notarised by Apple, so the first launch is blocked. Open **System Settings, Privacy & Security** and choose **Open Anyway**.

**Windows:** download `Chip_Spec-windows-x64.exe` (or `arm64`) and run it. It is not code signed, so SmartScreen may warn: choose **More info, Run anyway**. Keep it in a folder you can write to, so it can update itself. It needs OpenGL 2.0 or newer.

## Updates

Chip_Spec checks GitHub for a new release when it starts. If there is one, it shows what changed and asks. If you agree, it downloads the file, checks its signature, replaces itself and restarts.

Checking for and downloading updates are the only network requests the app makes.

## What your computer may not share

- **Windows temperatures and fans:** Windows has no general way to read CPU temperature or fan speed without a kernel driver, and Chip_Spec installs none. You see the thermal zones Windows exposes and NVIDIA GPU readings.
- **Fanless Macs** have no fan readings.
- **Windows Wi-Fi details** can need Location access switched on in Settings.
- **Upgrade advice on Windows** repeats what the firmware reports, which can be wrong on laptops with soldered memory.
- A value that cannot be read is left out, never guessed.
- The Windows build is checked automatically on GitHub's servers. It has not yet been tested by hand on a real PC.

## Build it yourself

```sh
cargo run --release            # the app
cargo run --release -- --json  # everything it reads, as JSON
cargo test
sh scripts/bundle-mac.sh       # Mac app bundle
```

## License

[MIT](LICENSE). The bundled Ubuntu Light font is under the [Ubuntu Font Licence](assets/Ubuntu-Light-LICENSE.txt).
