"""Run equivalent payroll through a local JSON-2 server backed by a disposable PostgreSQL database."""
import json
import os
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

import fixture

origin = os.environ["PAYROLL_BENCH_URL"].rstrip("/")
db = os.environ["PAYROLL_BENCH_DB"]
if not (db.startswith("payrollbench_") or db in {"payrollqa","payrollfinal"}) or urllib.parse.urlparse(origin).hostname not in {"localhost", "127.0.0.1", "::1"}:
    raise ValueError("Choose a local server and a disposable payrollbench_*, payrollqa or payrollfinal database")
company = int(os.environ.get("PAYROLL_BENCH_COMPANY", "1"))
headers = {"Content-Type": "application/json", "X-ERP-Database": db}
if key_file := os.environ.get("PAYROLL_BENCH_KEY_FILE"):
    headers["Authorization"] = "Bearer " + Path(key_file).read_text().strip()
elif cookie_file := os.environ.get("PAYROLL_BENCH_COOKIE_FILE"):
    headers["Cookie"] = Path(cookie_file).read_text().strip()
else:
    raise ValueError("Supply a local test API key or session cookie file")


def rpc(model, method, args):
    data = json.dumps({**args, "context": {"allowed_company_ids": [company]}}).encode()
    req = urllib.request.Request(f"{origin}/erp/json/2/{model}/{method}", data,
                                 headers if method == "search_count" else {**headers, "Idempotency-Key": str(uuid.uuid4())})
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req, timeout=1800) as response:
                return json.load(response)
        except urllib.error.HTTPError as exc:
            if exc.code == 429 and attempt < 3:
                time.sleep(max(1, int(exc.headers.get("Retry-After", 1))))
                continue
            raw = exc.read().decode(errors="replace")
            raise RuntimeError(f"{model}.{method} failed with HTTP {exc.code}: {raw[:900]}") from None


def create(model, rows):
    ids = []
    for start in range(0, len(rows), 100):
        result = rpc(model, "create", {"vals_list": rows[start:start+100]})
        ids.extend(result)
    return ids


def read_all(model, domain, fields):
    """Every record of the domain, in pages, with relations as bare ids."""
    rows = []
    while True:
        page = rpc(model, "search_read", {"domain": domain, "fields": fields, "order": "id",
                                          "offset": len(rows), "limit": 5000, "load": False})
        rows.extend(page)
        if len(page) < 5000:
            return rows


def query(statement):
    result = subprocess.run(["psql", "--no-psqlrc", "--tuples-only", "--no-align", "-F", "\t",
                             "-v", "ON_ERROR_STOP=1", "-d", db, "-c", statement],
                            check=True, capture_output=True, text=True)
    return [line.split("\t") for line in result.stdout.splitlines()]


def statements():
    result = query("""SELECT coalesce(sum(calls),0)::bigint FROM pg_stat_statements
               WHERE dbid=(SELECT oid FROM pg_database WHERE datname=current_database())
                 AND query NOT LIKE '%pg_stat_statements%'""")
    return int(result[0][0])


if rpc("hr.payroll.structure", "search_count", {"domain": [["name", "=", fixture.PREFIX]]}):
    raise ValueError("This benchmark tag already exists in this database")
structure, = create("hr.payroll.structure", [{"name": fixture.PREFIX, "company_id": company}])
rule_rows = []
for seq, (code, kind, arg) in enumerate(fixture.rules(), 1):
    row = {"name": code, "code": code, "sequence": seq, "company_id": company, "structure_id": structure,
           "kind": "luau" if kind in {"percent", "net"} else kind, "affects_net": kind != "net"}
    if kind == "fixed":
        row["amount"] = arg
    elif kind == "percent":
        row["formula"] = f"return money.mul(wage, '0.{arg:02}')"
    elif kind == "net":
        row["formula"] = "return net_so_far"
    rule_rows.append(row)
create("hr.salary.rule", rule_rows)
employees = create("hr.employee", [{"name": f"{fixture.PREFIX}{i:05}", "company_id": company}
                                   for i in range(fixture.COUNT)])
indices = {employee: i for i, employee in enumerate(employees)}
create("hr.employee.version", [{"name": f"{fixture.PREFIX}{i:05}", "employee_id": employee,
                                "date_start": fixture.START, "wage": fixture.salary(i),
                                "state": "running", "payroll_structure_id": structure}
                               for i, employee in enumerate(employees)])
samples = []
print(f"Benchmark prepared for {fixture.COUNT} employees", flush=True)
for i in range(fixture.REPEATS):
    run, = create("hr.payslip.run", [{"name": f"{fixture.PREFIX}{i+1}", "company_id": company,
            "date_from": fixture.START, "date_to": fixture.END, "structure_id": structure}])
    run = int(run)
    count = statements()
    with fixture.timed_sample(db, application_pid=os.environ.get("PAYROLL_BENCH_APP_PID")) as timing:
        rpc("hr.payslip.run", "action_compute", {"ids": [run]})
    seconds = timing["seconds"]
    queries = statements() - count
    # The amounts are encrypted in the database: read them as the application does, after the
    # statement count of the sample.
    slips = read_all("hr.payslip", [["run_id", "=", run]], ["employee_id", "net_amount"])
    employee = {slip["id"]: indices[slip["employee_id"]] for slip in slips}
    lines = read_all("hr.payslip.line", [["slip_id.run_id", "=", run]], ["slip_id", "code", "amount"])
    digest = fixture.verify(((employee[line["slip_id"]], line["code"], line["amount"]) for line in lines),
                            {indices[slip["employee_id"]]: slip["net_amount"] for slip in slips})
    samples.append({**timing, "sql_statements": queries, "digest": digest})
    print(f"Sample {i+1}: {seconds:.3f}s, {queries} statements, {digest[:12]}", flush=True)
fixture.report("ERPForAll hr_payroll", samples)
