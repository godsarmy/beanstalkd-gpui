"""Run with python3 tests/desktop_reservation.py in a macOS desktop session.

Requires Xcode command-line tools, beanstalkd, Screen Recording and Accessibility.
Keep the test window in front while the script sends input.
"""

import socket
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


@contextmanager
def process(*args):
    with subprocess.Popen(args, cwd=ROOT) as child:
        try:
            yield child
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)


def eventually(check, description):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.15)
    raise AssertionError(description)


def seed(port):
    try:
        connection = socket.create_connection(("127.0.0.1", port), timeout=1)
    except ConnectionRefusedError:
        return False
    with connection, connection.makefile("rwb") as stream:
        for tube, ttr in (("alpha", 900), ("bravo", 6)):
            stream.write(f"use {tube}\r\nput 100 0 {ttr} 4\r\ntest\r\n".encode())
            stream.flush()
            assert stream.readline().startswith(b"USING ")
            assert stream.readline().startswith(b"INSERTED ")
    return True


def state(port, job):
    connection = socket.create_connection(("127.0.0.1", port), timeout=1)
    with connection, connection.makefile("rwb") as stream:
        stream.write(f"stats-job {job}\r\n".encode())
        stream.flush()
        header = stream.readline().split()
        assert header[0] == b"OK", header
        lines = stream.read(int(header[1])).decode().splitlines()
        return next(
            line.removeprefix("state: ") for line in lines if line.startswith("state: ")
        )


def exercise(helper, app_pid, port, *, expiry=False):
    def ui(command, *args):
        return subprocess.run(
            [helper, str(app_pid), command, *args],
            check=False,
            capture_output=True,
            text=True,
            timeout=5,
        )

    def visible(*labels):
        result = ui("text")
        if result.returncode != 0:
            return False
        lines = result.stdout.splitlines()
        return all(any(label in line for line in lines) for label in labels)

    def click(label):
        def try_click():
            result = ui("click", label)
            if "test window must be in front" in result.stderr:
                ui("activate").check_returncode()
                return False
            if result.returncode not in (0, 3):
                result.check_returncode()
            return result.returncode == 0

        try:
            eventually(try_click, f"Missing UI control: {label}")
        except AssertionError as error:
            raise AssertionError(
                f"{error}\nVisible text:\n{ui('text').stdout}"
            ) from error

    def reservation_tooltip(tube, job):
        ui("hover-reservation", tube).check_returncode()
        return visible(f"job #{job} reserved")

    eventually(
        lambda: ui("activate").returncode == 0, "Could not activate the test window"
    )
    eventually(lambda: visible("alpha", "bravo"), "Test tubes did not appear")
    if expiry:
        click("bravo")
        click("Consume")
        eventually(lambda: state(port, 2) == "reserved", "Job #2 was not reserved")
        click("bravo")
        eventually(
            lambda: reservation_tooltip("bravo", 2),
            "Collapsed tube lost its reservation tooltip",
        )
        eventually(lambda: state(port, 2) == "ready", "Job #2 did not expire")
        eventually(
            lambda: visible("Tubes") and not reservation_tooltip("bravo", 2),
            "Expired reservation indicator did not clear",
        )
        click("bravo")
        click("Consume")
        eventually(
            lambda: state(port, 2) == "reserved", "Could not consume after expiry"
        )
        return

    click("alpha")
    click("Consume")
    eventually(lambda: state(port, 1) == "reserved", "Job #1 was not reserved")

    eventually(lambda: visible("Defer"), "The reservation controls did not appear")
    click("alpha")
    eventually(
        lambda: reservation_tooltip("alpha", 1),
        "Collapsed tube lost its reservation tooltip",
    )
    click("bravo")
    eventually(
        lambda: visible("Peek Ready") and reservation_tooltip("alpha", 1),
        "Opening the other tube moved the reservation",
    )

    def filter_hides_owner():
        if visible("Tube alpha", "Defer"):
            return True
        if ui("click", "rch tubes").returncode == 0:
            time.sleep(0.25)
            ui("type", "bravo").check_returncode()
        return False

    try:
        eventually(
            filter_hides_owner,
            "Filtering did not show the reservation controls under Tubes",
        )
    except AssertionError as error:
        raise AssertionError(f"{error}\nVisible text:\n{ui('text').stdout}") from error
    click("Defer")
    eventually(
        lambda: state(port, 1) == "delayed", "Fallback Defer did not delay job #1"
    )

    def reservation_cleared():
        result = ui("text")
        result.check_returncode()
        lines = result.stdout.splitlines()
        return any("Deferred job" in line for line in lines) and "Defer" not in lines

    eventually(reservation_cleared, "Reservation panel did not clear")
    assert state(port, 2) == "ready", "The other tube's job changed"


def main():
    subprocess.run(["cargo", "build", "--quiet"], cwd=ROOT, check=True)
    with tempfile.TemporaryDirectory(prefix="beanstalkd-desktop-") as directory:
        helper = Path(directory) / "desktop-input"
        subprocess.run(
            ["swiftc", str(ROOT / "tests/desktop_input.swift"), "-o", helper],
            check=True,
        )
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        with process("beanstalkd", "-l", "127.0.0.1", "-p", str(port)) as server:

            def server_listening():
                if server.poll() is not None:
                    raise RuntimeError(
                        f"Beanstalkd exited with status {server.returncode}"
                    )
                listeners = subprocess.run(
                    [
                        "/usr/sbin/lsof",
                        "-a",
                        "-p",
                        str(server.pid),
                        f"-iTCP:{port}",
                        "-sTCP:LISTEN",
                    ],
                    capture_output=True,
                    check=False,
                )
                return listeners.returncode == 0

            eventually(server_listening, "Beanstalkd did not start")
            assert seed(port), "Could not connect to the isolated Beanstalkd"
            for expiry in (False, True):
                with process(
                    str(ROOT / "target/debug/beanstalkd-gpui"), f"127.0.0.1:{port}"
                ) as app:
                    exercise(helper, app.pid, port, expiry=expiry)
    print("Desktop reservation flow passed")


if __name__ == "__main__":
    main()
