"""scripts/live-conformance, against a stand-in API on this computer."""

import contextlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/live-conformance"))
import api  # noqa: E402
import cassette  # noqa: E402
import flows  # noqa: E402
import live  # noqa: E402

KEY = "sk-test-0123456789abcdef"


def answer(response_id, output, status="completed", **more):
    return {"id": response_id, "object": "response", "created_at": 1766400000, "status": status,
            "model": "gpt-6.3-astra", "output": output,
            "usage": {"input_tokens": 1000, "output_tokens": 100}, **more}


class Server:
    """Gives the answers in order and keeps what it was asked."""

    def __init__(self, answers):
        asked = self.asked = []
        answers = iter(answers)

        class Handler(BaseHTTPRequestHandler):
            def reply(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                asked.append((self.command, self.path, dict(self.headers), body))
                status, value = next(answers)
                self.send_response(status)
                if status == 302:
                    self.send_header("Location", "/elsewhere")
                self.end_headers()
                self.wfile.write(json.dumps(value).encode())

            do_GET = do_POST = do_DELETE = reply

            def log_message(self, *_):
                pass

        self.http = HTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.http.server_port}/v1"

    def __enter__(self):
        threading.Thread(target=self.http.serve_forever, daemon=True).start()
        return self

    def __exit__(self, *_):
        self.http.shutdown()
        self.http.server_close()


def live_api(server, requests=10, usd=1.0, seconds=60):
    return api.LiveApi("gpt-6.3-astra", KEY, server.url, api.Budget(requests, usd), seconds, ["/tmp/work"])


class Scrubbing(unittest.TestCase):
    def test_ids_keep_their_links_and_secrets_go(self):
        scrubber = cassette.Scrubber(["/tmp/work"])
        first = scrubber.value({
            "id": "resp_68f0aabbccddeeff0011", "created_at": 1766400000, "user": "someone",
            "metadata": {"team": "x"}, "output": [
                {"type": "reasoning", "id": "rs_1234567890abcdef99", "encrypted_content": "gAAAA"},
                {"type": "function_call", "call_id": "call_AbCdEf123456", "arguments": "{\"path\": \"/tmp/work/a\"}"}]})
        then = scrubber.value({"input": [{"type": "function_call_output", "call_id": "call_AbCdEf123456",
                                          "output": "data:image/png;base64,iVBORw0KGgo="}],
                               "file_id": "file-AbCdEf1234567890"})
        self.assertEqual(first["output"][1]["call_id"], then["input"][0]["call_id"])
        self.assertEqual(first["output"][1]["arguments"], "{\"path\": \"WORK/a\"}")
        self.assertEqual(first["output"][0]["encrypted_content"], cassette.REMOVED)
        self.assertEqual((first["created_at"], first["user"], first["metadata"]), (0, cassette.REMOVED, {}))
        self.assertTrue(then["input"][0]["output"].startswith("[media image/png, "))
        self.assertEqual(then["file_id"], "file_0001")
        self.assertEqual(list(cassette.secrets([first, then])), [])

    def test_the_same_answers_give_the_same_recording(self):
        def scrub(mark):
            return cassette.Scrubber().value({"id": f"resp_{mark * 20}", "previous": f"see resp_{mark * 20}"})
        self.assertEqual(scrub("a"), scrub("b"))

    def test_a_recording_with_a_secret_is_not_written(self):
        for value in (KEY, "Bearer abcdefghijk", "org-AbCdEf1234", "file-AbCdEf1234567", "a@example.com",
                      "/Us" + "ers/someone/x", "resp_68f0aabbccddeeff0011", "data:audio/wav;base64,AAAA"):
            with tempfile.TemporaryDirectory() as folder, self.subTest(value):
                target = Path(folder) / "x.json"
                with self.assertRaises(cassette.SecretError):
                    cassette.save(target, {"text": [value]})
                self.assertFalse(target.exists())
        self.assertTrue(list(cassette.secrets({"encrypted_content": "gAAAA"})))

    def test_no_committed_recording_holds_a_secret(self):
        found = list((ROOT / "tests/fixtures/live").glob("*/*.json"))
        self.assertGreaterEqual(len(found), 8)
        for path in found:
            self.assertEqual(list(cassette.secrets(json.loads(path.read_text(encoding="utf-8")))), [], path)


class Shapes(unittest.TestCase):
    def test_changes_are_named_and_can_be_accepted(self):
        before = answer("r", [{"type": "message", "content": [{"type": "output_text", "text": "x"}]}])
        contract = cassette.learn_shapes({}, [before])
        self.assertEqual(cassette.compare_shapes(contract, [before]), [])
        after = answer("r", [{"type": "message", "content": [{"type": "output_text", "text": 3, "tone": "x"}]},
                             {"type": "surprise"}])
        del after["usage"]["output_tokens"]
        lines = cassette.compare_shapes(contract, [after])
        self.assertEqual(lines, [
            "item message: content[output_text].text is now number, was string",
            "item message: new field content[output_text].tone (string)",
            "item surprise: a new object",
            "response: field usage.output_tokens is gone"])
        wider = cassette.learn_shapes(contract, [after])
        self.assertEqual(cassette.compare_shapes(wider, [before, after]), [])


