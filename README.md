# Heimdall GUI AppImage

An x86_64 Sharun-based AppImage containing both the Heimdall CLI and the Qt 5 Heimdall Frontend. The frontend is Heimdall's upstream GUI; when it starts the CLI, Sharun's bundled `bin` directory is on `PATH`, so it uses the copy included in the same AppImage. The AppImage uses the Heimdall icon in `assets/heimdall-frontend.png`.

> **Warning:** Heimdall writes firmware to a connected device. Flashing can permanently damage or “brick” a device if done incorrectly. Read the upstream instructions, verify firmware and device details, and proceed only if you understand the risk.

## Build

The script downloads and builds upstream Heimdall `v1.4.2`, packages the CLI and frontend with a pinned quick-sharun revision, and runs a GUI smoke test under Xvfb.

On Ubuntu or Debian, install the build dependencies:

```sh
sudo apt-get install build-essential cmake curl file libgl1-mesa-dev \
  libglvnd-dev libusb-1.0-0-dev qtbase5-dev xvfb zlib1g-dev
```

Then run:

```sh
bash scripts/build-appimage.sh
```

The resulting AppImage is written to `dist/`. To skip only the GUI smoke test (for example, when Xvfb is unavailable), set `SKIP_GUI_SMOKE_TEST=1`. The GitHub Actions workflow builds and uploads the AppImage artifact on pushes to `main`, tags, pull requests, and manual runs.

## Run

Make the file executable if needed, then launch it:

```sh
chmod +x dist/*.AppImage
./dist/*.AppImage
```

The GUI opens by default. To run the bundled CLI, pass its command-line arguments after the AppImage path, for example:

```sh
./dist/*.AppImage heimdall version
```

## USB access

The AppImage does not grant elevated privileges or change USB device permissions. Your user account must already have permission to access the device; depending on your distribution, this may require its documented Heimdall/Samsung USB udev rule or an appropriate group membership. Follow your distribution's guidance, reconnect the device after changing permissions, and do not run the AppImage as root as a substitute for understanding the access requirements.

## Upstream

- [Heimdall project](https://github.com/Benjamin-Dobell/Heimdall)
- [Linux build and usage instructions](https://github.com/Benjamin-Dobell/Heimdall/blob/v1.4.2/Linux/README)
- [Sharun](https://github.com/VHSgunzo/sharun)
