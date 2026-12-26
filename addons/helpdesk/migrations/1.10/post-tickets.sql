-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Open tickets whose reporter wrote after the last public answer. The first message of a new
-- ticket is its request, not a reply.
UPDATE helpdesk_ticket t SET customer_replied = true
 WHERE t.state <> 'resolved' AND t.first_response_at IS NOT NULL
   AND (SELECT u.kind FROM helpdesk_update u
         WHERE u.ticket_id = t.id AND u.kind IN ('customer', 'agent', 'promise')
         ORDER BY u.occurred_at DESC, u.id DESC LIMIT 1) = 'customer';
