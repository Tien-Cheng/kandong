"""Where text comes from and may go: a second Lookup of a selection, a picture, Lookups that stay on this computer, closing early."""
from panel_common import *
gsettings("enable-hot-corners", "false")
settings(backends=[backend("Cloud", 443, "cloud.invalid"), backend("Mock")], default_backend="mock")

# Mixed text selected and looked up again is said all in Chinese; other text again closes the panel.
chat = other_app(MIXED); key(CTRL, "a"); time.sleep(.3)
kandong("selection"); until(lambda: focus() == "Kandong", what="the panel"); until(lambda: len(Ai.requests) == 1, what="Learn"); time.sleep(1)
kandong("selection"); until(lambda: len(Ai.requests) == 2, what="the flip"); time.sleep(1); shot("flipped")
assert [row[3] for row in history()] == ["learn", "reverse"], history()

# Ctrl+Shift+C copies the Chinese, which the clipboard Lookup then finds.
key(CTRL, SHIFT, "c"); time.sleep(.5); key(ESC); until(lambda: focus() == "Chat", what="the panel to close")
kandong("clipboard"); until(lambda: focus() == "Kandong", what="the panel"); time.sleep(1.5); shot("clipboard")
assert history()[-1][0] == "行！我七点前到，别点太辣的。", history()[-1]
kandong("clipboard"); time.sleep(.5); key(ESC); until(lambda: focus() == "Chat", what="the panel to close")

# Closing stops the Backend, and nothing half done is kept.
Ai.delay = .2
look_up(SHORT); key(ESC); time.sleep(1); assert history()[-1][:2] == (SHORT, ""), history()[-1]
Ai.delay = .005
chat.kill()

# A picture. The stand-in can't read one, so Tesseract does.
code = ("import gi; gi.require_version('Gtk','4.0'); from gi.repository import Gtk,Gdk,GLib\n"
        "def go(a):\n w=Gtk.ApplicationWindow(application=a,title='Picture',default_width=600,default_height=300); l=Gtk.Label(); w.set_child(l)\n"
        " l.set_markup('<span font=\"40\" foreground=\"black\">今天天气很好</span>'); w.present()\n"
        " def copy():\n  p=Gtk.WidgetPaintable.new(l); s=Gtk.Snapshot(); c=Gdk.RGBA(); c.parse('white')\n"
        "  from gi.repository import Graphene\n  s.append_color(c, Graphene.Rect().init(0,0,600,300)); p.snapshot(s,600,300)\n"
        "  t=w.get_renderer().render_texture(s.to_node(), None)\n  w.get_clipboard().set_content(Gdk.ContentProvider.new_for_bytes('image/png', t.save_to_png_bytes())); return False\n GLib.timeout_add(800, copy)\n"
        "a=Gtk.Application(); a.connect('activate',go); a.run()")
picture = subprocess.Popen(["python3", "-c", code]); atexit.register(picture.kill)
until(lambda: focus() == "Picture", what="the picture"); key(SHIFT); time.sleep(1.5)  # Only an app that has had input may copy.
kandong("clipboard"); until(lambda: focus() == "Kandong", what="the panel"); time.sleep(.3); shot("reading-picture")
until(lambda: history()[-1][0] != SHORT, what="the picture to be read"); time.sleep(1); shot("picture")
assert "天气" in history()[-1][0], history()[-1]
key(ESC); kandong("quit"); time.sleep(1)

# With a Default Backend elsewhere, --local goes only to the Local one.
settings(backends=[backend("Cloud", 443, "cloud.invalid"), backend("Mock")], default_backend="cloud", local_backend="mock", always_explain=True)
look_up("我们明天再说。", "--local", asks=2); shot("local-explained")
assert history("SELECT backend_id FROM lookups ORDER BY id")[-1] == ("mock",)
finish()
