-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Open tickets whose reporter wrote after the last public answer. The first message of a new
-- ticket is its request, not a reply. The id gives the order: the time can be equal, or cut to seconds.
UPDATE helpdesk_ticket t SET customer_replied = true
 WHERE t.state <> 'resolved' AND t.first_response_at IS NOT NULL
   AND (SELECT u.kind FROM helpdesk_update u
         WHERE u.ticket_id = t.id AND u.kind IN ('customer', 'agent', 'promise')
         ORDER BY u.id DESC LIMIT 1) = 'customer';

-- A ticket that waits for its customer with a paused clock owes no update, unless an agent
-- promised one during the pause.
UPDATE helpdesk_ticket t SET next_update_at = NULL
 WHERE t.state = 'waiting' AND t.paused_at IS NOT NULL
   AND NOT (t.next_update_at > timezone('UTC', now())
            AND EXISTS (SELECT FROM helpdesk_update u
                         WHERE u.ticket_id = t.id AND u.kind = 'promise' AND u.occurred_at >= t.paused_at));

-- The sender of an imported email was kept only on its receipt, which agents cannot read.
UPDATE helpdesk_ticket t SET email_from = i.sender
  FROM helpdesk_incoming i
 WHERE i.ticket_id = t.id AND i.disposition = 'new' AND t.email_from IS NULL;
