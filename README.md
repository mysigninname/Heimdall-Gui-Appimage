# Heimdall GUI AppImage

An x86_64 Sharun-based AppImage containing the Heimdall CLI and a native Rust/egui GUI. The GUI runs the bundled CLI directly, streams its output, and asks for an explicit typed confirmation before any `flash` command. The AppImage uses the icon in `assets/heimdall-frontend.png`.

> **Warning:** Heimdall writes firmware to a connected device. Flashing can permanently damage or “brick” a device if done incorrectly. Read the upstream instructions, verify firmware and device details, and proceed only if you understand the risk.

## Build

The script downloads and builds upstream Heimdall `v1.4.2` CLI and the Rust GUI, packages both with a pinned quick-sharun revision, and runs a GUI smoke test under Xvfb.

On Ubuntu or Debian, install the build dependencies:

```sh
sudo apt-get install build-essential cmake curl file libegl1-mesa-dev \
  libgl1-mesa-dev libglvnd-dev libusb-1.0-0-dev libwayland-dev libx11-dev \
  libxkbcommon-dev libxkbcommon-x11-0 xvfb zlib1g-dev
```

Install stable Rust with [rustup](https://rustup.rs/), then run:

```sh
bash scripts/build-appimage.sh
```

The resulting AppImage is written to `dist/`. Xvfb is required while packaging so Sharun can discover libraries the GUI loads dynamically. To skip only the final GUI launch smoke test, set `SKIP_GUI_SMOKE_TEST=1`. The GitHub Actions workflow builds and uploads the AppImage artifact on pushes to `main`, tags, pull requests, and manual runs.

## Run

Make the file executable if needed, then launch it:

```sh
chmod +x dist/*.AppImage
./dist/*.AppImage
```

The GUI opens by default. It includes quick buttons for device detection and version information, a command-argument editor, and a live output panel. Enter one CLI argument per line. Any command beginning with `flash` requires typing `FLASH` in the confirmation dialog before the bundled CLI is started; arguments are passed directly without a shell. To run the bundled CLI directly, pass its command-line arguments after `heimdall`, for example:

```sh
./dist/*.AppImage heimdall version
```

## USB access

The AppImage does not grant elevated privileges or change USB device permissions. Your user account must already have permission to access the device; depending on your distribution, this may require its documented Heimdall/Samsung USB udev rule or an appropriate group membership. Follow your distribution's guidance, reconnect the device after changing permissions, and do not run the AppImage as root as a substitute for understanding the access requirements.

## Upstream

- [Heimdall project](https://github.com/Benjamin-Dobell/Heimdall)
- [Linux build and usage instructions](https://github.com/Benjamin-Dobell/Heimdall/blob/v1.4.2/Linux/README)
- [Sharun](https://github.com/VHSgunzo/sharun)
