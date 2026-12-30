import json
import re
import shlex
from abc import ABC, abstractmethod
from datetime import timedelta
from functools import cached_property

Geometry = tuple[float, float, list[int]]
timeout = timedelta(seconds=30)


class Compositor(ABC):
    def __init__(self, username: str) -> None:
        self.username = username

    @property
    @abstractmethod
    def environment_extra(self) -> tuple[str, ...]:
        """Additional environment variables to copy from the peck daemon."""

    @property
    @abstractmethod
    def layers(self) -> str:
        """Command listing layer-shell surfaces by namespace."""

    @abstractmethod
    def window_geometry(self) -> Geometry:
        """Return the focused window's output-local x, y and [width, height]."""

    @cached_property
    def session_environment(self) -> str:
        pid = machine.wait_until_succeeds(
            f"pgrep -u {shlex.quote(self.username)} -of '(^|/)peck daemon$'",
            timeout=timedelta(minutes=2),
        ).strip()
        names = [
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "WAYLAND_DISPLAY",
            *self.environment_extra,
        ]
        variables = machine.succeed(
            f"grep -zE '^({'|'.join(names)})=' "
            rf"/proc/{pid}/environ | tr '\0' '\n'"
        )
        assert "WAYLAND_DISPLAY=" in variables, (
            "Missing Wayland display in peck daemon environment"
        )
        return shlex.join(variables.splitlines())

    def session(self, command: str) -> str:
        script = f"cd ~; export {self.session_environment}; {command}"
        return shlex.join(["su", self.username, "-c", script])


class Niri(Compositor):
    environment_extra = ("NIRI_SOCKET",)
    layers = "niri msg layers"

    def window_geometry(self) -> Geometry:
        layout = json.loads(
            machine.succeed(self.session("niri msg -j focused-window"))
        )["layout"]
        tx, ty = layout["tile_pos_in_workspace_view"]
        dx, dy = layout["window_offset_in_tile"]
        return tx + dx, ty + dy, layout["window_size"]


class Umbriel(Compositor):
    environment_extra = ("UMBRIEL_SOCKET",)
    layers = "umbriel layers --json"

    def window_geometry(self) -> Geometry:
        window = json.loads(
            machine.succeed(self.session("umbriel focused-window --json"))
        )
        return window["x"], window["y"], [window["w"], window["h"]]


def get_compositor(compositor_name: str, username: str) -> Compositor:
    if compositor_name == "niri":
        return Niri(username)
    if compositor_name == "umbriel":
        return Umbriel(username)
    raise ValueError(f"Unsupported compositor {compositor_name!r}")


def panel(compositor: Compositor, query: str, *, screenshot: bool = False) -> None:
    machine.succeed(
        compositor.session(": > events; peck activate > result 2>&1 </dev/null &")
    )
    machine.wait_until_succeeds(
        compositor.session(f"{compositor.layers} | grep peck-panel"), timeout=timeout
    )
    machine.sleep(duration=timedelta(seconds=2))
    if screenshot:
        machine.screenshot("peck-panel")
    machine.send_chars(query, delay=timedelta(milliseconds=100))


def run_test(compositor_name: str, username: str) -> None:
    compositor = get_compositor(compositor_name, username)
    session = compositor.session

    def event(line: str) -> None:
        machine.wait_until_succeeds(
            session(f"grep -Fx {shlex.quote(line)} events"), timeout=timeout
        )

    with subtest("Wait for peck and start GTK app"):
        machine.wait_until_succeeds(
            session('test -S "$XDG_RUNTIME_DIR/peck.sock"'), timeout=timeout
        )
        machine.succeed(session("peck-test-app >> events 2> gtk.log </dev/null &"))

    with subtest("GTK accessibility tree"):
        machine.wait_until_succeeds(
            session("peck dump-tree | grep Cherry"), timeout=timeout
        )
        tree = machine.succeed(session("peck dump-tree"))
        assert "Apple" in tree and "Berry" in tree, tree

    with subtest("Peck bounds match GTK button allocations"):
        ox, oy, size = compositor.window_geometry()
        bounds = machine.succeed(session("grep '^bounds ' events | tail -1"))
        gtk = json.loads(bounds.removeprefix("bounds "))
        assert gtk["window_size"] == size, (gtk, size)
        dump = machine.succeed(session("peck dump-coords"))
        for name in ("Apple", "Berry", "Cherry"):
            x, y, w, h = gtk[name]
            expected = (ox + x, oy + y, w, h)
            match = re.search(
                rf"Button\s*\|\s*{name}\s*\| x=(-?\d+)\s+y=(-?\d+)\s+w=(\d+)\s+h=(\d+)",
                dump,
            )
            assert match, f"Missing {name} bounds in {dump}"
            actual = tuple(map(int, match.groups()))
            assert actual == expected, f"{name}: peck {actual}, GTK {expected}"

    with subtest("Left click"):
        panel(compositor, "apple", screenshot=True)
        machine.send_key("ret")
        event("Apple 1")
        machine.wait_until_succeeds(session("grep clicked result"), timeout=timeout)

    with subtest("Right click"):
        panel(compositor, "berry")
        machine.send_key("ctrl-ret")
        event("Berry 3")
        machine.wait_until_succeeds(
            session("grep right-clicked result"), timeout=timeout
        )

    with subtest("Warp and scroll"):
        panel(compositor, "cherry")
        machine.send_key("ctrl")
        event("enter Cherry")
        machine.send_monitor_command("sendkey ctrl-shift-j 1")
        event("scrolled")
