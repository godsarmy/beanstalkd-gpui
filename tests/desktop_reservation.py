"""Run with python3 tests/desktop_reservation.py in a macOS desktop session.

Requires Xcode command-line tools, beanstalkd, Screen Recording and Accessibility.
Keep the test window in front while the script sends input.
"""

import json
import os
import re
import socket
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


@contextmanager
def process(*args, env=None):
    with subprocess.Popen(args, cwd=ROOT, env=env) as child:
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


def desktop(helper, app_pid):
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
        lines = (
            result.stdout.lower()
            .replace("tirne to run", "time to run")
            .replace("connection narne", "connection name")
            .replace("ilter by name", "filter by name")
            .splitlines()
        )
        return all(any(label.lower() in line for line in lines) for label in labels)

    def click(label, panel="", command="click"):
        def try_click():
            result = ui(command, label, panel)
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

    return ui, visible, click


def exercise_timestamp_format(helper, app_pid, suffix):
    ui, visible, click = desktop(helper, app_pid)
    eventually(lambda: ui("activate").returncode == 0, "Could not activate the test window")
    ui("bounds", "1000", "780").check_returncode()

    def shows_timestamp(prefix, clock):
        pattern = rf"{prefix}{clock}\s*{re.escape(suffix)}"
        text = ui("text").stdout.replace("−", "-")
        return re.search(pattern, text, re.IGNORECASE | re.MULTILINE)

    seconds = r"\d{2}:\d{2}:\d{2}"
    eventually(
        lambda: shows_timestamp(r"Updated\s+", seconds),
        "Dashboard timestamp has the wrong format",
    )
    click("alpha")
    click("Peek Ready")
    eventually(
        lambda: shows_timestamp(r"Peeked\s+", r"\d{2}:\d{2}"),
        "Job timestamp has the wrong format",
    )
    click("Refresh")
    eventually(lambda: visible("Refreshed server stats"), "Manual refresh did not finish")
    click("Activity")
    eventually(
        lambda: shows_timestamp(r"^\s*", seconds) and visible("Refreshed server stats"),
        "Activity history timestamp has the wrong format",
    )


