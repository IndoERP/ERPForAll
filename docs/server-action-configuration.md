# Server action configuration — acceptance plan

This is the first UI slice for contributor feedback. Server actions use Luau, not Python.

## Implemented in this change

- State-dependent configuration for Update Record (path, optional matching field, value type,
  boolean/relational operations), Create Record (target model, name value, optional link),
  Multi Actions (children/sequence), and Execute Code (Luau editor).
- Create/Remove Contextual Action use the existing Actions binding and the caller's ordinary
  ORM permissions; the buttons are for system administrators. They do not create or delete
  the action itself. A scheduled action cannot be published via the create button.
- Existing directly configured bindings remain stored. The button targets the action's own model.
  Base's patch version advances so a normal module upgrade can load the new view.

## Limits and follow-up

This slice exposes existing runtime capabilities, not complete parity. Update via Sequence and
Webhook are still unsupported; Duplicate Record is a separate runtime change. Field selectors
are not yet a validated relational-path builder; value editing uses existing field semantics,
not a type-aware wizard. Create Record currently initializes the record name only. Multi-action
children follow the existing parent ownership and cascade semantics. View-specific binding
filtering and a preflight that checks the actual field path/configuration are follow-up work.

Do not enable ambient network/filesystem capabilities or execute Python. Webhook should use a
bounded post-commit outbox and an explicit allowlist; Sequence must go through secured sequence
dispatch.

## Acceptance before merge

1. On a disposable PostgreSQL 18 database, install/upgrade Base and open Settings → Technical →
   Actions → Server Actions. Inspect each type and verify the appropriate fields, hidden fields
   and Luau editor. Save, reopen and execute Update/Create/Multi/Code on fixture records.
2. Create and remove a contextual binding; open the target list/form and run it as the actual
   caller. Verify binding cache invalidation, group restrictions, no duplicate binding, and
   refusal for scheduled or unauthorized configurations.
3. Run `cargo fmt --all --check`, layer checks, strict Clippy and
   `cargo test --locked -p erp-security --test server_actions` on a reviewed runner.
4. Run browser acceptance at desktop/mobile widths using actual installed metadata; check
   saved/unsaved forms and permission errors. Unsupported runtime types must fail explicitly.

Tests are authored; actual compilation, database and browser results are not yet available.
