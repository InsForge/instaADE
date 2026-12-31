"""PTY fixture for cli.rs. Only the test's fake instabox is invoked."""
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import sys
import termios
import time

exe = sys.argv[1]
release = Path.home() / "first-row-visible"


def run(*args):
    pid, fd = pty.fork()
    if not pid:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        os.environ.update(TERM="xterm-256color", WAIT_FOR_FIRST_ROW=str(release))
        os.execv(exe, [exe, "ls", "--all", *args])

    data = b""
    chosen = False
    deadline = time.monotonic() + 12
    try:
        while time.monotonic() < deadline:
            if not select.select([fd], [], [], .2)[0]:
                continue
            try:
                part = os.read(fd, 16384)
            except OSError as e:
                if e.errno == errno.EIO:
                    break
                raise
            if not part:
                break
            data += part
            # The slow account is blocked until the first account is printed.
            if not args and not release.exists() and b"dev-fast" in data:
                assert b"Finding accounts" in data
                assert b"dev-slow" not in data
                release.touch()
            if "-i" in args and b"Esc exit" in data and not chosen:
                chosen = True
                os.write(fd, b"slow\r")
        else:
            os.kill(pid, signal.SIGKILL)
            raise AssertionError("terminal did not finish")
    finally:
        os.close(fd)
        _, status = os.waitpid(pid, 0)
    assert status == 0, data[-1200:]
    return data


listing = run()
assert b"2 machines" in listing and b"2 accounts" in listing
assert listing.index(b"dev-fast") < listing.index(b"dev-slow")
assert b"instaade --profile slow ssh m_2" in run("-i")
assert b"Finding accounts" not in run("--no-progress")
assert b"\x1b" not in run("--json")
