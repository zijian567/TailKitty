"""Finder layout, in points. Positions are the centres of the real, draggable icons."""
import os

app = defines["app"]
files = [app]
symlinks = {"Applications": "/Applications"}
icon = os.path.join(app, "Contents", "Resources", "AppIcon.icns")
background = defines["background"]
# Finder counts the title and optional path bars in these bounds.
window_rect = ((180, 140), (762, 436))
icon_size = 124
text_size = 14
icon_locations = {"TailKitty.app": (194, 190), "Applications": (568, 190)}
format = "UDZO"
compression_level = 9
