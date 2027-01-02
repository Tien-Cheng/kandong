"""What can go wrong, and where text may go: errors, no Backend, and Lookups that stay on this computer."""
from panel_common import *
gsettings("enable-hot-corners", "false")
settings(backends=[backend("Gone", 18499), backend("Mock"), backend("Cloud", 443, "cloud.invalid")], default_backend="gone", local_backend="")
look_up(SHORT, asks=0); time.sleep(2); shot("unreachable"); fits()
key("p")

# No Local Backend: nothing is asked, whatever else there is.
look_up("我们明天再说。", "--local", asks=0); shot("no-local"); assert not Ai.requests, Ai.requests
# Explaining it isn't a way out either.
key("e"); time.sleep(.5); assert not Ai.requests

Ai.reply = lambda body: (500, '{"error": {"message": "out of memory"}}')
look_up(SHORT + "好。", asks=0); time.sleep(1)
kandong("quit"); time.sleep(1)

settings(backends=[], default_backend="", has_chosen_level=False)
look_up(SHORT, asks=0); shot("no-backend"); fits()
key("p"); look_up(LONG, asks=0); shot("no-backend-long"); fits()
kandong("quit"); time.sleep(1)

settings(has_answered_open_at_login=False)
look_up(SHORT); time.sleep(1); shot("server-error"); fits()
Ai.reply = answer
key(ESC); look_up(SHORT); shot("login"); fits()
finish()
