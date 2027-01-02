"""A short text: its Reading, a word's card, Vocabulary and Terms, the Explanation, and the keys."""
import csv
from panel_common import *
gsettings("enable-hot-corners", "false")
Ai.reply = lambda body: NOTES if is_explaining(body) else answer(body)
Ai.delay = .03
settings(my_level=1)
kandong("lookup", SHORT); until(lambda: focus() == "Kandong", what="the panel")
until(lambda: Ai.requests, what="the Backend to be asked"); time.sleep(.6); shot("writing"); time.sleep(2.5); shot("short"); fits()
Ai.delay = .005

# ← → go to the words; S saves one with its sentence, and again takes it out.
for _ in range(14): key(RIGHT)
key("s"); time.sleep(.5); shot("card"); fits()
def vocabulary(): return [row[0] for row in csv.reader(open(f"{CONFIG}/vocabulary.csv"))]
assert "火锅" in vocabulary() and SHORT in open(f"{CONFIG}/vocabulary.csv").read(), vocabulary()
key("s"); time.sleep(.4); assert "火锅" not in vocabulary(); key("s"); time.sleep(.4)

# … → Add to Terms. Keys typed in its fields are text, and Esc leaves only the fields.
def edit(): press(200, -32); time.sleep(.4); key(ENTER); time.sleep(.5)
press(200, -32); time.sleep(.4); shot("card-menu"); key(ENTER); time.sleep(.5)
type_("sep"); time.sleep(.3); shot("term"); key(ESC); time.sleep(.3)
edit(); type_("hot pot"); key(ENTER); time.sleep(.5); shot("term-saved")
terms = "".join(open(file).read() for file in glob.glob(f"{CONFIG}/terms*"))
assert "火锅" in terms and "hot pot" in terms and "sep" not in terms, terms

# E explains; Esc lets go of the word first and then closes.
before = len(Ai.requests)
key("e"); time.sleep(2.5); assert len(Ai.requests) == before + 1; key(ESC); time.sleep(.3); shot("explained"); fits()
assert focus() == "Kandong"

# A menu opened from the panel doesn't close it, and Esc closes only the menu.
press(-115, 23); time.sleep(.7); shot("menu"); key(ESC); time.sleep(.5); assert focus() == "Kandong"
key(ESC); until(lambda: focus() != "Kandong", what="the panel to close")

# The Term makes it another question; after that the same again is answered from before, and Regenerate asks.
look_up(SHORT); key(ESC)
before = len(Ai.requests); kandong("lookup", SHORT); until(lambda: focus() == "Kandong", what="the panel"); time.sleep(1)
assert len(Ai.requests) == before, "asked again for an answer it had"
press(-115, 23); time.sleep(.7); shot("reused-menu"); key(ENTER)
until(lambda: len(Ai.requests) == before + 1, what="Regenerate to ask"); time.sleep(1)
assert [row[0] for row in history()] == [SHORT] * len(history()) and all(row[1] for row in history()), history()
finish()
