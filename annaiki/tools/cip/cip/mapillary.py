"""Mapillary: street-level photos near a place, the signs Mapillary has
found in them (map features, each with the detections in the photos
that saw it), and crops of those signs for a model to read.

Photos are kept by id and size, so each is downloaded once."""

from __future__ import annotations

import base64
import io
import math
from dataclasses import dataclass

from PIL import Image

from . import geo, http
from .config import cache_dir, mapillary_token

GRAPH = "https://graph.mapillary.com"
IMAGE_FIELDS = "id,captured_at,computed_compass_angle,compass_angle,computed_geometry,geometry,is_pano,camera_type,width,height,sequence,creator"
# Metadata is kept a week; photos and detections don't change.
META_AGE = 7 * 86400

# Map feature values that are guide or lane signs.
GUIDE_SIGNS = [
    "object--traffic-sign--direction-front",
    "information--highway-exit--g1",
    "information--highway-interchange--g1",
    "information--general-directions--g1",
    "information--motorway--g1",
    "information--exit--g1",
]
LANE_SIGNS_PREFIX = ("regulatory--turn-", "regulatory--go-straight", "regulatory--keep-", "regulatory--only-", "complementary--", "information--lane")
MARKINGS_PREFIX = ("marking--discrete--arrow",)


def _headers() -> dict:
    return {"Authorization": f"OAuth {mapillary_token()}"}


def _get(path: str, params: dict, max_age: float | None = META_AGE) -> dict:
    return http.get_json(f"{GRAPH}/{path}", params, headers=_headers(), kind="mapillary", max_age=max_age)


def _tiles(bbox: tuple[float, float, float, float], step: float = 0.01):
    w, s, e, n = bbox
    x = w
    while x < e:
        y = s
        while y < n:
            yield (x, y, min(x + step, e), min(y + step, n))
            y += step
        x += step


def images(bbox: tuple[float, float, float, float]) -> list[dict]:
    out: dict[str, dict] = {}
    for b in _tiles(bbox):
        j = _get("images", {"bbox": ",".join(f"{v:.6f}" for v in b), "fields": IMAGE_FIELDS, "limit": 2000})
        for im in j.get("data", []):
            out[im["id"]] = im
    return list(out.values())


TILES = "https://tiles.mapillary.com/maps/vtp/{layer}/2/{z}/{x}/{y}"
FEATURE_LAYERS = ("mly_map_feature_traffic_sign", "mly_map_feature_point")


def _tile_range(bbox: tuple[float, float, float, float], z: int):
    def xy(lon, lat):
        n = 2 ** z
        la = math.radians(lat)
        return int((lon + 180) / 360 * n), int((1 - math.log(math.tan(la) + 1 / math.cos(la)) / math.pi) / 2 * n)

    x0, y1 = xy(bbox[0], bbox[1])
    x1, y0 = xy(bbox[2], bbox[3])
    for x in range(x0, x1 + 1):
        for y in range(y0, y1 + 1):
            yield x, y


def _tile_lonlat(z: int, x: int, y: int, px: float, py: float, extent: int) -> tuple[float, float]:
    n = 2 ** z
    lon = (x + px / extent) / n * 360 - 180
    lat = math.degrees(math.atan(math.sinh(math.pi * (1 - 2 * (y + py / extent) / n))))
    return lon, lat


def decode_tile(data: bytes, z: int, x: int, y: int) -> list[dict]:
    """A vector tile's point features: properties and lon/lat."""
    out = []
    for f, _, layer in _fields(data):
        if f != 3:
            continue
        keys, values, feats, extent = [], [], [], 4096
        for lf, _, lv in _fields(layer):
            if lf == 3:
                keys.append(lv.decode())
            elif lf == 4:
                val = None
                for vf, vt, vv in _fields(lv):
                    val = vv.decode() if vt == 2 else (vv if vt == 0 else None)
                values.append(val)
            elif lf == 5:
                extent = lv
            elif lf == 2:
                feats.append(lv)
        for feat in feats:
            props, geom = {}, []
            for ff, _, fv in _fields(feat):
                if ff == 1:
                    props["_id"] = fv
                elif ff == 2:
                    ints, i = [], 0
                    while i < len(fv):
                        v, i = _varint(fv, i)
                        ints.append(v)
                    for k in range(0, len(ints) - 1, 2):
                        props[keys[ints[k]]] = values[ints[k + 1]]
                elif ff == 4:
                    i = 0
                    ints = []
                    while i < len(fv):
                        v, i = _varint(fv, i)
                        ints.append(v)
                    if len(ints) >= 3:
                        dx, dy = ints[1], ints[2]
                        geom = [(dx >> 1) ^ -(dx & 1), (dy >> 1) ^ -(dy & 1)]
            if geom:
                props["lonlat"] = _tile_lonlat(z, x, y, geom[0], geom[1], extent)
                out.append(props)
    return out


