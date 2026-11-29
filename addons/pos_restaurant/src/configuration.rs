// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keep a served check's table and kitchen routes within their original POS.
use crate::models::{Floor, Station, Table};
use erp_sdk::{Operation, prelude::*};

async fn keep_parent(
    tx: &mut Transaction,
    rows: &Records,
    values: &RawVals,
    field: &str,
) -> Result<()> {
    if let Some(new) = values.get(field) {
        rows.check_access(tx, Operation::Write).await?;
        for row in rows.iter() {
            if row.cell(tx, field).await? != *new {
                return Err(Error::validation(
                    "The service location belongs to its original floor or POS. Create a location in the destination instead.",
                ));
            }
        }
    }
    Ok(())
}

#[methods(Floor, addon = "pos_restaurant")]
impl Floor {
    #[method(override)]
    async fn write(
        this: &RecordSet<Floor>,
        tx: &mut Transaction,
        values: RawVals,
        sup: Super,
    ) -> Result<()> {
        keep_parent(tx, this.as_records(), &values, "config_id").await?;
        sup.call(tx, this.as_records(), (values,)).await
    }
}

#[methods(Table, addon = "pos_restaurant")]
impl Table {
    #[method(override)]
    async fn write(
        this: &RecordSet<Table>,
        tx: &mut Transaction,
        values: RawVals,
        sup: Super,
    ) -> Result<()> {
        keep_parent(tx, this.as_records(), &values, "floor_id").await?;
        sup.call(tx, this.as_records(), (values,)).await
    }
}

#[methods(Station, addon = "pos_restaurant")]
impl Station {
    #[method(override)]
    async fn write(
        this: &RecordSet<Station>,
        tx: &mut Transaction,
        values: RawVals,
        sup: Super,
    ) -> Result<()> {
        keep_parent(tx, this.as_records(), &values, "config_id").await?;
        sup.call(tx, this.as_records(), (values,)).await
    }
}
