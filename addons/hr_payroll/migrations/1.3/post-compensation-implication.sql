-- SPDX-License-Identifier: MIT OR Apache-2.0
-- The shipped payroll officer group is noupdate. Add its new implication while
-- retaining every other direct or inherited role the operator has configured.
INSERT INTO public.res_groups_implied_rel (gid, hid)
VALUES ((SELECT res_id FROM public.ir_model_data
          WHERE module = 'hr_payroll' AND name = 'group_payroll_user' AND model = 'res.groups'),
        (SELECT res_id FROM public.ir_model_data
          WHERE module = 'hr' AND name = 'group_hr_compensation' AND model = 'res.groups'))
ON CONFLICT DO NOTHING;
