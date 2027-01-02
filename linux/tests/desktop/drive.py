"""Keyboard, mouse, screenshots and a stand-in AI server for scenarios run by run.sh: `from drive import *`."""
import atexit, http.server, json, os, subprocess, threading, time
import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

OUT, BIN, HOME = os.environ["KANDONG_OUT"], os.environ["KANDONG_BIN"], os.environ["KANDONG_TEST_HOME"]
CONFIG = f"{HOME}/.config/kandong"
SHIFT, CTRL, ALT, SUPER = 0xFFE1, 0xFFE3, 0xFFE9, 0xFFEB
ESC, LEFT, UP, RIGHT, DOWN, TAB, ENTER, SPACE, DELETE = 0xFF1B, 0xFF51, 0xFF52, 0xFF53, 0xFF54, 0xFF09, 0xFF0D, 0x20, 0xFFFF
bus = Gio.bus_get_sync(Gio.BusType.SESSION)

def call(name, path, interface, method, arguments=None):
    return bus.call_sync(name, path, interface, method, arguments, None, 0, 8000, None).unpack()

def until(check, seconds=10, what="it"):
    """Waits for `check()` to be true and returns it; fails the scenario if it never is."""
    end = time.time() + seconds
    while time.time() < end:
        if value := check(): return value
        time.sleep(.05)
    shot("failed")
    raise SystemExit(f"Waited {seconds} s for {what}: see {OUT}/failed.png")

def owned(name):
    return call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", GLib.Variant("(s)", (name,)))[0]

def js(code):
    """Runs JavaScript in GNOME Shell; its value, decoded."""
    ok, value = call("org.gnome.Shell", "/org/gnome/Shell", "org.gnome.Shell", "Eval", GLib.Variant("(s)", (code,)))
    return json.loads(value) if ok and value else None

def shot(name):
    """Saves the whole screen as OUT/name.png."""
    call("org.gnome.Shell.Screenshot", "/org/gnome/Shell/Screenshot", "org.gnome.Shell.Screenshot", "Screenshot",
         GLib.Variant("(bbs)", (False, False, f"{OUT}/{name}.png")))

def focus():
    """The title of the window with the keyboard, or ""."""
    return js('global.display.focus_window ? global.display.focus_window.title : ""')

def windows():
    return js("global.get_window_actors().map(a => a.meta_window.title)")

RD = "org.gnome.Mutter.RemoteDesktop"
def input_(method, signature, *values):
    call(RD, session, RD + ".Session", method, GLib.Variant(signature, values))

def key(*symbols):
    """Presses keys together: key(CTRL, "a"), key(ESC)."""
    symbols = [Gdk_symbol(s) for s in symbols]
    for s in symbols: input_("NotifyKeyboardKeysym", "(ub)", s, True); time.sleep(.02)
    for s in reversed(symbols): input_("NotifyKeyboardKeysym", "(ub)", s, False); time.sleep(.02)
    time.sleep(.1)

def Gdk_symbol(s):
    return s if isinstance(s, int) else ord(s) if ord(s) < 256 else 0x01000000 | ord(s)

def type_(text):
    for c in text: key(c)

def click(x, y):
    """Clicks at a place on the 1280x900 screen, as in the screenshots."""
    # From the bottom right, as the top left corner opens the overview.
    input_("NotifyPointerMotionRelative", "(dd)", 5000.0, 5000.0); time.sleep(.05)
    # Relative motion is accelerated, so it is put right from where it landed.
    for _ in range(20):
        px, py = js("global.get_pointer().slice(0, 2)")
        if abs(px - x) < 1.5 and abs(py - y) < 1.5: break
        input_("NotifyPointerMotionRelative", "(dd)", (x - px) * .7, (y - py) * .7); time.sleep(.03)
    for down in (True, False): input_("NotifyPointerButton", "(ib)", 0x110, down); time.sleep(.05)
    time.sleep(.15)

def kandong(*arguments, **options):
    """Runs a command in a Kandong that stays running; started on first use."""
    global process
    if process is None or process.poll() is not None:
        process = subprocess.Popen([BIN, "background"], stderr=open(f"{OUT}/kandong.log", "a"))
        until(lambda: owned("com.tiencheng.kandong"), what="Kandong to start")
    if arguments: subprocess.run([BIN, *arguments], check=True, timeout=10, **options)

def log():
    return open(f"{OUT}/kandong.log").read()

