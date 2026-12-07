// SPDX-License-Identifier: MIT OR Apache-2.0
//! Feature switches for schema-only stock tests, without importing the data crate.
use erp_sdk::prelude::*;

pub async fn enable(tx: &mut Transaction, feature: &str) {
    let mut groups = Vec::new();
    for (module, key) in [("base", "group_user"), ("stock", feature)] {
        let gid: i64 = tx.query(
            "INSERT INTO res_groups(name) VALUES(jsonb_build_object('en_US',$1::text)) RETURNING id::bigint",
            &[&key],
        ).await.unwrap()[0].get(0);
        tx.execute(
            "INSERT INTO ir_model_data(module,name,model,res_id) VALUES($1,$2,'res.groups',$3)",
            &[&module, &key, &gid],
        )
        .await
        .unwrap();
        groups.push(gid);
    }
    tx.execute(
        "INSERT INTO res_groups_implied_rel(gid,hid) VALUES($1,$2)",
        &[&groups[0], &groups[1]],
    )
    .await
    .unwrap();
}
