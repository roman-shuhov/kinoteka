#!/usr/bin/env python3
# kinoteka: name=Event log
# kinoteka: description=Appends every server event to events.log in the data folder
# kinoteka: events=*
"""The smallest useful plugin: shows what Kinoteka sends and when.

Copy this file into <data>/plugins/ and watch <data>/events.log.
Every event arrives as one JSON object on stdin:

    {"event": "playback.started", "time": 1765300000,
     "data": {"item": {...}, "library": {...}, "position": 0},
     "server": {"name": "Kinoteka", "version": "0.1.0", "url": "http://127.0.0.1:8321"}}
"""
import json
import os
import sys

event = json.load(sys.stdin)
log = os.path.join(os.environ.get("KINOTEKA_DATA_DIR", "."), "events.log")
with open(log, "a", encoding="utf-8") as f:
    f.write(json.dumps(event, ensure_ascii=False) + "\n")
