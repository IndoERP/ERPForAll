# SPDX-License-Identifier: MIT OR Apache-2.0
"""Exercise IMAP over TLS, JSON-2 over loopback and OAuth refresh without external accounts."""
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socketserver
import ssl
import tempfile
import threading
import unittest
from unittest.mock import patch

from cryptography import x509
from cryptography.fernet import Fernet
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID
import mailbox_worker as worker
import oauth_mailbox as oauth


def certs(folder):
    key = ec.generate_private_key(ec.SECP256R1())
    subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    now = datetime.now(timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(subject).issuer_name(subject)
            .serial_number(x509.random_serial_number()).public_key(key.public_key())
            .not_valid_before(now - timedelta(minutes=1)).not_valid_after(now + timedelta(days=1))
            .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost")]), False)
            .sign(key, hashes.SHA256()))
    cert_file = folder / "cert.pem"
    cert_file.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    key_file = folder / "key.pem"
    key_file.write_bytes(key.private_bytes(serialization.Encoding.PEM,
                                           serialization.PrivateFormat.PKCS8,
                                           serialization.NoEncryption()))
    return cert_file, key_file


RAW = (b"From: Customer <user@example.org>\r\nSubject: Support request\r\n"
       b"Message-ID: <preview@example.org>\r\n\r\nMy order is late.\r\n")


class IMAP(socketserver.StreamRequestHandler):
    def handle(self):
        self.wfile.write(b"* OK Local mailbox\r\n")
        while line := self.rfile.readline(4096):
            tag, command, *rest = line.strip().split()
            if command == b"CAPABILITY":
                self.wfile.write(b"* CAPABILITY IMAP4rev1\r\n")
            elif command == b"LOGIN":
                pass
            elif command == b"EXAMINE":
                self.wfile.write(b"* 1 EXISTS\r\n* OK [UIDVALIDITY 4] ready\r\n* OK [UIDNEXT 3] next\r\n")
            elif command == b"UID" and rest[0] == b"SEARCH":
                self.wfile.write(b"* SEARCH 2\r\n")
            elif command == b"UID" and rest[0] == b"FETCH":
                if b"RFC822.SIZE" in line:
                    self.wfile.write(b"* 1 FETCH (UID 2 RFC822.SIZE %d)\r\n" % len(RAW))
                else:
                    self.wfile.write(b"* 1 FETCH (UID 2 BODY[]<0> {%d}\r\n" % len(RAW) + RAW + b")\r\n")
            elif command == b"LOGOUT":
                self.wfile.write(b"* BYE\r\n" + tag + b" OK logout\r\n")
                return
            else:
                self.wfile.write(tag + b" BAD unexpected\r\n")
                continue
            self.wfile.write(tag + b" OK complete\r\n")


