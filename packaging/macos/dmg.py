# The macOS disk image's window, read by dmgbuild (scripts/release/package.sh passes `app`). Positions are the icons'
# centres in points. scripts/release/dmg-background.py draws the picture from them.
import os.path

SIZE = (660, 420)
APP, FOLDER = (180, 168), (480, 168)

app = defines["app"]  # noqa: F821
name = os.path.basename(app)
files = [app]
symlinks = {"Applications": "/Applications"}
icon_locations = {name: APP, "Applications": FOLDER}

background = defines.get("background")  # noqa: F821
icon = defines.get("icon")  # noqa: F821
window_rect = ((200, 200), SIZE)
default_view = "icon-view"
icon_size = 128
text_size = 13
format = "UDZO"
