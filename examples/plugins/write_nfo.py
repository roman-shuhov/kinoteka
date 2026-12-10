#!/usr/bin/env python3
# kinoteka: name=Write NFO
# kinoteka: description=Saves a movie's metadata next to its file as movie.nfo (Kodi/Jellyfin format)
# kinoteka: action=Save metadata next to the file
# kinoteka: kinds=movie
"""An *action* plugin: it adds a button to movie pages.

It shows the second half of the plugin interface: calling back into the
server. $KINOTEKA_URL is the local API; anything the web client can do, a
plugin can do too (see docs/API.md).

Whatever JSON object the script prints is shown to the person who pressed
the button: {"message": "...", "rescan": true}.
"""
import json
import os
import sys
import urllib.request
from xml.sax.saxutils import escape

event = json.load(sys.stdin)
item = event["data"]["item"]
api = os.environ["KINOTEKA_URL"] + "/api/v1"

# The token lets the plugin read everything, whoever has to sign in otherwise.
request = urllib.request.Request(f'{api}/items/{item["id"]}', headers={"Authorization": "Bearer " + os.environ.get("KINOTEKA_TOKEN", "")})
with urllib.request.urlopen(request, timeout=10) as response:
    detail = json.load(response)

folder = item["path"] if os.path.isdir(item["path"]) else os.path.dirname(item["path"])
if os.path.isdir(item["path"]):
    target = os.path.join(folder, "movie.nfo")
else:  # a loose file: the NFO carries the file's own name
    target = os.path.splitext(item["path"])[0] + ".nfo"


def tag(name, value):
    return f"  <{name}>{escape(str(value))}</{name}>\n" if value not in (None, "") else ""


xml = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<movie>\n'
xml += tag("title", detail["title"]) + tag("originaltitle", detail.get("original_title"))
xml += tag("year", detail.get("year")) + tag("plot", detail.get("overview")) + tag("tagline", detail.get("tagline"))
xml += tag("rating", detail.get("rating")) + tag("mpaa", detail.get("content_rating")) + tag("studio", detail.get("studio"))
xml += tag("premiered", detail.get("release_date"))
for genre in detail.get("genres", []):
    xml += tag("genre", genre)
if detail.get("tmdb_id"):
    xml += f'  <uniqueid type="tmdb" default="true">{detail["tmdb_id"]}</uniqueid>\n'
if detail.get("imdb_id"):
    xml += f'  <uniqueid type="imdb">{escape(detail["imdb_id"])}</uniqueid>\n'
for collection in detail.get("collections", []):
    xml += f'  <set><name>{escape(collection["name"])}</name></set>\n'
for credit in detail.get("credits", []):
    if credit["role"] == "director":
        xml += tag("director", credit["name"])
    elif credit["role"] == "actor":
        xml += f'  <actor><name>{escape(credit["name"])}</name>' + (
            f'<role>{escape(credit["character"])}</role>' if credit.get("character") else ""
        ) + "</actor>\n"
xml += "</movie>\n"

try:
    with open(target, "w", encoding="utf-8") as f:
        f.write(xml)
except OSError as error:
    print(json.dumps({"message": f"Could not write {target}: {error}"}))
    sys.exit(1)

print(json.dumps({"message": f"Saved {target}", "rescan": True}))
