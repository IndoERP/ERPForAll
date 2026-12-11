// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bank accounts on the installed addons: a sales order's invoice takes the company's bank account,
//! a purchase order's bill the vendor's, the customer invoice prints the account it is paid to, the
//! access rows of bank accounts hold for sales, accounting and settings users, and a bank account
//! of another company stays hidden.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration assertions"
)]

use std::path::Path;
use std::str::FromStr;

use erp_fields::{Cell, DateTime, Decimal, ErrorKind, RecId};
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_orm::{Command, Context, Env, Orm, RawVals, Records, SUPERUSER_ID, Transaction, UserId};
use erp_sdk::Value;
use erp_testkit::{TemplateDb, TestDb};

fn system_for_pool(pool: erp_testkit::deadpool_postgres::Pool) -> ModuleSystem {
    let mut index = AddonIndex::new(true);
    index.add_dev_path(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons")
            .canonicalize()
            .unwrap(),
    );
    let identities = index
        .discover_entries()
        .unwrap()
        .into_iter()
        .map(|(name, entry)| {
            let snapshot = erp_modules::artifact_identity::ArtifactSnapshot::capture(
                name.as_str(),
                Path::new(entry.source_location()),
            )
            .unwrap();
            (name, snapshot.digest().to_owned())
        })
        .collect();
    ModuleSystem::builder(pool, index)
        .native_artifact_identities(identities)
        .view_types(erp_addon_web::view_type_contributions())
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
        .require_sql_uninstall_guards([&erp_addon_account::reconcile::history_guard::UNINSTALL])
        .code([
            &erp_addon_base::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_mail::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_product_mail::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_account::ADDON,
            &erp_addon_account_mail::ADDON,
            &erp_addon_reporting::ADDON,
            &erp_addon_sales_team::ADDON,
            &erp_addon_sale::ADDON,
            &erp_addon_purchase::ADDON,
            &erp_addon_purchase_mail::ADDON,
        ])
        .build()
        .unwrap()
}

/// Run `body` on a thread with a large stack: a full install chain exceeds the default one.
fn run(body: impl std::future::Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(body);
        })
        .unwrap()
        .join()
        .unwrap();
}

/// The `sale` and `purchase` install of `report_providers.rs`: the same addons, so the same template.
async fn installed() -> (TestDb, Orm) {
    let db = TemplateDb::clone_or_init("erp-suite-sale:report-providers:v2", |pool| async move {
        let system = system_for_pool(pool);
        let initialized = Box::pin(system.initialize(InitOptions::new()))
            .await
            .map_err(|e| e.to_string())?;
        if !initialized.post_commit.is_clean() {
            return Err(format!("initialize: {:?}", initialized.post_commit));
        }
        let modules = ["sale", "purchase"].map(|name| ModuleName::new(name).unwrap());
        let installed =
            Box::pin(system.button_immediate_install(&system.system_env(Context::new()), &modules))
                .await
                .map_err(|e| e.to_string())?;
        if !installed.post_commit.is_clean() {
            return Err(format!("install: {:?}", installed.post_commit));
        }
        Ok::<(), String>(())
    })
    .await
    .unwrap();
    let loaded = Box::pin(system_for_pool(db.pool().clone()).load())
        .await
        .unwrap();
    (db, loaded.orm)
}

/// The installed ORM with the database's compiled access policy, built after the fixture commit.
async fn policy_orm(db: &TestDb, installed: &Orm) -> Orm {
    let source = erp_security::source::PolicySource::build(
        std::sync::Arc::clone(installed.registry()),
        db.pool().clone(),
    )
    .await
    .unwrap();
    Orm::builder(
        std::sync::Arc::clone(installed.registry()),
        db.pool().clone(),
    )
    .generation_attachment(erp_orm::GenerationAttachment::new(
        std::sync::Arc::clone(installed.registry()),
        installed
            .env(SUPERUSER_ID, Context::new())
            .generation_attachment::<erp_views::PublishedViewTypes>()
            .unwrap(),
    ))
    .require_core_tables(erp_security::auth::core_tables())
    .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
    .resolver(erp_security::resolver::Resolver::for_registry(installed.registry()).unwrap())
    .policy(std::sync::Arc::new(source) as std::sync::Arc<dyn erp_orm::PolicyProvider>)
    .impls(erp_modules::base_models::IMPLS.iter().copied())
    .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
    .unlink_hook(erp_data::model_data::UNLINK_HOOK)
    .build()
    .unwrap()
}

