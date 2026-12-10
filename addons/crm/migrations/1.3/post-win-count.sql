-- SPDX-License-Identifier: MIT OR Apache-2.0
UPDATE public.crm_lead
   SET won_count = CASE WHEN state = 'won' THEN 1 ELSE 0 END
 WHERE won_count IS DISTINCT FROM CASE WHEN state = 'won' THEN 1 ELSE 0 END;
