# SPDX-License-Identifier: MIT OR Apache-2.0
"""Optional wire smoke with a disposable RabbitMQ instance and an HTTP fixture (no ERP database)."""

import json
import os
import tempfile
import threading
import unittest
from argparse import Namespace
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch
from uuid import uuid4

import rabbitmq_relay as relay
from test_rabbitmq_relay import page


@unittest.skipUnless(os.environ.get("POS_TEST_AMQP_URL"), "requires a disposable RabbitMQ vhost")
class BrokerDelivery(unittest.TestCase):
    def test_http_feed_through_confirmed_amqp_to_a_desktop_consumer(self):
        import pika

        cursors = []

        class Feed(BaseHTTPRequestHandler):
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if (
                    self.path != "/json/2/pos.config/events_v1"
                    or self.headers["Authorization"] != "Bearer fixture"
                    or self.headers["X-ERP-Database"] != "test"
                    or body["ids"] != [3]
                    or body["context"] != {"allowed_company_ids": [2]}
                ):
                    self.send_error(400)
                    return
                after = body["after"]
                cursors.append(after)
                data = json.dumps(page(after + 1)).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        url = os.environ["POS_TEST_AMQP_URL"]
        connection = pika.BlockingConnection(pika.URLParameters(url))
        self.addCleanup(connection.close)
        ch = connection.channel()
        ch.exchange_declare(exchange=relay.EXCHANGE, exchange_type="topic", durable=True)
        queue = ch.queue_declare(queue="", exclusive=True).method.queue
        source = uuid4()
        route = f"{source}.2.3.#"
        ch.queue_bind(queue=queue, exchange=relay.EXCHANGE, routing_key=route)
        server = ThreadingHTTPServer(("127.0.0.1", 0), Feed)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        with (
            tempfile.TemporaryDirectory() as temp,
            patch.dict(os.environ, {"POS_ERP_API_KEY": "fixture", "POS_AMQP_URL": url}),
        ):
            cursor = Path(temp) / "cursor"
            args = Namespace(
                erp_url=f"http://127.0.0.1:{server.server_port}",
                database="test",
                source=source,
                register=3,
                company=2,
                cursor_file=cursor,
                once=True,
            )
            relay.run(args)
            method, props, body = ch.basic_get(queue, auto_ack=False)
            self.assertEqual(method.routing_key, f"{source}.2.3.receipt.paid")
            self.assertEqual(props.message_id, f"{source}/pos/3/1")
            self.assertEqual(props.delivery_mode, 2)
            self.assertEqual(json.loads(body)["event"]["resource"], {"model": "pos.order", "id": 8})
            ch.basic_ack(method.delivery_tag)
            ch.queue_unbind(queue=queue, exchange=relay.EXCHANGE, routing_key=route)
            with self.assertRaises(pika.exceptions.UnroutableError):
                relay.run(args)
            self.assertEqual(json.loads(cursor.read_text())["cursor"], 1)
            ch.queue_bind(queue=queue, exchange=relay.EXCHANGE, routing_key=route)
            relay.run(args)
            self.assertEqual(cursors, [0, 1, 1])
            self.assertEqual(json.loads(cursor.read_text())["cursor"], 2)
            _, props, _ = ch.basic_get(queue, auto_ack=True)
            self.assertEqual(props.message_id, f"{source}/pos/3/2")