class Live(unittest.TestCase):
    def test_cost_has_a_higher_tier_for_the_whole_request(self):
        usage = {"input_tokens": 200_000, "output_tokens": 1000, "input_tokens_details": {"cached_tokens": 100_000}}
        self.assertAlmostEqual(api.cost("gpt-6.3-astra", usage), 0.8 + 0.04 + 0.04)
        self.assertAlmostEqual(api.cost("gpt-6.3-astra", {"input_tokens": 300_000, "output_tokens": 1000}), 4.86)
        self.assertIsNone(api.cost("another", usage))

    def test_a_request_is_recorded_without_its_key(self):
        with Server([(200, answer("resp_68f0aabbccddeeff0011", []))]) as server:
            client = live_api(server)
            client.create({"input": "hello"})
        method, path, headers, body = server.asked[0]
        self.assertEqual((method, path, headers["Authorization"]), ("POST", "/v1/responses", f"Bearer {KEY}"))
        self.assertIs(json.loads(body)["store"], False)
        self.assertNotIn(KEY, json.dumps(client.exchanges))
        self.assertEqual(client.exchanges[0]["response"]["body"]["id"], "resp_0001")
        self.assertAlmostEqual(client.usage["usd"], 0.012)

    def test_limits_stop_before_the_next_request(self):
        with Server([(200, answer("resp_1", []))] * 3) as server:
            client = live_api(server, requests=1)
            client.create({"input": "a"})
            with self.assertRaisesRegex(api.BudgetError, "max-requests"):
                client.create({"input": "b"})
            client = live_api(server, usd=0.01)
            client.create({"input": "a"})
            with self.assertRaisesRegex(api.BudgetError, "max-usd"):
                client.create({"input": "b"})
            with self.assertRaisesRegex(api.BudgetError, "max-seconds"):
                live_api(server, seconds=0).create({"input": "a"})
        self.assertEqual(len(server.asked), 2)

    def test_a_background_request_past_its_limit_is_cancelled(self):
        waiting = answer("resp_68f0aabbccddeeff0011", [], status="in_progress")
        with Server([(200, waiting), (200, waiting), (200, dict(waiting, status="cancelled"))]) as server:
            client = live_api(server)
            pauses = iter([None, None])

            def pause():
                next(pauses)
                if len(server.asked) == 2:
                    client.until = 0
            client.pause = pause
            with self.assertRaises(api.BudgetError):
                client.create({"input": "a", "background": True})
        self.assertEqual(server.asked[-1][:2], ("POST", "/v1/responses/resp_68f0aabbccddeeff0011/cancel"))
        self.assertNotIn("68f0aabb", json.dumps(client.exchanges))

    def test_the_key_goes_to_https_or_this_computer_only(self):
        with self.assertRaisesRegex(ValueError, "https"):
            api.send(KEY, "http://example.com/v1", "GET", "/x", None, None, 1)
        with Server([(302, {})]) as server:
            status, _ = api.send(KEY, server.url, "GET", "/x", None, None, 5)
        self.assertEqual((status, len(server.asked)), (302, 1))

    def test_a_refused_strict_schema_is_noted_and_asked_again(self):
        refused = (400, {"error": {"code": "invalid_json_schema", "message": "no"}})
        done = (200, answer("resp_1", [{"type": "message", "content": [{"type": "output_text", "text": "{}"}]}]))
        with Server([refused, done]) as server, tempfile.TemporaryDirectory() as work:
            context = flows.Context(live_api(server), "docsvg", work)
            self.assertEqual(context.ask("x", {"type": "object"}, {"input": []}), {})
        self.assertIn("invalid_json_schema", context.strict["x"])
        self.assertIs(json.loads(server.asked[1][3])["text"]["format"]["strict"], False)

    def test_run_needs_a_key_and_a_yes(self):
        with mock.patch.dict(os.environ, clear=False) as environment:
            environment.pop("OPENAI_API_KEY", None)
            with self.assertRaisesRegex(SystemExit, "OPENAI_API_KEY"):
                live.main(["run", "--yes"])
            environment["OPENAI_API_KEY"] = KEY
            with self.assertRaisesRegex(SystemExit, "--yes"):
                live.main(["run"])

    def test_status_does_not_call_a_documented_flow_run(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()) as said:
            self.assertEqual(live.main(["--folder", folder, "status"]), 0)
        self.assertEqual(said.getvalue().count("not run on the real API"), len(flows.FLOWS))


class Strict(unittest.TestCase):
    def test_the_documented_rules(self):
        good = flows.fields(a={"type": ["string", "null"]})
        self.assertEqual(flows.strict_problems(good), [])
        self.assertEqual(flows.strict_problems({"type": "object", "properties": {"a": {"allOf": []}}}),
                         ["$: additionalProperties is not false", "$: not required: a", "$.a: allOf"])


if __name__ == "__main__":
    unittest.main()
