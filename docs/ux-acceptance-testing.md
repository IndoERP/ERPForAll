# UX acceptance: task-first pilot

Functional and browser regression tests remain mandatory. This pack evaluates whether a human
or browser-capable AI agent can actually find and complete a task without knowing implementation
details. It is intentionally a task manifest and evidence evaluator, not an autonomous AI runner.

## Run protocol

Use a disposable, reviewed ERP deployment at the exact Git SHA. Never run these exercises against
production or real customer data. Prepare the scenario fixture independently. Give the agent only
the task, its fixture identities, and an ordinary authenticated browser session. Do not disclose
selectors, button locations, source code, oracle logic, hints, or the guidebook in the first pass.
Let it use visible UI, keyboard and ordinary navigation; do not allow direct RPC, console mutation,
database access or changing roles/settings beyond the task. Ask it to record each deliberate UI
interaction (click, text entry commit, menu navigation or equivalent keyboard action), any external
hint, outcome, and concise redacted observation. Do not expose passwords, tokens or real record values.

An independent checker, not the task agent, validates the described database or authorized
metadata outcome. Collect its evidence and attach the exact tested revision. Keep screenshots
and detailed evidence locally on a reviewed test host; the evaluator only accepts evidence
summaries/references and does not validate or upload screenshots. Each task starts from a clean
fixture at desktop 1440px and mobile 390px; use a consistent browser, theme, locale and reset state.
The interaction targets are proposed thresholds, not measured baselines; calibrate them with
human tests before making them release gates. Preserve unsuccessful traces instead of rerunning
until green.

The initial scenarios are provisional, especially stock transfer: the original report did not
identify the exact hidden control. Confirm the reported path with the contributor before treating
this pilot as a reproduced bug. The Server Action and Developer Mode scenarios depend on their
corresponding feature PRs; an unavailable feature is not a pass.

## Evidence format

```json
{
  "schema": 1,
  "revision": "0000000000000000000000000000000000000000",
  "runs": [
    {
      "task": "stock-receipt-discovery",
      "width": 1440,
      "outcome": "completed",
      "interactions": 18,
      "hints": 0,
      "observation": "Illustrative example only; replace with actual observation.",
      "oracle": {
        "verified": false,
        "evidence": "No independent result yet."
      }
    }
  ]
}
```

Run from the repository root:

```sh
node --test web/scripts/ux-acceptance.test.mjs
node web/scripts/ux-acceptance.mjs /path/to/observations.json
```

Exit 0: every required task/viewport accepted. Exit 1: missing runs, failed/unverified
functional oracle or UX improvement required. Exit 2: malformed evidence. The evaluator trusts
the explicitly supplied independent oracle; it is not proof that an AI or a database actually ran.
The test suite covers that classification logic, not live browser behavior.

## Next slice

Connect a reviewed browser-agent adapter with fixed action budget, fixture reset, deterministic
oracle checks, redaction and artifact retention. Add accessibility checks, cross-theme keyboard
navigation and repeat trials. Keep agent-generated judgments supplemental; hard ERP correctness
and security invariants are tested by independent deterministic checks.
