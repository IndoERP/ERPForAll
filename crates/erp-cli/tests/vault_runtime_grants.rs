// SPDX-License-Identifier: MIT OR Apache-2.0
//! The published custody privileges work for the actual runtime login. A node admits the
//! registry only while that login still has the expected table and sequence access.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    reason = "integration fixture assertions and shared HTTP helpers"
)]

#[path = "support/native_http.rs"]
mod native_http;

use erp_testkit::tokio_postgres::{Client, NoTls};
use native_http::{NativeFixture, request};
use std::process::Command;

async fn check_tables(runtime: &Client) {
    let crud = ["SELECT", "INSERT", "UPDATE", "DELETE"];
    let create_and_remove = ["SELECT", "INSERT", "DELETE"];
    let tables: &[(&str, &[&str])] = &[
        ("public.ir_vault", &["SELECT", "INSERT", "UPDATE"]),
        ("public.erp_vault_member", &crud),
        ("public.erp_vault_invite", &crud),
        ("public.erp_vault_session", &crud),
        ("public.erp_vault_attempt", &crud),
        ("public.erp_vault_rotation", &create_and_remove),
        ("public.erp_vault_rotation_invite", &create_and_remove),
        ("public.erp_vault_job_ticket", &create_and_remove),
    ];
    for &(table, allowed) in tables {
        let rows = runtime.query(
            "SELECT op, has_table_privilege($1::text, op), \
                    has_table_privilege($1::text, op || ' WITH GRANT OPTION') \
             FROM unnest(ARRAY['SELECT','INSERT','UPDATE','DELETE','TRUNCATE','REFERENCES','TRIGGER','MAINTAIN']) AS priv(op)",
            &[&table],
        ).await.unwrap();
        for row in rows {
            let op: &str = row.get(0);
            assert_eq!(row.get::<_, bool>(1), allowed.contains(&op), "{table} {op}");
            assert!(!row.get::<_, bool>(2), "{table} {op} is not delegable");
        }
    }
}

async fn check_sequence(runtime: &Client) {
    let row = runtime
        .query_one(
            "SELECT has_sequence_privilege('public.erp_vault_change','SELECT'), \
                has_sequence_privilege('public.erp_vault_change','UPDATE'), \
                has_sequence_privilege('public.erp_vault_change','USAGE')",
            &[],
        )
        .await
        .unwrap();
    assert!(row.get::<_, bool>(0) && row.get::<_, bool>(1) && !row.get::<_, bool>(2));
    let next: i64 = runtime
        .query_one("SELECT nextval('public.erp_vault_change')", &[])
        .await
        .unwrap()
        .get(0);
    let restored: i64 = runtime
        .query_one(
            "SELECT setval('public.erp_vault_change', $1)",
            &[&(next + 1)],
        )
        .await
        .unwrap()
        .get(0);
    let observed: i64 = runtime
        .query_one("SELECT last_value FROM public.erp_vault_change", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!((restored, observed), (next + 1, next + 1));
}

/// A registry signal forces the live node through the same verifier used after publish-grants.
/// Safe navigation refreshes the generation before returning the page.
async fn refresh(fixture: &NativeFixture, sql: &str) -> u16 {
    fixture
        .client
        .batch_execute(&format!(
            "{sql}; INSERT INTO erp_signal_generation(key) VALUES ('registry')"
        ))
        .await
        .unwrap();
    request(
        fixture.port,
        "GET",
        "/erp",
        &[("cookie", &fixture.cookies)],
        "",
    )
    .status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publish_and_refresh_verify_vault_grants_as_the_runtime_login() {
    let fixture = NativeFixture::start().await;
    let path = fixture.dir.path().join("server.toml");
    let published = Command::new(env!("CARGO_BIN_EXE_erp"))
        .args(["db", "publish-grants", "--config"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        published.status.success(),
        "publish-grants: {}",
        String::from_utf8_lossy(&published.stderr)
    );

    let config = erp_server::config::ServerConfig::load(&path).unwrap();
    let (runtime, connection) = config.runtime_connection().connect(NoTls).await.unwrap();
    let connection = tokio::spawn(connection);
    let user: String = runtime
        .query_one("SELECT current_user::text", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(user, fixture.role);
    check_tables(&runtime).await;
    check_sequence(&runtime).await;
    drop(runtime);
    connection.await.unwrap().unwrap();

    // Only the owner changes ACLs in this test's database. The runtime login never switches roles.
    let role = erp_sql::quote(&fixture.role);
    let mut outcomes = Vec::new();
    for (change, restore) in [
        (
            format!("REVOKE UPDATE ON SEQUENCE public.erp_vault_change FROM {role}"),
            format!("GRANT UPDATE ON SEQUENCE public.erp_vault_change TO {role}"),
        ),
        (
            format!("GRANT USAGE ON SEQUENCE public.erp_vault_change TO {role}"),
            format!("REVOKE USAGE ON SEQUENCE public.erp_vault_change FROM {role}"),
        ),
        (
            format!("GRANT UPDATE(wrapped) ON public.erp_vault_rotation_invite TO {role}"),
            format!("REVOKE UPDATE(wrapped) ON public.erp_vault_rotation_invite FROM {role}"),
        ),
    ] {
        let blocked = refresh(&fixture, &change).await;
        let recovered = refresh(&fixture, &restore).await;
        outcomes.push((change, blocked, recovered));
    }
    fixture.cleanup().await;
    for (change, blocked, recovered) in outcomes {
        assert_eq!(blocked, 503, "node admitted the damaged ACL after {change}");
        assert_eq!(recovered, 200, "node did not recover after {change}");
    }
}
