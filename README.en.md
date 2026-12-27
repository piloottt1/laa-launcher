# LAA Launcher

[Читать на русском](README.md)

[Download the launcher](https://github.com/piloottt1/laa-launcher/releases/latest) · [Minecraft modpacks](https://github.com/piloottt1/laa-packs) · [LAA Freesm](https://github.com/piloottt1/laa-freesm) · [Discord](https://discord.gg/wweVSEV5ng)

**LAA Launcher** installs Minecraft modpacks from the LAA Packs catalog and keeps them up to date. Choose a pack, set up your account and click **Install and play**. The launcher downloads the required Java runtime and game libraries for you.

![LAA Launcher with GT New Horizons selected](docs/screenshots/launcher.webp)

## Getting started

1. Download the ZIP for your system from [LAA Launcher releases](https://github.com/piloottt1/laa-launcher/releases/latest) and extract it to a new folder. On Windows, open `laa-launcher.exe`. On Linux, run `./laa-launcher` from that folder.
2. Open **Settings** and choose **By nickname** or **Ely.by**. If you previously joined the server by nickname, use the same name to keep your progress. For Ely.by, confirm the sign-in in your browser.
3. Choose a modpack and click **Install and play**. The first launch takes longer while the launcher downloads the modpack, Java and libraries.

## Settings and updates

In Settings, you can adjust memory allocation, language and accent color. The launcher checks for modpack updates when you start the game. It backs up the pack before updating and carries over saves, custom settings and extra mods according to the pack’s update rules.

<details>
<summary>Updating a modpack</summary>

![Download progress for a GT New Horizons update](docs/screenshots/updating.webp)

</details>

The `data` folder next to the launcher holds your modpacks, settings and game data. If you move the launcher to another drive, take the entire folder with you.

The portable Linux x64 ZIP requires glibc 2.39 or later. See [Linux portability](https://github.com/piloottt1/laa-launcher/actions/workflows/linux-portability.yml) for startup checks on Debian, Fedora and Arch Linux.

The ZIP includes FFmpeg for video playback in cards and video import in the editor. On Windows, both programs use `bin/ffmpeg/ffmpeg.exe`.

To update the launcher on Linux, extract the new ZIP to a separate folder and move your `data` folder into it.

## Repository

The interface uses Rust and Slint. The standalone Pack Editor lets you design modpack cards and customize splash text.

| Path | Contents |
| --- | --- |
| [`src/`](src/) and [`pack-editor/`](pack-editor/) | Launcher, updater and modpack editor |
| [`docs/pack-format-v3.md`](docs/pack-format-v3.md) | Catalog, appearance profiles and modpack update formats |
| [`old/`](old/) | Previous Electron and React launcher |

The [laa-packs](https://github.com/piloottt1/laa-packs) repository hosts the modpack catalog, translations and modpack downloads. [LAA Freesm](https://github.com/piloottt1/laa-freesm), our fork of Freesm Launcher 3.0.0, starts Minecraft.

## Development

Install stable Rust and run these commands from the repository root.

```sh
cargo test --workspace --locked
cargo build --workspace --locked
```

To create a portable ZIP, build [LAA Freesm](https://github.com/piloottt1/laa-freesm/tree/36057f9b53a762c7605f9eb2ddd5b53d4a5dd664) with its submodules and install it in the `freesm` subfolder of your dependencies directory. Check that the Freesm Launcher `--help` output lists `--laa-login`, `--profile-id` and `--quiet-launch`.

Build FFmpeg with `bash scripts/build-ffmpeg.sh /path/to/dependencies/ffmpeg`. On Windows, run this command in MSYS2 UCRT64 with GCC, make and pkg-config installed. Then package the launcher.

```sh
python scripts/package.py --vendor-root C:/path/to/dependencies --output release
```

The source tree and launcher ZIP exclude Java and game data. The launcher downloads Java to `bin/java` on first use and stores modpacks and settings in `data`. See the [pack format guide](docs/pack-format-v3.md) for details on packaging, the catalog and the editor.

## License

LAA Launcher source code is licensed under [GPL-3.0-only](LICENSE). Bundled fonts have their own licenses in [`third-party/fonts/`](third-party/fonts/). See [`third-party/ffmpeg.txt`](third-party/ffmpeg.txt) for FFmpeg details. Minecraft, GT New Horizons, Java and Freesm Launcher are subject to their respective licenses.
