"""What the models are asked: each task's system prompt, question and
answer schema. A task's version is part of every answer's cache key (its
prompt), so changing a prompt asks again."""

from __future__ import annotations

ARROWS = ["left", "slight_left", "sharp_left", "through", "slight_right", "right", "sharp_right", "reverse", "merge_to_left", "merge_to_right", "none", "unknown"]
CONFIDENCE = {"type": "string", "enum": ["high", "medium", "low"]}

READ_SIGN_SYSTEM = """You read road signs in street-level photos for a map's turn-by-turn guidance. Transcribe exactly what is printed; never guess text you cannot read (leave it out and lower confidence). Several photos may show the same sign from different places; combine them. Route shields: Interstate (red/blue shield) is network "I"; US route (white shield, black number) "US"; Michigan state route (white diamond with "M") "M"; other states' routes use their two-letter code ("OH", "IN"); a business route has a "BUSINESS" or "BUS" banner: "US BUS" or "I BUS" (green business loop shield is "I BUS"); county route "County". Route direction banners (NORTH, SOUTH, EAST, WEST) above a shield belong to that route. A panel is one destination group with its own arrow. Answer only with the JSON asked for."""

READ_SIGN_SCHEMA = {
    "type": "object",
    "properties": {
        "legible": {"type": "boolean", "description": "Any of the sign's text or shields can be read."},
        "kind": {"type": "string", "enum": ["advance_guide", "exit_direction", "exit_gore", "lane_control", "route_markers", "street_name", "distance", "other"],
                 "description": "advance_guide: destinations with a distance or 'NEXT RIGHT'; exit_direction: destinations at the exit with an up-right (or up-left) arrow; exit_gore: 'EXIT 99' with an arrow at the split; lane_control: arrows a lane; route_markers: shields with direction banners and arrows at a junction."},
        "exit_number": {"type": "string", "description": "The exit number as printed (e.g. '99', '96A'), else ''."},
        "distance": {"type": "string", "description": "As printed (e.g. '1 MILE', '1/2 MILE', 'NEXT RIGHT'), else ''."},
        "panels": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "routes": {"type": "array", "items": {"type": "object", "properties": {
                        "network": {"type": "string"}, "number": {"type": "string"},
                        "direction": {"type": "string", "enum": ["North", "South", "East", "West", ""]}},
                        "required": ["network", "number", "direction"]}},
                    "destinations": {"type": "array", "items": {"type": "string"}, "description": "Place and street names, each as printed, in reading order."},
                    "arrow": {"type": "string", "enum": ["none", "up", "up_right", "up_left", "right", "left", "down_lanes"]},
                    "exit_only": {"type": "boolean"},
                    "down_arrows": {"type": "integer", "description": "Down arrows (one a lane) on the panel, else 0."},
                },
                "required": ["routes", "destinations", "arrow", "exit_only", "down_arrows"],
            },
        },
        "text": {"type": "string", "description": "Everything printed, lines separated by ' / '."},
        "confidence": CONFIDENCE,
        "notes": {"type": "string"},
    },
    "required": ["legible", "kind", "exit_number", "distance", "panels", "text", "confidence", "notes"],
}

LANES_SYSTEM = """You count traffic lanes in aerial photos for a map's lane guidance. The photo is turned so traffic on the road of interest drives up the page toward a junction marked by a short magenta bar; yellow numbers down the left edge are metres back from it. Faint red lines are the map's centrelines and may be off. Count only lanes for traffic going up the page (not shoulders, bike lanes, parking, or the other direction's lanes, which may show at the left edge: their arrows point down the page); a two-way left-turn lane in the middle counts for neither direction (say so). Lane arrows painted on the road are the best evidence of what each lane is for; a short lane that opens to the left before a junction is usually a left-turn lane, one to the right a right-turn lane. If you can't see something, say 'unknown' rather than guess. Answer only with the JSON asked for."""

LANES_SCHEMA = {
    "type": "object",
    "properties": {
        "visible": {"type": "boolean", "description": "The road and its markings can be seen (not hidden by trees, shadow, blur)."},
        "lanes_at_junction": {"type": "integer", "description": "Lanes for traffic going up the page just before the junction."},
        "arrows": {"type": "array", "items": {"type": "string", "enum": ARROWS},
                   "description": "For each of those lanes, left to right: where it goes (from painted arrows, or 'unknown'). A lane with a through-and-right arrow is 'through;right' — use ';' between, e.g. 'left;through'."},
        "lanes_far_back": {"type": "integer", "description": "Lanes for traffic going up the page at the bottom of the photo."},
        "profile": {"type": "array", "items": {"type": "object", "properties": {
            "at_m": {"type": "integer"}, "lanes": {"type": "integer"}}, "required": ["at_m", "lanes"]},
            "description": "At each yellow tick of image 1 (0, 20, 40 ... metres back), the lanes going up the page there, counting a lane once it is full width."},
        "added": {"type": "array", "items": {"type": "object", "properties": {
            "side": {"type": "string", "enum": ["left", "right"]},
            "begins_m": {"type": "integer", "description": "Metres back from the junction where the added lane is first full width."},
            "kind": {"type": "string", "enum": ["turn", "through", "unknown"]}}, "required": ["side", "begins_m", "kind"]},
            "description": "Lanes that begin between the bottom of the photo and the junction."},
        "center_turn_lane": {"type": "boolean"},
        "lanes_other_way": {"type": "integer", "description": "Lanes for traffic going down the page alongside, within 70 m of the junction, if they show at the left; else -1."},
        "confidence": CONFIDENCE,
        "notes": {"type": "string"},
    },
    "required": ["visible", "lanes_at_junction", "arrows", "lanes_far_back", "profile", "added", "center_turn_lane", "lanes_other_way", "confidence", "notes"],
}
# The arrows' enum is loose (combinations are allowed as 'a;b').
LANES_SCHEMA["properties"]["arrows"]["items"] = {"type": "string"}