def exercise(helper, app_pid, port, *, expiry=False):
    ui, visible, click = desktop(helper, app_pid)

    eventually(lambda: ui("activate").returncode == 0, "Could not activate the test window")
    eventually(lambda: visible("alpha", "bravo"), "Test tubes did not appear")
    if expiry:
        click("bravo")
        click("Reserve next")
        eventually(lambda: state(port, 2) == "reserved", "Job #2 was not reserved")
        eventually(lambda: visible("Job #2 Reserved", "Release"), "Reserved job card did not appear")
        time.sleep(0.4)
        click("Delete job")
        eventually(lambda: visible("Cancel", "permanent"), "Could not open confirmation before expiry")
        eventually(lambda: state(port, 2) == "ready", "Job #2 did not expire")
        ui("key", "escape").check_returncode()
        eventually(lambda: not visible("Cancel"), "Expired confirmation did not close")
        assert state(port, 2) == "ready"
        eventually(
            lambda: visible("Job #2 Ready"),
            "Expired job card did not return to Ready",
        )
        click("Reserve next")
        eventually(lambda: state(port, 2) == "reserved", "Could not reserve after expiry")
        return

    click("alpha")
    click("Peek Ready")
    eventually(lambda: visible("Job #1", "test"), "Peek did not show the ready job")
    assert state(port, 1) == "ready"
    with socket.create_connection(("127.0.0.1", port), timeout=1) as worker:
        with worker.makefile("rwb") as stream:
            stream.write(b"watch alpha\r\nignore default\r\nreserve-with-timeout 0\r\n")
            stream.flush()
            assert stream.readline() == b"WATCHING 2\r\n"
            assert stream.readline() == b"WATCHING 1\r\n"
            assert stream.readline() == b"RESERVED 1 4\r\n"
    eventually(lambda: state(port, 1) == "ready", "Separate worker did not release the job")
    click("Reserve next")
    eventually(lambda: state(port, 1) == "reserved", "Job #1 was not reserved")
    eventually(lambda: visible("Job #1 Reserved", "Delay job", "Bury job"), "Reservation controls did not appear")
    click("Release")
    eventually(lambda: state(port, 1) == "ready", "Release did not return job #1 to Ready")
    eventually(lambda: visible("Job #1 Ready"), "Released job card did not return to Ready")
    click("Reserve next")
    eventually(lambda: visible("Job #1 Reserved", "Release"), "Reservation controls did not reappear")
    time.sleep(0.4)
    click("Delete job")
    eventually(lambda: visible("Cancel", "permanent"), "Deletion confirmation did not appear")
    ui("key", "escape").check_returncode()
    eventually(lambda: not visible("Cancel"), "Escape did not dismiss confirmation")
    assert state(port, 1) == "reserved"
    click("bravo")
    click("Filter by name")
    ui("type", "bravo").check_returncode()
    eventually(
        lambda: visible("Job #1 Reserved", "Delay job", "bravo") and not visible("default"),
        "Filtering did not hide the owner tube while leaving the reserved card visible",
    )
    assert not visible("View reserved job"), "Redundant reservation shortcut is visible"
    click("Delay job")
    eventually(lambda: visible("Delay (seconds)"), "Delay did not prompt for a duration")
    click("Delay job")
    eventually(lambda: state(port, 1) == "delayed", "Delay did not delay job #1")
    eventually(lambda: visible("Job #1 Delayed"), "Delayed job card did not update")
    assert state(port, 2) == "ready", "The other tube's job changed"


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def seed_dashboard(port, marker, tubes):
    try:
        connection = socket.create_connection(("127.0.0.1", port), timeout=1)
    except ConnectionRefusedError:
        return False
    with connection, connection.makefile("rwb") as stream:
        for index in range(tubes):
            tube = f"batch-{index:02}"
            if index == tubes - 1 and tubes > 1:
                tube += "-" + "long-name-" * 15
            stream.write(f"use {tube}\r\n".encode())
            stream.flush()
            assert stream.readline().startswith(b"USING ")
            payload = {
                1: b'  {"event":"demo","values":[true,false,3]}\r\n',
                2: (b"line wrapped payload " * 12 + b"\n") * 70,
                3: b"\x00\xff\r\n",
            }.get(index, f"{marker} {index + 1}".encode())
            stream.write(f"put 1024 0 60 {len(payload)}\r\n".encode() + payload + b"\r\n")
            stream.flush()
            assert stream.readline() == f"INSERTED {index + 1}\r\n".encode()
        for count in range(1, min(tubes, 6)):
            stream.write(f"use batch-{count:02}\r\n".encode())
            stream.flush()
            assert stream.readline().startswith(b"USING ")
            for _ in range(count):
                stream.write(b"put 2048 0 60 5\r\nextra\r\n")
                stream.flush()
                assert stream.readline().startswith(b"INSERTED ")
    return True


def update_stamp(text):
    match = re.search(r"upda(?:t|i)ed ([0-9:. ']+ UTC)", text, re.IGNORECASE)
    return re.sub(r"\D", "", match.group(1)) if match else None


