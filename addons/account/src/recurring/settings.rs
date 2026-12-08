// SPDX-License-Identifier: MIT OR Apache-2.0
//! Administrator-owned bounds of recurring and deferred schedules.
use erp_sdk::prelude::*;
use erp_sdk::settings::ParameterDecl;

/// Most periods one schedule is planned for when it starts.
pub const MAX_PERIODS: &str = "account.deferral_max_periods";

fn parameters() -> Result<Vec<ParameterDecl>> {
    Ok(vec![ParameterDecl::integer(
        MAX_PERIODS,
        "Recurring and deferred entries: maximum periods of one schedule",
        120,
        (1, 600),
    )?])
}
erp_sdk::system_parameters!(parameters);

pub(crate) async fn max_periods(tx: &mut Transaction) -> Result<i32> {
    let value = erp_sdk::params::get_int(tx, &crate::ADDON, MAX_PERIODS).await?;
    i32::try_from(value).map_err(|error| Error::internal(format!("{MAX_PERIODS}: {error}")))
}
