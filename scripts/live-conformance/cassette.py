"""Recordings of Responses API calls: scrubbing, secret checks and shapes."""

import base64
import hashlib
import json
from pathlib import Path
import re

FORMAT = "document-svg/live-cassette"
ORIGINS = ("documented", "recorded")
REMOVED = "[removed]"

# Values that name a person, an account or a key, whatever they look like.
PRIVATE_KEYS = {
    "authorization", "api_key", "encrypted_content", "organization", "organization_id",
    "project", "project_id", "prompt_cache_key", "safety_identifier", "user", "user_id",
    "metadata", "continuation_id", "obfuscation",
}
TIME_KEYS = re.compile(r"(^|_)(at|time|deadline)$")
ISO_TIME = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d(:\d\d(\.\d+)?)?(Z|[+-]\d\d:\d\d)?")
ID_KEY = re.compile(r"^(id|.*_id)$")
DATA_URL = re.compile(r"data:([a-z]+/[a-z0-9.+-]+);base64,([A-Za-z0-9+/=]*)")
SECRETS = {
    "API key": re.compile(r"\bsk-[A-Za-z0-9_-]{8,}"),
    "bearer token": re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._~+/-]{8,}"),
    "organization or project id": re.compile(r"\b(org|proj)[-_][A-Za-z0-9]{8,}"),
    "file id": re.compile(r"\bfile[-_][A-Za-z0-9]{8,}"),
    "response or item id": re.compile(r"\b(resp|msg|rs|fc|vrc|req|call)_[A-Za-z0-9]{16,}"),
    "e-mail address": re.compile(r"\b[\w.+-]+@[\w-]+\.[A-Za-z]{2,}\b"),
    "home folder": re.compile(r"(/Users/|/home/|\\Users\\)[^/\\\s\"']+"),
    "inline media": re.compile(r"data:[a-z]+/[a-z0-9.+-]+;base64,"),
}


class SecretError(Exception):
    pass


class Scrubber:
    """Replaces identifiers by numbered placeholders, the same one each time,
    and removes keys, media, accounts, folders and times."""

    def __init__(self, folders=()):
        self.ids = {}
        self.count = {}
        self.folders = [str(folder) for folder in folders]

    def alias(self, value, prefix):
        if value not in self.ids:
            number = self.count[prefix] = self.count.get(prefix, 0) + 1
            self.ids[value] = f"{prefix}_{number:04d}"
        return self.ids[value]

    def _id(self, key, value):
        if value in self.ids.values():
            return value
        found = re.match(r"([a-z]+)[-_]", value)
        prefix = found.group(1) if found else (key[:-3] if key.endswith("_id") else "item")
        return self.alias(value, prefix)

    # An id this API made: a known prefix, or a call id. Ids inside a model's
    # JSON answer (a remark's, a point's) are text and are not touched here.
    API_ID = re.compile(r"^[a-z]+[-_][A-Za-z0-9_-]{3,}$")

    def value(self, item, key=""):
        if key in PRIVATE_KEYS and item not in (None, "", {}, []):
            # The type stays, so that a change of it is still seen.
            return {dict: {}, list: []}.get(type(item), REMOVED)
        if isinstance(item, dict):
            return {name: self.value(part, name) for name, part in item.items()}
        if isinstance(item, list):
            return [self.value(part) for part in item]
        if isinstance(item, (int, float)) and not isinstance(item, bool) and TIME_KEYS.search(key):
            return 0
        if not isinstance(item, str):
            return item
        if TIME_KEYS.search(key) or key == "output":
            if ISO_TIME.fullmatch(item):
                return "1970-01-01T00:00:00Z"
        if ID_KEY.match(key) and key != "video_id" and self.API_ID.match(item):
            return self._id(key, item)
        return self.text(item)

    def text(self, text):
        for original in sorted(self.ids, key=len, reverse=True):
            text = text.replace(original, self.ids[original])
        for folder in self.folders:
            text = text.replace(folder, "WORK")

        def media(found):
            data = found.group(2)
            digest = hashlib.sha256(base64.b64decode(data + "=" * (-len(data) % 4))).hexdigest()
            return f"[media {found.group(1)}, {len(data) * 3 // 4} bytes, sha256 {digest[:16]}]"

        text = DATA_URL.sub(media, text)
        for name, pattern in SECRETS.items():
            text = pattern.sub(f"[{name}]", text)
        return text