def exercise_scrolling(helper, app_pid, primary_port, secondary_port):
    ui, visible, click = desktop(helper, app_pid)

    def top(pattern, panel):
        result = ui("text", panel)
        result.check_returncode()
        match = re.search(pattern, result.stdout, re.IGNORECASE)
        return match.group() if match else None

    def left():
        return top(r"batch[- ]\d{2}", "tubes")

    def right():
        return top(r"Job #\d+", "inspector")

    def lookup(job):
        ui("lookup-field").check_returncode()
        ui("key", "select-all").check_returncode()
        ui("type", str(job)).check_returncode()
        ui("key", "return").check_returncode()
        eventually(lambda: right() == f"Job #{job}" and visible("Refresh job"), f"Job #{job} was not revealed")

    def scroll(panel, amount):
        ui("scroll", panel, str(amount)).check_returncode()
        time.sleep(0.35)

    eventually(lambda: ui("activate").returncode == 0, "Could not activate the dashboard")
    ui("bounds", "820", "732").check_returncode()
    first = eventually(left, "The left panel has no visible tubes")
    click("batch-00")
    eventually(lambda: visible("Actions", "Peek Ready", "Reserve next"), "Selecting a tube did not expand it")
    ui("key", "down").check_returncode()
    ui("key", "return").check_returncode()
    ui("key", "left").check_returncode()
    eventually(lambda: not visible("Peek Ready"), "Left arrow did not collapse the tube")
    ui("key", "return").check_returncode()
    click("Peek Ready")
    eventually(lambda: right() == "Job #2", "Switching tubes did not change the Peek target")
    click("batch-00")
    click("Peek Ready")
    eventually(lambda: right() == "Job #1" and visible("Primary payload"), "Peek did not display the job in the right pane")
    ui("key", "end").check_returncode()
    eventually(lambda: left() not in (None, first), "End did not move the focused tube list")
    ui("key", "home").check_returncode()
    eventually(lambda: left() == first, "Home did not restore the first tube")
    assert visible("Primary payload"), "Keyboard scrolling moved the inspector"
    scroll("tubes", -630)
    anchor = eventually(lambda: item if (item := left()) and item != first else None,
                        "Wheel input did not move the tube list")
    assert visible("Look up"), "Job search was hidden by the peek"
    for job in range(1, 11):
        lookup(job)
    assert left() == anchor, "Lookup moved the tube list"
    initial_job = right()
    for _ in range(3):
        scroll("inspector", -615)
    eventually(lambda: (item := right()) and item != initial_job, "Wheel input did not move results")
    assert left() == anchor, "Scrolling results moved the tube list"
    assert visible("Look up", "Version"), "Fixed controls scrolled out of view"
    current_job = right()
    scroll("tubes", -375)
    assert right() == current_job, "Scrolling tubes moved the results"
    scroll_anchor = left(), right()
    previous_update = update_stamp(ui("text").stdout)
    assert previous_update, "The latest update time is missing"
    click("Auto-refresh")
    time.sleep(10.7)
    refreshed = update_stamp(ui("text").stdout)
    assert refreshed and refreshed != previous_update, "Auto-refresh did not update the snapshot timestamp"
    assert (left(), right()) == scroll_anchor, "Auto-refresh moved either panel"

    def restore_top(panel, first_item, probe):
        for _ in range(4):
            scroll(panel, 4000)
            if probe() == first_item:
                return
        raise AssertionError(f"{panel} did not return to {first_item}")

    restore_top("tubes", "batch-00", left)
    restore_top("inspector", "Job #10", right)
    top_left, top_right = left(), right()
    ui("drag-scrollbar", "tubes", "292", "450").check_returncode()
    eventually(lambda: left() not in (None, top_left), "Dragging the tube thumb did not move its list")
    assert right() == top_right, "Dragging the tube thumb moved the results"
    dragged_left = left()
    ui("drag-scrollbar", "inspector", "292", "510").check_returncode()
    eventually(lambda: right() != top_right, "Dragging the results thumb did not move its cards")
    assert left() == dragged_left, "Dragging the results thumb moved the tubes"
    restore_top("inspector", "Job #10", right)

    ui("bounds", "1280", "832").check_returncode()
    time.sleep(0.5)
    wide_left, wide_right = left(), right()
    scroll("tubes", 470)
    eventually(lambda: left() not in (None, wide_left), "Wide tube list did not scroll")
    assert right() == wide_right
    scroll("inspector", -780)
    eventually(lambda: right() not in (None, wide_right), "Wide results did not scroll")
    ui("bounds", "520", "732").check_returncode()
    eventually(lambda: visible("Back to tubes", "Look up"), "Compact results were lost on resize")
    click("Back to tubes")
    eventually(lambda: visible("ter by name", "Jobs") and not visible("Look up"), "Compact list did not restore its filter and Jobs shortcut")
    click("Jobs", command="click-first")
    eventually(lambda: visible("Back to tubes", "Look up"), "Compact Jobs shortcut did not restore search and results")
    ui("key", "end").check_returncode()
    eventually(lambda: visible("Job #2 Ready"), "End did not move the compact results to the last card")
    ui("key", "home").check_returncode()
    eventually(lambda: visible("Job #10 Ready"), "Home did not restore the first result")
    ui("bounds", "820", "732").check_returncode()
    ui("lookup-field").check_returncode()
    ui("key", "select-all").check_returncode()
    ui("type", "draft id").check_returncode()
    scroll("tubes", 4000)
    click("batch-00")
    click("Peek Ready")
    eventually(
        lambda: right() == "Job #1" and visible("draft id", "Primary payload", "10 jobs shown"),
        "Peek did not promote the existing job while preserving the draft and job count",
    )
    ui("connection-menu").check_returncode()
    click("All connections")
    eventually(lambda: visible("Close", "Secondary"), "All connections did not open")
    time.sleep(0.4)
    click("Secondary")
    eventually(lambda: visible("2 of 2") or visible("2of2"), "The secondary server did not load")
    lookup(1)
    eventually(lambda: visible("Secondary payload"), "The second tab showed the wrong payload")
    ui("connection-menu").check_returncode()
    click("All connections")
    eventually(lambda: visible("Close", "Secondary"), "All connections did not reopen")
    time.sleep(0.4)
    click(f"127.0.0.1:{secondary_port}", command="click-last")
    eventually(lambda: not visible("Close") and visible("Secondary payload"),
               "Reopening the same profile did not preserve its tab")
    click("Primary")
    def primary_restored():
        text = ui("text").stdout
        return "primary payload" in text.lower() and bool(
            re.search(r"jobs\s*[({]?\s*[1il][0o]", text, re.IGNORECASE)
        )
    eventually(primary_restored, "The primary tab lost its retained results or Peek")
    ui("lookup-field").check_returncode()
    ui("key", "select-all").check_returncode()
    ui("type", "1").check_returncode()
    ui("key", "return").check_returncode()
    eventually(lambda: visible("Job #1 Ready", "Primary payload"), "Repeated lookup did not reveal the original card")

    click("Delete job", "inspector", "click-last")
    eventually(lambda: visible("Cancel", "permanent"), "Lookup deletion confirmation did not open")
    ui("key", "escape").check_returncode()
    eventually(lambda: not visible("Cancel"), "Lookup deletion confirmation did not close")
    assert state(primary_port, 1) == "ready"
    click("×", "inspector", "click-last")
    eventually(lambda: not visible("Primary payload"), "Dismissed lookup card stayed visible")
    assert state(primary_port, 1) == "ready"


