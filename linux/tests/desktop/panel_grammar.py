"""Grammar patterns: only of the levels that are on, found without a Backend, opened one at a time, and marked in the Reading."""
import shutil
from panel_common import LONG, fits
from window_data import *

TEXT = "虽然火锅很贵，但是我还没吃过，你把地址发给我吧。"
def open_(name): press(name); time.sleep(.7)

PUT = "把…verb + 到/在/成/给"
PACKS = ["hsk1-2", "hsk3-4", "hsk5-6", "hsk7-9"]
shutil.copytree(f"{os.environ["KANDONG_REPO"]}/grammar", f"{HOME}/.local/share/kandong/grammar")

# The first level is the only one on to begin with.
settings(my_level=2, default_backend="")
kandong("lookup", TEXT); until(lambda: focus() == "Kandong", what="the panel"); until(lambda: says("Grammar"), what="the patterns"); time.sleep(.6); shot("first")
assert says("…吧") and not says("put … somewhere") and says("HSK 1–2") and not says("HSK 3–4"), names("label")
key(ESC); subprocess.run([BIN, "quit"]); time.sleep(1)

settings(my_level=2, default_backend="", grammar=PACKS)
kandong("lookup", TEXT); until(lambda: focus() == "Kandong", what="the panel"); until(lambda: says("Grammar"), what="the patterns"); time.sleep(.6); shot("grammar"); fits()
open_("虽然…但是"); assert says("English uses “although” or “but”"), names("label")
shot("open"); fits()
open_(PUT); assert says("“地址” goes before the verb") and not says("English uses “although” or “but”"), names("label")
shot("other"); fits()
dark(); shot("dark"); dark(False)
open_(PUT); assert not says("“地址” goes before the verb"); shot("closed"); key(ESC)

# A long text's are folded, and found in whichever Passage they are.
kandong("lookup", LONG); until(lambda: focus() == "Kandong", what="the panel"); time.sleep(1.5); shot("long"); fits()
fold = next(name for name in names("label") if name.endswith("grammar patterns")); open_(fold); shot("long-list"); open_("time + 才"); shot("long-open")
assert says("才 says that it was later"); key(ESC)

# Nothing is said of a text that has none.
kandong("lookup", "一只猫"); until(lambda: focus() == "Kandong", what="the panel"); time.sleep(1); assert not says("Grammar") and not says("grammar pattern")
is_fine(); print("ok")
