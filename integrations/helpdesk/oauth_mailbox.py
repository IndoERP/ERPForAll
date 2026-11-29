# SPDX-License-Identifier: MIT OR Apache-2.0
"""Delegated OAuth connections for IMAP. All secrets stay on the connector host."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat
import tempfile
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import Request, urlopen
import webbrowser

from cryptography.fernet import Fernet


class MailError(ValueError):
    """An operator-facing error safe to log."""


def secret(path):
    path = Path(path)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as f:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o077:
            raise MailError("Credential files must be private to the connector account.")
        data = f.read(65537)
        if len(data) > 65536:
            raise MailError("Credential file too large.")
        return data.strip()


def save_private(path, data):
    path = Path(path)
    fd, temp = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.replace(temp, path)
    finally:
        Path(temp).unlink(missing_ok=True)


def provider(c):
    if c["provider"] == "google":
        return ("https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token", "https://mail.google.com/", "imap.gmail.com")
    if c["provider"] == "microsoft":
        tenant = c["tenant"]
        if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9.-]{0,252}", tenant):
            raise MailError("Invalid Microsoft tenant.")
        authority = f"https://login.microsoftonline.com/{tenant}/oauth2/v2.0/"
        return (authority + "authorize", authority + "token",
                "offline_access https://outlook.office.com/IMAP.AccessAsUser.All",
                "outlook.office365.com")
    raise MailError("Unknown OAuth provider.")


def exchange(config, fields):
    fields = dict(fields, client_id=config["client_id"])
    if config.get("client_secret_file"):
        fields["client_secret"] = secret(config["client_secret_file"]).decode()
    try:
        req = Request(provider(config)[1], data=urlencode(fields).encode("ascii"))
        with urlopen(req, timeout=25) as response:
            result = json.loads(response.read(65536))
    except HTTPError as exc:
        with exc:
            if exc.code == 400:
                detail = json.loads(exc.read(8192))
                if detail.get("error") == "invalid_grant":
                    raise MailError("Reconnect the mailbox.") from None
        raise MailError("OAuth token exchange failed.") from None
    if not isinstance(result.get("access_token"), str) or not result["access_token"]:
        raise MailError("OAuth did not issue an access token.")
    return result


def persist_token(c, token):
    key = secret(c["encryption_key_file"])
    save_private(c["token_file"], Fernet(key).encrypt(token.encode()))


def bearer(c):
    cached = c.get("_imap_access")
    if cached and time.monotonic() < cached[1]:
        return cached[0]
    cipher = Fernet(secret(c["encryption_key_file"]))
    refresh = cipher.decrypt(secret(c["token_file"])).decode()
    result = exchange(c, {"grant_type": "refresh_token", "refresh_token": refresh})
    if result.get("refresh_token") and result["refresh_token"] != refresh:
        persist_token(c, result["refresh_token"])
    lifetime = result.get("expires_in")
    if type(lifetime) is int and lifetime > 90:
        c["_imap_access"] = (result["access_token"], time.monotonic() + lifetime - 60)
    return result["access_token"]


def connect(c):
    state = secrets.token_urlsafe(32)
    verifier = secrets.token_urlsafe(64)
    digest = hashlib.sha256(verifier.encode("ascii")).digest()
    challenge = base64.urlsafe_b64encode(digest).decode().rstrip("=")
    result = {}

    class Callback(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass  # URLs can contain the authorization code.

        def do_GET(self):
            query = urlsplit(self.path)
            values = parse_qs(query.query, max_num_fields=20)
            valid = (query.path == "/mailbox/callback" and values.get("state") == [state]
                     and len(values.get("code", [])) == 1)
            if valid:
                result["code"] = values["code"][0]
            self.send_response(200 if valid else 400)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(b"Return to the connector." if valid else b"Invalid authorization response.")

    with HTTPServer(("127.0.0.1", int(c.get("callback_port", 8765))), Callback) as server:
        redirect = f"http://127.0.0.1:{server.server_port}/mailbox/callback"
        endpoint, _, scope, _ = provider(c)
        args = dict(client_id=c["client_id"], response_type="code", redirect_uri=redirect,
                    scope=scope, state=state, code_challenge=challenge, code_challenge_method="S256")
        if c["provider"] == "google":
            args.update(access_type="offline", prompt="consent")
        url = endpoint + "?" + urlencode(args)
        print("Open the following URL in a browser on this connector host:", url, flush=True)
        webbrowser.open(url)
        server.timeout = 1
        until = time.monotonic() + 240
        while not result and time.monotonic() < until:
            server.handle_request()
    if not result:
        raise MailError("Mailbox authorization timed out.")
    token = exchange(c, dict(grant_type="authorization_code", code=result["code"],
                             redirect_uri=redirect, code_verifier=verifier))
    if not token.get("refresh_token"):
        raise MailError("Offline access was not granted.")
    persist_token(c, token["refresh_token"])
