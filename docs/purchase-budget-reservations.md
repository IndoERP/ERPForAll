# Purchase Request reservations and Budget Availability Control

A department records its requirement in a Purchase Request. Its authorized approval reserves the estimated cost against the applicable expense or capital budget lines. Buyers can compare several supplier quotations for that requirement. A quotation draft, a quotation sent to a supplier and a blanket agreement consume no additional funds. An existing PO without a Purchase Request continues through the normal commitment workflow.

This default reflects the internal request and availability check in section 3.2 of the Indonesian procurement guide below. Oracle supports reserving on submission or approval. ERPForAll uses approval as the event that binds funds. [Pedoman Pengadaan PT PII, section 3.2](https://www.ptpii.co.id/cfind/source/files/pedoman-pengadaan-barang-dan-jasa-2021.pdf) · [Oracle requisition funds reservation](https://docs.oracle.com/en/cloud/saas/procurement/25c/oaprc/how-funds-are-reserved-for-requisitions.html)

## Example in rupiah

A department has a released budget of Rp120,000. Its approved request is for ten units estimated at Rp10,000 each. A buyer orders four at Rp12,000 each and the supplier bills two. Each row shows the ending balance after that event.

| Event | Reserved on request | Open PO commitment | Actual | Available |
| --- | ---: | ---: | ---: | ---: |
| Draft request | 0 | 0 | 0 | 120,000 |
| Approve request | 100,000 | 0 | 0 | 20,000 |
| Request quotations from three suppliers | 100,000 | 0 | 0 | 20,000 |
| Confirm PO for four units | 60,000 | 48,000 | 0 | 12,000 |
| Post a linked bill for two units charged to that budget | 60,000 | 24,000 | 24,000 | 12,000 |
| Reset that bill to draft | 60,000 | 48,000 | 0 | 12,000 |

Conversion releases the estimate for the converted quantity and records the accepted order value. At confirmation only the Rp8,000 price increase consumes additional availability. Cancelling an unbilled PO reopens the converted quantity on an eligible open request. Closing the request releases its unused estimate. Existing PO commitments and posted journal entries retain their source documents. Posting or reversing a linked bill changes the PO and actual stages according to the linked bill lines. A refund on its own does not create another purchase request.

## Controls and reconciliation

Released funds less open request reservations, open PO commitments and actuals gives the remaining availability. The control profile's procurement tracking setting applies to the first two stages. Informational mode records the balances. Warning mode flags a threshold breach. Hard-stop mode refuses additional exposure beyond the blocking threshold unless the operator holds the configured budget override. Calculations use the budget's company currency. An edit, retry or cancellation must leave each source portion counted once.

Open Budget Availability Control in Accounting Reporting and expand the budget. **Reserved (PR)** opens the request reservations behind a budget line. **Committed (PO)** opens its remaining PO commitments. **Actual** opens the journal items or analytic items used by the line's dimensions. The date selector chooses budgets and lines whose dates overlap the report window. Each line's actuals cover its own budget period. **Revisions** opens the approved amendment lines targeting that line. The original, released and available amounts open the budget line itself. Record and company permissions apply when opening these details.
