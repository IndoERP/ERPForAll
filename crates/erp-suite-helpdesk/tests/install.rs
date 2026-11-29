// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, reason = "disposable installation fixtures")]
mod common;
#[test]
fn standalone_application_installs_with_demo() {
    common::run(|| async {
        let (_db, orm) = common::installed(&["helpdesk"], true).await;
        let mut tx = orm.begin(erp_orm::SUPERUSER_ID).await.unwrap();
        let rows = tx
            .query("SELECT count(*)::bigint FROM helpdesk_ticket", &[])
            .await
            .unwrap();
        assert!(rows[0].get::<_, i64>(0) > 0);
    });
}
