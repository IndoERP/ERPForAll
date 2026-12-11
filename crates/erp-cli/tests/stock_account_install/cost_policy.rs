// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ordinary company and category configuration of the costing method.

use super::*;
use erp_sdk::{Records, Transaction, Value};

#[test]
fn company_cost_policy_is_scoped_and_its_default_is_guarded() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(verify_cost_policy());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn verify_cost_policy() {
    let db = TestDb::create().await.unwrap();
    let lifecycle = system(&db);
    let initialized =
        Box::pin(lifecycle.initialize(InitOptions::new().with_skip_auto_install(true)))
            .await
            .unwrap();
    let installed = Box::pin(lifecycle.button_immediate_install(
        &initialized.orm.env(SUPERUSER_ID, Context::new()),
        &[ModuleName::new("stock_account").unwrap()],
    ))
    .await
    .unwrap();
    assert!(installed.post_commit.is_clean());
    let orm = installed.orm;
    let mut setup = erp_testkit::begin_audited_fixture(&orm, SUPERUSER_ID)
        .await
        .unwrap();
    let ids = setup
        .query(
            "SELECT c.id,c.currency_id,
        (SELECT res_id FROM ir_model_data WHERE module='base' AND name='group_system'),
        (SELECT res_id FROM ir_model_data WHERE module='stock' AND name='group_stock_manager')
        FROM res_company c ORDER BY c.id LIMIT 1",
            &[],
        )
        .await
        .unwrap();
    let (company, currency, admin_group, reader_group): (i64, i64, i64, i64) =
        (ids[0].get(0), ids[0].get(1), ids[0].get(2), ids[0].get(3));
    let env = setup.env();
    let peer = create(
        &mut setup,
        &env.records("res.company").unwrap(),
        RawVals::new()
            .set_cell("name", Cell::Str("Cost policy peer company".into()))
            .set_cell("currency_id", Cell::Id(currency)),
    )
    .await;
    let users = env.records("res.users").unwrap();
    let administrator = create(
        &mut setup,
        &users,
        user_values("cost_policy_admin", company, admin_group, &[company, peer]),
    )
    .await;
    let reader = create(
        &mut setup,
        &users,
        user_values(
            "cost_policy_reader",
            company,
            reader_group,
            &[company, peer],
        ),
    )
    .await;
    let foreign_reader = create(
        &mut setup,
        &users,
        user_values("cost_policy_restricted", company, reader_group, &[company]),
    )
    .await;
    let categories = env
        .with_company(company)
        .unwrap()
        .records("product.category")
        .unwrap();
    let parent = create(
        &mut setup,
        &categories,
        RawVals::new().set_cell("name", Cell::Str("Cost policy parent".into())),
    )
    .await;
    let category = create(
        &mut setup,
        &categories,
        RawVals::new()
            .set_cell("name", Cell::Str("Cost policy leaf".into()))
            .set_cell("parent_id", Cell::Id(parent)),
    )
    .await;
    let templates = env
        .with_company(company)
        .unwrap()
        .records("product.template")
        .unwrap();
    let product = create(
        &mut setup,
        &templates,
        product_values("Shared costing test", category),
    )
    .await;
    let owned = create(
        &mut setup,
        &env.with_company(peer)
            .unwrap()
            .records("product.template")
            .unwrap(),
        product_values("Peer costing test", category).set_cell("company_id", Cell::Id(peer)),
    )
    .await;
    let variant: i64 = setup
        .query(
            "SELECT id FROM product_product WHERE product_tmpl_id=$1",
            &[&product],
        )
        .await
        .unwrap()[0]
        .get(0);
    setup.commit().await.unwrap();
    drop(setup);

    let policy = PolicySource::build(Arc::clone(orm.registry()), db.pool().clone())
        .await
        .unwrap();
    let runtime = Orm::builder(Arc::clone(orm.registry()), db.pool().clone())
        .require_core_tables(erp_security::auth::core_tables())
        .resolver(Resolver::for_registry(orm.registry()).unwrap())
        .policy(Arc::new(policy) as Arc<dyn erp_orm::PolicyProvider>)
        .impls(erp_modules::base_models::IMPLS.iter().copied())
        .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
        .build()
        .unwrap();
    let mut tx = runtime
        .begin_caller(UserId::new(administrator).unwrap())
        .await
        .unwrap();
    let env = tx.env().with_context([(
        "allowed_company_ids",
        Value::list([Value::Int(company), Value::Int(peer)]),
    )]);
    let main = env
        .records("res.company")
        .unwrap()
        .browse([company])
        .unwrap();
    let peer_company = env.records("res.company").unwrap().browse([peer]).unwrap();
    let parent = env
        .records("product.category")
        .unwrap()
        .browse([parent])
        .unwrap();
    let leaf = env
        .records("product.category")
        .unwrap()
        .browse([category])
        .unwrap();
    let value = |method: &str| Cell::Str(method.into());
    assert_eq!(
        main.cell(&mut tx, "cost_method").await.unwrap(),
        value("standard")
    );
    assert_eq!(
        peer_company.cell(&mut tx, "cost_method").await.unwrap(),
        value("standard")
    );
    assert_eq!(
        leaf.cell(&mut tx, "property_cost_method").await.unwrap(),
        value("standard")
    );
    parent
        .write(&mut tx, method_values("property_cost_method", "average"))
        .await
        .unwrap();
    peer_company
        .write(&mut tx, method_values("cost_method", "fifo"))
        .await
        .unwrap();
    assert_eq!(
        env.with_company(peer)
            .unwrap()
            .records("product.category")
            .unwrap()
            .browse([category])
            .unwrap()
            .cell(&mut tx, "property_cost_method")
            .await
            .unwrap(),
        value("fifo")
    );
    let current = env
        .records("product.template")
        .unwrap()
        .browse([product])
        .unwrap();
    let owner_scoped = env
        .records("product.template")
        .unwrap()
        .browse([owned])
        .unwrap();
    assert_eq!(
        current.cell(&mut tx, "cost_method").await.unwrap(),
        value("standard")
    );
    assert_eq!(
        owner_scoped.cell(&mut tx, "cost_method").await.unwrap(),
        value("fifo")
    );
    leaf.write(&mut tx, method_values("property_cost_method", "average"))
        .await
        .unwrap();
    assert_eq!(
        current.cell(&mut tx, "cost_method").await.unwrap(),
        value("average")
    );
    leaf.write(&mut tx, method_values("property_cost_method", "standard"))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    drop(tx);

    let user = UserId::new(reader).unwrap();
    let mut tx = runtime.begin_caller(user).await.unwrap();
    let env = tx.env().with_context([(
        "allowed_company_ids",
        Value::list([Value::Int(company), Value::Int(peer)]),
    )]);
    for (context, method) in [
        (env.clone(), "standard"),
        (env.with_company(peer).unwrap(), "fifo"),
    ] {
        let record = context
            .records("product.product")
            .unwrap()
            .browse([variant])
            .unwrap();
        assert_eq!(
            record.cell(&mut tx, "cost_method").await.unwrap(),
            value(method)
        );
    }
    let main = env
        .records("res.company")
        .unwrap()
        .browse([company])
        .unwrap();
    let leaf = env
        .records("product.category")
        .unwrap()
        .browse([category])
        .unwrap();
    for (records, field, description) in [
        (main, "cost_method", "'Company' (res.company)"),
        (
            leaf,
            "property_cost_method",
            "'Product Category' (product.category)",
        ),
    ] {
        let err = records
            .write(&mut tx, method_values(field, "average"))
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Access);
        assert!(err.message().contains(description), "{err}");
    }
    tx.rollback().await.unwrap();
    drop(tx);
    let mut tx = runtime
        .begin_caller(UserId::new(foreign_reader).unwrap())
        .await
        .unwrap();
    let forbidden = tx
        .env()
        .with_company(peer)
        .unwrap()
        .records("product.product")
        .unwrap()
        .browse([variant])
        .unwrap();
    let err = forbidden.cell(&mut tx, "cost_method").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Access);
    assert_eq!(
        err.message(),
        "One of the selected companies does not exist or is not one of yours."
    );
    tx.rollback().await.unwrap();
    drop(tx);

    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    default_scope_is_guarded(&mut tx, company).await;
    tx.rollback().await.unwrap();
}