def other_app(text, title="Chat"):
    """A window of another app with `text` in it, focused; key(CTRL, "a") selects it."""
    code = ("import gi,sys; gi.require_version('Gtk','4.0'); from gi.repository import Gtk\n"
            "def go(a):\n w=Gtk.ApplicationWindow(application=a,title=sys.argv[2],default_width=600,default_height=300); v=Gtk.TextView(wrap_mode=2)\n"
            " v.get_buffer().set_text(sys.argv[1]); w.set_child(v); w.present(); v.grab_focus()\n"
            "a=Gtk.Application(); a.connect('activate',go); a.run()")
    app = subprocess.Popen(["python3", "-c", code, text, title], stderr=subprocess.DEVNULL)
    atexit.register(app.kill)
    until(lambda: focus() == title, what=title)
    return app

class Ai(http.server.BaseHTTPRequestHandler):
    """An OpenAI-compatible server on port PORT. Set Ai.reply to a function of the request's body that
    returns the reply's text, or (status, body) for an error. Requests are kept in Ai.requests."""
    requests, delay = [], .005
    def reply(body):
        system, user = body["messages"][0]["content"], body["messages"][-1]["content"]
        if "patient Chinese teacher" in system: return "- **Structure**: 还没 (`hái méi`) + verb = *not yet*.\n- **Words**: **请** qǐng here means *to treat*."
        schema = (body.get("response_format") or {}).get("json_schema", {}).get("schema", {}).get("properties", {})
        answer = {}
        for name, value in schema.items():
            if name == "translation": answer[name] = "I still haven’t paid you back for last time. How about I treat you to hot pot tonight?"
            elif name == "chinese" and value["type"] == "string": answer[name] = "行！我七点前到，别点太辣的。"
            elif name in ("passages", "chinese"): answer[name] = {k: f"Passage {k}." if name == "passages" else f"这是第{k}段。" for k in value["properties"]}
            elif name == "readings": answer[name] = {k: v["enum"][0] for k, v in value["properties"].items()}
            elif name == "readingCorrections": answer[name] = []
            elif name == "note": answer[name] = "Casual; fine for friends."
        return json.dumps(answer or {"translation": "No schema was sent."}, ensure_ascii=False)
    def log_message(self, *_): pass
    def do_GET(self):
        body = json.dumps({"object": "list", "data": [{"id": "mock-small", "object": "model"}, {"id": "mock-large", "object": "model"}]}).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        Ai.requests.append({"path": self.path, "key": self.headers.get("Authorization"), **body})
        reply = Ai.reply(body)
        if isinstance(reply, tuple):
            self.send_response(reply[0]); self.end_headers(); self.wfile.write(reply[1].encode()); return
        self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.end_headers()
        try:
            for i in range(0, len(reply), 6):
                self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {'content': reply[i:i + 6]}}]})}\n\n".encode()); self.wfile.flush(); time.sleep(Ai.delay)
            self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {}, 'finish_reason': 'stop'}]})}\n\ndata: [DONE]\n\n".encode())
        except BrokenPipeError: pass

_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ai)
PORT = _server.server_port
threading.Thread(target=_server.serve_forever, daemon=True).start()

def settings(**changes):
    """Writes settings.json, before Kandong starts, with the stand-in AI as Default and Local Backend."""
    os.makedirs(CONFIG, exist_ok=True)
    mock = {"id": "mock", "name": "Mock", "kind": {"type": "openAi", "preset": "other", "url": f"http://127.0.0.1:{PORT}/v1"}, "model": "mock-small"}
    chatgpt = {"id": "chatgpt", "name": "ChatGPT", "kind": {"type": "chatGpt", "account": None}}
    with open(f"{CONFIG}/settings.json", "w") as file:
        json.dump({"backends": [chatgpt, mock], "default_backend": "mock", "local_backend": "mock", "has_chosen_level": True,
                   "has_answered_open_at_login": True, "check_for_updates": False, **changes}, file)

process = None
_end = time.time() + 25
while time.time() < _end and not (owned(RD) and owned("org.gnome.Shell.Screenshot")): time.sleep(.1)
session = call(RD, "/org/gnome/Mutter/RemoteDesktop", RD, "CreateSession")[0]
call(RD, session, RD + ".Session", "Start")
while time.time() < _end and js("Main.overview.visible || Main.layoutManager._startingUp") is not False:
    js("Main.overview.hide()"); time.sleep(.2)
key(SHIFT)  # The first key only makes the keyboard.
@atexit.register
def _quit():
    if process is not None and process.poll() is None: subprocess.run([BIN, "quit"], timeout=10)