class Connector(unittest.TestCase):
    def test_tls_mailbox_and_durable_acknowledgement(self):
        accepted = []
        fail_once = [True]

        class API(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if "payload" in data:
                    accepted.append(json.loads(data["payload"]))
                    if fail_once:
                        fail_once.pop()
                        self.send_error(503)
                        return
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"null")

        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            cert, key = certs(folder)
            ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx.minimum_version = ssl.TLSVersion.TLSv1_2
            ctx.load_cert_chain(cert, key)
            with socketserver.ThreadingTCPServer(("localhost", 0), IMAP) as imap, \
                 ThreadingHTTPServer(("localhost", 0), API) as api:
                imap.socket = ctx.wrap_socket(imap.socket, server_side=True)
                for server in (imap, api):
                    threading.Thread(target=server.serve_forever, daemon=True).start()
                try:
                    cred = folder / "credential"
                    oauth.save_private(cred, b"fixture")
                    cursor = folder / "cursor"
                    config = dict(provider="password", host="localhost", port=imap.server_address[1],
                                  user="support@example.org", password_file=cred, ca_file=cert,
                                  mailbox_id=1, company_id=1, database="fixture", api_key_file=cred,
                                  origin=f"http://localhost:{api.server_port}", cursor_file=cursor,
                                  import_existing=True)
                    with worker.session(config) as box:
                        self.assertIn(box.sock.version(), ("TLSv1.2", "TLSv1.3"))
                        with self.assertRaises(worker.MailError):
                            worker.snapshot(config, box)
                        self.assertFalse(cursor.exists())
                    # A new connection can retry the same ERP receipt after a lost acknowledgement.
                    for _ in range(2):
                        with worker.session(config) as box:
                            worker.snapshot(config, box)
                    self.assertEqual([m["delivery_key"] for m in accepted], ["4/2", "4/2"])
                    self.assertEqual(accepted[1]["sender"], "user@example.org")
                    self.assertEqual(json.loads(cursor.read_bytes())["uid"], 2)
                finally:
                    imap.shutdown()
                    api.shutdown()

    def test_refresh_rotation_is_encrypted_for_both_providers(self):
        for provider in ("microsoft", "google"):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                key = folder / "key"
                oauth.save_private(key, Fernet.generate_key())
                c = dict(provider=provider, tenant="organizations", client_id="test",
                         encryption_key_file=key, token_file=folder / "token")
                oauth.persist_token(c, "old-refresh")
                with patch.object(oauth, "exchange", return_value={
                        "access_token":"access", "refresh_token":"rotated-refresh"}) as exchange:
                    self.assertEqual(oauth.bearer(c), "access")
                    exchange.assert_called_once_with(c, {"grant_type":"refresh_token","refresh_token":"old-refresh"})
                self.assertNotIn(b"rotated-refresh", c["token_file"].read_bytes())
                self.assertEqual(Fernet(oauth.secret(key)).decrypt(oauth.secret(c["token_file"])), b"rotated-refresh")
                os.chmod(key, 0o644)
                with self.assertRaises(oauth.MailError):
                    oauth.bearer(c)

    def test_revoked_oauth_grant_reports_reconnect(self):
        from io import BytesIO
        from urllib.error import HTTPError
        failure = HTTPError("https://example.org/token", 400, "bad grant", {}, BytesIO(b'{"error":"invalid_grant"}'))
        with patch.object(oauth, "urlopen", side_effect=failure), self.assertRaisesRegex(oauth.MailError, "Reconnect"):
            oauth.exchange(dict(provider="google", client_id="fixture"), {"grant_type":"refresh_token"})

    def test_authorization_checks_state_and_exchanges_matching_pkce_verifier(self):
        import base64
        import hashlib
        import socket
        from urllib.error import HTTPError
        from urllib.parse import parse_qs, urlencode, urlsplit
        from urllib.request import urlopen

        for provider in ("google", "microsoft"):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                with socket.socket() as reserve:
                    reserve.bind(("127.0.0.1", 0))
                    port = reserve.getsockname()[1]
                c = dict(provider=provider, tenant="organizations", client_id="fixture",
                         callback_port=port, token_file=folder / "token.enc", encryption_key_file=folder / "key")
                oauth.save_private(c["encryption_key_file"], Fernet.generate_key())
                observed = {}

                def consent(url):
                    query = parse_qs(urlsplit(url).query)
                    observed.update(query)

                    def callback():
                        redirect = query["redirect_uri"][0]
                        try:
                            urlopen(redirect + "?" + urlencode(dict(state="wrong", code="rejected")), timeout=3)
                        except HTTPError as err:
                            observed["invalid"] = err.code
                            err.close()
                        with urlopen(redirect + "?" + urlencode(dict(state=query["state"][0], code="approved")),
                                     timeout=3) as resp:
                            resp.read()

                    threading.Thread(target=callback, daemon=True).start()
                    return True

                def exchange(_, fields):
                    self.assertEqual(observed["invalid"], 400)
                    self.assertEqual(fields["code"], "approved")
                    digest = hashlib.sha256(fields["code_verifier"].encode()).digest()
                    self.assertEqual(observed["code_challenge"], [base64.urlsafe_b64encode(digest).decode().rstrip("=")])
                    self.assertEqual(observed["redirect_uri"], [fields["redirect_uri"]])
                    return dict(access_token="access", refresh_token="refresh")

                with patch("webbrowser.open", consent), patch.object(oauth, "exchange", exchange), patch("builtins.print"):
                    oauth.connect(c)
                self.assertEqual(Fernet(oauth.secret(c["encryption_key_file"])).decrypt(oauth.secret(c["token_file"])), b"refresh")
