"""The Responses API as the kit uses it: live with a budget, or replayed."""

import json
import time
import urllib.error
import urllib.parse
import urllib.request

import cassette

# US dollars for a million tokens, from OpenAI's price list on 2026-12-23.
# Over LONG input tokens the whole request is charged at the second pair.
PRICES = {"gpt-6.3-astra": {"input": (8, 16), "cached": (0.4, 0.8), "output": (40, 60)}}
LONG = 272_000


class BudgetError(Exception):
    pass


class ApiError(Exception):
    def __init__(self, status, body):
        self.status = status
        self.body = body
        error = body.get("error") if isinstance(body, dict) else None
        error = error if isinstance(error, dict) else {}
        self.code = error.get("code")
        super().__init__(f"HTTP {status} {self.code or ''} {str(error.get('message', ''))[:300]}")


class StaleError(Exception):
    pass


def cost(model, usage):
    """An estimate in US dollars; cache writes are not told apart."""
    price = next((p for name, p in PRICES.items() if model.startswith(name)), None)
    if price is None:
        return None
    asked = usage.get("input_tokens", 0)
    cached = (usage.get("input_tokens_details") or {}).get("cached_tokens", 0)
    tier = 1 if asked > LONG else 0
    return ((asked - cached) * price["input"][tier] + cached * price["cached"][tier]
            + usage.get("output_tokens", 0) * price["output"][tier]) / 1e6


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect would carry the key to another address."""

    def redirect_request(self, *_arguments):
        return None


def send(key, base, method, path, data, content_type, timeout):
    address = urllib.parse.urlsplit(base)
    if address.scheme != "https" and address.hostname not in ("127.0.0.1", "localhost", "::1"):
        raise ValueError("the API address must be https")
    request = urllib.request.Request(base.rstrip("/") + path, data=data, method=method)
    request.add_header("Authorization", f"Bearer {key}")
    if content_type:
        request.add_header("Content-Type", content_type)
    try:
        with urllib.request.build_opener(NoRedirect).open(request, timeout=timeout) as answer:
            return answer.status, json.loads(answer.read())
    except urllib.error.HTTPError as problem:
        with problem:
            raw = problem.read()
        try:
            return problem.code, json.loads(raw)
        except ValueError:
            return problem.code, {"error": {"message": raw[:300].decode("utf-8", "replace")}}


class Budget:
    """What all flows of one run may use together."""

    def __init__(self, requests, usd):
        self.requests = requests
        self.usd = usd
        self.spent = 0.0

    def before(self):
        if self.requests <= 0:
            raise BudgetError("the request limit (--max-requests) is reached")
        if self.spent >= self.usd:
            raise BudgetError(f"about ${self.spent:.2f} is spent, the limit (--max-usd) is reached")
        self.requests -= 1


class Api:
    """Shared by both: what a flow calls, and what is counted."""

    live = False

    def __init__(self, model):
        self.model = model
        self.exchanges = []
        self.usage = {"requests": 0, "input_tokens": 0, "cached_input_tokens": 0,
                      "output_tokens": 0, "usd": 0.0}
        self.answered_by = set()
        self.videos = []

    def video(self, video_id):
        """A recording names videos in the order a flow registers them, as
        their real ids are hashes of files that may be drawn anew."""
        self.videos.append(video_id)

    def create(self, body):
        body = {"model": self.model, "store": False,
                "include": ["reasoning.encrypted_content"], **body}
        response = self.call("POST", "/responses", body)
        if body.get("background"):
            response = self.wait(response)
        self.count(response)
        if response.get("status") != "completed":
            why = response.get("incomplete_details") or response.get("error")
            raise ApiError(200, {"error": {"code": response.get("status"), "message": str(why)}})
        return response

    def wait(self, response):
        try:
            while response.get("status") in ("queued", "in_progress"):
                self.pause()
                response = self.call("GET", f"/responses/{response['id']}")
        except BaseException:
            # Left alone a background response keeps working, and costing.
            self.call("POST", f"/responses/{response['id']}/cancel", last=True)
            raise
        return response

    def count(self, response):
        usage = response.get("usage") or {}
        self.answered_by.add(response.get("model"))
        self.usage["input_tokens"] += usage.get("input_tokens", 0)
        self.usage["output_tokens"] += usage.get("output_tokens", 0)
        details = usage.get("input_tokens_details") or {}
        self.usage["cached_input_tokens"] += details.get("cached_tokens", 0)
        dollars = cost(response.get("model") or self.model, usage)
        if dollars is None:
            self.usage["usd"] = None
        elif self.usage["usd"] is not None:
            self.usage["usd"] += dollars
        return dollars


class LiveApi(Api):
    live = True

    def __init__(self, model, key, base, budget, seconds, folders=()):
        super().__init__(model)
        self.key = key
        self.base = base
        self.budget = budget
        self.until = time.monotonic() + seconds
        self.scrubber = cassette.Scrubber(folders)

    def video(self, video_id):
        super().video(video_id)
        self.scrubber.alias(video_id, "video")

    def pause(self):
        time.sleep(3)

    def count(self, response):
        dollars = super().count(response)
        if dollars is None:
            raise BudgetError(f"no price is known for {response.get('model')}, so --max-usd "
                              "cannot be kept; add it to PRICES in api.py")
        self.budget.spent += dollars

    def call(self, method, path, body=None, upload=None, last=False):
        """`last` is for cleaning up, which no limit may stop."""
        left = self.until - time.monotonic()
        if not last:
            if left <= 0:
                raise BudgetError("the time limit (--max-seconds) is reached")
            if method == "POST":
                self.budget.before()
        if upload is not None:
            data, content_type = multipart(body, upload)
        else:
            data = None if body is None else json.dumps(body).encode()
            content_type = "application/json" if data else None
        self.usage["requests"] += 1
        timeout = 60 if last else max(1, min(left, 600))
        status, answer = send(self.key, self.base, method, path, data, content_type, timeout)
        self.note(method, path, body, status, answer)
        if status >= 400:
            raise ApiError(status, answer)
        return answer

    def note(self, method, path, body, status, answer):
        # The answer first: its ids are what the next request repeats.
        scrubbed = self.scrubber.value(answer)
        entry = {"request": {"method": method, "path": self.scrubber.text(path),
                             "body": self.scrubber.value(body)},
                 "response": {"status": status, "body": scrubbed}}
        before = self.exchanges[-1] if self.exchanges else None
        if (method == "GET" and before and before["request"] == entry["request"]
                and before["response"]["body"].get("status") == scrubbed.get("status")):
            return  # the same wait again
        self.exchanges.append(entry)


class ReplayApi(Api):
    """Answers from a recording. The requests of today's kit must have the
    fields they had then, or the recording says nothing about them."""

    def __init__(self, recording, update=False):
        super().__init__(recording["model"])
        self.recording = [dict(entry) for entry in recording["exchanges"]]
        self.update = update
        self.scrubber = cassette.Scrubber()
        self.next = 0

    def video(self, video_id):
        super().video(video_id)
        self.scrubber.alias(video_id, "video")

    def pause(self):
        pass

    def call(self, method, path, body=None, upload=None, last=False):
        if self.next >= len(self.recording):
            raise StaleError(f"the recording has no answer for request {self.next + 1}, {method} {path}")
        entry = self.recording[self.next]
        self.next += 1
        sent = {"method": method, "path": path, "body": self.scrubber.value(body)}
        if not self.update:
            before = entry["request"]
            if (before["method"], before["path"]) != (method, path):
                raise StaleError(f"request {self.next} is {method} {path}, "
                                 f"the recording has {before['method']} {before['path']}")
            then, now = (cassette.request_shape(b) for b in (before["body"], sent["body"]))
            if then != now:
                changes = [f"new field {f}" for f in sorted(now - then)]
                changes += [f"field {f} is gone" for f in sorted(then - now)]
                raise StaleError(f"request {self.next} differs from the recording: " + "; ".join(changes))
        self.usage["requests"] += 1
        self.exchanges.append({"request": sent, "response": entry["response"]})
        text = json.dumps(entry["response"]["body"])
        for number, video_id in enumerate(self.videos, 1):
            text = text.replace(f"video_{number:04d}", video_id)
        answer = json.loads(text)
        if entry["response"]["status"] >= 400:
            raise ApiError(entry["response"]["status"], answer)
        return answer

    def finish(self):
        if self.next != len(self.recording):
            raise StaleError(f"{len(self.recording) - self.next} recorded answer(s) were not asked for")


def multipart(fields, upload):
    boundary = "docsvg-live-conformance-boundary"
    name, content_type, data = upload
    parts = []
    for key, value in fields.items():
        if key != "file":
            for sub, part in (value.items() if isinstance(value, dict) else [(None, value)]):
                label = key if sub is None else f"{key}[{sub}]"
                parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="{label}"'
                             f"\r\n\r\n{part}\r\n".encode())
    parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{name}"'
                 f"\r\nContent-Type: {content_type}\r\n\r\n".encode() + data + b"\r\n")
    parts.append(f"--{boundary}--\r\n".encode())
    return b"".join(parts), f"multipart/form-data; boundary={boundary}"
