"""A long text in Passages: one that fails partway, the rest after it, ↑ ↓ and explaining a Passage."""
from panel_common import *
gsettings("enable-hot-corners", "false"); dark()
ENGLISH = "It goes on for about as long as the Chinese does, or the engine takes it for half a Translation. " * 2
def some(body):
    if is_explaining(body): return NOTES
    got = json.loads(answer(body))
    # The last Passage is never there, as when a model stops early.
    if "passages" in got: got["passages"] = {k: f"What Passage {k} says, in English. " + ENGLISH for k in got["passages"] if k != "p05" or is_well}
    return json.dumps(got)
Ai.reply, is_well = some, False
settings(my_level=2)
look_up(LONG)
def kept(): return json.loads(history()[-1][2] or "[]")
until(kept, what="an answer"); time.sleep(.6); shot("partly"); fits()
assert [bool(text) for text in kept()] == [True, True, False, True, False], kept()

# Only the missing one is asked for again.
is_well, before = True, len(Ai.requests)
press(100, -88); time.sleep(2); shot("whole"); fits()
asked = [body["response_format"]["json_schema"]["schema"]["properties"].get("passages") for body in Ai.requests[before:] if "response_format" in body]
assert [list(p["properties"]) for p in asked if p] == [["p05"]], asked
assert kept()[0] and kept()[4], kept()

key(DOWN); key(DOWN); time.sleep(.4); shot("second"); fits()
key(ESC); key(DOWN); key(DOWN); key("e"); time.sleep(1.5); key(ESC); time.sleep(.3); shot("explained"); fits()
assert "新能源" not in Ai.requests[-1]["messages"][-1]["content"], "explained more than the Passage"

# One turned down after it came whole isn't left in History.
Ai.reply = lambda body: json.dumps({"passages": {k: "Short." for k in json.loads(answer(body))["passages"]}})
key("p"); before = len(Ai.requests); look_up(LONG + "好。"); time.sleep(4)
assert not any(kept()) and not history()[-1][1], history()[-1]
shot("turned-down"); fits()
finish()
