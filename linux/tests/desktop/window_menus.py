"""What can be done to one Lookup or word, with the keyboard; and the window on a first run."""
from window_data import *
MENU, BACKSPACE = 0xFF67, 0xFF08
def count():
    db = sqlite3.connect(f"{HOME}/.local/share/kandong/history.sqlite"); n = db.execute("SELECT COUNT(*) FROM lookups").fetchone()[0]; db.close()
    return n
def clipboard():
    js("global._clip = null; imports.gi.St.Clipboard.get_default().get_text(imports.gi.St.ClipboardType.CLIPBOARD, (c, text) => global._clip = text || '')")
    until(lambda: js("global._clip") is not None, what="the clipboard"); return js("global._clip")
def words(): return [name for name in names("label") if name in ("火锅", "还", "多模态", "体验", "吗", "新")]
def choose(down):
    """An item, by how many are above it."""
    for _ in range(down): key(DOWN)
    key(ENTER); time.sleep(.4)

settings(has_added_shortcuts=True); history(); vocabulary(); terms()
go("history"); until(lambda: says("before seven"), what="History")

# The first Lookup's menu, without the mouse.
def menu(): key(CTRL, "f"); key(TAB); key(MENU); time.sleep(.5)
menu(); choose(3); assert clipboard().startswith("I still haven’t"), clipboard()
menu(); choose(1); shot("menus-again"); choose(3)
until(lambda: any("火锅" in str(r["messages"]) for r in Ai.requests), what="the Backend to be asked"); until(lambda: focus() == "Kandong", what="the panel"); time.sleep(1.5); shot("menus-panel"); key(ESC)
until(lambda: focus().startswith("History"), what="the window"); time.sleep(.5)
before = count(); key(CTRL, "f"); key(TAB); key(DELETE); until(lambda: count() == before - 1, what="one fewer")
press("Clear History…", "button"); time.sleep(.5); press("Clear History", "button"); until(lambda: count() == 0, what="none"); until(lambda: says("No Lookups Yet"), what="the empty page")

# Words: sorted by a header, found by a file changed elsewhere, and their sentence looked up.
go("vocabulary"); until(lambda: says("7–9"), what="the HSK levels"); print(words())
press("Seen", "button") if find("Seen", "button") else press("Seen"); time.sleep(.5); first = words(); press("Seen", "button") if find("Seen", "button") else press("Seen"); time.sleep(.5)
print(first, words()); assert first != words() and "火锅" in (first[0], words()[0]); shot("menus-sorted")
with open(f"{CONFIG}/vocabulary.csv", "a") as file: file.write("新,新,xīn,new,,2027-01-02,\n")
until(lambda: "新" in words(), what="the word added elsewhere")
Ai.requests.clear(); press("火锅", "label"); key(MENU); time.sleep(.4); shot("menus-word")
choose(1); until(lambda: any("今晚我请你" in str(r["messages"]) for r in Ai.requests), what="the sentence"); key(ESC)
is_fine()

# A first run: no Backend but ChatGPT, and none chosen.
subprocess.run([BIN, "quit"]); time.sleep(1); os.remove(f"{CONFIG}/settings.json"); gsettings("set", "org.gnome.desktop.interface", "color-scheme", "default")
go("ai"); time.sleep(1); shot("menus-first-run"); is_fine(); print("ok")
