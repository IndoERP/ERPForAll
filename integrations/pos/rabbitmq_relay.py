#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Forward one ERPForAll register's committed events to RabbitMQ from a Linux/macOS middleware host."""

import argparse
import fcntl
import http.client
import json
import os
import ssl
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlsplit
from uuid import UUID

EXCHANGE = "erpforall.pos.v1"
PAGE_SIZE = 100
MAX_BODY = 256 * 1024
RESOURCE_MODELS = {
    "shift.opened": "pos.session",
    "shift.closed": "pos.session",
    "cash.moved": "pos.cash.event",
    "receipt.review_required": "pos.order",
    "receipt.paid": "pos.order",
    "receipt.refunded": "pos.order",
}


class ContractError(ValueError):
    """Safe, operator-facing configuration or wire error."""


def endpoint(url, secure, local):
    parts = urlsplit(url)
    if not parts.hostname or not (
        parts.scheme == secure
        or (parts.scheme == local and parts.hostname in {"localhost", "127.0.0.1", "::1"})
    ):
        raise ContractError(f"use {secure} or a loopback address")
    return parts


def fetch_page(origin, database, token, company, register, cursor):
    parts = endpoint(origin, "https", "http")
    if (
        parts.username
        or parts.password
        or parts.query
        or parts.fragment
        or parts.path not in {"", "/"}
    ):
        raise ContractError("ERP URL must contain only the origin")
    conn_type = (
        http.client.HTTPSConnection if parts.scheme == "https" else http.client.HTTPConnection
    )
    connection = conn_type(parts.hostname, parts.port, timeout=15)
    try:
        connection.request(
            "POST",
            "/json/2/pos.config/events_v1",
            json.dumps(
                {
                    "ids": [register],
                    "after": cursor,
                    "limit": PAGE_SIZE,
                    "context": {"allowed_company_ids": [company]},
                }
            ),
            {
                "Authorization": f"Bearer {token}",
                "Content-Type": "application/json",
                "X-ERP-Database": database,
            },
        )
        response = connection.getresponse()
        if response.status != 200:
            raise ContractError(f"ERP event feed returned HTTP {response.status}")
        data = response.read(MAX_BODY + 1)
        if len(data) > MAX_BODY:
            raise ContractError("ERP event page exceeds the byte limit")
        return json.loads(data)
    finally:
        connection.close()


def validated_events(page, company, register, after):
    if not isinstance(page, dict) or type(page.get("version")) is not int or page["version"] != 1:
        raise ContractError("unsupported ERP event schema")
    events = page.get("events")
    if (
        not isinstance(events, list)
        or len(events) > PAGE_SIZE
        or type(page.get("has_more")) is not bool
    ):
        raise ContractError("invalid ERP event page")
    cursor = after
    facts = []
    for event in events:
        if not isinstance(event, dict):
            raise ContractError("invalid ERP event")
        sequence = event.get("sequence")
        kind = event.get("type")
        resource = event.get("resource")
        if (
            not isinstance(kind, str)
            or kind not in RESOURCE_MODELS
            or not isinstance(resource, dict)
            or resource.get("model") != RESOURCE_MODELS[kind]
            or type(resource.get("id")) is not int
            or resource["id"] < 1
            or type(event.get("session_id")) is not int
            or event["session_id"] < 1
            or type(event.get("occurred_at_ms")) is not int
        ):
            raise ContractError("unsupported POS event type or resource")
        if (
            type(sequence) is not int
            or sequence <= cursor
            or type(event.get("company_id")) is not int
            or event["company_id"] != company
            or type(event.get("config_id")) is not int
            or event["config_id"] != register
            or event.get("event_id") != f"pos/{register}/{sequence}"
        ):
            raise ContractError("unexpected register, event identity or order")
        # Project the v1 fields explicitly before external delivery.
        fact = {
            key: event[key]
            for key in (
                "event_id",
                "type",
                "sequence",
                "company_id",
                "config_id",
                "session_id",
                "occurred_at_ms",
            )
        }
        fact["resource"] = {"model": resource["model"], "id": resource["id"]}
        facts.append(fact)
        cursor = sequence
    if (
        type(page.get("next_cursor")) is not int
        or page["next_cursor"] != cursor
        or (page["has_more"] and not events)
    ):
        raise ContractError("invalid ERP continuation")
    return facts