def exercise_recovery(helper, app_pid, primary_port, primary_server):
    ui, visible, click = desktop(helper, app_pid)
    ui("scroll", "tubes", "4000").check_returncode()
    click("batch-00")
    click("Peek Ready")
    eventually(lambda: visible("Primary payload"), "The primary preview was lost")
    click("Auto-refresh")
    time.sleep(0.4)

    old_update = update_stamp(ui("text").stdout)
    assert old_update, "The connected snapshot lacks a timestamp"
    primary_server.terminate()
    primary_server.wait(timeout=5)
    click("Refresh")
    eventually(lambda: visible("Connection refused", "Stale", "Retry"), "No stale snapshot after stopping server")
    assert update_stamp(ui("text").stdout) == old_update and visible("65"), "A failed refresh replaced the saved snapshot"
    click("Secondary")
    eventually(lambda: visible("Secondary payload"), "The other tab failed while primary was offline")
    click("Primary")
    with process("beanstalkd", "-l", "127.0.0.1", "-p", str(primary_port)):
        eventually(lambda: seed(primary_port), "Could not restart the primary test server")
        click("Retry")
        eventually(lambda: visible("Version", "disappeared during refresh"), "Reconnect did not clear the vanished tube")
        assert not visible("Stale")
        exercise_minimum_composer(helper, app_pid, primary_port)
        exercise_send_options(helper, app_pid, primary_port)


