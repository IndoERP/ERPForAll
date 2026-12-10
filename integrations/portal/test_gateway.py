"""Exercise the example's public route contract against an isolated Nginx upstream."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent / "nginx"
HOST = "erpforall.example.id"


@unittest.skipUnless(shutil.which("nginx") and shutil.which("curl"), "requires nginx and curl")
class PortalGateway(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        directory = Path(tmp.name)
        cls.socket = directory / "portal.sock"
        config = directory / "nginx.conf"
        config.write_text(
            f"""pid {directory}/nginx.pid;
error_log {directory}/nginx.log;
events {{}}
http {{
    access_log off;
    include "{ROOT}/routes.conf";
    server {{
        listen unix:{cls.socket};
        server_name {HOST};
        include "{ROOT}/api.conf";
        location /erp/ {{ return 200 "$request_method $uri"; }}
    }}
}}
"""
        )
        cmd = ["nginx", "-p", str(directory), "-c", str(config)]
        subprocess.run(cmd, check=True, capture_output=True)
        cls.addClassCleanup(subprocess.run, [*cmd, "-s", "quit"], check=True, capture_output=True)

    def call(self, path, *headers, origin=None):
        arguments = [
            "curl", "--silent", "--show-error", "--noproxy", "*",
            "--unix-socket", str(self.socket), "--max-time", "5",
            "-H", "Content-Type: application/json", "-H", f"Origin: {origin or 'https://' + HOST}",
            "--data-binary", "{}", "--write-out", "\\n%{http_code}",
        ]
        for header in headers:
            arguments.extend(["-H", header])
        reply = subprocess.check_output([*arguments, f"http://{HOST}/portal/api/v1/tickets/{path}"], text=True)
        body, code = reply.rsplit("\n", 1)
        return int(code), body

    def test_read_and_write_preserve_post_and_select_explicit_methods(self):
        self.assertEqual(self.call("list"), (200, "POST /erp/json/2/helpdesk.ticket/portal_index"))
        for operation, method in [("history", "public_history"), ("file", "portal_file")]:
            with self.subTest(operation=operation):
                self.assertEqual(self.call(operation), (200, f"POST /erp/json/2/helpdesk.ticket/{method}"))
                self.assertEqual(self.call(operation, origin="https://other.example.invalid")[0], 403)
        key = "Idempotency-Key: 6fb792d7-dffc-4605-a9fc-d99e66619574"
        self.assertEqual(self.call("reply", key), (200, "POST /erp/json/2/helpdesk.ticket/portal_reply"))

    def test_rejects_unlisted_actions_and_invalid_request_context(self):
        self.assertEqual(self.call("unlisted")[0], 404)
        self.assertEqual(self.call("reply")[0], 400)
        self.assertEqual(self.call("list", origin="https://other.example.invalid")[0], 403)
        self.assertEqual(self.call("list", "X-ERP-Database: other")[0], 400)
        self.assertEqual(self.call("list", "Authorization: Bearer fixture")[0], 403)
