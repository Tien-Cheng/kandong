"""The login entry: where it goes, what it runs, and repairing one left by another build."""
from drive import *
entry = f"{HOME}/.config/autostart/com.tiencheng.kandong.desktop"
os.makedirs(os.path.dirname(entry))
with open(entry, "w") as file: file.write('[Desktop Entry]\nType=Application\nName=Kandong\nExec="/gone/kandong" background\n')
settings()
kandong()
until(lambda: "/gone/" not in open(entry).read(), what="the login entry to be repaired")
subprocess.run(["desktop-file-validate", entry], check=True)
# It starts Kandong, with no window.
subprocess.run([BIN, "quit"])
until(lambda: not owned("com.tiencheng.kandong"), what="Kandong to quit")
subprocess.run(["gio", "launch", entry], check=True)
until(lambda: owned("com.tiencheng.kandong"), what="Kandong to start from the login entry")
time.sleep(1)
assert not windows(), windows()
subprocess.run([BIN, "quit"])
print("ok")
