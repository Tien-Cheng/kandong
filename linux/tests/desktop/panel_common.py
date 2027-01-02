"""Not a scenario: what the panel's scenarios share."""
import glob, sqlite3
from drive import *

SHORT = "上次的钱我还没还你，今晚我请你吃火锅，行吗？"
MIXED = "这个 weekend 我们一起去看海，带上你的 camera。"
LONG = """新能源汽车今年的销量又创下了新的纪录。根据行业协会上周公布的数据，前十个月国内一共卖出了1280万辆，比去年同期增长了32%，其中纯电动车占了六成以上。

不过，价格战也让很多企业的日子越来越难过。BYD 在三月份率先降价，其他品牌只好跟着降，有些车型一个季度就便宜了4万块钱，利润几乎被压缩到了零。

https://example.com/a

@老王 你上次说想换车，现在可能是个不错的 timing。我昨天去 Tesla 的店里 test drive 了一下，感觉还行，就是内饰太简单了。

充电仍然是最大的问题。国庆节那几天，高速公路服务区里排队的车一眼望不到头，有人等了整整5个小时才充上电，最后干脆在车里睡了一觉。"""
NOTES = """## Structure
- **还没还**: the same character twice. 还没 (`hái méi`) is *still haven’t*; the second 还 (huán) is “to pay back”.
  - also 还钱

| Word | Pinyin | Here it means |
|---|:-:|---|
| 还 | hái | still, yet; with 没 it makes “not yet” |
| 还 | huán | to pay back money or return a thing |

See [this page](https://example.com/a) for more."""
answer = Ai.reply

def is_explaining(body): return "patient Chinese teacher" in body["messages"][0]["content"]
def dark(): gsettings("color-scheme", "prefer-dark")
def gsettings(key_, value): subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", key_, value], check=True)

def backend(name, port=18434, host="127.0.0.1"):
    return {"id": name.lower(), "name": name, "kind": {"type": "openAi", "preset": "other", "url": f"http://{host}:{port}/v1"}, "model": "mock-small"}

def look_up(text, *options, asks=1, shown=True):
    """Looks `text` up and waits for the stand-in AI to have been asked `asks` more times."""
    before = len(Ai.requests)
    kandong("lookup", text, *options)
    if shown: until(lambda: focus() == "Kandong", what="the panel")
    until(lambda: len(Ai.requests) >= before + asks, what="the Backend to be asked")
    time.sleep(1.2)

def frame():
    return until(lambda: js("(() => { const r = global.display.focus_window?.get_frame_rect(); return r ? [r.x, r.y, r.width, r.height] : null })()"), what="a window")

def press(x, y):
    """Clicks in the panel; from its right or bottom edge if negative."""
    left, top, width, height = frame()
    click(left + x + (width if x < 0 else 0), top + y + (height if y < 0 else 0))

def fits():
    """The panel is as wide as it should be and all of it is on the screen."""
    x, y, width, height = frame()
    assert width == 480 and y >= 0 and y + height <= 900, (x, y, width, height)

def history(query="SELECT text, translation, passages, direction FROM lookups ORDER BY id"):
    file = f"{HOME}/.local/share/kandong/history.sqlite"
    return sqlite3.connect(f"file:{file}?mode=ro", uri=True).execute(query).fetchall()

def finish():
    assert "CRITICAL" not in log() and "panicked" not in log() and "WARNING" not in log(), log()
    print("ok")
