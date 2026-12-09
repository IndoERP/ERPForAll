// SPDX-License-Identifier: MIT OR Apache-2.0
//! The payroll flow of `payroll.rs` on a node that has field keys: the amounts are sealed, and the
//! journal totals are summed from the opened lines instead of by the database.

#[path = "payroll.rs"]
mod flow;
