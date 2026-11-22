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
    args = parser.parse_args()
    vendor = args.vendor_root.resolve(strict=True)
    if not all((vendor / name).is_dir() for name in ("pinecone", "java8", "java25")):
        parser.error("vendor-root must contain pinecone, java8 and java25 directories")
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / ("cargo.exe" if PLATFORM == "windows" else "cargo"))
    subprocess.run([cargo, "build", "--release", "--locked", "--manifest-path", str(NATIVE / "Cargo.toml")], check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", NATIVE / "target")).resolve()
    version = __import__("tomllib").loads((NATIVE / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"LAA-Launcher-Native-v{version}-{PLATFORM}-{ARCH}.zip"
    files = []
    for name in ("laa-launcher-native", "laa-updater"):
        binary = target / "release" / (name + SUFFIX)
        if not binary.is_file():
            parser.error(f"missing built binary: {binary}")
        files.append((binary, binary.name))
    sources = [
        (NATIVE / "config", "config"),
        (NATIVE / "LICENSE", ""),
        (NATIVE / "third-party" / "fonts", "licenses/fonts"),
        (vendor / "pinecone", "vendor/pinecone"),
        (vendor / "java8", "vendor/java8"),
        (vendor / "java25", "vendor/java25"),
    ]
    for source, prefix in sources:
        if source.is_file():
            files.append((source, source.name))
        else:
            for file in source.rglob("*"):
                if file.is_symlink():
                    parser.error(f"symlink in package: {file}")
                if file.is_file():
                    files.append((file, f"{prefix}/{file.relative_to(source).as_posix()}"))
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6, allowZip64=True) as zipped:
        for source, target in files:
            zipped.write(source, target)
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    print(json.dumps({"platform": f"{PLATFORM}-{ARCH}", "version": version, "file": str(archive), "size": archive.stat().st_size, "sha256": digest}, indent=2))

if __name__ == "__main__":
    main()