async fn xmlid(tx: &mut Transaction, module: &str, name: &str) -> i64 {
    tx.query(
        "SELECT res_id::int8 FROM ir_model_data WHERE module = $1::text AND name = $2::text",
        &[&module, &name],
    )
    .await
    .unwrap()[0]
        .get(0)
}

fn id(value: i64) -> RecId {
    RecId::from_real(value).unwrap()
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

fn dec(value: &str) -> Decimal {
    Decimal::from_str(value).unwrap()
}

async fn create(tx: &mut Transaction, company: i64, model: &str, vals: RawVals) -> i64 {
    tx.env()
        .with_company(company)
        .unwrap()
        .records(model)
        .unwrap()
        .create(tx, vec![vals])
        .await
        .unwrap()
        .ids()[0]
}

/// The main company with a bank account of its own, sale and purchase journals and their accounts,
/// a vendor with a bank account and a customer.
struct Books {
    company: i64,
    company_bank: i64,
    vendor: i64,
    vendor_bank: i64,
    customer: i64,
}

async fn books(tx: &mut Transaction) -> Books {
    let company = xmlid(tx, "base", "main_company").await;
    let company_partner = xmlid(tx, "base", "main_partner").await;
    let mut accounts = std::collections::BTreeMap::new();
    for (code, kind) in [
        ("BNK400", "income"),
        ("BNK121", "asset_receivable"),
        ("BNK600", "expense"),
        ("BNK211", "liability_payable"),
    ] {
        let account = create(
            tx,
            company,
            "account.account",
            RawVals::new()
                .set_cell("code", text(code))
                .set_cell("name", text(code))
                .set_cell("account_type", text(kind)),
        )
        .await;
        accounts.insert(kind, account);
    }
    for (name, code, kind, account) in [
        ("Bank sales", "BNKS", "sale", accounts["income"]),
        ("Bank bills", "BNKP", "purchase", accounts["expense"]),
    ] {
        create(
            tx,
            company,
            "account.journal",
            RawVals::new()
                .set_cell("name", text(name))
                .set_cell("code", text(code))
                .set_cell("type", text(kind))
                .set_cell("company_id", Cell::Id(company))
                .set_cell("default_account_id", Cell::Id(account)),
        )
        .await;
    }
    let company_bank = create(
        tx,
        company,
        "res.partner.bank",
        RawVals::new()
            .set_cell("partner_id", Cell::Id(company_partner))
            .set_cell("company_id", Cell::Id(company))
            .set_cell("account_number", text("1234 5678 9012"))
            .set_cell("bank_name", text("Demo Bank"))
            .set_cell("bank_bic", text("demoidja")),
    )
    .await;
    let vendor = create(
        tx,
        company,
        "res.partner",
        RawVals::new().set_cell("name", text("Mitra Kayu")),
    )
    .await;
    let vendor_bank = create(
        tx,
        company,
        "res.partner.bank",
        RawVals::new()
            .set_cell("partner_id", Cell::Id(vendor))
            .set_cell("account_number", text("0987 6543 21"))
            .set_cell("bank_name", text("Example Regional Bank"))
            .set_cell("bank_bic", text("EXRBIDJB")),
    )
    .await;
    let customer = create(
        tx,
        company,
        "res.partner",
        RawVals::new().set_cell("name", text("Kopi Gunung")),
    )
    .await;
    Books {
        company,
        company_bank,
        vendor,
        vendor_bank,
        customer,
    }
}

async fn recipient(tx: &mut Transaction, entry: &Records) -> Option<i64> {
    match entry.cell(tx, "partner_bank_id").await.unwrap() {
        Cell::Id(id) => Some(id),
        Cell::Null | Cell::Bool(false) => None,
        other => panic!("partner_bank_id is {other:?}"),
    }
}

/// A confirmed sales order of one product invoiced on ordered quantities, and its draft invoice.
async fn sales_invoice(tx: &mut Transaction, b: &Books) -> Records {
    let env = tx.env().with_company(b.company).unwrap();
    let product = create(
        tx,
        b.company,
        "product.product",
        RawVals::new()
            .set_cell("name", text("Teak chair"))
            .set_cell("type", text("consu"))
            .set_cell("invoice_policy", text("order")),
    )
    .await;
    let order = create(
        tx,
        b.company,
        "sale.order",
        RawVals::new()
            .set_cell("partner_id", Cell::Id(b.customer))
            .set_cell("company_id", Cell::Id(b.company))
            .set_commands(
                "order_line",
                [Command::create(
                    RawVals::new()
                        .set_cell("product_id", Cell::Id(product))
                        .set_cell("product_uom_qty", Cell::Decimal(dec("2")))
                        .set_cell("price_unit", Cell::Decimal(dec("100"))),
                )],
            ),
    )
    .await;
    let order = env.records("sale.order").unwrap().browse([order]).unwrap();
    order
        .call::<(), ()>(tx, "action_confirm", ())
        .await
        .unwrap();
    let action: Value = order
        .call(tx, "action_create_draft_invoice", ())
        .await
        .unwrap();
    let Ok(Value::Int(invoice)) = action.dict().unwrap().get("res_id") else {
        panic!("the invoice action names no invoice: {action:?}")
    };
    env.records("account.move")
        .unwrap()
        .browse([invoice])
        .unwrap()
}

/// A confirmed purchase order of a service (billed on ordered quantities), and its draft bill.
async fn purchase_bill(tx: &mut Transaction, b: &Books) -> Records {
    let env = tx.env().with_company(b.company).unwrap();
    let unit = xmlid(tx, "uom", "product_uom_unit").await;
    let service = create(
        tx,
        b.company,
        "product.product",
        RawVals::new()
            .set_cell("name", text("Sawing service"))
            .set_cell("type", text("service"))
            .set_cell("uom_id", Cell::Id(unit)),
    )
    .await;
    let order = create(
        tx,
        b.company,
        "purchase.order",
        RawVals::new()
            .set_cell("partner_id", Cell::Id(b.vendor))
            .set_cell("company_id", Cell::Id(b.company))
            .set_commands(
                "order_line",
                [Command::create(
                    RawVals::new()
                        .set_cell("product_id", Cell::Id(service))
                        .set_cell("name", text("Sawing service"))
                        .set_cell("product_qty", Cell::Decimal(dec("3")))
                        .set_cell("price_unit", Cell::Decimal(dec("40")))
                        .set_cell(
                            "date_planned",
                            Cell::DateTime(DateTime::parse_odoo("2026-11-20 08:00:00").unwrap()),
                        ),
                )],
            ),
    )
    .await;
    let order = env
        .records("purchase.order")
        .unwrap()
        .browse([order])
        .unwrap();
    order
        .call::<(), ()>(tx, "button_confirm", ())
        .await
        .unwrap();
    let Value::Json(action) = order
        .call::<(), Value>(tx, "action_create_vendor_bill", ())
        .await
        .unwrap()
    else {
        panic!("the bill action is not a document action")
    };
    env.records("account.move")
        .unwrap()
        .browse([action["res_id"].as_i64().unwrap()])
        .unwrap()
}

/// The HTML preview of the invoice report of `entry`.
async fn printed(tx: &mut Transaction, entry: &Records) -> String {
    let report = erp_addon_base::report_print::find(tx, "account.report_invoice")
        .await
        .unwrap();
    let document = erp_addon_base::report_print::prepare(tx, &report, &entry.ids())
        .await
        .unwrap();
    erp_report::render_html(&document, &[]).unwrap()
}

#[test]
fn sales_order_invoice_takes_the_company_bank_account() {
    run(async {
        let (db, orm) = installed().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let b = books(&mut tx).await;
        let invoice = sales_invoice(&mut tx, &b).await;
        assert_eq!(
            invoice.cell(&mut tx, "move_type").await.unwrap(),
            text("out_invoice")
        );
        assert_eq!(recipient(&mut tx, &invoice).await, Some(b.company_bank));
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}

#[test]
fn purchase_order_bill_takes_the_vendor_bank_account() {
    run(async {
        let (db, orm) = installed().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let b = books(&mut tx).await;
        let bill = purchase_bill(&mut tx, &b).await;
        assert_eq!(
            bill.cell(&mut tx, "move_type").await.unwrap(),
            text("in_invoice")
        );
        assert_eq!(recipient(&mut tx, &bill).await, Some(b.vendor_bank));
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}

#[test]
fn the_customer_invoice_prints_the_receiving_bank_account() {
    run(async {
        let (db, orm) = installed().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let company = xmlid(&mut tx, "base", "main_company").await;
        tx.rollback().await.unwrap();
        drop(tx);
        // the report reads account codes, which belong to the active company
        let mut tx = orm
            .begin_with(SUPERUSER_ID, Context::new().with_company_id(company))
            .await
            .unwrap();
        let b = books(&mut tx).await;
        let invoice = sales_invoice(&mut tx, &b).await;
        tx.flush().await.unwrap();
        let html = printed(&mut tx, &invoice).await;
        for expected in [
            "Bank Account",
            "1234 5678 9012",
            "Demo Bank",
            "DEMOIDJA",
            "Account holder",
        ] {
            assert!(
                html.contains(expected),
                "{expected} is not printed:\n{html}"
            );
        }
        invoice
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let issued = printed(&mut tx, &invoice).await;
        let master = tx
            .env()
            .records("res.partner.bank")
            .unwrap()
            .browse([b.company_bank])
            .unwrap();
        master
            .write(
                &mut tx,
                RawVals::new()
                    .set_cell("account_number", text("NEW-12345"))
                    .set_cell("bank_name", text("New bank"))
                    .set_cell("bank_bic", text("NEWBIC"))
                    .set_cell("holder_name", text("New holder")),
            )
            .await
            .unwrap();
        tx.flush().await.unwrap();
        assert_eq!(printed(&mut tx, &invoice).await, issued);
        let fresh = sales_invoice(&mut tx, &b).await;
        let fresh_html = printed(&mut tx, &fresh).await;
        for value in ["NEW-12345", "New bank", "NEWBIC", "New holder"] {
            assert!(
                fresh_html.contains(value) && !issued.contains(value),
                "{value}"
            );
        }
        let bill = purchase_bill(&mut tx, &b).await;
        tx.flush().await.unwrap();
        let html = printed(&mut tx, &bill).await;
        assert!(
            !html.contains("Bank Account") && !html.contains("0987 6543 21"),
            "a vendor bill prints no recipient bank account:\n{html}"
        );
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}

/// An internal user of the main company in the groups `groups` (module, xml id).
async fn user(tx: &mut Transaction, company: i64, login: &str, groups: &[(&str, &str)]) -> i64 {
    let mut ids = Vec::new();
    for (module, name) in groups {
        ids.push(id(xmlid(tx, module, name).await));
    }
    let partner = create(
        tx,
        company,
        "res.partner",
        RawVals::new().set_cell("name", text(login)),
    )
    .await;
    create(
        tx,
        company,
        "res.users",
        RawVals::new()
            .set_cell("name", text(login))
            .set_cell("login", text(login))
            .set_cell("partner_id", Cell::Id(partner))
            .set_cell("company_id", Cell::Id(company))
            .set_commands("company_ids", [Command::set([id(company)])])
            .set_commands("group_ids", [Command::set(ids)]),
    )
    .await
}

async fn as_user(orm: &Orm, user: i64, company: i64) -> (Transaction, Env) {
    let tx = orm.begin(UserId::new(user).unwrap()).await.unwrap();
    let env = tx.env().with_company(company).unwrap();
    (tx, env)
}

fn bank_vals(owner: i64, number: &str) -> RawVals {
    RawVals::new()
        .set_cell("partner_id", Cell::Id(owner))
        .set_cell("account_number", text(number))
}

async fn try_create_bank(
    tx: &mut Transaction,
    env: &Env,
    vals: RawVals,
) -> erp_fields::Result<i64> {
    let banks = env.records("res.partner.bank").unwrap();
    tx.savepoint(async move |tx| {
        let created = banks.create(tx, vec![vals]).await?;
        tx.flush().await?;
        Ok(created.ids()[0])
    })
    .await
}

async fn readable_banks(tx: &mut Transaction, env: &Env) -> Vec<i64> {
    env.records("res.partner.bank")
        .unwrap()
        .search(tx, &erp_sdk::Domain::TRUE)
        .await
        .unwrap()
        .ids()
}

#[test]
fn bank_accounts_follow_the_access_rows() {
    run(async {
        let (db, installed) = installed().await;
        let mut tx = erp_testkit::begin_audited_fixture(&installed, SUPERUSER_ID)
            .await
            .unwrap();
        let b = books(&mut tx).await;
        // the base rule refuses a change of users while the database has no administrator
        let admin = user(
            &mut tx,
            b.company,
            "bank-admin",
            &[("base", "group_system"), ("base", "group_user")],
        )
        .await;
        let seller = user(
            &mut tx,
            b.company,
            "bank-seller",
            &[("sales_team", "group_sale_salesman")],
        )
        .await;
        let accountant = user(
            &mut tx,
            b.company,
            "bank-accountant",
            &[("account", "group_account_user")],
        )
        .await;
        let auditor = user(
            &mut tx,
            b.company,
            "bank-auditor",
            &[("account", "group_account_readonly")],
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);
        let orm = policy_orm(&db, &installed).await;

        // a sales-only internal user reads bank accounts, also through the contact, and creates none
        let (mut tx, env) = as_user(&orm, seller, b.company).await;
        let seen = readable_banks(&mut tx, &env).await;
        assert!(
            seen.contains(&b.company_bank) && seen.contains(&b.vendor_bank),
            "{seen:?}"
        );
        let vendor = env
            .records("res.partner")
            .unwrap()
            .browse([b.vendor])
            .unwrap();
        assert_eq!(
            vendor.related(&mut tx, "bank_ids").await.unwrap().ids(),
            vec![b.vendor_bank]
        );
        let error = try_create_bank(&mut tx, &env, bank_vals(b.customer, "SELLER-1"))
            .await
            .expect_err("a salesperson creates no bank account");
        assert_eq!(error.kind(), ErrorKind::Access, "{error}");
        tx.rollback().await.unwrap();
        drop(tx);

        // an accounting user records and corrects a vendor's bank account
        let (mut tx, env) = as_user(&orm, accountant, b.company).await;
        let created = try_create_bank(&mut tx, &env, bank_vals(b.customer, "ACCOUNTANT-1"))
            .await
            .unwrap();
        let record = env
            .records("res.partner.bank")
            .unwrap()
            .browse([created])
            .unwrap();
        record
            .write(
                &mut tx,
                RawVals::new().set_cell("holder_name", text("Kopi Gunung Ltd")),
            )
            .await
            .unwrap();
        assert_eq!(
            record.cell(&mut tx, "holder_name").await.unwrap(),
            text("Kopi Gunung Ltd")
        );
        tx.rollback().await.unwrap();
        drop(tx);

        // a settings administrator creates bank accounts but deletes none: archive instead
        let (mut tx, env) = as_user(&orm, admin, b.company).await;
        let created = try_create_bank(&mut tx, &env, bank_vals(b.customer, "ADMIN-1"))
            .await
            .unwrap();
        let record = env
            .records("res.partner.bank")
            .unwrap()
            .browse([created])
            .unwrap();
        let error = tx
            .savepoint(async move |tx| {
                record.unlink(tx).await?;
                tx.flush().await
            })
            .await
            .expect_err("only the superuser deletes a bank account");
        assert_eq!(error.kind(), ErrorKind::Access, "{error}");
        tx.rollback().await.unwrap();
        drop(tx);

        // an accounting auditor reads them
        let (mut tx, env) = as_user(&orm, auditor, b.company).await;
        let seen = readable_banks(&mut tx, &env).await;
        assert!(seen.contains(&b.vendor_bank), "{seen:?}");
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}

#[test]
fn a_bank_account_of_another_company_is_hidden() {
    run(async {
        let (db, installed) = installed().await;
        let mut tx = erp_testkit::begin_audited_fixture(&installed, SUPERUSER_ID)
            .await
            .unwrap();
        let b = books(&mut tx).await;
        let currency: i64 = tx
            .query(
                "SELECT currency_id::int8 FROM res_company WHERE id = $1",
                &[&b.company],
            )
            .await
            .unwrap()[0]
            .get(0);
        let other = tx
            .env()
            .records("res.company")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("name", text("Bank Company B"))
                        .set_cell("currency_id", Cell::Id(currency)),
                ],
            )
            .await
            .unwrap()
            .ids()[0];
        let hidden = create(
            &mut tx,
            b.company,
            "res.partner.bank",
            bank_vals(b.vendor, "OTHER-COMPANY-1").set_cell("company_id", Cell::Id(other)),
        )
        .await;
        let private = create(
            &mut tx,
            other,
            "res.partner",
            RawVals::new()
                .set_cell("name", text("Private holder"))
                .set_cell("company_id", Cell::Id(other)),
        )
        .await;
        let other_env = tx.env().with_company(other).unwrap();
        let guarded = try_create_bank(&mut tx, &other_env, bank_vals(private, "MISSING-COMPANY"))
            .await
            .expect_err("a new shared bank cannot belong to a company-specific partner");
        assert_eq!(guarded.kind(), ErrorKind::UserError);
        let private_bank = create(
            &mut tx,
            other,
            "res.partner.bank",
            bank_vals(private, "PRIVATE-HOLDER").set_cell("company_id", Cell::Id(other)),
        )
        .await;
        // Older data can lack the bank's own company. Its private holder must still
        // hide the account, independently of the direct company restriction above.
        tx.flush().await.unwrap();
        tx.execute(
            "UPDATE res_partner_bank SET company_id=NULL WHERE id=$1",
            &[&private_bank],
        )
        .await
        .unwrap();
        let shared = create(
            &mut tx,
            b.company,
            "res.partner",
            RawVals::new()
                .set_cell("name", text("Shared holder"))
                .set_cell("company_id", Cell::Null),
        )
        .await;
        let shared_bank = create(
            &mut tx,
            b.company,
            "res.partner.bank",
            bank_vals(shared, "SHARED-HOLDER"),
        )
        .await;
        user(
            &mut tx,
            b.company,
            "bank-company-admin",
            &[("base", "group_system"), ("base", "group_user")],
        )
        .await;
        let seller = user(
            &mut tx,
            b.company,
            "bank-company-seller",
            &[("sales_team", "group_sale_salesman")],
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);
        let orm = policy_orm(&db, &installed).await;
        let (mut tx, env) = as_user(&orm, seller, b.company).await;
        let seen = readable_banks(&mut tx, &env).await;
        assert!(
            seen.contains(&b.vendor_bank)
                && seen.contains(&shared_bank)
                && !seen.contains(&private_bank)
                && !seen.contains(&hidden),
            "{seen:?}"
        );
        let error = env
            .records("res.partner.bank")
            .unwrap()
            .browse([hidden])
            .unwrap()
            .cell(&mut tx, "account_number")
            .await
            .expect_err("a bank account of a company the user is not in");
        assert_eq!(error.kind(), ErrorKind::Access, "{error}");
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}
