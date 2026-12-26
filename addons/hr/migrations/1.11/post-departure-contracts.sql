-- Before 1.11 "Set Contract End Date" changed only the employee, so payroll kept paying the open
-- contract of people who had left. End these contracts now, as the dialog does.
UPDATE hr_employee_version v
   SET closed_by_departure = e.departure_date,
       end_before_departure = v.date_end,
       date_end = CASE WHEN v.date_start > e.departure_date THEN v.date_end ELSE e.departure_date END,
       state = CASE WHEN v.date_start > e.departure_date THEN 'cancelled' ELSE v.state END
  FROM hr_employee e
 WHERE e.id = v.employee_id
   AND e.active IS NOT TRUE
   AND e.contract_date_end = e.departure_date
   AND v.state IN ('running', 'expired')
   AND (v.date_end IS NULL OR v.date_end > e.departure_date);
