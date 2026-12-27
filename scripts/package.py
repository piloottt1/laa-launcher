"""Build a portable LAA Launcher archive without player data."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import stat
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLATFORM = {"Windows": "windows", "Linux": "linux", "Darwin": "macos"}[platform.system()]
ARCH = {"AMD64": "x64", "x86_64": "x64", "aarch64": "arm64", "arm64": "arm64"}[platform.machine()]
SUFFIX = ".exe" if PLATFORM == "windows" else ""

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--vendor-root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    vendor = args.vendor_root.resolve(strict=True)
    if not (vendor / "freesm").is_dir():
        parser.error("vendor-root must contain a freesm directory")
    backend = vendor / "freesm"
    executable = {
        "windows": "freesmlauncher.exe",
        "linux": "bin/freesmlauncher",
        "macos": "FreesmLauncher.app/Contents/MacOS/freesmlauncher",
    }[PLATFORM]
    if not (backend / executable).is_file():
        parser.error(f"missing Freesm executable: {executable}")
    if PLATFORM == "windows":
        for dll in ("Qt6Svg.dll", "iconengines/qsvgicon.dll", "imageformats/qsvg.dll"):
            if not (backend / dll).is_file():
                parser.error(f"missing Qt SVG support: {dll}")
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / ("cargo.exe" if PLATFORM == "windows" else "cargo"))
    subprocess.run([cargo, "build", "--release", "--locked", "--workspace", "--manifest-path", str(ROOT / "Cargo.toml")], check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    version = __import__("tomllib").loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"LAA-Launcher-v{version}-{PLATFORM}-{ARCH}.zip"
    files = []
    for name in ("laa-launcher", "laa-updater", "laa-pack-editor"):
        binary = target / "release" / (name + SUFFIX)
        if not binary.is_file():
            parser.error(f"missing built binary: {binary}")
        files.append((binary, binary.name if name == "laa-launcher" else f"bin/{binary.name}"))
    sources = [
        (ROOT / "config", "config"),
        (ROOT / "LICENSE", ""),
        (ROOT / "third-party" / "ffmpeg.txt", "licenses"),
        (ROOT / "third-party" / "fonts", "licenses/fonts"),
        (vendor / "freesm", "bin/freesm"),
    ]
    ffmpeg = vendor / "ffmpeg" / ("ffmpeg" + SUFFIX)
    if not ffmpeg.is_file() or (PLATFORM != "windows" and not os.access(ffmpeg, os.X_OK)):
        parser.error(f"vendor-root must contain an executable ffmpeg/{ffmpeg.name}")
    source = ffmpeg.parent / "source"
    if not all((source / name).is_file() for name in (
        "ffmpeg-9.1.tar.xz", "x264.tar.gz", "COPYING.GPLv3", "build-ffmpeg.sh"
    )):
        parser.error("FFmpeg package must include its sources, license, and build script")
    sources.append((ffmpeg, "bin/ffmpeg"))
    sources.append((source, "licenses/ffmpeg-source"))
    for source, prefix in sources:
        if source.is_file():
            files.append((source, f"{prefix}/{source.name}" if prefix else source.name))
        else:
            for file in source.rglob("*"):
                if file.is_symlink():
                    if PLATFORM == "windows" or source != vendor / "freesm":
                        parser.error(f"symlink in package: {file}")
                    if Path(os.readlink(file)).is_absolute() or not file.resolve(strict=True).is_relative_to(source):
                        parser.error(f"symlink leaves Freesm bundle: {file}")
                if file.is_symlink() or file.is_file():
                    files.append((file, f"{prefix}/{file.relative_to(source).as_posix()}"))
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6, allowZip64=True) as zipped:
        zipped.writestr("bin/java/", b"")
        for source, target in files:
            if source.is_symlink():
                # Freesm's portable layout uses relative links for bundled libraries.
                entry = zipfile.ZipInfo(target)
                entry.create_system = 3
                entry.external_attr = (stat.S_IFLNK | 0o777) << 16
                zipped.writestr(entry, os.readlink(source))
            else:
                zipped.write(source, target)
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    print(json.dumps({"platform": f"{PLATFORM}-{ARCH}", "version": version, "file": str(archive), "size": archive.stat().st_size, "sha256": digest}, indent=2))

if __name__ == "__main__":
    main()
