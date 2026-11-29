# SPDX-License-Identifier: MIT OR Apache-2.0
import copy
import json
import tempfile
import unittest
from pathlib import Path

import rabbitmq_relay as relay

SUB = {
    "source": "d52e1883-a861-4c18-90c0-42950c42b31d",
    "company": 2,
    "register": 3,
    "origin": "https://erp.example.invalid",
    "database": "retail",
}


def fact(seq):
    return {
        "event_id": f"pos/3/{seq}",
        "sequence": seq,
        "type": "receipt.paid",
        "company_id": 2,
        "config_id": 3,
        "session_id": 7,
        "occurred_at_ms": 1234,
        "resource": {"model": "pos.order", "id": 8},
    }


def page(*seq, after=0):
    return {
        "version": 1,
        "events": [fact(n) for n in seq],
        "has_more": False,
        "next_cursor": seq[-1] if seq else after,
    }


class RelayTests(unittest.TestCase):
    def test_publishes_in_order_and_checkpoints_only_confirmed_messages(self):
        published, saved = [], []

        def publish(route, key, body):
            self.assertEqual(route, f"{SUB['source']}.2.3.receipt.paid")
            self.assertEqual(json.loads(body)["source"], SUB["source"])
            published.append(key)
            if len(published) == 2:
                raise ConnectionError("broker confirmation lost")

        with self.assertRaises(ConnectionError):
            relay.deliver(page(1, 4), SUB, 0, publish, saved.append)
        self.assertEqual(saved, [1])
        relay.deliver(page(4), SUB, 1, publish, saved.append)
        self.assertEqual(published[-2:], [f"{SUB['source']}/pos/3/4"] * 2)
        self.assertEqual(saved, [1, 4])

    def test_malformed_page_is_rejected_before_first_publish(self):
        for field, value in [
            ("company_id", 9),
            ("config_id", 9),
            ("event_id", "pos/2/3"),
            ("type", "#"),
            ("sequence", True),
        ]:
            bad = page(1, 2)
            bad["events"][1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                relay.deliver(bad, SUB, 0, self.fail, self.fail)
        for bad in [
            page(2, 1),
            {**page(1), "next_cursor": 0},
            {**page(), "has_more": True},
            {**page(1), "version": 2},
            {**page(), "events": None},
        ]:
            with self.assertRaises(ValueError):
                relay.deliver(bad, SUB, 0, self.fail, self.fail)
        self.assertEqual(relay.deliver(page(after=5), SUB, 5, self.fail, self.fail), 5)

    def test_only_the_public_v1_projection_leaves_the_relay(self):
        extended = page(1)
        extended["events"][0]["contact"] = "private"
        extended["events"][0]["resource"]["details"] = "private"
        published = []
        relay.deliver(
            extended,
            SUB,
            0,
            lambda route, key, body: published.append(json.loads(body)),
            lambda position: None,
        )
        self.assertEqual(published[0]["event"], fact(1))
        extended["events"][0]["resource"]["model"] = "pos.session"
        with self.assertRaises(ValueError):
            relay.deliver(extended, SUB, 0, self.fail, self.fail)

    def test_restart_and_database_identity(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "cursor")
            self.assertEqual(relay.read_cursor(path, SUB), 0)
            relay.save_cursor(path, SUB, 7)
            self.assertEqual(relay.read_cursor(path, SUB), 7)
            for key in SUB:
                other = copy.copy(SUB)
                other[key] = "other"
                with self.assertRaises(ValueError):
                    relay.read_cursor(path, other)
            path.write_text("{")
            with self.assertRaises(ValueError):
                relay.read_cursor(path, SUB)

    def test_remote_transports_require_tls(self):
        with self.assertRaises(ValueError):
            relay.endpoint("amqp://example.invalid", "amqps", "amqp")
        self.assertEqual(relay.endpoint("http://[::1]:9000", "https", "http").port, 9000)


if __name__ == "__main__":
    unittest.main()