def read_cursor(path, subscription):
    try:
        saved = json.loads(path.read_bytes())
    except FileNotFoundError:
        return 0
    if (
        not isinstance(saved, dict)
        or saved.get("subscription") != subscription
        or type(saved.get("cursor")) is not int
        or saved["cursor"] < 0
    ):
        raise ContractError("cursor belongs to a different subscription or is invalid")
    return saved["cursor"]


def save_cursor(path, subscription, cursor):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        name = Path(tmp.name)
        try:
            tmp.write(json.dumps({"subscription": subscription, "cursor": cursor}).encode())
            tmp.flush()
            os.fsync(tmp.fileno())
            os.replace(name, path)
            directory = os.open(path.parent, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            name.unlink(missing_ok=True)


def deliver(page, subscription, cursor, publish, checkpoint):
    source, company, register = (subscription[key] for key in ("source", "company", "register"))
    for event in validated_events(page, company, register, cursor):
        message_id = f"{source}/{event['event_id']}"
        route = f"{source}.{company}.{register}.{event['type']}"
        body = json.dumps(
            {"version": 1, "source": source, "event": event}, separators=(",", ":")
        ).encode()
        publish(route, message_id, body)
        # A crash between the broker confirm and this fsync can repeat the same message_id.
        checkpoint(event["sequence"])
        cursor = event["sequence"]
    return cursor


def run(args):
    import pika

    token, broker = os.environ.get("POS_ERP_API_KEY"), os.environ.get("POS_AMQP_URL")
    if not token or not broker:
        raise ContractError("set POS_ERP_API_KEY and POS_AMQP_URL in the service environment")
    target = endpoint(broker, "amqps", "amqp")
    params = pika.URLParameters(broker)
    if target.scheme == "amqps":
        params.ssl_options = pika.SSLOptions(ssl.create_default_context(), target.hostname)
    params.blocked_connection_timeout = 15
    params.socket_timeout = 10
    subscription = {
        "source": str(args.source),
        "origin": args.erp_url.rstrip("/"),
        "database": args.database,
        "company": args.company,
        "register": args.register,
        "destination": [params.host, params.port, params.virtual_host, EXCHANGE],
    }
    if args.company < 1 or args.register < 1:
        raise ContractError("company and register must be positive IDs")
    with Path(str(args.cursor_file) + ".lock").open("a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        cursor = read_cursor(args.cursor_file, subscription)
        connection = pika.BlockingConnection(params)
        try:
            channel = connection.channel()
            channel.confirm_delivery()

            def publish(route, message_id, body):
                channel.basic_publish(
                    exchange=EXCHANGE,
                    routing_key=route,
                    body=body,
                    mandatory=True,
                    properties=pika.BasicProperties(
                        content_type="application/json", delivery_mode=2, message_id=message_id
                    ),
                )

            while True:
                page = fetch_page(
                    subscription["origin"],
                    args.database,
                    token,
                    args.company,
                    args.register,
                    cursor,
                )
                cursor = deliver(
                    page,
                    subscription,
                    cursor,
                    publish,
                    lambda n: save_cursor(args.cursor_file, subscription, n),
                )
                if args.once:
                    break
                if not page["has_more"]:
                    connection.sleep(2)
        finally:
            if connection.is_open:
                connection.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--erp-url", required=True)
    parser.add_argument("--database", required=True)
    parser.add_argument(
        "--source", required=True, type=UUID, help="stable UUID for this ERP database incarnation"
    )
    parser.add_argument("--company", required=True, type=int)
    parser.add_argument("--register", required=True, type=int)
    parser.add_argument("--cursor-file", required=True, type=Path)
    parser.add_argument("--once", action="store_true", help="forward at most one page and exit")
    args = parser.parse_args()
    try:
        from pika.exceptions import AMQPError
    except ImportError:
        sys.exit("Install the middleware dependencies from integrations/pos/requirements.txt.")
    try:
        run(args)
    except ContractError as exc:
        sys.exit(f"POS event relay stopped: {exc}")
    except (AMQPError, http.client.HTTPException, OSError, ValueError) as exc:
        # AMQP library exception strings can contain connection parameters or broker data.
        sys.exit(
            f"POS event relay stopped ({type(exc).__name__}). Check configuration, ERP permissions, broker bindings and cursor storage."
        )


if __name__ == "__main__":
    main()
