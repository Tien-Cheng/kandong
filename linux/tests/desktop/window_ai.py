"""AI: adding, setting up and removing Backends, and where keys go. Nothing leaves this computer."""
from window_data import *
for name in ("http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"): os.environ[name] = "http://127.0.0.1:9"
# Kandong offers a model only where there is room for it, which the session's own folder doesn't have.
home = os.environ["HOME"] = f"{OUT}/home"; os.makedirs(home, exist_ok=True)
if os.path.exists(f"{home}/keyring.json"): os.remove(f"{home}/keyring.json")
SECRET = "sk-very-secret-1234"
sent, progress = [], iter([.1, .3, .5, .7, .9])

def get(self):
    """The stand-in, with LM Studio's own API as well."""
    sent.append((self.headers["Host"], self.path, self.headers.get("Authorization")))
    if self.path == "/api/v1/models": body = {"models": [{"key": "qwen/qwen3-4b", "display_name": "Qwen3 4B", "type": "llm", "capabilities": {"vision": True, "reasoning": {"allowed_options": ["off", "on"]}}}]}
    elif self.path.startswith("/api/v1/models/download/status/"): body = {"status": "downloading", "downloaded_bytes": next(progress, .95) * 1000, "total_size_bytes": 1000}
    else: return models(self)
    body = json.dumps(body).encode()
    self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
def post(self):
    if not self.path.startswith("/api/v1/models/download"): return chat(self)
    self.rfile.read(int(self.headers["Content-Length"])); body = b'{"status": "downloading", "job_id": "j"}'
    self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
models, Ai.do_GET, chat, Ai.do_POST = Ai.do_GET, get, Ai.do_POST, post

def saved(): return json.load(open(f"{CONFIG}/settings.json"))
def backend(name): return next((b for b in saved()["backends"] if b["name"] == name), None)
def keys(): return [item["secret"] for item in json.load(open(f"{home}/keyring.json"))] if os.path.exists(f"{home}/keyring.json") else []
def typed(field, role, text): press(field, role); key(CTRL, "a"); type_(text); key(ENTER); time.sleep(.5)

lmstudio = {"id": "lm", "name": "LM Studio", "kind": {"type": "openAi", "preset": "lmStudio", "url": f"http://127.0.0.1:{PORT}/v1"}, "model": "qwen/qwen3-4b"}
settings(has_added_shortcuts=True)
state = saved(); state["backends"].append(lmstudio); json.dump(state, open(f"{CONFIG}/settings.json", "w"))
other_app("别的应用里选中的文字"); key(CTRL, "a"); until(lambda: primary() == "别的应用里选中的文字", what="a selection")
go("ai"); until(lambda: says("mock-small"), what="the statuses")

# The choices, and one of them added.
press("Add…", "button"); shot("ai-add")
for name in ("LM Studio", "Ollama", "Claude", "OpenRouter", "OpenAI", "Antigravity", "Cursor", "Grok Build", "Other ACP agent", "Other OpenAI-compatible server"): assert find(name, "list item"), name
size(360); shot("ai-add-narrow"); key(ESC); time.sleep(.5); size(1000)
press("Add…", "button"); press("Other OpenAI-compatible server", "list item")
until(lambda: backend("Other OpenAI-compatible server"), what="the Backend"); time.sleep(1); shot("ai-added")
assert primary() == "别的应用里选中的文字", primary()

# Nothing goes to an address while it is typed; a wrong one isn't kept.
typed("URL", "text", "127.0.0.1"); assert says("A URL starts with"); shot("ai-url-wrong")
typed("URL", "text", f"http://127.0.0.1:{PORT}"); until(lambda: backend("Other OpenAI-compatible server")["kind"]["url"] == f"http://127.0.0.1:{PORT}/v1", what="the URL")

# A key is saved in the keyring, sent to its server, and never shown or written down.
typed("API Key (optional)", "password text", SECRET); until(lambda: keys() == [SECRET], what="the key")
until(lambda: find("API Key (one is saved in your keyring)", "password text"), what="the row to say so"); time.sleep(.5); shot("ai-key")
until(lambda: any(s[2] == f"Bearer {SECRET}" for s in sent), what="the key at its server")
assert not says(SECRET) and SECRET not in open(f"{CONFIG}/settings.json").read()

# Another address doesn't get it unless the user says so.
def elsewhere(): return [s for s in sent if s[0].startswith("localhost") and s[2]]
typed("URL", "text", f"http://localhost:{PORT}"); until(lambda: says("Use the Saved Key at the New URL?"), what="the question"); shot("ai-url-key")
key(ESC); time.sleep(1); assert backend("Other OpenAI-compatible server")["kind"]["url"].startswith("http://127.0.0.1") and not elsewhere()
typed("URL", "text", f"http://localhost:{PORT}"); press("Delete the Key", "button")
until(lambda: backend("Other OpenAI-compatible server")["kind"]["url"] == f"http://localhost:{PORT}/v1", what="the new URL"); time.sleep(1.5)
assert keys() == [] and not elsewhere() and any(s[0].startswith("localhost") for s in sent), sent

# A model chosen, and one typed.
press("Model", "list item"); until(lambda: says("mock-large"), what="the models"); shot("ai-models"); type_("large"); time.sleep(.5); key(ENTER)
until(lambda: backend("Other OpenAI-compatible server")["model"] == "mock-large", what="the model")
press("Model", "list item"); type_("my-own"); time.sleep(.5); key(ENTER)
until(lambda: backend("Other OpenAI-compatible server")["model"] == "my-own", what="the typed model")
press("Test", "button"); until(lambda: says("It works: "), what="the test"); shot("ai-tested")
press("Name", "text"); key(CTRL, "a"); type_("Mine"); until(lambda: backend("Mine"), what="the name")
size(360); shot("ai-page-narrow"); move(200, 700); wheel(8); time.sleep(.4); shot("ai-page-narrow-2"); wheel(30); time.sleep(.4); shot("ai-page-narrow-3"); size(1000)

# Removed, after a question.
press("Remove…", "button"); time.sleep(.4); shot("ai-remove"); press("Remove", "button"); until(lambda: backend("Mine") is None, what="it to go")
until(lambda: find("Add…", "button"), what="the list"); time.sleep(.6)

# LM Studio: what it has, and the recommended model on its way.
press("LM Studio", "list item"); until(lambda: find("Download", "button") or says("No model to recommend"), what="a recommendation"); time.sleep(.5); shot("ai-lmstudio")
if find("Download", "button"):
    press("Download", "button"); until(lambda: says(" GB"), what="progress"); time.sleep(2.5); shot("ai-download"); dark(); shot("ai-download-dark"); dark(False)
    press("Stop Watching", "button"); until(lambda: find("Download", "button"), what="it to stop")
key(ESC); time.sleep(.6)
is_fine(); print("ok")
