# Developer mode: technical inspector, first slice

Activate or deactivate developer mode from the user menu, or open a route with
`?debug=1`. The switch uses the existing unsaved-change guard and reloads the page.
The developer menu no longer depends on addon providers to appear. On a loaded
model-backed view it shows technical model, actual view type/id, window action id,
saved record id, registry revision and the admitted fields' technical names/types.
A generated view has no stored id. Related actions do not pretend to have their
source action's id. Copy Technical Context copies this whitelist to the clipboard;
it makes no request, does not send data to AI and never includes record values,
action context, cookies or CSRF tokens. All existing access rules remain in force.

## Follow-up plan

- Resolve XML IDs and inherited view origins only through checked metadata RPCs.
- Add dedicated model, action and resolved-view panels with field search; add
  group/ACL and record-rule diagnostics only for authorized technical users.
- Inspect nested dialogs/subviews and effective field modifiers. The first slice
  reports the mounted main screen, not a popup or each individual field occurrence.
- Add field hover inspection and a redacted reproducibility bundle for QA. Do not
  export raw business records or scripts automatically.

## Acceptance gates

- Web typecheck and full web unit suite, including inspector and app regressions.
- Real browser on a reviewed deployment: activate/deactivate, inspect form/list,
  navigate between models, save a new record, open a generated/related view,
  verify clipboard and keyboard/mobile behavior, unsaved-change guard, and no
  stale context after access denial or company switch.
- Verify users with denied fields never receive those fields in diagnostics.
  Debug is presentation only, not privilege elevation.

Tests are authored, not executed. The full XML ID, security and view architecture
inspector is not yet implemented.
