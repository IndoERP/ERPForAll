-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Preserve the old HR assignments, including inactive users. Inherited HR administration
-- is not an explicit compensation assignment.
INSERT INTO public.res_groups_users_rel (gid, uid)
SELECT DISTINCT
       (SELECT res_id FROM public.ir_model_data
         WHERE module = 'hr' AND name = 'group_hr_compensation' AND model = 'res.groups'),
       r.uid
  FROM public.res_groups_users_rel r
  JOIN public.ir_model_data d ON d.res_id = r.gid AND d.model = 'res.groups'
 WHERE d.module = 'hr' AND d.name IN ('group_hr_user', 'group_hr_manager')
ON CONFLICT DO NOTHING;
