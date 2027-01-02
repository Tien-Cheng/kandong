"""What the main window's scenarios share: things to show, and ways to get about."""
import csv, sqlite3
from drive import *
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

def gsettings(*arguments):
    """In this session's own settings."""
    return subprocess.run(["gsettings", *arguments], check=True, capture_output=True, text=True).stdout.strip()

gsettings("set", "org.gnome.desktop.interface", "toolkit-accessibility", "true")
gsettings("set", "org.gnome.desktop.interface", "enable-hot-corners", "false")
Atspi.init()

def dark(on=True): gsettings("set", "org.gnome.desktop.interface", "color-scheme", "prefer-dark" if on else "default"); time.sleep(.8)

TITLE = "Kandong"
def size(width, height=800):
    js(f"global.get_window_actors().map(a => a.meta_window).filter(w => w.title.endsWith('{TITLE}')).forEach(w => w.move_resize_frame(true, 20, 40, {width}, {height}))")
    time.sleep(.8)

def primary():
    """What the user has selected, in any app."""
    js("global._primary = null; imports.gi.St.Clipboard.get_default().get_text(imports.gi.St.ClipboardType.PRIMARY, (c, text) => global._primary = text || '')")
    until(lambda: js("global._primary") is not None, what="the primary selection")
    return js("global._primary")

def everything(node=None):
    """Every widget on show in Kandong, as a screen reader is told of it."""
    if node is None:
        desktop = Atspi.get_desktop(0)
        apps = [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]
        for app in apps:
            if app and app.get_name() == "kandong":
                for i in range(app.get_child_count()): yield from everything(app.get_child_at_index(i))
        return
    try:
        if not node.get_state_set().contains(Atspi.StateType.SHOWING): return
        yield node
        children = [node.get_child_at_index(i) for i in range(node.get_child_count())]
    except GLib.Error: return  # It went while we looked.
    for child in children:
        if child: yield from everything(child)

def find(name, role=None):
    """The widget on show with a name (or the start of one, before an ellipsis), or None."""
    for node in everything():
        try:
            if node.get_name() == name and (role is None or node.get_role_name() == role): return node
        except GLib.Error: pass

def press(name, role=None):
    """Clicks the middle of a widget, scrolling to it first if the list is long."""
    node = until(lambda: find(name, role), what=f"“{name}” ({role})")
    left, top = js("(() => { const r = global.display.focus_window.get_frame_rect(); return [r.x, r.y]; })()")
    list_ = node
    while list_ and list_.get_role_name() != "scroll pane": list_ = list_.get_parent()
    place = list_ and list_.get_extents(Atspi.CoordType.WINDOW)
    has_moved = False
    for _ in range(60):
        at = node.get_extents(Atspi.CoordType.WINDOW); y = at.y + at.height / 2
        if not place or place.y + 8 < y < place.y + place.height - 8: break
        if not has_moved: move(left + place.x + 12, top + place.y + place.height / 2); has_moved = True
        wheel(1 if y > place.y + place.height / 2 else -1)
    click(left + at.x + at.width / 2, top + y); time.sleep(.4)

def move(x, y):
    """Points there, as `click` does before it clicks."""
    input_("NotifyPointerMotionRelative", "(dd)", 5000.0, 5000.0); time.sleep(.05)
    for _ in range(20):
        px, py = js("global.get_pointer().slice(0, 2)")
        if abs(px - x) < 1.5 and abs(py - y) < 1.5: break
        input_("NotifyPointerMotionRelative", "(dd)", (x - px) * .7, (y - py) * .7); time.sleep(.03)

def wheel(steps):
    input_("NotifyPointerAxisDiscrete", "(ui)", 0, steps); time.sleep(.12)
    return True

def go(tab):
    """Opens a section the way `kandong history` does."""
    kandong(tab); until(lambda: focus().lower().startswith(tab), what=f"{tab}"); time.sleep(.5)

def paste(text):
    """Types what isn't on the keyboard, such as Chinese."""
    js(f"imports.gi.St.Clipboard.get_default().set_text(imports.gi.St.ClipboardType.CLIPBOARD, {json.dumps(text)})"); time.sleep(.2)
    key(CTRL, "v"); time.sleep(.2)

