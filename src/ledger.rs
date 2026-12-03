//! Point of Sale's postings to the ledger, through ERP's declared operations (pos-interapp): an entry for a record
//! (`accounting.company.post_entry`, merged and rounded by ERP), its reversal (`reverse_entries`, dated like the
//! original while its period is open), and the settlement of an invoice by a closing (`allocate`, `unallocate`). Each is
//! called with Point of Sale's granted use, inside the caller's transaction, under a key of the logical posting.

use crate::keys;
use chrono::NaiveDate;
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::{Error, HookCtx, Result};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use uuid::Uuid;

/// One line of an entry: a signed amount in the company's currency (debit positive).
#[derive(Debug, Clone)]
pub(crate) struct Line {
    account: Uuid,
    amount: Decimal,
    customer: Option<Uuid>,
    cost_center: Option<Uuid>,
    against: Option<(String, Uuid)>,
    remarks: Option<String>,
}

impl Line {
    pub(crate) fn new(account: Uuid, amount: Decimal) -> Line {
        Line { account, amount, customer: None, cost_center: None, against: None, remarks: None }
    }
    pub(crate) fn customer(mut self, customer: Option<Uuid>) -> Line {
        self.customer = customer;
        self
    }
    pub(crate) fn cost_center(mut self, cost_center: Option<Uuid>) -> Line {
        self.cost_center = cost_center;
        self
    }
    pub(crate) fn against(mut self, entity: &str, id: Uuid) -> Line {
        self.against = Some((entity.to_string(), id));
        self
    }
    pub(crate) fn remarks(mut self, remarks: impl Into<String>) -> Line {
        self.remarks = Some(remarks.into());
        self
    }
    /// The row ERP takes: a debit or a credit as decimal text, at most 9 decimals (what `merge` takes: a return's stock
    /// value is finer, its rate kept to 12); nothing for a zero amount.
    fn row(&self) -> Option<Value> {
        let amount = self.amount.round_dp(9);
        if amount.is_zero() {
            return None;
        }
        let mut r = json!({"account": self.account});
        if amount > Decimal::ZERO {
            r["debit"] = json!(amount.to_string());
        } else {
            r["credit"] = json!((-amount).to_string());
        }
        if let Some(c) = self.customer {
            r["customer"] = json!(c);
        }
        if let Some(c) = self.cost_center {
            r["cost_center"] = json!(c);
        }
        if let Some((e, i)) = &self.against {
            r["against_entity"] = json!(e);
            r["against_id"] = json!(i);
        }
        if let Some(m) = &self.remarks {
            r["remarks"] = json!(m);
        }
        Some(r)
    }
}

async fn erp(hc: &mut HookCtx<'_>, capability: &str, company: Uuid, params: Value, key: String) -> Result<Value> {
    let call = Invocation::new(capability, json!({"id": company, "params": params})).key(key);
    match hc.kernel.call_tx(&keys::handle(hc.kernel)?, hc.ctx, hc.tx, &call).await {
        Ok(r) => Ok(r.result),
        Err(e) if e.code() == "capability_unavailable" => Err(Error::invalid(format!("Point of Sale needs ERP's {capability} (ERP 0.44 or later): {e}"))),
        Err(e) => Err(e),
    }
}

/// One entry of `company`'s ledger for record `source`, dated `on`; nothing when every line is zero.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn post(
    hc: &mut HookCtx<'_>,
    company: Uuid,
    on: NaiveDate,
    source: (&str, Uuid),
    number: Option<String>,
    memo: Option<String>,
    lines: Vec<Line>,
    key: String,
) -> Result<Option<Uuid>> {
    let rows: Vec<Value> = lines.iter().filter_map(Line::row).collect();
    if rows.is_empty() {
        return Ok(None);
    }
    let params = json!({"posting_date": on, "source_entity": source.0, "source_id": source.1, "source_number": number, "memo": memo,
                        "merge": true, "lines": serde_json::to_string(&rows).map_err(|e| Error::internal(e.to_string()))?});
    let out = erp(hc, "accounting.company.post_entry", company, params, key).await?;
    Ok(out.get("entry").and_then(Value::as_str).and_then(|e| e.parse().ok()))
}

/// Every entry posted for `source` and not reversed yet, reversed: each dated like its original while that period is
/// open, else `on`. Answers how many.
pub(crate) async fn reverse(hc: &mut HookCtx<'_>, company: Uuid, source: (&str, Uuid), on: NaiveDate, key: String) -> Result<usize> {
    let params = json!({"source_entity": source.0, "source_id": source.1, "on": on, "as_original": true});
    let out = erp(hc, "accounting.company.reverse_entries", company, params, key).await?;
    Ok(out.get("reversed").and_then(Value::as_u64).unwrap_or_default() as usize)
}

/// Settles `amount` of invoice `invoice` by record `by` on `on`; answers the company-currency amount ERP took.
pub(crate) async fn allocate(
    hc: &mut HookCtx<'_>,
    company: Uuid,
    invoice: Uuid,
    by: (&str, Uuid),
    on: NaiveDate,
    amount: Decimal,
    key: String,
) -> Result<Decimal> {
    let params =
        json!({"open_item": invoice, "payment_entity": by.0, "payment_id": by.1, "on": on, "amount": amount.to_string(), "base_amount": amount.to_string()});
    let out = erp(hc, "accounting.company.allocate", company, params, key).await?;
    Ok(out.get("base_amount").and_then(Value::as_str).and_then(|a| a.parse().ok()).unwrap_or(amount))
}

/// Every live allocation record `by` made, reversed; answers the day ERP dated them (the record's own while its period
/// is open, else today), the day its postings are reversed on.
pub(crate) async fn unallocate(hc: &mut HookCtx<'_>, company: Uuid, by: (&str, Uuid), posting_date: NaiveDate, key: String) -> Result<NaiveDate> {
    let params = json!({"payment_entity": by.0, "payment_id": by.1, "posting_date": posting_date});
    let out = erp(hc, "accounting.company.unallocate", company, params, key).await?;
    out.get("on").and_then(Value::as_str).and_then(|d| d.parse().ok()).ok_or_else(|| Error::internal("ERP's unallocate answered no day"))
}
