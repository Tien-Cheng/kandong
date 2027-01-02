"""A long text in Passages: one that fails partway, the rest after it, ↑ ↓ and explaining a Passage."""
from panel_common import *
gsettings("enable-hot-corners", "false"); dark()
def some(body):
    if is_explaining(body): return NOTES
    got = json.loads(answer(body))
    # The last Passage is never there, as when a model stops early.
    if "passages" in got: got["passages"] = {k: f"What Passage {k} says, in English." for k in got["passages"] if k != "5" or is_well}
    return json.dumps(got)
Ai.reply, is_well = some, False
settings(my_level=2)
look_up(LONG); time.sleep(2); shot("partly"); fits()
kept = lambda: json.loads(history()[-1][2])
assert [bool(text) for text in kept()] == [True, True, False, True, False], kept()

# Only the missing one is asked for again.
is_well, before = True, len(Ai.requests)
press(112, -32); time.sleep(2); shot("whole"); fits()
asked = [body["response_format"]["json_schema"]["schema"]["properties"].get("passages") for body in Ai.requests[before:] if "response_format" in body]
assert [list(p["properties"]) for p in asked if p] == [["5"]], asked
assert kept()[0] and kept()[4], kept()

key(DOWN); key(DOWN); time.sleep(.4); shot("second"); fits()
key(ESC); key(DOWN); key(DOWN); key("e"); time.sleep(1.5); key(ESC); time.sleep(.3); shot("explained"); fits()
assert "新能源" not in Ai.requests[-1]["messages"][-1]["content"], "explained more than the Passage"
finish()
