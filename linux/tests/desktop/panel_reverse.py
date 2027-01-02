"""Saying English in Chinese, flipping mixed text, and a long text that way."""
from panel_common import *
settings()
look_up("Sure! I’ll be there before seven. Don’t order anything too spicy."); shot("reverse"); fits()
key(ESC); look_up(MIXED); shot("mixed")
key("r"); time.sleep(1.5); shot("flipped")
assert [row[3] for row in history()] == ["reverse", "learn", "reverse"], history()
key("p"); look_up("The price war has made life harder for many companies. " * 12 + "\n\n" + "Charging is still the biggest problem. " * 12); time.sleep(1.5); shot("long"); fits()
text, translation, passages, _ = history()[-1]
assert translation and all(json.loads(passages)), history()[-1]
finish()
