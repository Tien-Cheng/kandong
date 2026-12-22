# dmgbuild settings for scripts/make-dmg.sh. Positions match scripts/dmg/make-background.swift.
import os

app = defines["app"]  # noqa: F821 (dmgbuild provides it)

format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}
# No hide_extensions: it puts Finder info on the app, which breaks its code signature.
icon = os.path.join(app, "Contents", "Resources", "AppIcon.icns")

background = defines["background"]  # noqa: F821
window_rect = ((200, 160), (640, 500))
default_view = "icon-view"
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False

icon_size = 112
text_size = 13
icon_locations = {os.path.basename(app): (170, 120), "Applications": (470, 120)}
