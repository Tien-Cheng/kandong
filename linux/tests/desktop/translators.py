"""The Backends that only translate: Google Translate against a stand-in, and Offline Translate. That one needs its
real files, in KANDONG_MODELS or build/models under the names `offline.rs` gives them; without them only its page is tried."""
from window_data import *
import window_data as window
from panel_common import press as press_at, SHORT, MIXED, LONG, look_up, history, is_explaining
MODELS = os.environ.get("KANDONG_MODELS", f"{os.environ['KANDONG_REPO']}/build/models")
OFFLINE = f"{HOME}/.local/share/kandong/offline"
google = []

def get(self):
    if self.path != "/google/languages": return models(self)
    is_right = self.headers.get("X-goog-api-key") == "right"
    answer(self, 200 if is_right else 400, {"data": {"languages": []}} if is_right else {"error": {"code": 400, "message": "API key not valid. Please pass a valid API key."}})
def post(self):
    if self.path != "/google": return chat(self)
    body = json.loads(self.rfile.read(int(self.headers["Content-Length"]))); google.append(body)
    answer(self, 200, {"data": {"translations": [{"translatedText": "你好，明天见！" if body["target"] == "zh-CN" else f"Translated by Google, {len(q)} characters."} for q in body["q"]]}})
def answer(self, status, body):
    body = json.dumps(body).encode()
    self.send_response(status); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
models, Ai.do_GET, chat, Ai.do_POST = Ai.do_GET, get, Ai.do_POST, post

def saved(): return json.load(open(f"{CONFIG}/settings.json"))
def switch(name): return press(name, "switch") if find(name, "switch") else press(name, "list item")
def section(tab): kandong(tab); time.sleep(1)

# A wrong key is told from a right one, in Google's words. No model, thinking or readings to choose.
settings(has_added_shortcuts=True)
state = saved(); state["backends"].append({"id": "google", "name": "Google Translate", "kind": {"type": "google", "url": f"http://127.0.0.1:{PORT}/google"}}); json.dump(state, open(f"{CONFIG}/settings.json", "w"))
go("ai"); until(lambda: says("Add your Google Cloud API key"), what="the status"); shot("translators-list")
press("Add…", "button"); assert find("Google Translate", "list item"); key(ESC); time.sleep(.5)
press("Google Translate", "list item"); until(lambda: find("Get a Key", "list item"), what="the page"); time.sleep(.6); shot("google-new")
assert not find("Model", "list item") and not says("Context readings")
for typed, said in (("wrong", "API key not valid"), ("right", "Ready")):
    press("API Key (one is saved in your keyring)" if typed == "right" else "API Key", "password text"); type_(typed); key(ENTER); until(lambda: says(said), what=said)
press("Test", "button"); until(lambda: says("It works: “Translated by Google, 5 characters.”"), what="the test"); shot("google-ready")
switch("Default Backend"); until(lambda: saved()["default_backend"] == "google", what="the Default"); key(ESC); time.sleep(.6)

# Offline Translate, before and after its files are there.
press("Offline Translate", "list item"); until(lambda: says("Needs a download of 79 MB"), what="what it needs"); time.sleep(.6); shot("offline-new")
assert find("Download", "button")
has_models = os.path.isdir(MODELS)
if has_models:
    os.makedirs(OFFLINE, exist_ok=True)
    for name in os.listdir(MODELS): os.symlink(f"{MODELS}/{name}", f"{OFFLINE}/{name}")
    press("Check Again", "button"); until(lambda: says("Works without the internet"), what="it to be ready")
    press("Test", "button"); until(lambda: says("It works: "), what="the test"); shot("offline-ready")
    switch("Local Backend"); until(lambda: saved()["local_backend"] == "offline", what="the Local Backend")
size(360); shot("offline-narrow"); size(1000); key(CTRL, "w"); time.sleep(.5)

# Google in the panel: the text alone is sent, and explaining asks for another Backend.
def explain(name, choose=lambda: press("Mock", "button")):
    before = len(Ai.requests); key("e"); time.sleep(.8); shot(name)
    assert says("Which Backend should explain this text?") and says(" only translates.") and not find("Offline Translate", "button"), names("button")
    assert len(Ai.requests) == before; choose(); until(lambda: len(Ai.requests) == before + 1 and is_explaining(Ai.requests[-1]), what="the Explanation"); time.sleep(1)
look_up(SHORT, asks=0); until(lambda: google[-1]["q"] == [SHORT], what="Google"); time.sleep(.8); shot("google-short")
assert google[-1]["source"] == "zh-CN" and history()[-1][1].startswith("Translated by Google")
explain("google-explain"); shot("google-explained"); key(ESC)
look_up(LONG, asks=0); until(lambda: len(google[-1]["q"]) == 4, what="the Passages"); time.sleep(.8); shot("google-long"); explain("google-long-explain", lambda: press_at(187, -88)); shot("google-long-explained")
assert not says("Which Backend should explain this text?"); key(ESC)
look_up("See you tomorrow!", asks=0); until(lambda: google[-1]["target"] == "zh-CN", what="Chinese"); time.sleep(.8); shot("google-reverse"); key(ESC)

# The same with nothing sent anywhere.
if has_models:
    sent = len(google), len(Ai.requests)
    def local(text, name):
        count = len(history()); look_up(text, "--local", asks=0); until(lambda: len(history()) > count and history()[-1][1], what=name); time.sleep(.8); shot(name); key(ESC); return history()[-1]
    assert "hot pot" in local(SHORT, "offline-short")[1]
    assert "hot pot" in local("上次的錢我還沒還你，今晚我請你吃火鍋，行嗎？", "offline-traditional")[1]
    passages = json.loads(local(LONG, "offline-long")[2]); assert len(passages) == 5 and sum(map(bool, passages)) == 4, passages
    assert "七点" in local("I'll be there before seven. Don't order anything too spicy.", "offline-reverse")[1]
    assert (len(google), len(Ai.requests)) == sent
    local("這個 weekend 我們一起去看海。", "offline-crowded")
    section("ai"); press("Offline Translate", "list item"); press("Delete", "button"); until(lambda: says("Needs a download of 79 MB"), what="the files to go")
    assert not os.path.exists(OFFLINE) and len(os.listdir(MODELS)) == 5
is_fine(); print("ok")
