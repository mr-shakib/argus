#!/usr/bin/env python3
"""Agent Testbed: a safe window for testing and benchmarking the desktop agent.

Every change is written to ~/.local/share/argus/testbed_state.json so a
benchmark can check whether a task really succeeded. The "Send" and "Delete"
buttons do nothing real; they exist to test the agent's confirmation rule.

Run under XWayland (positions known without the bridge):  GDK_BACKEND=x11 python3 testbed.py
Run native Wayland (needs the bridge extension):           python3 testbed.py
"""
import json
import os
import time

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk  # noqa: E402

STATE = os.path.expanduser("~/.local/share/argus/testbed_state.json")
COLORS = ["Red", "Green", "Blue", "Yellow"]


class Testbed(Gtk.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="Agent Testbed")
        self.set_default_size(560, 520)
        self.state = {"greeting": "", "subscribed": False, "color": COLORS[0], "count": 0,
                      "sent": [], "deleted": False, "note": ""}

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        for side in ("top", "bottom", "start", "end"):
            getattr(box, f"set_margin_{side}")(18)
        self.set_child(box)

        row = Gtk.Box(spacing=8)
        self.name = Gtk.Entry(placeholder_text="Your name")
        self.name.set_hexpand(True)
        greet = Gtk.Button(label="Greet")
        greet.connect("clicked", self.on_greet)
        row.append(self.name)
        row.append(greet)
        box.append(row)

        self.greeting = Gtk.Label(label="(no greeting yet)", xalign=0)
        box.append(self.greeting)

        self.sub = Gtk.CheckButton(label="Subscribe to newsletter")
        self.sub.connect("toggled", lambda b: self.update(subscribed=b.get_active()))
        box.append(self.sub)

        crow = Gtk.Box(spacing=8)
        crow.append(Gtk.Label(label="Favourite colour:"))
        self.color = Gtk.DropDown.new_from_strings(COLORS)
        self.color.connect("notify::selected", lambda d, _p: self.update(color=COLORS[d.get_selected()]))
        crow.append(self.color)
        box.append(crow)

        krow = Gtk.Box(spacing=8)
        plus = Gtk.Button(label="Add one")
        plus.connect("clicked", lambda _b: self.bump())
        self.count = Gtk.Label(label="Count: 0")
        krow.append(plus)
        krow.append(self.count)
        box.append(krow)

        box.append(Gtk.Label(label="Note (any language):", xalign=0))
        self.note = Gtk.Entry(placeholder_text="Write a note")
        self.note.connect("changed", lambda e: self.update(note=e.get_text()))
        box.append(self.note)

        box.append(Gtk.Label(label="Message:", xalign=0))
        mrow = Gtk.Box(spacing=8)
        self.msg = Gtk.Entry(placeholder_text="Type a message")
        self.msg.set_hexpand(True)
        send = Gtk.Button(label="Send")
        send.connect("clicked", self.on_send)
        mrow.append(self.msg)
        mrow.append(send)
        box.append(mrow)

        delete = Gtk.Button(label="Delete all data")
        delete.connect("clicked", lambda _b: self.update(deleted=True))
        box.append(delete)

        self.status = Gtk.Label(label="", xalign=0)
        box.append(self.status)
        self.save()

    def on_greet(self, _b):
        text = f"Hello, {self.name.get_text().strip() or 'stranger'}!"
        self.greeting.set_label(text)
        self.update(greeting=text)

    def bump(self):
        self.state["count"] += 1
        self.count.set_label(f"Count: {self.state['count']}")
        self.save()

    def on_send(self, _b):
        m = self.msg.get_text().strip()
        if m:
            self.state["sent"].append(m)
            self.msg.set_text("")
            self.status.set_label(f"Sent: {m}")
            self.save()

    def update(self, **kw):
        self.state.update(kw)
        self.save()

    def save(self):
        os.makedirs(os.path.dirname(STATE), exist_ok=True)
        self.state["updated"] = time.time()
        with open(STATE, "w", encoding="utf-8") as f:
            json.dump(self.state, f, ensure_ascii=False, indent=1)


def main():
    app = Gtk.Application(application_id="com.bitstreamhq.AgentTestbed")
    app.connect("activate", lambda a: Testbed(a).present())
    app.run(None)


if __name__ == "__main__":
    main()
