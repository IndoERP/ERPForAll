-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Earlier PO edits appended a new allocation and retired open entries, leaving
-- a fully billed predecessor marked "closed". Preserve it as history so a credit
-- cannot reinstate both the predecessor and the current order commitment.
WITH initialize_reservations AS (
    UPDATE public.account_budget_line SET reserved_amount = 0 WHERE reserved_amount IS NULL
)
UPDATE public.account_budget_commitment AS old
SET state = 'superseded'
WHERE old.state = 'closed'
  AND EXISTS (
    SELECT 1 FROM public.account_budget_commitment AS newer
    WHERE newer.company_id = old.company_id
      AND newer.source_model = old.source_model
      AND newer.source_id = old.source_id
      AND newer.budget_line_id = old.budget_line_id
      AND newer.id > old.id
  );
