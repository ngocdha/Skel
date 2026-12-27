"""Stands in for `ssh` in verify_skel_ssh.py: the other machine is this one, with a home of its own.

It takes the options `skel --ssh` gives, logs each call, and runs the command as `sshd` does: by
the login shell, in a terminal and a session of its own, with a short PATH. The file that
FAKE_SSH names holds the settings, and files beside it are its orders and its log.
"""

import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import time
import tty
from pathlib import Path

root = Path(os.environ["FAKE_SSH"])
settings = json.loads((root / "ssh.json").read_text())
arguments = sys.argv[1:]
with (root / "ssh.log").open("a") as log:
    log.write(json.dumps(arguments) + "\n")
kept = ("HOSTED_CHAT_API_KEY", "DEEPSEEK_API_KEY", "CODEX_HOME")
leaked = [name for name in kept if name in os.environ]
(root / "leaked").write_text(" ".join(leaked))

if "-G" in arguments:
    if settings.get("unknown"):
        print("ssh_config: line 1: Bad configuration option: x", file=sys.stderr)
        sys.exit(255)
    own = "yes\nlocalcommand x" if settings.get("own") else "no"
    print(
        f"host box\npermitlocalcommand {own}\nserveraliveinterval 0\ncontrolpath none"
    )
    sys.exit(0)
if "-O" in arguments:
    sys.exit(255)

terminal = "-t" in arguments
options, host, command = {}, None, None
while arguments:
    word = arguments.pop(0)
    if word == "-o":
        name, _, value = arguments.pop(0).partition("=")
        options[name] = value
    elif word == "--":
        host, command = arguments
        break

calls = sum(1 for line in (root / "ssh.log").open() if '"-t"' in line)
if calls in settings.get("refused", []):
    print("me@box: Permission denied (publickey).", file=sys.stderr)
    sys.exit(255)
if own := options.get("LocalCommand"):
    subprocess.run([os.environ.get("SHELL", "/bin/sh"), "-c", own], check=True)

env = {
    "HOME": str(root),
    "PATH": settings["path"],
    "TERM": os.environ["TERM"],
    "SSH_CONNECTION": "192.0.2.1 1 192.0.2.2 22",
    **settings["env"],
}
if not terminal:
    done = subprocess.run(
        [settings["shell"], "-c", command], env=env, cwd=root, check=False
    )
    sys.exit(done.returncode)
master, slave = pty.openpty()


def resize(*_):
    size = fcntl.ioctl(0, termios.TIOCGWINSZ, b"\0" * 8)
    fcntl.ioctl(master, termios.TIOCSWINSZ, size)


resize()
signal.signal(signal.SIGWINCH, resize)


def own_terminal():
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)


remote = subprocess.Popen(
    [settings["shell"], "-c", command],
    env=env,
    cwd=root,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    preexec_fn=own_terminal,
)
os.close(slave)
before = termios.tcgetattr(0)
tty.setraw(0)
drop = root / "drop"
status = None
try:
    while True:
        if drop.exists():
            # `dead` keeps the other side's terminal, as a network that is gone does.
            dead = drop.read_text() == "dead"
            drop.unlink()
            if dead and os.fork() == 0:
                for fd in (0, 1, 2):
                    os.close(fd)
                os.setsid()
                while root.exists() and not (root / "over").exists():
                    time.sleep(0.05)
                os._exit(0)
            status = 255
            break
        ready = select.select([0, master], [], [], 0.02)[0]
        # What it started can have the terminal open for longer, which `sshd` does not wait for.
        if master not in ready and remote.poll() is not None:
            status = remote.returncode
            break
        if master in ready:
            try:
                data = os.read(master, 65536)
            except OSError:
                data = b""
            if not data:
                status = remote.wait()
                break
            os.write(1, data)
        if 0 in ready:
            os.write(master, os.read(0, 65536))
finally:
    termios.tcsetattr(0, termios.TCSADRAIN, before)
if status == 255:
    print("client_loop: send disconnect: Broken pipe", file=sys.stderr)
    os.close(master)
sys.exit(status if status >= 0 else 255)
