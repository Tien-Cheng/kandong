"""History, Vocabulary and Terms: what they show, and what each thing done to them does to the files."""
from window_data import *
settings(has_added_shortcuts=True)
TABS = ("history", "vocabulary", "terms", "ai", "settings")
other_app("别的应用里选中的文字")
key(CTRL, "a"); until(lambda: primary() == "别的应用里选中的文字", what="a selection")

# Empty first.
for name, header in (("terms.csv", "chinese,english,note\n"), ("vocabulary.csv", "simplified,traditional,pinyin,gloss,source_sentence,added_at\n")):
    os.makedirs(CONFIG, exist_ok=True); open(f"{CONFIG}/{name}", "w").write(header)
kandong("history"); until(lambda: says("No Lookups Yet"), what="an empty History")
for tab in TABS[:3]: go(tab); shot(f"{tab}-empty")
assert says("No Terms Yet")

history(); vocabulary(); terms(); time.sleep(1)
for is_dark in (False, True):
    dark(is_dark)
    for width, how in ((1000, "wide"), (360, "narrow")):
        size(width)
        for tab in TABS: go(tab); time.sleep(.5); shot(f"{tab}-{how}-{'dark' if is_dark else 'light'}")
assert primary() == "别的应用里选中的文字", primary()
dark(False); size(1000)

# History: search, copy, delete, clear.
go("history")
key(CTRL, "f"); type_("hot pot"); until(lambda: not says("before seven"), what="the search"); shot("history-search")
# Closed with text in the search, and opened again over a selection in another app.
key(CTRL, "w"); until(lambda: focus() == "Chat", what="the other app"); key(CTRL, "a"); time.sleep(.3)
go("history"); time.sleep(.5); assert primary() == "别的应用里选中的文字", primary()
key(CTRL, "f"); key(RIGHT); type_("zz"); until(lambda: says("No Results Found"), what="nothing found"); shot("history-nothing")
key(CTRL, "a"); key(0xFF08); until(lambda: says("before seven"), what="everything again")
press("加油 <b>&amp;</b> 100%", "label")
until(lambda: "Kandong" == focus(), what="the panel"); time.sleep(.5); shot("history-open"); key(ESC)
until(lambda: "History" in focus(), what="the window again")
key(CTRL, "f"); key(TAB); key(0xFF67); time.sleep(.5); shot("history-menu"); key(ESC); time.sleep(.3)
press("Clear History…", "button"); time.sleep(.5); shot("history-clear")
key(ESC); time.sleep(.5); assert says("before seven")

# Vocabulary: remove and undo, then remove for good.
go("vocabulary"); until(lambda: says("7–9"), what="the HSK levels")
before = open(f"{CONFIG}/vocabulary.csv").read()
press("火锅", "label"); key(DELETE); until(lambda: says("Removed 火锅") or find("Undo", "button"), what="Undo"); shot("vocabulary-removed")
press("Undo", "button"); until(lambda: says("火锅"), what="the word back"); time.sleep(.5)
assert open(f"{CONFIG}/vocabulary.csv").read() == before
press("火锅", "label"); key(DELETE); until(lambda: find("Undo", "button"), what="Undo")
until(lambda: "火锅" not in [row[0] for row in rows("vocabulary.csv")], 12, "the file to change")
assert ["mine"] == rows("vocabulary.csv")[0][6:] and len(rows("vocabulary.csv")) == 5, rows("vocabulary.csv")
key(CTRL, "f"); type_("duomo"); until(lambda: not says("体验"), what="the pinyin search"); shot("vocabulary-search")

# Terms: one that is there already, a new one, a change, one deleted and wanted again at once.
go("terms"); press("Add a Term…", "button"); paste("加油"); time.sleep(.4); shot("terms-taken")
assert says("There is already a Term for 加油.")
key(CTRL, "a"); paste("看懂"); key(TAB); type_("understand, by reading"); key(ENTER)
until(lambda: ["看懂", "understand, by reading", ""] in rows("terms.csv"), what="the new Term")
press("小明", "label"); time.sleep(.5); shot("terms-edit"); key(TAB); key(CTRL, "a"); type_("Ming"); key(ENTER)
until(lambda: ["小明", "Ming", "a colleague"] in rows("terms.csv"), what="the changed Term")
press("Delete 大模型", "button"); until(lambda: find("Undo", "button"), what="Undo")
press("Add a Term…", "button"); paste("大模型"); key(TAB); type_("LLM"); key(ENTER)
until(lambda: ["大模型", "LLM", ""] in rows("terms.csv"), what="the Term added again"); time.sleep(7)
assert ["大模型", "LLM", ""] in rows("terms.csv")

# A file that can't be read is said to be, and left alone.
open(f"{CONFIG}/terms.csv", "wb").write(b"\xff\xfe\x00"); until(lambda: says("terms.csv Can’t Be Read"), what="the error"); shot("terms-broken")
assert open(f"{CONFIG}/terms.csv", "rb").read() == b"\xff\xfe\x00"
is_fine(); print("ok")
