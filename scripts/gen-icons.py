#!/usr/bin/env python3
"""Generates crisp RGBA PNG app icons & macOS menu-bar template tray icon for PawCursor."""
import math
import os
import struct
import zlib


def encode_rgba_png(width: int, height: int, pixel_fn) -> bytes:
    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter type 0
        for x in range(width):
            r, g, b, a = pixel_fn(x, y, width, height)
            raw.extend((r, g, b, a))

    def chunk(tag: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def write_rgba_png(path: str, width: int, height: int, pixel_fn) -> None:
    png = encode_rgba_png(width, height, pixel_fn)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(png)


def encode_bgra_dib(width: int, height: int, pixel_fn) -> bytes:
    xor_data = bytearray()
    and_row_bytes = ((width + 31) // 32) * 4
    and_data = bytearray()
    for y in range(height - 1, -1, -1):
        row_mask = bytearray(and_row_bytes)
        for x in range(width):
            r, g, b, a = pixel_fn(x, y, width, height)
            xor_data.extend((b, g, r, a))
            if a == 0:
                row_mask[x // 8] |= 1 << (7 - (x % 8))
        and_data.extend(row_mask)

    header = struct.pack(
        "<IiiHHIIiiII",
        40,  # biSize
        width,
        height * 2,  # XOR + AND mask height
        1,  # biPlanes
        32,  # biBitCount
        0,  # BI_RGB
        len(xor_data) + len(and_data),
        0,
        0,
        0,
        0,
    )
    return header + bytes(xor_data) + bytes(and_data)


def write_ico(path: str, sizes: list[int], pixel_fn) -> None:
    entries: list[tuple[int, bytes]] = []
    for sz in sizes:
        payload = encode_rgba_png(sz, sz, pixel_fn) if sz >= 256 else encode_bgra_dib(sz, sz, pixel_fn)
        entries.append((sz, payload))

    out = bytearray(struct.pack("<HHH", 0, 1, len(entries)))
    offset = 6 + 16 * len(entries)
    for sz, payload in entries:
        dim = 0 if sz >= 256 else sz
        out.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(payload), offset))
        offset += len(payload)
    for _, payload in entries:
        out.extend(payload)

    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(out)


def sd_circle(px: float, py: float, cx: float, cy: float, r: float) -> float:
    return math.hypot(px - cx, py - cy) - r


def sd_triangle(px: float, py: float, ax: float, ay: float, bx: float, by: float, cx: float, cy: float) -> float:
    # Barycentric inside test + edge distance
    def edge_dist(x1, y1, x2, y2):
        vx, vy = x2 - x1, y2 - y1
        wx, wy = px - x1, py - y1
        t = max(0.0, min(1.0, (wx * vx + wy * vy) / (vx * vx + vy * vy + 1e-9)))
        return math.hypot(px - (x1 + t * vx), py - (y1 + t * vy))

    d = min(edge_dist(ax, ay, bx, by), edge_dist(bx, by, cx, cy), edge_dist(cx, cy, ax, ay))
    c1 = (bx - ax) * (py - ay) - (by - ay) * (px - ax)
    c2 = (cx - bx) * (py - by) - (cy - by) * (px - bx)
    c3 = (ax - cx) * (py - cy) - (ay - cy) * (px - cx)
    inside = (c1 >= 0 and c2 >= 0 and c3 >= 0) or (c1 <= 0 and c2 <= 0 and c3 <= 0)
    return -d if inside else d


def cat_head_sdf(nx: float, ny: float) -> float:
    # Normalized coordinates [-1, 1]
    head = sd_circle(nx, ny - 0.08, 0.0, 0.0, 0.50)
    ear_l = sd_triangle(nx, ny, -0.46, -0.10, -0.42, -0.66, -0.06, -0.34) - 0.05
    ear_r = sd_triangle(nx, ny, 0.46, -0.10, 0.42, -0.66, 0.06, -0.34) - 0.05
    return min(head, ear_l, ear_r)


def app_icon_pixel(x: int, y: int, w: int, h: int):
    nx = (x + 0.5) / w * 2.0 - 1.0
    ny = (y + 0.5) / h * 2.0 - 1.0
    aa = 2.2 / w

    # Rounded warm amber card background
    bx = max(abs(nx) - 0.56, 0.0)
    by = max(abs(ny) - 0.56, 0.0)
    bg_d = math.hypot(bx, by) - 0.34
    if bg_d > aa:
        return (0, 0, 0, 0)
    bg_alpha = max(0.0, min(1.0, 0.5 - bg_d / (2 * aa)))

    cat_d = cat_head_sdf(nx, ny)
    # White die-cut sticker border around black cat head
    sticker_d = cat_head_sdf(nx, ny) - 0.10

    r, g, b = 233, 180, 58  # --amber-pad

    if sticker_d < aa:
        t = max(0.0, min(1.0, 0.5 - sticker_d / (2 * aa)))
        r = int(r * (1 - t) + 255 * t)
        g = int(g * (1 - t) + 255 * t)
        b = int(b * (1 - t) + 255 * t)

    if cat_d < aa:
        t = max(0.0, min(1.0, 0.5 - cat_d / (2 * aa)))
        r = int(r * (1 - t) + 22 * t)
        g = int(g * (1 - t) + 22 * t)
        b = int(b * (1 - t) + 24 * t)

    # Golden cat eyes
    eye_l = sd_circle(nx, ny, -0.19, 0.06, 0.095)
    eye_r = sd_circle(nx, ny, 0.19, 0.06, 0.095)
    eye_d = min(eye_l, eye_r)
    if eye_d < aa:
        t = max(0.0, min(1.0, 0.5 - eye_d / (2 * aa)))
        r = int(r * (1 - t) + 244 * t)
        g = int(g * (1 - t) + 185 * t)
        b = int(b * (1 - t) + 59 * t)

    return (r, g, b, int(bg_alpha * 255))


def tray_icon_pixel(x: int, y: int, w: int, h: int):
    # Monochrome black + alpha template icon for macOS Menu Bar (adapts automatically to dark/light bar)
    nx = (x + 0.5) / w * 2.0 - 1.0
    ny = (y + 0.5) / h * 2.0 - 1.0
    aa = 2.4 / w

    cat_d = cat_head_sdf(nx * 0.92, ny * 0.92)
    if cat_d > aa:
        return (0, 0, 0, 0)
    alpha = max(0.0, min(1.0, 0.5 - cat_d / (2 * aa)))

    # Cut out eyes so template icon has expressive hollow eyes in menu bar!
    eye_d = min(
        sd_circle(nx * 0.92, ny * 0.92, -0.19, 0.06, 0.095),
        sd_circle(nx * 0.92, ny * 0.92, 0.19, 0.06, 0.095),
    )
    if eye_d < aa:
        cut = max(0.0, min(1.0, 0.5 - eye_d / (2 * aa)))
        alpha *= 1.0 - cut

    return (0, 0, 0, int(alpha * 255))


if __name__ == "__main__":
    base = os.path.join(os.path.dirname(__file__), "..", "assets", "icons")
    for size, name in [
        (32, "32x32.png"),
        (128, "128x128.png"),
        (256, "128x128@2x.png"),
        (256, "icon.png"),
    ]:
        write_rgba_png(os.path.join(base, name), size, size, app_icon_pixel)
    write_rgba_png(os.path.join(base, "tray.png"), 44, 44, tray_icon_pixel)
    write_ico(os.path.join(base, "icon.ico"), [16, 24, 32, 48, 64, 128, 256], app_icon_pixel)
    print("Generated RGBA PNG & ICO icons in", os.path.abspath(base))