def exercise_minimum_composer(helper, app_pid, port):
    ui, visible, click = desktop(helper, app_pid)
    ui("bounds", "520", "352").check_returncode()
    time.sleep(0.3)
    if visible("Back to tubes"):
        click("Back to tubes")
    eventually(lambda: visible("Send job", "Jobs", "Version"), "Minimum-size controls clipped")
    click("Send job")
    eventually(lambda: visible("Payload", "Close"), "Composer footer or Payload clipped")
    time.sleep(0.4)
    click("Payload", command="field-below")
    ui("type", "minimum window payload").check_returncode()
    click("Send job", command="click-last")
    eventually(lambda: visible("Sent job #3"), "Default send at minimum size did not report success")
    assert state(port, 3) == "ready"


def exercise_send_options(helper, app_pid, port):
    ui, visible, click = desktop(helper, app_pid)
    click("Send job")
    eventually(lambda: visible("Payload", "Close"), "Send job dialog did not open")
    time.sleep(0.4)
    click("Payload", command="field-below")
    ui("type", "draft retained through validation").check_returncode()
    ui("scroll", "dialog", "-340").check_returncode()
    eventually(lambda: visible("60", "1024", "Priority"), "Send fields were not visible after scrolling the form")
    click("60", command="click-last")
    ui("key", "select-all").check_returncode()
    ui("type", "0").check_returncode()
    click("Send job", command="click-last")
    eventually(lambda: visible("Enter a time to run"), "Zero time to run did not get an inline error")
    ui("key", "select-all").check_returncode()
    ui("type", "60").check_returncode()
    click("Send job", command="click-last")
    eventually(lambda: visible("Sent job #4"), "Correcting time to run did not send the existing draft")
    assert state(port, 4) == "ready"
    with socket.create_connection(("127.0.0.1", port), timeout=1) as connection:
        with connection.makefile("rwb") as stream:
            stream.write(b"peek 4\r\n")
            stream.flush()
            reply, job, size = stream.readline().split()
            assert (reply, job) == (b"FOUND", b"4")
            assert stream.read(int(size)) == b"draft retained through validation"


def exercise_connection_editor(helper, app_pid, port):
    ui, visible, click = desktop(helper, app_pid)
    eventually(lambda: ui("activate").returncode == 0, "Could not activate the welcome screen")
    ui("bounds", "520", "352").check_returncode()
    click("New connection")
    eventually(lambda: visible("Save and Connect", "Cancel"), "Minimum connection footer clipped")
    time.sleep(0.4)
    click("Save and Connect")
    eventually(lambda: visible("connection name"), "Blank name error was not visible")
    ui("type", "Local Smoke Test").check_returncode()
    ui("scroll", "dialog", "-350").check_returncode()
    click("11300", command="click-last")
    ui("key", "select-all").check_returncode()
    ui("type", str(port)).check_returncode()
    click("Save and Connect")
    eventually(lambda: visible("Version", "Local Smoke Test"), "Could not connect at minimum size")


def capture_layouts(helper, app_pid, directory, label):
    ui, visible, _ = desktop(helper, app_pid)
    eventually(lambda: ui("activate").returncode == 0, "Could not activate for capture")
    eventually(lambda: visible("batch-00"), "Capture fixture did not load")
    directory.mkdir(parents=True, exist_ok=True)
    for width, height in [(820, 700), (520, 320), (1280, 800)]:
        ui("bounds", str(width), str(height + 32)).check_returncode()
        time.sleep(0.5)
        ui("capture", str(directory / f"{label}-{width}x{height}.png")).check_returncode()