/// The database keeps a default costing method to one of the three methods, set for a company
/// and for everyone in it (ERP68), whoever writes the default.
pub(super) async fn default_scope_is_guarded(tx: &mut Transaction, company: i64) {
    const INSERT: &str = "INSERT INTO ir_default (field_id, json_value, company_id, user_id) \
         SELECT f.id, $1, $2, $3 FROM ir_model_fields f \
         WHERE f.model = 'product.category' AND f.name = 'property_cost_method'";
    let user: i64 = tx
        .query("SELECT id FROM res_users ORDER BY id LIMIT 1", &[])
        .await
        .unwrap()[0]
        .get(0);
    for (value, company_id, user_id) in [
        ("\"lifo\"", Some(company), None),
        ("\"average\"", None, None),
        ("\"average\"", Some(company), Some(user)),
    ] {
        let err = tx
            .savepoint(async |tx| tx.execute(INSERT, &[&value, &company_id, &user_id]).await)
            .await
            .unwrap_err();
        assert_eq!(err.sqlstate(), Some("ERP68"), "{err:?}");
        assert_eq!(
            err.constraint(),
            Some("stock_valuation_cost_method_default_scope")
        );
        assert_eq!(
            err.message(),
            "Set a supported default costing method on the company record."
        );
    }
    // a default in scope is accepted; moving it out of scope is refused like a wrong insert
    tx.execute(
        "DELETE FROM ir_default d USING ir_model_fields f WHERE f.id = d.field_id AND f.model = \
         'product.category' AND f.name = 'property_cost_method' AND d.company_id = $1",
        &[&company],
    )
    .await
    .unwrap();
    let none: Option<i64> = None;
    assert_eq!(
        tx.execute(INSERT, &[&"\"fifo\"", &Some(company), &none])
            .await
            .unwrap(),
        1
    );
    let err = tx
        .savepoint(async |tx| {
            tx.execute(
                "UPDATE ir_default d SET user_id = $1 FROM ir_model_fields f WHERE f.id = \
                 d.field_id AND f.model = 'product.category' AND f.name = 'property_cost_method' \
                 AND d.company_id = $2",
                &[&user, &company],
            )
            .await
        })
        .await
        .unwrap_err();
    assert_eq!(err.sqlstate(), Some("ERP68"), "{err:?}");
}

async fn create(tx: &mut Transaction, records: &Records, values: RawVals) -> i64 {
    records.create(tx, vec![values]).await.unwrap().ids()[0]
}

fn user_values(login: &str, company: i64, group: i64, allowed: &[i64]) -> RawVals {
    RawVals::new()
        .set_cell("name", Cell::Str(login.into()))
        .set_cell("login", Cell::Str(login.into()))
        .set_cell("company_id", Cell::Id(company))
        .set_commands(
            "company_ids",
            [Command::set(
                allowed.iter().map(|&id| RecId::from_real(id).unwrap()),
            )],
        )
        .set_commands(
            "group_ids",
            [Command::set([RecId::from_real(group).unwrap()])],
        )
}

fn product_values(name: &str, category: i64) -> RawVals {
    RawVals::new()
        .set_cell("name", Cell::Str(name.into()))
        .set_cell("categ_id", Cell::Id(category))
        .set_cell("is_storable", Cell::Bool(true))
}

fn method_values(field: &'static str, method: &str) -> RawVals {
    RawVals::new().set_cell(field, Cell::Str(method.into()))
}