STREET_LANES_SYSTEM = """You look at a street-level photo taken by a driver approaching a junction, for a map's lane guidance. Report the lanes for traffic going the photo's way just before the junction: how many, and where each goes, from painted arrows or lane-use signs over or beside the road. Use 'unknown' for a lane whose use you can't see. Transcribe any guide or lane-use sign text. Answer only with the JSON asked for."""

STREET_LANES_SCHEMA = {
    "type": "object",
    "properties": {
        "junction_visible": {"type": "boolean"},
        "lanes": {"type": "integer"},
        "arrows": {"type": "array", "items": {"type": "string"}, "description": "Left to right, as OSM turn:lanes values: left, through, right, slight_right, 'through;right', none, unknown."},
        "signs": {"type": "string", "description": "Text of guide or lane-use signs, ' / ' between lines."},
        "confidence": CONFIDENCE,
        "notes": {"type": "string"},
    },
    "required": ["junction_visible", "lanes", "arrows", "signs", "confidence", "notes"],
}

REVIEW_SYSTEM = """You review a proposed OpenStreetMap edit for road guidance (destination signs, exit numbers, lanes) before a mapper submits it. You get the evidence (photo crops of the signs, aerial strips, earlier readings) and the edit. Check: the evidence supports every value; values follow OSM tagging conventions (destination= place names ';'-separated in sign order; destination:ref= e.g. 'US 127 South'; junction ref= exit number on the motorway_junction node; turn:lanes left to right with one value a lane, as many lanes as the lanes tag, recording painted arrows: a lane with none is empty, as in left||, never through); nothing true in the current data is lost. Approve only what the evidence shows. Answer only with the JSON asked for."""

REVIEW_SCHEMA = {
    "type": "object",
    "properties": {
        "verdict": {"type": "string", "enum": ["approve", "reject", "change"]},
        "tags": {"type": "array", "items": {"type": "object", "properties": {
            "element": {"type": "string"}, "key": {"type": "string"}, "value": {"type": "string"}, "ok": {"type": "boolean"}, "why": {"type": "string"}},
            "required": ["element", "key", "value", "ok", "why"]}},
        "changes": {"type": "array", "items": {"type": "object", "properties": {
            "element": {"type": "string"}, "key": {"type": "string"}, "value": {"type": "string"}}, "required": ["element", "key", "value"]},
            "description": "With verdict 'change': the values to use instead (value '' to drop the key from the edit)."},
        "reason": {"type": "string"},
        "process_note": {"type": "string", "description": "Anything about the evidence or tools that would have made this easier or more certain."},
    },
    "required": ["verdict", "tags", "changes", "reason", "process_note"],
}


def read_sign_text(context: str, views: int) -> str:
    return f"{views} photo crop(s) of one sign. {context}\nTranscribe the sign."


def lanes_text(context: str) -> str:
    return f"{context}\nReport the lanes going up the page."


def street_text(context: str) -> str:
    return f"{context}\nReport the lanes going the photo's way at the junction ahead."

DEEP_SYSTEM = """You are the last reviewer of an OpenStreetMap guidance finding that cheaper models couldn't settle: their readings disagree, or the data says otherwise, or the fix is more than tags. You see every piece of evidence (aerial strips turned so traffic drives up the page, with metres back from the junction in yellow; street-level photos; sign crops) and every reading so far. Decide:
- fix: the evidence shows what's right, and you give the edit;
- ok: the data is right as it is;
- unsure: the evidence can't settle it (say what would);
- annaiki: the data is right and the navigation app reads it wrong.
Edits are operations: tag (set keys on an element; value '' removes a key), or lanes (lane tags on the stretch of a way arriving at a junction node: lanes for traffic that way, turn:lanes left to right as OSM writes it, recording the painted arrows: a lane with no arrow, or none you can make out, is left empty (left||), not filled in from the turns the junction allows; from_m metres back from the junction where those lanes begin, or 0 for the whole block; the tool splits the way and keeps relations whole). On a two-way way, destination and lane tags take :forward or :backward for the direction driven (forward is the way's node order). Follow OSM conventions (destination=places ';'-separated in sign order; destination:ref like 'US 127 South'; exit numbers as ref on the highway=motorway_junction node). Propose only what the evidence shows. Answer only with the JSON asked for."""

DEEP_SCHEMA = {
    "type": "object",
    "properties": {
        "verdict": {"type": "string", "enum": ["fix", "ok", "unsure", "annaiki"]},
        "ops": {"type": "array", "items": {"type": "object", "properties": {
            "op": {"type": "string", "enum": ["tag", "lanes"]},
            "type": {"type": "string", "enum": ["node", "way", "relation", ""]},
            "id": {"type": "integer"},
            "set": {"type": "array", "items": {"type": "object", "properties": {"key": {"type": "string"}, "value": {"type": "string"}}, "required": ["key", "value"]}},
            "way": {"type": "integer"}, "node": {"type": "integer"}, "forward": {"type": "boolean"},
            "from_m": {"type": "integer"}, "lanes": {"type": "integer"}, "turn_lanes": {"type": "string"}, "other_lanes": {"type": "integer"}},
            "required": ["op"]}},
        "note": {"type": "string", "description": "Why, citing the evidence."},
        "needs": {"type": "string", "description": "With unsure: what evidence would settle it."},
        "process_note": {"type": "string", "description": "What in the evidence or the earlier readings misled or helped, for improving the pipeline."},
    },
    "required": ["verdict", "ops", "note", "needs", "process_note"],
}
