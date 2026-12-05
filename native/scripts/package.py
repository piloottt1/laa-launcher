"""Build a portable LAA Launcher archive without player data."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

NATIVE = Path(__file__).resolve().parents[1]
PLATFORM = {"Windows": "windows", "Linux": "linux", "Darwin": "macos"}[platform.system()]
ARCH = {"AMD64": "x64", "x86_64": "x64", "aarch64": "arm64", "arm64": "arm64"}[platform.machine()]
SUFFIX = ".exe" if PLATFORM == "windows" else ""

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--vendor-root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--ffmpeg", type=Path, help="static FFmpeg executable to bundle for video playback")
    args = parser.parse_args()
    vendor = args.vendor_root.resolve(strict=True)
    if not (vendor / "pinecone").is_dir():
        parser.error("vendor-root must contain a pinecone directory")
    ffmpeg = args.ffmpeg or (Path(shutil.which("ffmpeg") or "") if shutil.which("ffmpeg") else None)
    if ffmpeg is None or not ffmpeg.is_file():
        parser.error("FFmpeg is required for portable video playback; pass --ffmpeg")
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / ("cargo.exe" if PLATFORM == "windows" else "cargo"))
    subprocess.run([cargo, "build", "--release", "--locked", "--workspace", "--manifest-path", str(NATIVE / "Cargo.toml")], check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", NATIVE / "target")).resolve()
    version = __import__("tomllib").loads((NATIVE / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"LAA-Launcher-v{version}-{PLATFORM}-{ARCH}.zip"
    files = []
    for name in ("laa-launcher", "laa-updater", "laa-pack-editor"):
        binary = target / "release" / (name + SUFFIX)
        if not binary.is_file():
            parser.error(f"missing built binary: {binary}")
        files.append((binary, binary.name if name == "laa-launcher" else f"bin/{binary.name}"))
    files.append((ffmpeg.resolve(), f"bin/ffmpeg/ffmpeg{SUFFIX}"))
    sources = [
        (NATIVE / "config", "config"),
        (NATIVE / "LICENSE", ""),
        (NATIVE / "third-party" / "ffmpeg.txt", "licenses"),
        (NATIVE / "third-party" / "fonts", "licenses/fonts"),
        (vendor / "pinecone", "bin/pinecone"),
    ]
    for source, prefix in sources:
        if source.is_file():
            files.append((source, f"{prefix}/{source.name}" if prefix else source.name))
        else:
            for file in source.rglob("*"):
                if file.is_symlink():
                    parser.error(f"symlink in package: {file}")
                if file.is_file():
                    files.append((file, f"{prefix}/{file.relative_to(source).as_posix()}"))
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6, allowZip64=True) as zipped:
        zipped.writestr("bin/java/", b"")
        for source, target in files:
            zipped.write(source, target)
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    print(json.dumps({"platform": f"{PLATFORM}-{ARCH}", "version": version, "file": str(archive), "size": archive.stat().st_size, "sha256": digest}, indent=2))

if __name__ == "__main__":
    main()
