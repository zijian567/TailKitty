#!/usr/bin/env python3
"""Package TailKitty's native icon assets on macOS. No third-party dependencies."""
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

SCRIPTS = Path(__file__).resolve().parent
ASSETS = SCRIPTS.parent / "assets"
SIZES = (16, 24, 32, 48, 64, 128, 256)


def pack_ico(directory: Path) -> bytes:
    """Wrap one PNG per Windows icon size in a multi-resolution ICO container."""
    header = bytearray(struct.pack("<HHH", 0, 1, len(SIZES)))
    offset = 6 + 16 * len(SIZES)
    images = bytearray()
    for size in SIZES:
        target = directory / f"{size}.png"
        subprocess.run(
            ["sips", "-z", str(size), str(size), directory / "windows.png", "--out", target],
            check=True, stdout=subprocess.DEVNULL,
        )
        data = target.read_bytes()
        if struct.unpack_from(">IIBB", data, 16) != (size, size, 8, 6):
            raise ValueError(f"Expected {size}×{size} RGBA PNG")
        dim = size % 256  # ICO uses 0 for 256 px.
        header.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        images.extend(data)
        offset += len(data)
    return bytes(header + images)


if __name__ == "__main__":
    destination = ASSETS / "icons"
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        staging = Path(tmp)
        subprocess.run(
            ["swift", SCRIPTS / "render-icons.swift", ASSETS / "brand/logo.png", staging],
            check=True,
        )
        (staging / "icon.ico").write_bytes(pack_ico(staging))
        for filename in ("tray.png", "icon.png", "icon.ico"):
            shutil.copyfile(staging / filename, destination / filename)
    print(f"Generated TailKitty app and tray icons in {destination}")
