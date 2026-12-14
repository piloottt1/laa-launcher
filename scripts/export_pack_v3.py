"""Export a v3 profile, a hash snapshot, and its version manifest."""
import argparse
import hashlib
import json
import zipfile
from pathlib import Path, PurePosixPath


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def reference(path: Path, url: str) -> dict:
    if not url.startswith("https://"):
        raise ValueError(f"HTTPS URL required: {url}")
    return {"url": url, "size": path.stat().st_size, "sha256": digest(path)}


def safe_name(name: str) -> str:
    if "\\" in name or ":" in name:
        raise ValueError(f"Unsafe ZIP path: {name}")
    parts = PurePosixPath(name).parts
    if not parts or name.startswith("/") or any(p in ("", ".", "..") for p in parts):
        raise ValueError(f"Unsafe ZIP path: {name}")
    return name


def snapshot(archive: Path, destination: Path) -> None:
    seen = set()
    with zipfile.ZipFile(archive) as source, zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_DEFLATED) as result:
        for item in source.infolist():
            name = safe_name(item.filename)
            if name.casefold() in seen:
                raise ValueError(f"Duplicate ZIP path: {name}")
            seen.add(name.casefold())
            if item.is_dir():
                result.writestr(name, b"")
                continue
            if item.external_attr >> 16 & 0o170000 == 0o120000:
                raise ValueError(f"Symlink in ZIP: {name}")
            hash_value = hashlib.sha256()
            with source.open(item) as stream:
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    hash_value.update(block)
            result.writestr(name, hash_value.hexdigest() + "\n")


def profile_archive(directory: Path, destination: Path, pack_id: str) -> None:
    profile = json.loads((directory / "profile.json").read_text(encoding="utf-8"))
    if profile.get("packId") != pack_id or profile.get("schema") != 1:
        raise ValueError("Profile packId/schema mismatch")
    if "canvas" in profile.get("appearance", {}) or "descriptionKey" in profile:
        raise ValueError("Obsolete profile fields")
    languages = profile.get("languages", [])
    keys = None
    for lang in languages:
        translation = json.loads((directory / "lang" / f"{lang}.json").read_text(encoding="utf-8"))
        if keys is None:
            keys = translation.keys()
        elif set(keys) != set(translation):
            raise ValueError(f"Translation keys differ: {lang}")
    with zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_DEFLATED) as result:
        for file in sorted(directory.rglob("*")):
            if file.is_symlink():
                raise ValueError(f"Symlink in profile: {file}")
            if file.is_file():
                result.write(file, safe_name(file.relative_to(directory).as_posix()))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("pack-id", "version", "instance-id", "archive-url", "snapshot-url", "profile-url"):
        parser.add_argument("--" + name, required=True)
    for name in ("archive", "profile-dir", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    archive = args.archive.resolve(strict=True)
    profile_dir = args.profile_dir.resolve(strict=True)
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    snapshot_file = output / f"{args.pack_id}-{args.version}.laahash"
    profile_file = output / f"{args.pack_id}.laapack"
    snapshot(archive, snapshot_file)
    profile_archive(profile_dir, profile_file, args.pack_id)
    manifest = {
        "schema": 3,
        "id": args.pack_id,
        "version": args.version,
        "instanceId": args.instance_id,
        "archive": reference(archive, args.archive_url),
        "profile": reference(profile_file, args.profile_url),
        "snapshots": {args.version: reference(snapshot_file, args.snapshot_url)},
    }
    target = output / f"{args.pack_id}.json"
    target.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(target)


if __name__ == "__main__":
    main()
