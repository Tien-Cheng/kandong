"""Settings: what each thing changes, recording a shortcut, and a desktop whose shortcuts Kandong can't set."""
import shutil
from window_data import *
for name in ("http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"): os.environ[name] = "http://127.0.0.1:9"
def saved(): return json.load(open(f"{CONFIG}/settings.json"))
def lookups():
    db = sqlite3.connect(f"{HOME}/.local/share/kandong/history.sqlite"); count = db.execute("SELECT COUNT(*) FROM lookups").fetchone()[0]; db.close()
    return count
def pick(row, choice): press(row, "combo box"); press(choice, "label"); time.sleep(.3)
def binding(command): return next((gsettings("get", f"{KEYS}:{path}", "binding") for path in paths() if command in gsettings("get", f"{KEYS}:{path}", "command")), None)
KEYS = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding"
def paths(): return [path for path in gsettings("get", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings").split("'") if path.startswith("/")]

settings(history_days=365); vocabulary(); terms()
history([(200, "selection", "learn", "加油", "You've got this", "Mock"), (40 * 86400, "selection", "learn", "你好", "Hello", "Mock")])
os.makedirs(f"{CONFIG}/dictionaries", exist_ok=True)
open(f"{CONFIG}/dictionaries/mine.u8", "w").write("# Mine\n多模態 多模态 [duo1 mo2 tai4] /multimodal/\n")
go("settings"); size(1000); until(lambda: says("Ctrl+Alt+L"), what="the shortcuts")
shot("settings-1"); move(600, 500); wheel(7); time.sleep(.4); shot("settings-2"); wheel(7); time.sleep(.4); shot("settings-3"); wheel(30); time.sleep(.4); shot("settings-4")

# At login, and the switches.
login = f"{HOME}/.config/autostart/com.tiencheng.kandong.desktop"
press("Open Kandong at Login", "switch"); until(lambda: os.path.exists(login), what="the entry"); assert "background" in open(login).read()
press("Open Kandong at Login", "switch"); until(lambda: not os.path.exists(login), what="it to go")
pick("My Level", "HSK 4"); until(lambda: saved()["my_level"] == 4, what="the level")
press("Pinyin Only Above My Level", "switch"); until(lambda: saved()["pinyin_for_unknown_only"], what="the switch")
pick("Chinese Typeface", "This computer’s own"); until(lambda: saved()["typeface"] == "system", what="the typeface")
press("Always Explain", "switch"); until(lambda: saved()["always_explain"], what="the switch")
press("Check for Updates Automatically", "switch"); until(lambda: saved()["check_for_updates"], what="the switch")
press("Check Now", "button"); time.sleep(1.5); shot("settings-update")

# Grammar: a level that isn't here yet is downloaded, which fails, and one that is here is just shown.
assert saved()["grammar"] == ["hsk1-2"]
press("HSK 3–4", "switch"); until(lambda: says("The patterns couldn’t be downloaded"), what="the failure"); time.sleep(.3); shot("settings-grammar-failed")
assert saved()["grammar"] == ["hsk1-2"] and says("Not downloaded")
os.makedirs(f"{HOME}/.local/share/kandong/grammar", exist_ok=True); shutil.copy(f"{os.environ["KANDONG_REPO"]}/grammar/hsk7-9.txt", f"{HOME}/.local/share/kandong/grammar/")
press("HSK 7–9", "switch"); until(lambda: saved()["grammar"] == ["hsk1-2", "hsk7-9"], what="the level")
press("HSK 1–2", "switch"); until(lambda: saved()["grammar"] == ["hsk7-9"], what="it to go"); shot("settings-grammar")

# Keeping less of History asks first.
pick("Keep History For", "1 month"); until(lambda: says("Delete Older Lookups?"), what="the question"); time.sleep(.3); shot("settings-history"); key(ESC); time.sleep(.5)
assert saved()["history_days"] == 365 and lookups() == 2
pick("Keep History For", "1 month"); press("Delete", "button"); until(lambda: saved()["history_days"] == 30, what="the days"); until(lambda: lookups() == 1, what="the old one to go")
pick("Keep History For", "Ever"); until(lambda: saved()["history_days"] == 0, what="for ever"); time.sleep(.5); assert lookups() == 1

# Dictionaries: a failed download says so, and one is deleted after a question.
press("Download", "button"); until(lambda: says("Couldn't download"), what="the failure"); shot("settings-download"); assert find("Download", "button")
press("Delete mine", "button"); time.sleep(.4); shot("settings-dictionary"); press("Delete", "button"); until(lambda: not os.path.exists(f"{CONFIG}/dictionaries/mine.u8"), what="it to go")

# Recording a shortcut: one for typing and one that is taken are refused.
press("Look up the selection", "list item"); time.sleep(1); shot("shortcut")
key("j"); time.sleep(.3); assert says("Hold Ctrl, Alt or Super"); shot("shortcut-plain")
key(CTRL, ALT, "s"); until(lambda: says("already uses those keys"), what="the refusal"); shot("shortcut-taken")
key(CTRL, ALT, SHIFT, "j"); until(lambda: "j" in (binding("selection") or ""), what="the new keys"); time.sleep(.6); shot("shortcut-kept"); print(binding("selection"))
press("Look up the selection", "list item"); time.sleep(.5); key(0xFF08); until(lambda: binding("selection") in (None, "''"), what="none")
press("Restore Defaults", "button"); until(lambda: "l" in (binding("selection") or ""), what="the defaults"); print(binding("selection"))

# About, and the same on another desktop.
press("About Kandong", "list item"); until(lambda: says("Legal"), what="About"); shot("about"); press("Legal", "list item"); time.sleep(.6); shot("about-legal"); key(ESC); key(ESC); time.sleep(.5)
is_fine()
subprocess.run([BIN, "quit"]); time.sleep(1); os.environ["XDG_CURRENT_DESKTOP"] = "KDE"
go("settings"); until(lambda: find("Copy “kandong selection”", "button"), what="the commands"); shot("settings-other"); size(360); shot("settings-other-narrow")
is_fine(); print("ok")
