// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who handles a ticket, and by when, after its reporter answers or reopens it.
use super::employees::{World, browse, employee, reply, world};
use super::*;

/// Give the desk exactly these agents.
async fn staff(w: &World, members: &[i64]) {
    let mut tx = erp_testkit::begin_audited_fixture(&w.orm, SUPERUSER_ID)
        .await
        .unwrap();
    let members = members
        .iter()
        .map(|id| RecId::from_real(*id).unwrap())
        .collect();
    browse(&tx, "helpdesk.team", w.desk)
        .write(
            &mut tx,
            RawVals::new().set_commands("member_ids", [Command::Set(members)]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// Move the ticket to the stage with this XML ID as its agent.
async fn stage(w: &World, ticket: i64, stage: &str) {
    let mut tx = start(&w.orm, w.agent.0).await;
    let stage = xid(&mut tx, "helpdesk", stage).await;
    browse(&tx, "helpdesk.ticket", ticket)
        .write(
            &mut tx,
            RawVals::new().set_cell("stage_id", Cell::Id(stage)),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// One public message of the reporter or, with "agent_reply", of the agent.
async fn say(w: &World, method: &str, ticket: i64) {
    let uid = if method == "agent_reply" {
        w.agent.0
    } else {
        w.writer
    };
    let mut tx = start(&w.orm, uid).await;
    reply(&mut tx, method, ticket, "It still fails.")
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn cell(w: &World, ticket: i64, field: &str) -> Cell {
    let mut tx = w.orm.begin(SUPERUSER_ID).await.unwrap();
    browse(&tx, "helpdesk.ticket", ticket)
        .cell(&mut tx, field)
        .await
        .unwrap()
}

#[test]
fn a_returning_ticket_leaves_an_agent_who_left_the_team() {
    common::run(|| async {
        let w = world().await;
        let mut tx = erp_testkit::begin_audited_fixture(&w.orm, SUPERUSER_ID)
            .await
            .unwrap();
        let company = xid(&mut tx, "base", "main_company").await;
        let agents = xid(&mut tx, "helpdesk", "group_helpdesk_agent").await;
        let (successor, _) = employee(&mut tx, "successor", &[company], agents).await;
        tx.commit().await.unwrap();
        drop(tx);
        staff(&w, &[w.agent.0]).await;
        let (closed, waiting) = (w.ticket().await, w.ticket().await);
        assert_eq!(cell(&w, closed, "user_id").await, Cell::Id(w.agent.0));

        // An owner who still belongs to the team keeps the ticket.
        stage(&w, closed, "stage_resolved").await;
        reopen(&w, closed).await;
        assert_eq!(cell(&w, closed, "user_id").await, Cell::Id(w.agent.0));

        stage(&w, closed, "stage_resolved").await;
        stage(&w, waiting, "stage_waiting").await;
        staff(&w, &[successor]).await;
        reopen(&w, closed).await;
        assert_eq!(cell(&w, closed, "user_id").await, Cell::Id(successor));

        // Without anybody to take it, it shows up in Unassigned.
        staff(&w, &[]).await;
        say(&w, "portal_reply", waiting).await;
        assert_eq!(cell(&w, waiting, "state").await, Cell::Str("open".into()));
        assert_eq!(cell(&w, waiting, "user_id").await, Cell::Null);
        let reason = cell(&w, waiting, "assignment_reason").await;
        assert!(
            matches!(&reason, Cell::Str(why) if why.starts_with("Triage required")),
            "{reason:?}"
        );
    });
}

async fn reopen(w: &World, ticket: i64) {
    let mut tx = start(&w.orm, w.writer).await;
    call(&mut tx, "portal_reopen", &[("ticket_id", ticket.into())])
        .await
        .unwrap();
    tx.commit().await.unwrap();
}
