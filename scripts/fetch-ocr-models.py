#!/usr/bin/env python3
"""Fetch the pinned PP-OCRv6 small assets used by iris-ocr.

Only the two ONNX files are downloaded; the 18,708-character dictionary is
shipped in the repository because it is small and needs no YAML parser at
build time. Every file is checked against the byte size and SHA-256 pinned in
crates/iris-ocr/models.lock.json.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "crates" / "iris-ocr" / "models.lock.json"
DEFAULT_DEST = ROOT / "target" / "ocr-models" / "ppocrv6-small"


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def valid(path: Path, entry: dict) -> bool:
    return (
        path.is_file()
        and path.stat().st_size == entry["bytes"]
        and sha256(path) == entry["sha256"]
    )


def download(url: str, target: Path) -> None:
    part = target.with_name(target.name + ".part")
    request = urllib.request.Request(
        url, headers={"User-Agent": "IrisPick-ocr-model-fetch/1"}
    )
    print(f"  downloading {url}")
    with urllib.request.urlopen(request, timeout=300) as response:
        with part.open("wb") as handle:
            shutil.copyfileobj(response, handle, length=1024 * 1024)
    os.replace(part, target)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dest",
        type=Path,
        default=DEFAULT_DEST,
        help=f"asset directory (default: {DEFAULT_DEST})",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify existing files and do not download",
    )
    parser.add_argument(
        "--force", action="store_true", help="replace even valid existing files"
    )
    args = parser.parse_args()
    dest = args.dest.resolve()

    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    print(f"model: {manifest['name']} ({manifest['license']})")
    print(f"dest:  {dest}")
    dest.mkdir(parents=True, exist_ok=True)

    missing = False
    for role, entry in manifest["files"].items():
        target = dest / entry["file"]
        if not args.force and valid(target, entry):
            print(f"  ok {role}: {target.name}")
            continue
        if args.check:
            print(f"  MISSING or invalid {role}: {target.name}", file=sys.stderr)
            missing = True
            continue

        if entry.get("bundled"):
            source = ROOT / entry["source"]
            print(f"  copy {role}: {source}")
            if not valid(source, entry):
                print(
                    f"  bundled asset is corrupt: {source}",
                    file=sys.stderr,
                )
                return 1
            tmp = target.with_name(target.name + ".part")
            shutil.copyfile(source, tmp)
            os.replace(tmp, target)
        else:
            download(entry["url"], target)

        if not valid(target, entry):
            print(
                f"  verification failed for {target} "
                f"(size {target.stat().st_size if target.exists() else 0}, "
                f"expected {entry['bytes']}, sha256 {entry['sha256']})",
                file=sys.stderr,
            )
            target.unlink(missing_ok=True)
            return 1
        print(f"  verified {role}: {target.name}")

    if missing:
        return 1
    license_source = ROOT / "crates" / "iris-ocr" / "assets" / "PaddleOCR-LICENSE.txt"
    if license_source.is_file() and not args.check:
        shutil.copyfile(license_source, dest / "PaddleOCR-LICENSE.txt")
    print("OCR model assets are ready.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
