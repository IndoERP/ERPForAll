SELECT jsonb_build_object('id', t.id, 'reference', t.reference, 'name', t.name, 'state', t.state,
                          'can_reply', t.partner_id = $2::bigint)
FROM helpdesk_ticket t
JOIN res_partner viewer ON viewer.id = $2::bigint
WHERE t.company_id = $1::bigint
  AND ($3::bigint = 0 OR t.id < $3)
  AND ($4::bigint = 0 OR t.id = $4)
  AND (t.partner_id = viewer.id OR EXISTS (
      SELECT FROM helpdesk_portal_grant g
      WHERE g.company_id = t.company_id AND g.contact_id = viewer.id
        AND g.organization_id = viewer.commercial_partner_id
        AND g.organization_id = t.organization_id
  ))
ORDER BY t.id DESC LIMIT 51
