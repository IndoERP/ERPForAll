# SPDX-License-Identifier: MIT OR Apache-2.0
"""Run through Odoo shell in a disposable benchmark database."""

import hashlib
import json
import os
from pathlib import Path

database = os.environ["ERP_ODOO_BENCH_DATABASE"]
if not database.startswith("odoo_docsign_bench_") or env.cr.dbname != database:  # noqa: F821
    raise RuntimeError("Use an isolated odoo_docsign_bench_* database.")

pdf = Path(os.environ["ERP_ODOO_BENCH_PDF"]).read_bytes()
if not pdf.startswith(b"%PDF-") or len(pdf) > 64 * 1024:
    raise ValueError("Supply a small, one-page PDF fixture.")

admin = env.ref("base.user_admin")  # noqa: F821
context = dict(tracking_disable=True, mail_create_nosubscribe=True, mail_notrack=True)
documents = env["documents.document"].with_user(admin).with_context(**context)  # noqa: F821
templates = env["sign.template"].with_user(admin).with_context(**context)  # noqa: F821

folder_name = "Benchmark Files"
template_name = "Benchmark signature"
prefix = "Benchmark document "
count = 10_000

if documents.search_count([("type", "=", "folder"), ("name", "=", folder_name)]):
    raise RuntimeError("The isolated database already has this fixture folder.")
if templates.search_count([("name", "=", template_name)]):
    raise RuntimeError("The isolated database already has this fixture template.")

folder = documents.create({"type": "folder", "name": folder_name, "owner_id": admin.id})
for start in range(1, count + 1, 250):
    documents.create([
        {
            "name": f"{prefix}{number:05}.pdf",
            "type": "binary",
            "folder_id": folder.id,
            "owner_id": admin.id,
            "raw": pdf,
            "mimetype": "application/pdf",
        }
        for number in range(start, min(start + 250, count + 1))
    ])

filename = f"{prefix}{count // 2:05}.pdf"
target = documents.search([("folder_id", "=", folder.id), ("name", "=", filename)])
if len(target) != 1 or documents.search_count([("folder_id", "=", folder.id)]) != count:
    raise RuntimeError("The benchmark folder did not contain exactly 10,000 files.")
template = templates.create({
    "name": template_name,
    "document_ids": [(0, 0, {"attachment_id": target.attachment_id.copy().id})],
})
env["sign.item"].with_user(admin).create({  # noqa: F821
    "document_id": template.document_ids.id,
    "type_id": env.ref("sign.sign_item_type_signature").id,  # noqa: F821
    "responsible_id": env.ref("sign.sign_item_role_default").id,  # noqa: F821
    "alignment": "left",
    "page": 1,
    "posX": 0.1,
    "posY": 0.6,
    "width": 0.23,
    "height": 0.06,
    "required": True,
})
env.cr.commit()  # noqa: F821
print(json.dumps({
    "database": database,
    "folder": folder.id,
    "file": target.id,
    "template": template.id,
    "documentCount": count,
    "pdfBytes": len(pdf),
    "pdfSha256": hashlib.sha256(pdf).hexdigest(),
}))
