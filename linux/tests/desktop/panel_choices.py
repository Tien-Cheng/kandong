"""The panel's questions and menus, a corrected reading, a Backend that reads pictures, and a screen capture."""
import window_data as window
from panel_common import *
gsettings("enable-hot-corners", "false")
def saved(): return json.load(open(f"{CONFIG}/settings.json"))
def mock(name, **changes): return {**backend(name), **changes}

def reply(body):
    content = body["messages"][-1]["content"]
    if is_explaining(body): return NOTES
    if isinstance(content, list): return "今天天气很好"
    answer_ = json.loads(answer(body))
    if "readingCorrections" in answer_: answer_["readingCorrections"] = [{"word": "行", "pinyin": "háng"}]
    return json.dumps(answer_, ensure_ascii=False)
Ai.reply = reply

# The two questions, one Lookup each, and a reading corrected by the Backend.
settings(backends=[mock("Mock", reading_mode="free", vision="yes"), backend("Other")], has_chosen_level=False, has_answered_open_at_login=False)
look_up(SHORT); shot("corrected")
window.press("3"); until(lambda: saved()["my_level"] == 3 and saved()["has_chosen_level"], what="the level")
time.sleep(.5); shot("level"); key(ESC)
look_up("我们明天再说。"); shot("login"); window.press("Open at Login")
until(lambda: os.path.exists(f"{HOME}/.config/autostart/com.tiencheng.kandong.desktop"), what="the login entry"); assert saved()["has_answered_open_at_login"]

# Another Backend from the badge's menu, which is then made the Default.
before = len(Ai.requests); press(-115, 23); time.sleep(.7); shot("menu")
key(DOWN); key(ENTER); until(lambda: len(Ai.requests) == before + 1, what="the other Backend"); time.sleep(1)
assert history("SELECT backend_id FROM lookups ORDER BY id")[-1] == ("other",); assert saved()["default_backend"] == "mock"
press(-115, 23); time.sleep(.7); shot("menu-other")
key(DOWN); key(DOWN); key(ENTER); until(lambda: saved()["default_backend"] == "other", what="the new Default")
key(ESC)

# All of a long text explained.
look_up(LONG); before = len(Ai.requests); shot("long")
press(-34, -32); time.sleep(.6); shot("explain-menu")
key(ENTER); until(lambda: len(Ai.requests) == before + 1, what="the Explanation"); time.sleep(1); shot("explained-whole")
assert "充电" in Ai.requests[-1]["messages"][-1]["content"] and "价格战" in Ai.requests[-1]["messages"][-1]["content"]
key(ESC); key(ESC); kandong("quit"); time.sleep(1)

# A capture goes as a picture to a Backend that reads them.
settings(backends=[mock("Mock", vision="yes")])
chat = other_app("今天天气很好"); kandong("capture"); time.sleep(2.5); shot("capture"); key(ENTER)
until(lambda: focus() == "Kandong", 15, "the panel"); until(lambda: history()[-1][0] == "今天天气很好", what="the picture to be read"); time.sleep(1); shot("captured")
pictures = [r for r in Ai.requests if isinstance(r["messages"][-1]["content"], list)]
assert len(pictures) == 1 and "data:image/png;base64," in json.dumps(pictures[0]["messages"]), len(pictures)
finish()