def secrets(value, where="$"):
    """Everything in `value` that must not be in a committed recording."""
    if isinstance(value, dict):
        for key, part in value.items():
            if key in PRIVATE_KEYS and part not in (None, "", {}, [], REMOVED):
                yield f"{where}.{key}: a value that is always removed"
            yield from secrets(part, f"{where}.{key}")
    elif isinstance(value, list):
        for number, part in enumerate(value):
            yield from secrets(part, f"{where}[{number}]")
    elif isinstance(value, str):
        for name, pattern in SECRETS.items():
            if pattern.search(value):
                yield f"{where}: {name}"


def save(path, cassette):
    found = list(secrets(cassette))
    if found:
        raise SecretError("not written, it still holds: " + "; ".join(found))
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(cassette, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")


def load(path):
    cassette = json.loads(Path(path).read_text(encoding="utf-8"))
    if cassette.get("format") != FORMAT or cassette.get("origin") not in ORIGINS:
        raise ValueError(f"{path} is not a {FORMAT} file with an origin of {ORIGINS}")
    return cassette


# --- shapes ---------------------------------------------------------------

def kind(value):
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "boolean"
    if isinstance(value, (int, float)):
        return "number"
    return {str: "string", list: "array", dict: "object"}[type(value)]


# Echoes of the request and maps with free keys: only their type is kept.
OPAQUE = {"tools", "tool_choice", "text", "metadata", "schema", "logprobs", "annotations"}


def _walk(value, path, into):
    into.setdefault(path, set()).add(kind(value))
    name = path.rsplit(".", 1)[-1]
    if isinstance(value, dict) and name not in OPAQUE:
        for key, part in value.items():
            _walk(part, f"{path}.{key}", into)
    elif isinstance(value, list) and name not in OPAQUE:
        for part in value:
            tag = part.get("type") if isinstance(part, dict) else None
            _walk(part, f"{path}[{tag or ''}]", into)


def response_shapes(body):
    """One field map per object: the response itself and each output item."""
    if body.get("object") == "response":
        fields = {}
        for key, part in body.items():
            _walk(part, key, fields) if key != "output" else fields.setdefault(key, {"array"})
        yield "response", fields
        for item in body.get("output", []):
            fields = {}
            for key, part in item.items():
                _walk(part, key, fields)
            yield f"item {item.get('type')}", fields
    else:
        fields = {}
        for key, part in body.items():
            _walk(part, key, fields)
        yield ("error" if "error" in body else body.get("object", "other")), fields


def request_shape(body):
    """The fields a request had, to tell when a recording is out of date."""
    fields = {}
    for key, part in (body or {}).items():
        _walk(part, key, fields)
    return set(fields)


def compare_shapes(contract, bodies):
    """How the responses differ from the shapes the adapters were written for,
    each line naming the field."""
    problems = []
    for body in bodies:
        for name, fields in response_shapes(body):
            known = contract.get(name)
            if known is None:
                problems.append(f"{name}: a new object")
                continue
            for path, kinds in fields.items():
                entry = known.get(path)
                if entry is None:
                    problems.append(f"{name}: new field {path} ({'|'.join(sorted(kinds))})")
                elif extra := kinds - set(entry["types"]):
                    problems.append(f"{name}: {path} is now {'|'.join(sorted(extra))}, "
                                    f"was {'|'.join(entry['types'])}")
            for path, entry in known.items():
                parent = re.sub(r"(\.[^.\[]+|\[[^\]]*\])$", "", path)
                if entry["required"] and path not in fields and (parent == path or parent in fields):
                    problems.append(f"{name}: field {path} is gone")
    return sorted(set(problems))


def learn_shapes(contract, bodies):
    """The contract widened to take these responses too: nothing seen before
    is dropped, and a field that was missing once is no longer required."""
    contract = json.loads(json.dumps(contract))
    for body in bodies:
        for name, fields in response_shapes(body):
            fresh = name not in contract
            known = contract.setdefault(name, {})
            for path, kinds in fields.items():
                entry = known.setdefault(path, {"types": [], "required": fresh})
                entry["types"] = sorted(set(entry["types"]) | kinds)
            for path, entry in known.items():
                parent = re.sub(r"(\.[^.\[]+|\[[^\]]*\])$", "", path)
                if path not in fields and (parent == path or parent in fields):
                    entry["required"] = False
    return {name: dict(sorted(fields.items())) for name, fields in sorted(contract.items())}
