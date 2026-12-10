// SPDX-License-Identifier: MIT OR Apache-2.0
use erp_sdk::prelude::*;

erp_sdk::model_ref!(Contract = "hr.employee.version");
#[extend(Contract, addon = "l10n_id_hr_payroll")]
pub struct IndonesiaContract {
    #[field(selection, selection=[("employee","Permanent tax employee"),("monthly_temp","Non-permanent paid monthly"),("daily","Non-permanent paid per day, week or piece"),("professional","Domestic non-employee")], groups="hr_payroll.group_payroll_user", string="PPh 21 recipient")]
    pub id_tax_recipient: Option<Arc<str>>,
    #[field(selection, selection=[("TK/0","TK/0"),("TK/1","TK/1"),("TK/2","TK/2"),("TK/3","TK/3"),("K/0","K/0"),("K/1","K/1"),("K/2","K/2"),("K/3","K/3")], groups="hr_payroll.group_payroll_user", string="PTKP status")]
    pub id_ptkp: Option<Arc<str>>,
    #[field(
        date,
        groups = "hr_payroll.group_payroll_user",
        string = "Continuous employment start"
    )]
    pub id_service_start: Option<Date>,
    #[field(
        date,
        groups = "hr_payroll.group_payroll_user",
        string = "Current fixed-term agreement start"
    )]
    pub id_pkwt_start: Option<Date>,
    #[field(
        date,
        groups = "hr_payroll.group_payroll_user",
        string = "End of employment for final tax"
    )]
    pub id_employment_end: Option<Date>,
    #[field(
        boolean,
        groups = "hr_payroll.group_payroll_user",
        string = "Enrolled in JKN"
    )]
    pub id_jkn: bool,
    #[field(
        boolean,
        groups = "hr_payroll.group_payroll_user",
        string = "Enrolled in JHT"
    )]
    pub id_jht: bool,
    #[field(
        boolean,
        groups = "hr_payroll.group_payroll_user",
        string = "Enrolled in JP"
    )]
    pub id_jp: bool,
    #[field(
        boolean,
        groups = "hr_payroll.group_payroll_user",
        string = "Enrolled in JKM"
    )]
    pub id_jkm: bool,
    #[field(
        boolean,
        groups = "hr_payroll.group_payroll_user",
        string = "Enrolled in JKP"
    )]
    pub id_jkp: bool,
    #[field(selection,selection=[("none","Not enrolled"),("very_low","Very low"),("low","Low"),("medium","Medium"),("high","High"),("very_high","Very high")],groups="hr_payroll.group_payroll_user",string="JKK risk class")]
    pub id_jkk_risk: Option<Arc<str>>,
    #[field(
        monetary,
        currency_field = "currency_id",
        groups = "hr_payroll.group_payroll_user",
        string = "JKN local minimum wage",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub id_minimum_wage: Decimal,
    #[field(
        monetary,
        currency_field = "currency_id",
        groups = "hr_payroll.group_payroll_user",
        string = "Fixed monthly allowances for BPJS / THR base",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub id_fixed_allowance: Decimal,
    #[field(
        char,
        groups = "hr_payroll.group_payroll_manager",
        string = "Employee tax identification number",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub id_payroll_tin: Option<Arc<str>>,
    #[field(
        char,
        groups = "hr_payroll.group_payroll_manager",
        string = "BPJS Ketenagakerjaan KPJ",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub id_payroll_kpj: Option<Arc<str>>,
    #[field(
        char,
        groups = "hr_payroll.group_payroll_manager",
        string = "JKN participant number",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub id_payroll_jkn_number: Option<Arc<str>>,
}