def main():
    subprocess.run(["cargo", "build", "--locked", "--quiet"], cwd=ROOT, check=True)
    application = str(ROOT / "target/debug/beanstalkd-gpui")
    with tempfile.TemporaryDirectory(prefix="beanstalkd-desktop-") as directory:
        config = Path(directory)
        environment = dict(os.environ, BEANSTALKD_GPUI_CONFIG_DIR=directory)
        helper = config / "desktop-input"
        subprocess.run(
            ["swiftc", str(ROOT / "tests/desktop_input.swift"), "-o", helper],
            check=True,
        )
        port = free_port()
        with process("beanstalkd", "-l", "127.0.0.1", "-p", str(port)):
            eventually(lambda: seed(port), "Could not seed the isolated Beanstalkd")
            config_file = config / "connections.json"
            config_file.write_text(json.dumps({"entries": [], "active": None, "appearance": "light"}))
            with process(application, env=environment) as app:
                exercise_connection_editor(helper, app.pid, port)
            config_file.unlink()
            print("Light-mode minimum connection editor passed", flush=True)
            for expiry in (False, True):
                with process(application, f"127.0.0.1:{port}", env=environment) as app:
                    exercise(helper, app.pid, port, expiry=expiry)
        print("Desktop reservation flow passed", flush=True)

        port = free_port()
        with process("beanstalkd", "-l", "127.0.0.1", "-p", str(port)):
            eventually(lambda: seed(port), "Could not seed the timestamp test server")
            timestamp_env = dict(environment, TZ="Asia/Kolkata")
            for mode, suffix in (("utc", "UTC"), ("local", "+05:30")):
                config_file.write_text(json.dumps({"entries": [], "activity_timezone": mode}))
                with process(application, f"127.0.0.1:{port}", env=timestamp_env) as app:
                    exercise_timestamp_format(helper, app.pid, suffix)
        print("Desktop timestamp formats passed", flush=True)

        primary, secondary = free_port(), free_port()
        while primary == secondary:
            secondary = free_port()
        with (
            process("beanstalkd", "-l", "127.0.0.1", "-p", str(primary)) as primary_server,
            process("beanstalkd", "-l", "127.0.0.1", "-p", str(secondary)),
        ):
            eventually(lambda: seed_dashboard(primary, "Primary payload", 50), "Could not seed primary")
            eventually(lambda: seed_dashboard(secondary, "Secondary payload", 1), "Could not seed secondary")
            profiles = [
                {"name": "Secondary", "host": "127.0.0.1", "port": secondary},
                {"name": "Spare One", "host": "127.0.0.1", "port": free_port()},
                {"name": "Spare Two", "host": "127.0.0.1", "port": free_port()},
                {"name": "Primary", "host": "127.0.0.1", "port": primary},
            ]
            (config / "connections.json").write_text(json.dumps({
                "entries": profiles, "active": 3, "recent": [3, 2, 1],
            }))
            address = f"127.0.0.1:{primary}"
            if folder := os.environ.get("BEANSTALKD_DESKTOP_CAPTURES"):
                evidence = Path(folder).resolve()
                if baseline := os.environ.get("BEANSTALKD_BASELINE_BINARY"):
                    with process(baseline, address, env=environment) as app:
                        capture_layouts(helper, app.pid, evidence, "before")
                with process(application, address, env=environment) as app:
                    capture_layouts(helper, app.pid, evidence, "after")
            with process(application, env=environment) as app:
                try:
                    exercise_scrolling(helper, app.pid, primary, secondary)
                    print("Desktop scrolling, keyboard navigation, and tab isolation passed", flush=True)
                    exercise_recovery(helper, app.pid, primary, primary_server)
                except (AssertionError, subprocess.CalledProcessError):
                    ui, _, _ = desktop(helper, app.pid)
                    print(ui("text").stdout, flush=True)
                    if folder:
                        ui("capture", str(evidence / "failure.png"))
                    raise
    print("Desktop recovery and minimum-window send passed")


if __name__ == "__main__":
    main()
