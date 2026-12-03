//! The till's Clock in and Clock out (POS-CLOCK, package `pos_hr`): the register's `clock` action asks HR, through its
//! declared operation `hr.employee_checkin.create` and Point of Sale's granted use of it, for the caller's own check-in,
//! made at this register. HR finds the employee from the person; Point of Sale names nobody and keeps nothing.

use crate::Profile;
use ferrum_domain::util::{id, s};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::{Doc, Error, HookCtx, Result};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// The connector package: the action exists only where it is installed.
pub(crate) const PACKAGE: &str = "pos_hr";

fn text<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params.get(name).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

/// `clock {log_type, at, latitude?, longitude?, accuracy?}` of register `profile`.
pub(crate) async fn clock(hc: &mut HookCtx<'_>, profile: &Doc, params: &Value) -> Result<Value> {
    let pid = id(profile, "id").ok_or_else(|| Error::internal("a register without an id"))?;
    let reg = Profile::load(hc.kernel, hc.ctx, hc.tx, pid).await?;
    if !reg.admits(&hc.ctx.email) {
        return Err(Error::Forbidden("this register is not yours".into()));
    }
    let log_type = match text(params, "log_type") {
        Some(t @ ("IN" | "OUT")) => t,
        _ => return Err(Error::field("log_type", "is IN or OUT")),
    };
    let at = text(params, "at").ok_or_else(|| Error::field("at", "is not a moment"))?;
    chrono::DateTime::parse_from_rfc3339(at).map_err(|_| Error::field("at", "is not a moment"))?;
    let mut values = json!({"log_type": log_type, "device_id": s(&reg.doc, "profile_name").unwrap_or_default(), "log_time": at});
    for name in ["latitude", "longitude", "accuracy"] {
        if let Some(v) = text(params, name) {
            let n: Decimal = v.parse().map_err(|_| Error::field(name, "is not a number"))?;
            values[name] = json!(n.to_string());
        }
    }
    if values.get("latitude").is_some() != values.get("longitude").is_some() {
        return Err(Error::field("longitude", "give both latitude and longitude"));
    }
    let key = format!("clock:{pid}:{}:{at}", hc.ctx.user);
    let call = Invocation::new("hr.employee_checkin.create", json!({"values": values})).key(key);
    let out = match hc.kernel.call_tx(&crate::keys::handle(hc.kernel)?, hc.ctx, hc.tx, &call).await {
        Ok(r) => r.result,
        Err(e) if e.code() == "capability_unavailable" => return Err(Error::invalid("Clock in is not available here: it needs HR 0.27 or later")),
        Err(e) => return Err(e),
    };
    Ok(json!({"checkin": out.get("id"), "employee_name": out.get("employee_name"), "log_type": log_type, "log_time": out.get("log_time")}))
}
