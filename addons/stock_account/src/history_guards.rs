// SPDX-License-Identifier: MIT OR Apache-2.0
//! The database rule of the default costing method, and the list of what versions up to 1.10
//! installed for the valuation engine that 1.11 removed.
use erp_sdk::sql_objects::{
    SqlConditionDecl, SqlConditionKind, SqlDep, SqlEvent, SqlFunctionDecl, SqlLanguage, SqlLevel,
    SqlObjectDecl, SqlObjectManifest, SqlResult, SqlTiming, SqlTriggerDecl,
};

/// Inventory of required linked declarations, verified when composing this bridge.
///
/// The retired keys and models are the valuation engine no addon wrote to: its history, receipt,
/// control, layer and cost book guards, the costing method transition rule that read only its
/// source table, and its eleven models. An upgrade drops them with the rows they hold.
pub static MANIFEST: SqlObjectManifest = SqlObjectManifest::new(
    "stock_account",
    &[
        "cost_method_default_scope",
        "fn_cost_default",
        "cost_default_insert",
        "cost_default_update",
    ],
)
.retired(&[
    "row_immutable",
    "receipt_final",
    "control_keys",
    "layer_original",
    "book_policy",
    "fn_history",
    "fn_receipt",
    "fn_control",
    "fn_layer",
    "fn_book_policy",
    "source_update",
    "source_delete",
    "source_truncate",
    "alloc_update",
    "alloc_delete",
    "alloc_truncate",
    "journal_update",
    "journal_delete",
    "journal_truncate",
    "remainder_update",
    "remainder_delete",
    "remainder_truncate",
    "consumption_update",
    "consumption_delete",
    "consumption_truncate",
    "receipt_update",
    "receipt_delete",
    "receipt_truncate",
    "control_update",
    "control_delete",
    "control_truncate",
    "layer_update",
    "book_update",
    "cost_method_transition",
    "fn_cost_category",
    "fn_cost_product",
    "fn_cost_variant",
    "fn_cost_category_delete",
    "cost_variant_update",
    "cost_category_delete",
    "cost_category_update",
    "cost_product_update",
    // without the transition rule a deleted default has nothing left to check
    "cost_default_delete",
])
.retired_models(&[
    ("stock.valuation.source", "stk_value_source"),
    ("stock.valuation.source.alloc", "stk_value_source_alloc"),
    ("stock.valuation.receipt", "stk_value_receipt"),
    ("stock.valuation.journal", "stk_value_journal"),
    ("stock.valuation.remainder", "stk_value_remainder"),
    ("stock.valuation.state", "stk_cost_state"),
    ("stock.valuation.control", "stk_cost_control"),
    ("stock.valuation.checkpoint", "stk_cost_checkpoint"),
    ("stock.valuation.layer", "stk_cost_layer"),
    ("stock.valuation.layer.consumption", "stk_layer_consumption"),
    ("stock.cost.book", "stock_cost_book"),
]);

macro_rules! object {
    ($name:ident, $decl:expr) => {
        #[erp_sdk::sql_objects::linkme::distributed_slice(erp_sdk::sql_objects::SQL_OBJECT_DECLS)]
        #[linkme(crate = erp_sdk::sql_objects::linkme)]
        static $name: SqlObjectDecl = $decl;
    };
}

object!(
    DEFAULT_SCOPE,
    SqlObjectDecl::condition(
        "stock_account",
        "cost_method_default_scope",
        SqlConditionDecl::new(
            "ERP68",
            "stock_valuation_cost_method_default_scope",
            "Set a supported default costing method on the company record.",
        )
        .kind(SqlConditionKind::Validation)
    )
);

// A default costing method is one of the three methods, set per company for everyone.
object!(
    COMPANY_POLICY,
    SqlObjectDecl::function(
        "stock_account",
        "fn_cost_default",
        SqlFunctionDecl::new(
            "stk_val_fn_cost_default",
            SqlLanguage::PlPgSql,
            SqlResult::Trigger,
            r#"
BEGIN
    IF EXISTS (
        SELECT FROM new_rows d JOIN public.ir_model_fields f ON f.id=d.field_id
        WHERE f.model='product.category' AND f.name='property_cost_method'
            AND (d.company_id IS NULL OR d.user_id IS NOT NULL OR d.condition IS NOT NULL
                OR (d.json_value::jsonb #>> '{}') IS NULL
                OR (d.json_value::jsonb #>> '{}') NOT IN ('standard','average','fifo'))
    ) THEN
        RAISE EXCEPTION 'cost method default scope' USING ERRCODE='ERP68', CONSTRAINT='stock_valuation_cost_method_default_scope';
    END IF;
    RETURN NULL;
END
"#
        )
        .deps(&[
            SqlDep::Object {
                addon: "stock_account",
                key: "cost_method_default_scope"
            },
            SqlDep::Model("ir.default"),
            SqlDep::Model("ir.model.fields"),
        ])
    )
);

macro_rules! default_trigger {
    ($symbol:ident, $event:ident, $name:literal $(, $relation:ident = $rows:literal)+) => {
        object!(
            $symbol,
            SqlObjectDecl::trigger(
                "stock_account",
                $name,
                SqlTriggerDecl::new(
                    concat!("stk_val_", $name),
                    "ir.default",
                    ("stock_account", "fn_cost_default"),
                    SqlTiming::After,
                    &[SqlEvent::$event],
                    SqlLevel::Statement,
                )
                $(.$relation($rows))+
            )
        );
    };
}
default_trigger!(
    DEFAULT_INSERT,
    Insert,
    "cost_default_insert",
    new_table = "new_rows"
);
// `old_rows` is no longer read; the trigger keeps the shape it was installed with.
default_trigger!(
    DEFAULT_UPDATE,
    Update,
    "cost_default_update",
    old_table = "old_rows",
    new_table = "new_rows"
);
