//! Point of sale: profiles, opening and closing, fast offline-tolerant invoices with split payments, consolidation into the books.
//!
//! A register (`PosProfile`) is worked in cashier sessions (`PosOpeningEntry` → `PosClosingEntry`).
//! POS invoices are priced by the selling engine, take their stock out at once and settle
//! their tenders on the spot; closing a session consolidates them into sales invoices, credit
//! notes and one settlement entry per closing, so the books see one invoice per customer
//! instead of every receipt. Loyalty points are a ledger of their own (`LoyaltyPointEntry`).

mod buyer;
mod clock;
mod closing;
mod devices;
pub use devices::GatewayReceipts;
mod invoice;
mod keys;
mod ledger;
mod limits;
mod logic;
mod loyalty;
mod masters;
mod receipt;
mod reports;
pub mod returns;
mod session;
mod shortfall;
pub mod site;
mod snapshot;
mod stored;

pub use logic::Kind;

use ferrum_domain::reports::ReportSource;
use ferrum_domain::util::{Company, b, get, id, rows, s};
use ferrum_kernel::{Ctx, Doc, Error, HookCtx, HookRegistry, Kernel, Result, Tx};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

/// Registers this package's document hooks. Call it inside the platform's registration of the app, `hooks.app("pos",
/// …)`: it takes its own vault handle there, which signs a till's snapshot (`keys.rs`).
pub fn register(h: &mut HookRegistry) {
    let site: Arc<dyn ferrum_kernel::Site> = Arc::new(site::PosSite);
    keys::remember(&site, h.vault());
    h.register("ModeOfPayment", Arc::new(masters::ModeOfPaymentHook))
        .register("PosProfile", Arc::new(masters::PosProfileHook))
        .register("ItemBarcode", Arc::new(masters::ItemBarcodeHook))
        .register("LoyaltyPointEntry", Arc::new(masters::PointEntryHook))
        .register("PosApproval", Arc::new(masters::EngineOnly))
        .register("PosHeldSale", Arc::new(masters::HeldSaleHook))
        .register("PosRoleLimit", Arc::new(masters::RoleLimitHook))
        .register("PosOpeningEntry", Arc::new(session::OpeningHook))
        .register("PosCashMovement", Arc::new(session::CashMovementHook))
        .register("PosInvoice", Arc::new(invoice::PosInvoiceHook))
        .register("PosClosingEntry", Arc::new(closing::ClosingHook))
        .register("PosStockShortfall", Arc::new(shortfall::ShortfallHook))
        .register("PosPriceDifference", Arc::new(shortfall::DifferenceHook))
        .register("PosReceiptEvent", Arc::new(masters::EngineOnly))
        .register("PosReceiptEvent", Arc::new(receipt::ReceiptEventHook))
        .register("PosDevice", Arc::new(devices::DeviceHook))
        .register("PosDrawerEvent", Arc::new(masters::EngineOnly))
        .add_job_handler(Arc::new(devices::Fiscalise))
        .add_event_sink(Arc::new(devices::GatewayReceipts))
        .register("SalesInvoice", Arc::new(closing::ConsolidatedGuard))
        .add_site("pos", site);
}

/// This package's reports.
pub fn reports() -> Vec<Arc<dyn ReportSource>> {
    vec![Arc::new(reports::PosReports)]
}

/// Upkeep for one workspace, called by the platform as it comes due; must be idempotent and cheap.
pub async fn maintenance(k: &Kernel, tenant: Uuid) -> Result<()> {
    loyalty::expire_points(k, tenant).await?;
    snapshot::forget(k, tenant).await
}

/// POS managers (and engine contexts) may exceed cashier limits and act in anyone's session.
pub(crate) fn is_manager(ctx: &Ctx) -> bool {
    ctx.is_system || ctx.has_role("POS Manager")
}

/// A mode of payment as the register uses it.
#[derive(Debug, Clone)]
pub(crate) struct Mode {
    pub id: Uuid,
    pub name: String,
    pub kind: Kind,
    pub doc: Doc,
}

impl Mode {
    pub async fn load(k: &Kernel, ctx: &Ctx, tx: &mut Tx, mode: Uuid) -> Result<Mode> {
        let doc = get(k, ctx, tx, "ModeOfPayment", mode).await?;
        let kind = s(&doc, "mode_type").and_then(Kind::parse).ok_or_else(|| Error::invalid("mode of payment without a valid type"))?;
        Ok(Mode { id: mode, name: s(&doc, "mode_name").unwrap_or_default().to_string(), kind, doc })
    }

    /// The account this mode settles into for `co`: its row for the company, else the company's
    /// cash or bank account for those types. Credit and loyalty points have none of their own.
    pub fn account(&self, co: &Company) -> Result<Uuid> {
        let own = rows(&self.doc, "accounts").iter().find(|r| id(r, "company") == Some(co.id)).and_then(|r| id(r, "account"));
        let fallback = match self.kind {
            Kind::Cash => co.account("default_cash_account"),
            Kind::Bank => co.account("default_bank_account"),
            _ => None,
        };
        own.or(fallback).ok_or_else(|| {
            Error::invalid(format!("set the account of payment method {} for company {} (Mode of Payment → Accounts per Company)", self.name, co.name()))
        })
    }
}

/// A register profile with its payment methods.
#[derive(Debug, Clone)]
pub(crate) struct Profile {
    pub id: Uuid,
    pub doc: Doc,
    pub warehouse: Uuid,
    /// `(mode, allowed in returns)` in profile order.
    pub modes: Vec<(Mode, bool)>,
}

