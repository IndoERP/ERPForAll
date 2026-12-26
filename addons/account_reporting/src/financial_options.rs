// SPDX-License-Identifier: MIT OR Apache-2.0
//! Financial report presets follow the selected company's fiscal calendar.
use erp_addon_account::fiscal::{calendar::previous_day, settings::FiscalCalendar};
use erp_addon_reporting::{
    definition::ReportDef,
    options::{ComparisonMode, Options, Period, Preset},
    provider::ReportCx,
    runtime::ReportOptionsHook,
};
use erp_sdk::prelude::*;
use erp_sdk::{BoxFuture, serde_json::Value as Json};

static INIT: ReportOptionsHook = init;

#[erp_sdk::__private::linkme::distributed_slice(erp_sdk::extensions::EXTENSIONS)]
#[linkme(crate = erp_sdk::__private::linkme)]
static FILTERS: erp_sdk::extensions::Extension =
    erp_sdk::extensions::Extension::new("reporting.report_options", "account_reporting", &INIT);

fn init<'a>(
    cx: &'a mut ReportCx<'_>,
    report: &'a mut ReportDef,
    options: &'a mut Options,
    filters: Option<&'a mut Json>,
) -> BoxFuture<'a, Result<()>> {
    Box::pin(async move {
        let [company] = options.companies.as_slice() else {
            return Ok(());
        };
        let annual = matches!(options.preset, Preset::ThisYear | Preset::LastYear);
        if filters.is_none() && !annual {
            return Ok(());
        }
        // Use the installed report identity, never its translated name or a client flag.
        let reports = cx.tx().query(
            "SELECT name FROM ir_model_data WHERE module='account_reporting'
             AND model='reporting.report' AND res_id=$1
             AND name IN ('report_general_ledger','report_ledger_trial_balance','report_balance_sheet',
             'report_profit_loss','report_executive_summary','report_cash_flow','report_aged_receivable',
             'report_aged_payable','report_partner_ledger','report_posted_journal_activity','report_account_movements')
             LIMIT 1",
            &[&report.id],
        ).await?;
        if reports.is_empty() {
            return Ok(());
        }
        if let Some(filters) = filters {
            filters["fiscal_year"] = Json::Bool(true);
        }
        if !annual {
            return Ok(());
        }
        let company = cx.env().records("res.company")?.browse([*company])?;
        let Cell::Id(root) = company.cell(cx.tx(), "root_id").await? else {
            return Err(Error::validation(
                "The selected company has no fiscal calendar root.",
            ));
        };
        let calendar = FiscalCalendar::read(cx.tx(), root).await?.year_end();
        let mut year = calendar.fiscal_year_of(cx.env().context_today()?)?;
        let main = options.main_group();
        for offset in 0..options.column_groups.len() {
            if offset > 0 && options.comparison == ComparisonMode::Custom {
                break;
            }
            if offset > 0 || options.preset == Preset::LastYear {
                year = calendar.fiscal_year_of(previous_day(year.date_from()))?;
            }
            let index = main.abs_diff(offset);
            options.column_groups[index] = Period {
                from: options.period.from.map(|_| year.date_from()),
                to: year.date_to(),
            };
        }
        options.period = options.column_groups[main];
        Ok(())
    })
}