def features(bbox: tuple[float, float, float, float], values: list[str] | None = None, z: int = 14) -> list[dict]:
    """Map features in `bbox` (from Mapillary's vector tiles), as the
    Graph API gives them: id, object_value, geometry; aligned_direction is
    looked up for each, as few as there are."""
    found: dict[str, dict] = {}
    for layer in FEATURE_LAYERS:
        for x, y in _tile_range(bbox, z):
            data = http.get(TILES.format(layer=layer, z=z, x=x, y=y), {"access_token": mapillary_token()}, kind="mapillary-tiles", max_age=META_AGE)
            for p in decode_tile(data, z, x, y):
                lon, lat = p["lonlat"]
                if not (bbox[0] <= lon <= bbox[2] and bbox[1] <= lat <= bbox[3]):
                    continue
                value = p.get("value", "")
                if values and value not in values and not any(value.startswith(v) for v in values if v.endswith("--")):
                    continue
                fid = str(p.get("id", p.get("_id")))
                found[fid] = {"id": fid, "object_value": value, "geometry": {"type": "Point", "coordinates": [lon, lat]},
                              "first_seen_at": p.get("first_seen_at"), "last_seen_at": p.get("last_seen_at")}
    return list(found.values())


def feature_details(fid: str) -> dict:
    return _get(fid, {"fields": "id,object_value,geometry,aligned_direction,first_seen_at,last_seen_at"}, max_age=None)


def feature_detections(fid: str) -> list[dict]:
    j = _get(f"{fid}/detections", {"fields": "id,image,geometry,value"}, max_age=None)
    return j.get("data", [])


def image_meta(iid: str) -> dict:
    return _get(iid, {"fields": IMAGE_FIELDS + ",thumb_1024_url,thumb_2048_url,thumb_original_url"})


def image_bytes(iid: str, size: str = "2048") -> bytes:
    path = cache_dir("mapillary-images") / f"{iid}_{size}.jpg"
    if path.exists():
        return path.read_bytes()
    meta = _get(iid, {"fields": f"thumb_{size}_url"}, max_age=3600)
    data = http.get(meta[f"thumb_{size}_url"], kind="mapillary-raw")
    path.write_bytes(data)
    return data


def position(im: dict) -> tuple[float, float]:
    g = im.get("computed_geometry") or im.get("geometry")
    return tuple(g["coordinates"])


def heading(im: dict) -> float:
    return im.get("computed_compass_angle", im.get("compass_angle", 0.0)) or 0.0


def link(iid: str) -> str:
    return f"https://www.mapillary.com/app/?pKey={iid}"


# Vector tile geometry, as Mapillary gives detections' outlines.

def _varint(b: bytes, i: int) -> tuple[int, int]:
    v = shift = 0
    while True:
        c = b[i]
        i += 1
        v |= (c & 0x7F) << shift
        if c < 0x80:
            return v, i
        shift += 7


def _fields(b: bytes):
    i = 0
    while i < len(b):
        key, i = _varint(b, i)
        f, t = key >> 3, key & 7
        if t == 0:
            v, i = _varint(b, i)
        elif t == 2:
            n, i = _varint(b, i)
            v = b[i:i + n]
            i += n
        elif t == 5:
            v = b[i:i + 4]
            i += 4
        elif t == 1:
            v = b[i:i + 8]
            i += 8
        else:
            raise ValueError("unknown wire type")
        yield f, t, v


def outline(geometry_b64: str) -> list[tuple[float, float]]:
    """A detection's outline, as fractions of the photo's width and
    height."""
    tile = base64.b64decode(geometry_b64)
    pts: list[tuple[float, float]] = []
    for f, _, layer in _fields(tile):
        if f != 3:
            continue
        extent = 4096
        feats = []
        for lf, _, lv in _fields(layer):
            if lf == 5:
                extent = lv
            elif lf == 2:
                feats.append(lv)
        for feat in feats:
            for ff, _, fv in _fields(feat):
                if ff != 4:
                    continue
                ints, i = [], 0
                while i < len(fv):
                    v, i = _varint(fv, i)
                    ints.append(v)
                x = y = 0
                k = 0
                while k < len(ints):
                    cmd, count = ints[k] & 7, ints[k] >> 3
                    k += 1
                    if cmd in (1, 2):
                        for _ in range(count):
                            dx, dy = ints[k], ints[k + 1]
                            k += 2
                            x += (dx >> 1) ^ -(dx & 1)
                            y += (dy >> 1) ^ -(dy & 1)
                            pts.append((x / extent, y / extent))
        break
    return pts


@dataclass
class Crop:
    image: str
    jpeg: bytes
    box: tuple[float, float, float, float]  # fractions of the photo
    pixels: tuple[int, int]  # the sign's size in the photo used
    captured_at: int
    distance: float  # metres from the camera to the sign
    pano: bool


