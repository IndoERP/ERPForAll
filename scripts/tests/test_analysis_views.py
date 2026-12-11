# SPDX-License-Identifier: MIT OR Apache-2.0
"""Window actions must reach the intended analysis, including after an upgrade."""

from pathlib import Path
import unittest
import xml.etree.ElementTree as ET


ADDONS = Path(__file__).resolve().parents[2] / "addons"
ACTIONS = {
    "account/views/account_analytic_views.xml": "action_analytic_line",
    "account/views/account_asset_views.xml": "action_account_asset",
    "account/views/account_bank_statement_views.xml": "action_bank_statement_tree action_bank_statement_line_reconcile",
    "account/views/account_batch_payment_views.xml": "action_batch_payment_in action_batch_payment_out",
    "account/views/account_budget_views.xml": "action_account_budget action_account_budget_commitment",
    "account/views/account_followup_views.xml": "action_account_followup_report",
    "account/views/account_move_views.xml": "action_move_journal_line action_account_moves_all",
    "account/views/account_payment_views.xml": "action_account_payments action_account_payments_payable",
    "account/views/account_recurring_views.xml": "action_account_recurring_entry",
    "hr/views/hr_config_views.xml": "hr_employee_version_action",
    "link_tracker/views/links.xml": "links_window",
    "mass_mailing/views/mailing.xml": "campaigns metrics",
    "membership/views/membership.xml": "action_ledger action_redemptions action_settlements",
    "promotion/views/promotions.xml": "usage_window usage_report_window",
    "sign/views/sign.xml": "request_action",
    "approvals/data/requests.xml": "requests_window overview_window",
    "crm/views/leads.xml": "pipeline_window lead_window opportunity_window attribution_window loss_window",
    "documents/views/menus.xml": "document_action request_action",
    "helpdesk/views/tickets.xml": (
        "action_tickets action_board action_backlog action_response action_resolution "
        "action_rating action_cycle_history"
    ),
    "hr/views/hr_attendance_views.xml": "attendance_records",
    "hr_expense/views/expenses.xml": "action_claims action_review action_rebillable action_unpaid",
    "hr_leave/views/leave.xml": "my_requests leave_analysis allocation_action",
    "hr_payroll/views/payroll.xml": "action_payslips",
    "hr_recruitment/views/applicants.xml": "applicants",
    "hr_recruitment/views/onboarding.xml": "onboarding",
    "hr_timesheet/views/timesheets.xml": "entry_action week_action cost_action cost_share_action",
    "mrp/views/menus.xml": "action_production",
    "mrp_planning/views/planning.xml": "proposal_action",
    "point_of_sale/views/operations.xml": (
        "receipt_analysis sellout_analysis tender_analysis closing_analysis return_window"
    ),
    "pos_restaurant/views/restaurant.xml": "ticket_window",
    "project/views/project_project_views.xml": "project_project_action",
    "project/views/project_milestone_views.xml": "project_milestone_action",
    "project/views/project_update_views.xml": "project_update_action",
    "purchase/views/purchase_request_views.xml": "action_purchase_request",
    "purchase/views/purchase_views.xml": "purchase_rfq purchase_form_action",
    "quality_control/views/quality_control_views.xml": "action_quality_check action_quality_alert",
    "sale/views/sale_order_views.xml": "action_quotations action_orders",
    "stock/views/stock_picking_views.xml": (
        "action_picking_tree_all action_picking_tree_incoming action_picking_tree_outgoing "
        "action_picking_tree_internal action_picking_tree_returns action_stock_move_line_history"
    ),
    "stock_sms/views/stock_sms_views.xml": "action_stock_delivery_notification",
    "stock_barcode/views/stock_barcode_views.xml": "action_stock_barcode_session",
    "stock_landed_costs/views/stock_landed_costs_views.xml": "action_stock_landed_cost",
    "sale_expense/views/expense.xml": "charge_action",
    "sale_crm/views/sale_crm_views.xml": "action_bookings",
    "stock/views/stock_scrap_views.xml": "action_stock_scrap",
}


def field(record, name):
    return record.find(f"field[@name='{name}']")


