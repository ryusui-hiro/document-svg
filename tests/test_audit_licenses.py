"""The licence audit fetches a few upstream files; a busy server is not a finding."""
import importlib.util
import io
from pathlib import Path
import urllib.error

import pytest

SPEC = importlib.util.spec_from_file_location(
    'audit_licenses', Path(__file__).resolve().parents[1] / 'scripts/audit-licenses.py')
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)


def answers(monkeypatch, *replies):
    replies, asked = list(replies), []

    def urlopen(url, timeout):
        asked.append(url)
        reply = replies.pop(0)
        if isinstance(reply, int):
            raise urllib.error.HTTPError(url, reply, 'refused', {}, None)
        return io.BytesIO(reply)

    audit.fetch.cache_clear()
    monkeypatch.setattr(audit.urllib.request, 'urlopen', urlopen)
    monkeypatch.setattr(audit.time, 'sleep', lambda seconds: None)
    return asked


def test_tries_again_when_the_server_is_busy_and_asks_once_per_file(monkeypatch):
    asked = answers(monkeypatch, 503, 429, b'licence text')
    assert audit.fetch('https://example.test/LICENSE', 7) == b'licence'
    assert audit.fetch('https://example.test/LICENSE', 7) == b'licence'
    assert len(asked) == 3


@pytest.mark.parametrize('replies, requests', [((404,), 1), ((503,) * 4, 4)])
def test_gives_up_on_a_missing_file_and_a_server_that_stays_down(monkeypatch, replies, requests):
    asked = answers(monkeypatch, *replies)
    with pytest.raises(urllib.error.HTTPError):
        audit.fetch('https://example.test/LICENSE', 7)
    assert len(asked) == requests