def crop_detection(det: dict, sign_at: tuple[float, float], margin: float = 0.35, min_px: int = 70) -> Crop | None:
    """The sign a detection outlines, cropped from its photo with some of
    what's around it, at a size a model reads well."""
    pts = outline(det["geometry"])
    if not pts:
        return None
    iid = det["image"]["id"]
    meta = image_meta(iid)
    x0, x1 = min(p[0] for p in pts), max(p[0] for p in pts)
    y0, y1 = min(p[1] for p in pts), max(p[1] for p in pts)
    w, h = meta.get("width", 2048), meta.get("height", 1536)
    size = "2048"
    scale = 2048 / max(w, h)
    if (x1 - x0) * w * scale < min_px and max(w, h) > 2048:
        size = "original"
    data = image_bytes(iid, size)
    im = Image.open(io.BytesIO(data)).convert("RGB")
    W, H = im.size
    bw, bh = (x1 - x0), (y1 - y0)
    box = (max(0.0, x0 - bw * margin), max(0.0, y0 - bh * margin), min(1.0, x1 + bw * margin), min(1.0, y1 + bh * margin))
    px = (int((x1 - x0) * W), int((y1 - y0) * H))
    if px[0] < 24 or px[1] < 12:
        return None
    c = im.crop((int(box[0] * W), int(box[1] * H), int(box[2] * W), int(box[3] * H)))
    # Small signs are enlarged, large ones kept within 768 pixels.
    longest = max(c.size)
    target = min(768, max(longest, 320))
    if longest != target:
        c = c.resize((max(1, round(c.size[0] * target / longest)), max(1, round(c.size[1] * target / longest))), Image.LANCZOS)
    buf = io.BytesIO()
    c.save(buf, "JPEG", quality=88)
    cam = position(meta)
    return Crop(iid, buf.getvalue(), box, px, meta.get("captured_at", 0), geo.meters(cam, sign_at), bool(meta.get("is_pano")))


def view(iid: str, toward: tuple[float, float], fov: float = 70.0, size: int = 768) -> bytes | None:
    """The photo looking toward a point: a panorama's view that way, or a
    plain photo if the point is in its field of view."""
    meta = image_meta(iid)
    cam = position(meta)
    rel = geo.turn(heading(meta), geo.bearing(cam, toward))
    data = image_bytes(iid, "2048")
    im = Image.open(io.BytesIO(data)).convert("RGB")
    W, H = im.size
    if meta.get("is_pano"):
        cx = (0.5 + rel / 360.0) * W
        half = fov / 360.0 * W / 2
        top, bottom = int(H * 0.30), int(H * 0.62)
        left = int(cx - half) % W
        if left + 2 * half <= W:
            strip = im.crop((left, top, int(left + 2 * half), bottom))
        else:
            a = im.crop((left, top, W, bottom))
            b = im.crop((0, top, int(left + 2 * half - W), bottom))
            strip = Image.new("RGB", (a.size[0] + b.size[0], bottom - top))
            strip.paste(a, (0, 0))
            strip.paste(b, (a.size[0], 0))
        im = strip
    elif abs(rel) > 30:
        return None
    longest = max(im.size)
    if longest > size:
        im = im.resize((round(im.size[0] * size / longest), round(im.size[1] * size / longest)), Image.LANCZOS)
    buf = io.BytesIO()
    im.save(buf, "JPEG", quality=85)
    return buf.getvalue()


def facing(f: dict, travel: float, tolerance: float = 50.0) -> bool:
    """Whether a sign faces traffic heading `travel`: its face points back
    at them."""
    if "aligned_direction" not in f:
        f.update(feature_details(f["id"]))
    a = f.get("aligned_direction")
    if a is None:
        return True
    return abs(geo.turn((travel + 180) % 360, a)) <= tolerance


def recency(ts_ms: int) -> float:
    """Years since a capture."""
    import time

    return max(0.0, (time.time() * 1000 - ts_ms) / (365.25 * 86400e3))


def pick_detections(dets: list[dict], sign_at: tuple[float, float], travel: float, k: int = 3) -> list[dict]:
    """The detections best for reading a sign: photos taken heading the
    way traffic does, close but not too close, recent, from different
    sequences."""
    scored = []
    for d in dets:
        g = (d.get("image") or {}).get("geometry")
        if not g:
            continue
        cam = tuple(g["coordinates"])
        dist = geo.meters(cam, sign_at)
        if dist < 8 or dist > 160:
            continue
        b = geo.bearing(cam, sign_at)
        if abs(geo.turn(travel, b)) > 60:
            continue
        # Closest readable distance for a guide sign is ~25–70 m.
        score = abs(math.log(max(dist, 1) / 40.0))
        scored.append((score, d))
    scored.sort(key=lambda x: x[0])
    return [d for _, d in scored[: k * 3]]
