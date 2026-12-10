#!/usr/bin/env python3
# kinoteka: name=Home Assistant
# kinoteka: description=Tells Home Assistant when playback starts, pauses and stops
# kinoteka: events=playback.started,playback.paused,playback.resumed,playback.stopped
# kinoteka: timeout=10
"""Forwards playback events to a Home Assistant webhook, for automations such
as "dim the living-room lights while a movie plays".

1. In Home Assistant create an automation with a *Webhook* trigger and note
   its id (the URL ends in /api/webhook/<id>).
2. Set HA_WEBHOOK below (or export KINOTEKA_HA_WEBHOOK for the server).
3. Copy this file into <data>/plugins/.

The automation receives, as trigger.json:
    {"event": "playback.started", "title": "The Matrix", "kind": "movie", "position": 0}

If you only need the raw events, a webhook in Settings does the same without
any script; this plugin exists to show how to reshape them.
"""
import json
import os
import sys
import urllib.request

HA_WEBHOOK = os.environ.get("KINOTEKA_HA_WEBHOOK", "http://homeassistant.local:8123/api/webhook/kinoteka")

event = json.load(sys.stdin)
item = event["data"].get("item") or {}
title = item.get("title", "")
if item.get("show"):
    title = f'{item["show"]} — S{item.get("season", 0):02d}E{item.get("episode", 0):02d} {title}'
payload = {
    "event": event["event"],
    "title": title,
    "kind": item.get("kind"),
    "position": event["data"].get("position"),
    "duration": event["data"].get("duration"),
}
request = urllib.request.Request(
    HA_WEBHOOK,
    data=json.dumps(payload).encode(),
    headers={"Content-Type": "application/json"},
)
try:
    urllib.request.urlopen(request, timeout=5).read()
except OSError as error:  # unreachable, refused, timed out, HTTP error
    sys.exit(f"Home Assistant did not accept the event at {HA_WEBHOOK}: {error}")
