// SPDX-License-Identifier: MIT OR Apache-2.0
//! Database fixture shared by the tests of this addon.
#![allow(clippy::unwrap_used, reason = "tests")]

use erp_sdk::prelude::*;
use erp_testkit::Harness;

pub async fn harness() -> Harness {
    harness_builder().build().await.unwrap()
}

pub fn harness_builder() -> erp_testkit::HarnessBuilder {
    Harness::builder([
        &erp_addon_base::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_uom::ADDON,
        &erp_addon_product::ADDON,
        &erp_addon_barcodes::ADDON,
        &erp_addon_barcodes_gs1_nomenclature::ADDON,
        &erp_addon_stock::ADDON,
        &erp_addon_reporting::ADDON,
        &erp_addon_analytic::ADDON,
        &erp_addon_account::ADDON,
        &erp_addon_stock_account::ADDON,
    ])
    .require_sql_objects([
        &erp_addon_account::reconcile::history_guard::MANIFEST,
        &erp_addon_stock::schema_guards::MANIFEST,
        &erp_addon_stock_account::history_guards::MANIFEST,
    ])
    .schema_sync_options(erp_testkit::SchemaSyncOptions::inline().lifecycle(true))
}

/// Raw fixtures write the required tax inclusion, rounding and accounting flags of `account` themselves: ORM column defaults
/// do not apply to raw SQL (`db_default`, is a closed list of fail-closed flags).
/// Raw fixtures deliberately avoid unrelated product create hooks.
pub async fn seed(tx: &mut Transaction) {
    let currency = erp_testkit::fixtures::seed_currency_in(tx).await.unwrap();
    tx.execute("INSERT INTO res_company (tz, id,name,currency_id,parent_path,account_price_include,tax_calculation_rounding_method,anglo_saxon_accounting,expects_chart_of_accounts,fpos_revision) VALUES ('UTC', 101,'C1',$1,'101/','tax_excluded','round_globally',false,true,0),('UTC', 102,'C2',$1,'102/','tax_excluded','round_globally',false,true,0)", &[&currency]).await.unwrap();
    tx.batch("INSERT INTO uom_uom(id,name,relative_factor) VALUES (101,'{\"en_US\":\"Unit\"}',1);
        INSERT INTO product_category(id,name) VALUES (101,'{\"en_US\":\"Category\"}');
        INSERT INTO product_template(id,name,uom_id,type,tracking) VALUES (101,'{\"en_US\":\"P1\"}',101,'consu','none'),(102,'{\"en_US\":\"P2\"}',101,'consu','none');
        INSERT INTO product_product(id,product_tmpl_id) VALUES (101,101),(102,102);
        INSERT INTO stock_location(id,name,usage) VALUES (101,'Internal','internal'),(102,'Customer','customer');
        INSERT INTO stock_lot(id,name,product_id) VALUES (101,'L1',101),(102,'L2',102);
        INSERT INTO stock_move(id,date,state,procure_method,quantity,open_line_version,company_id,product_id,uom_id,location_id,location_dest_id,product_uom_qty,product_qty,quantity_product_uom,uom_factor,product_uom_factor,product_unit_digits,is_scrap,picked)
          VALUES(101,'2026-01-01','draft','make_to_stock',1,0,101,101,101,101,102,1,1,1,1,1,2,false,false);
        INSERT INTO stock_move_line(id,membership,active,correction_seq,child_mode,picked,move_id,company_id,product_id,uom_id,location_id,location_dest_id,quantity,quantity_product_uom,uom_factor,product_uom_factor,product_unit_digits)
          VALUES(101,'open',true,0,false,false,101,101,101,101,101,102,1,1,1,1,2);").await.unwrap();
}
