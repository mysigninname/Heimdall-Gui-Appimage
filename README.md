# Heimdall GUI AppImage

An x86_64 Sharun-based AppImage containing the Heimdall CLI and a native Rust/egui GUI. The GUI runs the bundled CLI directly, streams its output, and asks for an explicit typed confirmation before any `flash` command. The icon in `assets/heimdall-frontend.png` is embedded in the window and packaged as the AppImage and desktop-entry icon.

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

The GUI opens by default. Its **CLI actions** list is loaded from Heimdall's own help output, so it displays every action and its complete documented option syntax for the bundled CLI. Choose an action or type any action name (including one added by another CLI build); enter its arguments one argv item per line. Each line is passed unchanged, with no shell tokenization or expansion. Any `flash` action requires typing `FLASH` in the confirmation dialog before the CLI is started.

The **Options > Appearance** menu switches between **Light** (the default) and **Dark** interfaces. The **Advanced** menu's **Resume Connection** and **Verbose Output** options add Heimdall's `--resume` and `--verbose` flags to Flash commands only. **Donate** opens the Glass Echidna donation page. **Help > About Heimdall** describes the tabs and displays both application versions.

The header shows both versions separately: the GUI/AppImage release version and the version reported by the bundled Heimdall CLI. The GUI release version defaults to the Cargo package version (`0.1.0`) and uses the version from a `v*` Git tag in GitHub Actions. To run the CLI directly, pass its command-line arguments after `heimdall`, for example:

```sh
./dist/*.AppImage heimdall version
```

## Flash

The **Flash** tab parses a selected PIT before enabling Repartition or partition mapping. Add a partition, choose its PIT name, then browse for its image; the Partitions (Files) list tracks each mapping. Its rows can be selected to edit or remove that mapping. **Start**, **No Reboot**, and the Flash-tab **Resume Connection** option remain disabled until a valid PIT and at least one existing partition file are configured. Start assembles the Heimdall arguments and retains the typed `FLASH` confirmation. The Status panel shows Heimdall output, its current status, and parsed upload progress. The complete raw CLI action and output controls remain available under **Advanced CLI command and output**.

## Utilities

The **Detect Device** indicator becomes selected only after Heimdall successfully detects a device in download mode. **Download PIT** requires a destination chosen with **Save As**. **Print PIT** defaults to **Device**; choosing **Local File** enables its PIT-file **Browse** button, and Print stays disabled until a file is chosen. The `?` buttons explain each operation.

## Load Package

The **Load Package** tab browses for Heimdall `.gz` firmware packages, reads `firmware.xml`, and displays the firmware name/version, platform, developers, supported devices, included files, and repartition/no-reboot recommendations. The recommendation options become editable after a package has loaded successfully and start with the values from its manifest. **Developer Homepage** opens the package's optional homepage URL in the system browser when it is a valid HTTP(S) link. **Load / Customise** extracts the referenced PIT and images to a temporary directory, fills in the Flash tab's `--pit`, partition-ID arguments, and options, then switches to Flash for review. It does not start flashing; the existing typed `FLASH` confirmation is still required.

## Create Package

The **Create Package** tab follows the original frontend's grouped layout: firmware and platform fields across the top, developer details and optional URLs below, and supported-device and device-information panels at the bottom. Set the PIT, repartition/no-reboot options, and partition/file mappings on the **Flash** tab first; Create Package becomes available once a PIT and at least one mapping are set. Enter an output path for the `.tar.gz`.

The package contains a generated `firmware.xml`, the PIT, and the selected files at the archive root. Required values are validated; XML text is escaped; source files must be regular files and not symlinks; archive basenames must be unique; and an existing output file is never overwritten. The package builder does not flash a device.

## USB access

The AppImage does not grant elevated privileges or change USB device permissions. Your user account must already have permission to access the device; depending on your distribution, this may require its documented Heimdall/Samsung USB udev rule or an appropriate group membership. Follow your distribution's guidance, reconnect the device after changing permissions, and do not run the AppImage as root as a substitute for understanding the access requirements.

## Upstream

- [Heimdall project](https://github.com/Benjamin-Dobell/Heimdall)
- [Linux build and usage instructions](https://github.com/Benjamin-Dobell/Heimdall/blob/v1.4.2/Linux/README)
- [Sharun](https://github.com/VHSgunzo/sharun)