impl Profile {
    pub async fn load(k: &Kernel, ctx: &Ctx, tx: &mut Tx, profile: Uuid) -> Result<Profile> {
        let doc = get(k, ctx, tx, "PosProfile", profile).await?;
        let warehouse = id(&doc, "warehouse").ok_or_else(|| Error::invalid("the POS profile has no warehouse"))?;
        let mut modes = Vec::new();
        for r in rows(&doc, "payments") {
            if let Some(m) = id(&r, "mode_of_payment") {
                modes.push((Mode::load(k, ctx, tx, m).await?, b(&r, "allow_in_returns")));
            }
        }
        Ok(Profile { id: profile, doc, warehouse, modes })
    }

    pub fn mode(&self, mode: Uuid) -> Option<&(Mode, bool)> {
        self.modes.iter().find(|(m, _)| m.id == mode)
    }

    /// The drawer's cash mode: the first Cash-type payment method.
    pub fn cash_mode(&self) -> Option<&Mode> {
        self.modes.iter().map(|(m, _)| m).find(|m| m.kind == Kind::Cash)
    }

    pub fn name(&self) -> &str {
        s(&self.doc, "profile_name").unwrap_or_default()
    }

    /// Whether `email` may work this register (an empty user list admits every cashier).
    pub fn admits(&self, email: &str) -> bool {
        let users = rows(&self.doc, "users");
        users.is_empty() || users.iter().any(|u| s(u, "user").is_some_and(|x| x.eq_ignore_ascii_case(email)))
    }
}

/// `Some(decimal)` when the field holds a value (null and missing are `None`).
pub(crate) fn opt_dec(doc: &Doc, k: &str) -> Option<rust_decimal::Decimal> {
    doc.get(k).filter(|v| !v.is_null()).and_then(|v| ferrum_kernel::value::parse_decimal(v).ok())
}

pub(crate) fn rows_value(rows: Vec<Doc>) -> Value {
    Value::Array(rows.into_iter().map(Value::Object).collect())
}

/// The id of the user's session, if open, at `profile`.
pub(crate) async fn open_session(hc: &mut HookCtx<'_>, profile: Uuid, user: &str) -> Result<Option<Uuid>> {
    open_session_in(hc.tx, hc.ctx.tenant, profile, user).await
}

/// [`open_session`] outside a hook (the returns desk asks too).
pub(crate) async fn open_session_in(tx: &mut Tx, tenant: Uuid, profile: Uuid, user: &str) -> Result<Option<Uuid>> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "select id from e_pos_opening_entry where tenant_id = $1 and pos_profile = $2 and lower(\"user\") = lower($3) and docstatus = 1 and status = 'Open' limit 1",
    )
    .bind(tenant)
    .bind(profile)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found)
}

/// Loads a session, locking its row when the caller is about to change what belongs to it, and
/// checks it is open: sales, cash movements and the closing serialize on this lock, so nothing
/// can slip into a session while it is being closed.
pub(crate) async fn live_session(hc: &mut HookCtx<'_>, session: Uuid, lock: bool) -> Result<Doc> {
    let doc = hc.kernel.get_tx(&ferrum_domain::util::sys(hc.ctx), hc.tx, "PosOpeningEntry", session, lock).await?;
    if s(&doc, "status") != Some("Open") {
        return Err(Error::field(
            "pos_opening_entry",
            format!("session {} is {}; open a new session", s(&doc, "number").unwrap_or_default(), s(&doc, "status").unwrap_or("not open").to_lowercase()),
        ));
    }
    Ok(doc)
}

include!(concat!(env!("OUT_DIR"), "/packages.rs"));
include!(concat!(env!("OUT_DIR"), "/ui.rs"));

/// This app's manifest (`app.yaml`).
pub const MANIFEST: &str = include_str!("../app.yaml");

/// The manifest of the connector app with HR (`connectors/hr/app.yaml`): its package is `pos_hr`, its code this crate's
/// (`clock.rs`). It ships with Point of Sale; the app's own manifest does not list the package.
pub const HR_CONNECTOR_MANIFEST: &str = include_str!("../connectors/hr/app.yaml");

/// This app's metadata packages, embedded at build time.
pub fn packages() -> std::result::Result<Vec<ferrum_meta::Package>, ferrum_meta::MetaError> {
    ferrum_meta::catalog::load_embedded(EMBEDDED)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_register_posts_no_ledger_line_through_the_crate() {
        let files = [("session.rs", include_str!("session.rs")), ("closing.rs", include_str!("closing.rs")), ("invoice.rs", include_str!("invoice.rs"))];
        for (name, code) in files {
            for crate_call in [
                "ferrum_app_erp::ledger::{",
                "ferrum_app_erp::ledger::post",
                "ferrum_app_erp::ledger::reverse(",
                "ferrum_app_erp::ledger::allocate",
                "ferrum_app_erp::ledger::unallocate",
            ] {
                assert!(!code.contains(crate_call), "{name} still calls {crate_call}");
            }
        }
        let points: usize = files.iter().map(|(_, c)| c.matches("ferrum_app_erp::ledger::reversal_point").count()).sum();
        assert_eq!(points, 1, "the stock moves' reversal point stays, once, in invoice.rs");
        assert!(files[2].1.contains("ferrum_app_erp::ledger::reversal_point"));
    }

    #[test]
    fn the_connector_with_hr_ships_its_own_package() {
        assert!(super::HR_CONNECTOR_MANIFEST.contains("packages: [pos_hr]"), "{}", super::HR_CONNECTOR_MANIFEST);
        assert!(super::MANIFEST.contains("packages: [pos]"), "the app's own manifest does not list the connector's package");
        let names: Vec<String> = super::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
        assert!(names.contains(&"pos_hr".to_string()), "embedded with the app: {names:?}");
    }
}
