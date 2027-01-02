"""Shortcuts through GNOME itself, the top bar's menu, and opening at login."""
import ast, glob
from drive import *
KEYS = "org.gnome.settings-daemon.plugins.media-keys"
def gsettings(*arguments): return subprocess.run(["gsettings", *arguments], check=True, capture_output=True, text=True).stdout.strip()
def binding(name): return ast.literal_eval(gsettings("get", f"{KEYS}.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/{name}/", "binding"))

settings()
js('Main.extensionManager.enableExtension("ubuntu-appindicators@ubuntu.com")')
# Something already has Kandong's Ctrl+Alt+S.
mine = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/"
for key_, value in (("name", "Mine"), ("command", "true"), ("binding", "<Alt><Primary>S")): gsettings("set", f"{KEYS}.custom-keybinding:{mine}", key_, value)
gsettings("set", KEYS, "custom-keybindings", str([mine]))
daemon = subprocess.Popen(["/usr/libexec/gsd-media-keys"], stderr=subprocess.DEVNULL); atexit.register(daemon.kill)
kandong()
until(lambda: "kandong-clipboard-local" in gsettings("get", KEYS, "custom-keybindings"), what="the shortcuts")
paths = ast.literal_eval(gsettings("get", KEYS, "custom-keybindings"))
assert mine in paths and len(paths) == 6, paths
assert "“Mine” already uses" in log(), log()
assert binding("kandong-selection") == "<Control><Alt>l" and binding("kandong-selection-local") == "<Control><Alt><Shift>l"

other_app("上次的钱我还没还你，今晚我请你吃火锅，行吗？")
key(CTRL, "a"); time.sleep(1)
key(CTRL, ALT, "l")
until(lambda: focus() == "Kandong", what="the panel from a shortcut")
key(ESC)

items = until(lambda: js('Object.keys(Main.panel.statusArea).filter(name => /tiencheng|appindicator/i.test(name))'), what="the icon in the top bar")
js(f'Main.panel.statusArea["{items[0]}"].menu.open(false)'); time.sleep(1)
shot("tray")
labels = js(f'Main.panel.statusArea["{items[0]}"].menu._getMenuItems().map(item => item.label ? item.label.text : "")')
print(labels)
assert "With the Local Backend (Mock)" in labels and "Quit Kandong" in labels
until(lambda: focus() != "Kandong", what="the panel to close")
key(DOWN); key(ENTER)
until(lambda: focus() == "Kandong", what="the panel from the icon")
shot("tray-panel")
assert "CRITICAL" not in log() and "panicked" not in log(), log()
print("ok")