class AnalysisViews(unittest.TestCase):
    def test_child_menus_keep_icons_out_of_the_menuitem_shorthand(self):
        for filename in ACTIONS:
            for menu in ET.parse(ADDONS / filename).iter("menuitem"):
                if menu.get("parent"):
                    self.assertNotIn("web_icon", menu.attrib, (filename, menu.get("id")))
        leave = ET.parse(ADDONS / "hr_leave/views/leave.xml")
        self.assertEqual(leave.find("menuitem[@action='leave_analysis']").get("groups"), "hr.group_hr_user")
        icon = leave.find("record[@id='menu_leave_analysis'][@model='ir.ui.menu']")
        self.assertEqual(field(icon, "web_icon").text, "lucide:chart-column")

    def test_schedules_keep_existing_entry_points_and_business_dates(self):
        for filename, actions, start, stop in [
            ("project/views/project_project_views.xml", ["project_project_action"], "date_start", "date"),
            ("hr/views/hr_config_views.xml", ["hr_employee_version_action"], "date_start", "date_end"),
            ("hr_leave/views/leave.xml", ["my_requests", "leave_analysis"], "start_on", "end_on"),
        ]:
            root = ET.parse(ADDONS / filename)
            for name in actions:
                with self.subTest(action=name):
                    action = root.find(f"record[@id='{name}']")
                    self.assertIn("gantt", field(action, "view_mode").text.split(",")[1:])
                    model = field(action, "res_model").text
                    view = next(row for row in root.findall("record/field/gantt/../..")
                                if field(row, "model").text == model)
                    chart = view.find("field/gantt")
                    self.assertEqual((chart.get("date_start"), chart.get("date_stop")), (start, stop))
                    self.assertEqual(chart.get("create"), "0")

    def test_billing_actions_keep_their_document_filters_and_open_in_list(self):
        root = ET.parse(ADDONS / "account/views/account_invoice_views.xml")
        actions = root.findall("record[@model='ir.actions.act_window']")
        self.assertEqual(len(actions), 8)
        for action in actions:
            self.assertEqual(field(action, "res_model").text, "account.move")
            self.assertEqual(field(action, "view_mode").text, "list,form,pivot,graph")
            if action.get("id").endswith("_documents"):
                self.assertIsNone(field(action, "domain"))
            else:
                self.assertIn("move_type", field(action, "domain").text)

    def test_actions_offer_both_formats_for_their_own_model(self):
        for filename, actions in ACTIONS.items():
            root = ET.parse(ADDONS / filename)
            ids = {}
            for row in root.findall("record[@id]"):
                model = ids.setdefault(row.get("id"), row.get("model"))
                self.assertEqual(model, row.get("model"), row.get("id"))
            for name in actions.split():
                with self.subTest(action=name):
                    action = root.find(f"record[@id='{name}']")
                    modes = field(action, "view_mode").text.split(",")
                    model = field(action, "res_model").text
                    self.assertEqual(len(modes), len(set(modes)))
                    for kind in ("pivot", "graph"):
                        self.assertIn(kind, modes)
                        self.assertTrue(any(
                            field(view, "model").text == model
                            for view in root.findall(f"record/field[@name='arch']/{kind}/../..")
                        ), (model, kind))

    def test_reports_with_several_charts_keep_their_own_axes(self):
        for filename, dimensions in [
            ("crm/views/leads.xml", {
                "attribution_window": "source_id kind",
                "lead_window": "team_id source_id",
                "loss_window": "closed_date team_id",
            }),
            ("helpdesk/views/tickets.xml", {
                "action_backlog": "team_id state",
                "action_response": "team_id response_met",
                "action_resolution": "team_id resolution_met",
                "action_rating": "team_id rating",
            }),
        ]:
            root = ET.parse(ADDONS / filename)
            for name, axes in dimensions.items():
                with self.subTest(action=name):
                    bindings = sorted(
                        (int(field(row, "sequence").get("eval")), field(row, "view_id").get("ref"))
                        for row in root.findall("record[@model='ir.actions.act_window.view']")
                        if field(row, "act_window_id").get("ref") == name
                    )
                    primary = field(root.find(f"record[@id='{name}']"), "view_id")
                    self.assertEqual(bindings[0][1], primary.get("ref"))
                    graph = root.find(f"record[@id='{bindings[-1][1]}']/field/graph")
                    self.assertEqual([column.get("name") for column in graph], axes.split())

    def test_timesheet_entry_totals_are_separate_from_restricted_costs(self):
        root = ET.parse(ADDONS / "hr_timesheet/views/timesheets.xml")
        cost = root.find("record[@id='cost_action']")
        self.assertEqual(field(cost, "view_id").get("ref"), "entry_cost_pivot")
        for kind in ("pivot", "graph"):
            view = root.find(f"record[@id='hr_timesheet_entry_{kind}']")
            measures = view.findall(f"field/{kind}/field[@type='measure']")
            self.assertEqual([m.get("name") for m in measures], ["minutes"])

    def test_billable_time_uses_approved_hours_without_costs(self):
        root = ET.parse(ADDONS / "sale_timesheet/views/billing.xml")
        action = root.find("record[@id='billable_action']")
        self.assertIn("approved", field(action, "domain").text)
        self.assertEqual(field(action, "view_mode").text, "list,form,pivot,graph")
        for kind in ("pivot", "graph"):
            view = root.find(f"record[@id='billable_action_bind_{kind}']")
            self.assertEqual(field(view, "view_id").get("ref"), f"hr_timesheet.hr_timesheet_entry_{kind}")

    def test_leave_overview_is_for_hr_and_personal_requests_stay_scoped(self):
        root = ET.parse(ADDONS / "hr_leave/views/leave.xml")
        menu = root.find("menuitem[@action='leave_analysis']")
        self.assertEqual(menu.get("groups"), "hr.group_hr_user")
        analysis = root.find("record[@id='leave_analysis']")
        self.assertIn("hr.group_hr_user", field(analysis, "group_ids").get("eval"))
        mine = root.find("record[@id='my_requests']")
        self.assertIn("employee_id.user_id", field(mine, "domain").text)