def names(role): return [node.get_name() for node in everything() if node.get_role_name() == role]
def says(text): return any(text in (node.get_name() or "") for node in everything())

def is_fine(): assert "CRITICAL" not in log() and "WARNING" not in log() and "panicked" not in log(), log()

def history(entries=None):
    """The Mac's tables, which are also Kandong for Linux's."""
    os.makedirs(f"{HOME}/.local/share/kandong", exist_ok=True)
    db = sqlite3.connect(f"{HOME}/.local/share/kandong/history.sqlite")
    db.execute("""CREATE TABLE IF NOT EXISTS lookups (id INTEGER PRIMARY KEY AUTOINCREMENT, created_at REAL NOT NULL, source TEXT NOT NULL, direction TEXT NOT NULL,
        text TEXT NOT NULL, translation TEXT NOT NULL DEFAULT '', backend TEXT NOT NULL DEFAULT '', passages TEXT NOT NULL DEFAULT '', backend_id TEXT NOT NULL DEFAULT '',
        backend_local INTEGER NOT NULL DEFAULT 0)""")
    db.execute("CREATE TABLE IF NOT EXISTS encounters (word TEXT PRIMARY KEY, count INTEGER NOT NULL, last_seen REAL NOT NULL)")
    for ago, source, direction, text, translation, backend in entries or [
        (200, "selection", "learn", "上次的钱我还没还你，今晚我请你吃火锅，行吗？", "I still haven’t paid you back for last time. How about I treat you to hot pot tonight?", "Mock · mock-small"),
        (4000, "clipboard", "reverse", "I'll be there before seven. Don't order anything too spicy.", "行！我七点前到，别点太辣的。", "ChatGPT · gpt-6.1"),
        (90000, "screenCapture", "learn", "随着大模型技术的快速发展，越来越多的企业开始将多模态能力融入自己的产品之中，以提升用户体验，并在激烈的市场竞争中占据有利位置。" * 3,
         "As large-model technology develops rapidly, more and more companies are building multimodal abilities into their products. " * 3, "Mock · mock-small"),
        (200000, "otherApp", "learn", "加油 <b>&amp;</b> 100%", "", ""),
    ]: db.execute("INSERT INTO lookups (created_at, source, direction, text, translation, backend) VALUES (?, ?, ?, ?, ?, ?)", (time.time() - ago, source, direction, text, translation, backend))
    db.executemany("INSERT OR REPLACE INTO encounters VALUES (?, ?, ?)", [("火锅", 12, time.time()), ("还", 3, time.time())])
    db.commit(); db.close()

def table(name, rows):
    os.makedirs(CONFIG, exist_ok=True)
    with open(f"{CONFIG}/{name}", "w", newline="") as file: csv.writer(file).writerows(rows)

def rows(name):
    with open(f"{CONFIG}/{name}", newline="") as file: return list(csv.reader(file))

def vocabulary():
    table("vocabulary.csv", [["simplified", "traditional", "pinyin", "gloss", "source_sentence", "added_at", "mine"],
        ["火锅", "火鍋", "huǒ guō", "hot pot", "今晚我请你吃火锅，行吗？", "2026-12-30", "yum"],
        ["还", "還", "hái", "still; yet; even more; also; too; in addition", "上次的钱我还没还你。", "2026-12-30", ""],
        ["多模态", "多模態", "duō mó tài", "multimodal", "越来越多的企业开始将多模态能力融入自己的产品之中", "2026-12-31", ""],
        ["体验", "體驗", "tǐ yàn", "to experience for oneself; experience (of using something)", "以提升用户体验", "2027-01-01", ""],
        ["吗", "嗎", "ma", "(question particle for \"yes-no\" questions)", "", "2027-01-01", ""]])

def terms():
    table("terms.csv", [["chinese", "english", "note"], ["加油", "you've got this", "Not “add oil”"], ["小明", "Xiaoming", "a colleague"], ["大模型", "large model", ""]])
