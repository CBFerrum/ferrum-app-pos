//! End-to-end POS test against a real PostgreSQL (`FERRUM_POS_TEST_DATABASE_URL`, default
//! `postgres://ferrum:ferrum@localhost:5432/ferrum_pos_test`). The database is reset first.
//!
//! A shop with two registers runs a day the way a POS client would drive the API: a cashier opens
//! a session, scans items, rings up split payments with change, offline replays, refused sales,
//! discounts, loyalty, a sale on account, a return, cash movements; a manager closes the session
//! with a cash shortage, the closing consolidates into sales invoices whose postings must equal the
//! register's totals exactly, is cancelled and redone, and a later return is consolidated against
//! the earlier invoice.

use chrono::Datelike;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
}

fn dec(v: &Value) -> Decimal {
    match v {
        Value::String(s) => Decimal::from_str(s).unwrap_or_else(|_| panic!("not a decimal: {s}")),
        Value::Number(n) => Decimal::from_str(&n.to_string()).unwrap(),
        Value::Null => Decimal::ZERO,
        other => panic!("not a decimal: {other}"),
    }
}

fn n(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn uid(doc: &Doc) -> Uuid {
    doc["id"].as_str().unwrap().parse().unwrap()
}

struct T {
    k: Arc<Kernel>,
    tenant: Uuid,
    admin: Ctx,
}

impl T {
    async fn insert(&self, ctx: &Ctx, entity: &str, v: Value) -> Doc {
        self.k.insert(ctx, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}"))
    }
    async fn submit(&self, ctx: &Ctx, entity: &str, id: Uuid) -> Doc {
        self.k.submit(ctx, entity, id, None).await.unwrap_or_else(|e| panic!("submit {entity}: {e:?}"))
    }
    /// Create and submit, as a register does for every sale.
    async fn sell(&self, ctx: &Ctx, v: Value) -> Doc {
        let d = self.insert(ctx, "PosInvoice", v).await;
        self.submit(ctx, "PosInvoice", uid(&d)).await
    }
    /// Create, then submit; returns the submit error (the draft is deleted).
    async fn refused(&self, ctx: &Ctx, v: Value) -> Error {
        let d = match self.k.insert(ctx, "PosInvoice", obj(v)).await {
            Ok(d) => d,
            Err(e) => return e,
        };
        let e = self.k.submit(ctx, "PosInvoice", uid(&d), None).await.expect_err("the sale should be refused");
        self.k.delete(&self.admin, "PosInvoice", uid(&d), None).await.expect("drop the refused draft");
        e
    }
    async fn get(&self, entity: &str, id: Uuid) -> Doc {
        self.k.get(&self.admin, entity, id, false).await.unwrap_or_else(|e| panic!("get {entity}: {e:?}"))
    }
    async fn find_one(&self, entity: &str, filters: Value) -> Doc {
        let page = self
            .k
            .list(&self.admin, entity, &ListQuery { filters: ferrum_kernel::query::parse_filters(&filters).unwrap(), ..Default::default() })
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 1, "{entity} {filters}");
        page.rows[0].clone()
    }
    async fn count(&self, sql: &str, id: Option<Uuid>) -> i64 {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string())).bind(self.tenant).bind(id).fetch_one(&mut *tx).await.unwrap()
    }
    /// Debit minus credit on an account (by name) across all postings.
    async fn gl(&self, account: &str) -> Decimal {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar(
            "select coalesce(sum(l.debit - l.credit), 0) from journal_line l join e_account a on a.tenant_id = l.tenant_id and a.id = l.account_id \
             where l.tenant_id = $1 and a.account_name = $2",
        )
        .bind(self.tenant)
        .bind(account)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
    }
    async fn stock(&self, item: Uuid, wh: Uuid) -> (Decimal, Decimal) {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_as::<_, (Decimal, Decimal)>("select qty, value from stock_balance where tenant_id = $1 and item_id = $2 and warehouse_id = $3")
            .bind(self.tenant)
            .bind(item)
            .bind(wh)
            .fetch_optional(&mut *tx)
            .await
            .unwrap()
            .unwrap_or_default()
    }
    async fn report(&self, ctx: &Ctx, name: &str, params: &[(&str, String)]) -> Value {
        let p: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        ferrum_domain::reports::run(&self.k, ctx, name, &p).await.unwrap_or_else(|e| panic!("report {name}: {e:?}"))
    }
    async fn user(&self, email: &str, role: &str) -> Ctx {
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &[role.into()], false).await.expect("user");
        self.k.load_ctx(self.tenant, id, None, "it".into()).await.expect("ctx")
    }
    /// The gate's receipts kept under `key` (an app's own key is kept as `{app}:{key}`).
    async fn receipts(&self, key: &str) -> i64 {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar("select count(*) from idempotency_key where tenant_id = $1 and key = $2")
            .bind(self.tenant)
            .bind(key)
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
    /// The answer the gate kept under `key`.
    async fn receipt(&self, key: &str) -> Option<Value> {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar("select response from idempotency_key where tenant_id = $1 and key = $2")
            .bind(self.tenant)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .unwrap()
            .flatten()
    }
    /// The entries posted for a record, reversals left out: (day, debit, credit), by day.
    async fn entries(&self, source: Uuid) -> Vec<(chrono::NaiveDate, Decimal, Decimal)> {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_as(
            "select posting_date, total_debit, total_credit from journal_entry where tenant_id = $1 and source_id = $2 and reversal_of is null \
             order by posting_date",
        )
        .bind(self.tenant)
        .bind(source)
        .fetch_all(&mut *tx)
        .await
        .unwrap()
    }
    /// The days the entries of a record were reversed on.
    async fn reversals(&self, source: Uuid) -> Vec<chrono::NaiveDate> {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar(
            "select r.posting_date from journal_entry r join journal_entry e on e.tenant_id = r.tenant_id and e.id = r.reversal_of \
             where r.tenant_id = $1 and e.source_id = $2 order by 1",
        )
        .bind(self.tenant)
        .bind(source)
        .fetch_all(&mut *tx)
        .await
        .unwrap()
    }
    /// The allocations a settling record made: (its entity, the invoice, day, amount, a reversal), in the order made.
    async fn allocations(&self, by: Uuid) -> Vec<(String, Uuid, chrono::NaiveDate, Decimal, bool)> {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_as(
            "select payment_entity, open_item_id, posting_date, amount, reversal_of is not null from allocation where tenant_id = $1 and payment_id = $2 \
             order by reversal_of is not null, created_at",
        )
        .bind(self.tenant)
        .bind(by)
        .fetch_all(&mut *tx)
        .await
        .unwrap()
    }
    /// The lines of the entries posted for a record: (account, debit, credit), by account.
    async fn lines_of(&self, source: Uuid) -> Vec<(String, Decimal, Decimal)> {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_as(
            "select a.account_name, l.debit, l.credit from journal_line l join journal_entry e on e.tenant_id = l.tenant_id and e.id = l.entry_id \
             join e_account a on a.tenant_id = l.tenant_id and a.id = l.account_id where l.tenant_id = $1 and e.source_id = $2 order by 1",
        )
        .bind(self.tenant)
        .bind(source)
        .fetch_all(&mut *tx)
        .await
        .unwrap()
    }
    /// Every journal entry balances, the trial balance balances, stock equals its accounts.
    async fn books_balance(&self, company: Uuid) {
        let tb = self.report(&self.admin, "trial_balance", &[("company", company.to_string())]).await;
        assert_eq!(tb["meta"]["balanced"], json!(true), "{}", tb["totals"]);
        let unbalanced = self
            .count("select count(*) from (select entry_id from journal_line where tenant_id = $1 and $2::uuid is null group by entry_id having sum(debit) <> sum(credit)) x", None)
            .await;
        assert_eq!(unbalanced, 0);
        let sb = self.report(&self.admin, "stock_balance", &[("company", company.to_string())]).await;
        assert_eq!(dec(&sb["totals"]["value"]), self.gl("Stock In Hand").await, "perpetual inventory: stock value equals the stock account");
    }
}

fn line(item: Uuid, qty: &str) -> Value {
    json!({"item": item.to_string(), "qty": qty})
}

fn pay(mode: &Doc, amount: &str) -> Value {
    json!({"mode_of_payment": mode["id"], "amount": amount})
}

/// What opens the test's vault: the database password of `url`, with Argon2id kept cheap for tests.
fn opener(url: &str) -> ferrum_kernel::vault::Opener {
    ferrum_kernel::vault::Opener {
        database_url: url.to_string(),
        file: "/nonexistent/root.key".into(),
        kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
        ..Default::default()
    }
}

#[test]
fn pos_end_to_end() {
    // Same runtime shape as the server: unoptimized async hook chains need more than 2 MiB.
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    let url = std::env::var("FERRUM_POS_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_pos_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 10, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists vault cascade; drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    ferrum_kernel::vault::open(&db, opener(&url), false).await.expect("the vault");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(ferrum_app_erp::packages().expect("ERP's packages"));
    // HR's packages: the till's connector with HR (pos_hr) depends on them.
    packages.extend(ferrum_app_hr::packages().expect("HR's packages"));
    packages.extend(ferrum_app_pos::packages().expect("app packages"));
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    let erp_packages: Vec<String> = ferrum_app_erp::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("erp", &[], ferrum_app_erp::register);
    hooks.own("erp", &erp_packages);
    for source in ferrum_app_erp::reports() {
        ferrum_domain::reports::add_source(source);
    }
    let pos_packages: Vec<String> = ferrum_app_pos::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("pos", &pos_packages, ferrum_app_pos::register);
    hooks.own("pos", &pos_packages);
    for source in ferrum_app_pos::reports() {
        ferrum_domain::reports::add_source(source);
    }
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: "shop".into(),
            name: "Corner Shop".into(),
            admin_email: "admin@shop.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["pos".into()],
            settings: Some(json!({"fiscal_year_start_month": 4})),
        })
        .await
        .expect("tenant");
    let session = k.login("shop", "admin@shop.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let t = T { k: k.clone(), tenant, admin };
    let a = t.admin.clone();

    // ───────────── the shop: company, tax, items with stock, registers ─────────────
    let inr = t.find_one("Currency", json!({"code": "INR"})).await;
    let company = t.insert(&a, "Company", json!({"company_name": "Corner Shop", "abbr": "CS", "default_currency": inr["id"], "round_total_to": "0.05"})).await;
    let cid = uid(&company);
    // The company comes with its current fiscal year; the shift across a month's end below can date back into the year
    // before (in a year's first month), which nothing posts into until it is made.
    let this_year = t.find_one("FiscalYear", json!({"company": cid.to_string()})).await;
    let year_start = chrono::NaiveDate::parse_from_str(this_year["start_date"].as_str().unwrap(), "%Y-%m-%d").unwrap();
    let year_before = t
        .insert(
            &a,
            "FiscalYear",
            json!({"year_name": "The year before", "company": cid.to_string(), "start_date": (year_start - chrono::Months::new(12)).to_string(),
                   "end_date": year_start.pred_opt().unwrap().to_string()}),
        )
        .await;
    let account = |name: &'static str| {
        let t = &t;
        async move { uid(&t.find_one("Account", json!({"account_name": name, "company": cid.to_string()})).await) }
    };
    let output_tax = account("Output Tax").await;
    let indirect = account("Indirect Expenses").await;
    let admin_expenses = account("Administrative Expenses").await;
    let bank = account("Primary Bank").await;
    let loyalty_account = uid(&t
        .insert(&a, "Account", json!({"account_name": "Loyalty Redemptions", "company": cid.to_string(), "parent_account": indirect.to_string(), "root_type": "Expense", "account_type": "Expense"}))
        .await);
    t.insert(
        &a,
        "TaxTemplate",
        json!({"title": "VAT 10%", "company": cid.to_string(), "kind": "Sales", "is_default": true,
               "rows": [{"charge_type": "On Net Total", "account": output_tax.to_string(), "description": "VAT 10%", "rate": "10"}]}),
    )
    .await;
    let stores = uid(&t.find_one("Warehouse", json!({"warehouse_name": "Stores", "company": cid.to_string()})).await);
    let products = t.find_one("ItemGroup", json!({"group_name": "Products"})).await;
    let nos = t.find_one("Uom", json!({"uom_name": "Nos"})).await;
    let selling = t.find_one("PriceList", json!({"price_list_name": "Standard Selling"})).await;
    let item = |code: &str, extra: Value| {
        let mut v = json!({"item_code": code, "item_name": code.to_lowercase(), "item_group": products["id"], "stock_uom": nos["id"]});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    let widget = uid(&t.insert(&a, "Item", item("WIDGET", json!({}))).await);
    let pen = uid(&t.insert(&a, "Item", item("PEN", json!({"barcode": "8901234567890"}))).await);
    let gum = uid(&t.insert(&a, "Item", item("GUM", json!({}))).await);
    let phone = uid(&t.insert(&a, "Item", item("PHONE", json!({"has_serial_no": true}))).await);
    for (it, rate) in [(widget, "100"), (pen, "9.99"), (gum, "2"), (phone, "500")] {
        t.insert(&a, "ItemPrice", json!({"item": it.to_string(), "price_list": selling["id"], "rate": rate, "valid_from": "2020-01-01"})).await;
    }
    let opening = t
        .insert(
            &a,
            "StockEntry",
            json!({"company": cid.to_string(), "purpose": "Opening Stock", "items": [
                {"item": widget.to_string(), "qty": "50", "basic_rate": "60", "target_warehouse": stores.to_string()},
                {"item": pen.to_string(), "qty": "100", "basic_rate": "4", "target_warehouse": stores.to_string()},
                {"item": gum.to_string(), "qty": "5", "basic_rate": "1", "target_warehouse": stores.to_string()},
                {"item": phone.to_string(), "qty": "2", "basic_rate": "300", "serial_no": "SN-1\nSN-2", "target_warehouse": stores.to_string()}]}),
        )
        .await;
    t.submit(&a, "StockEntry", uid(&opening)).await;

    let mode = |name: &'static str| {
        let t = &t;
        async move { t.find_one("ModeOfPayment", json!({"mode_name": name})).await }
    };
    let (cash, card, credit, points) = (mode("Cash").await, mode("Card").await, mode("Credit").await, mode("Loyalty Points").await);
    let walk_in = uid(&t.find_one("Customer", json!({"customer_name": "Walk-in Customer"})).await);
    let payments = json!([
        {"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true},
        {"mode_of_payment": card["id"], "allow_in_returns": true},
        {"mode_of_payment": credit["id"], "allow_in_returns": true},
        {"mode_of_payment": points["id"], "allow_in_returns": true}]);
    let counter1 = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Counter 1", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
                   "customer": walk_in.to_string(), "invoice_prefix": "c1", "payments": payments, "write_off_limit": "0.10",
                   "allow_discount_change": true, "max_discount": "10"}),
        )
        .await);
    let counter2 = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Counter 2", "company": cid.to_string(), "warehouse": stores.to_string(), "customer": walk_in.to_string(),
                   "invoice_prefix": "C2", "payments": payments, "allow_negative_stock": true}),
        )
        .await);
    t.insert(&a, "ItemBarcode", json!({"barcode": "BOX-WIDGET", "item": widget.to_string(), "qty": "2"})).await;

    // ───────────── the snapshot: what a till prices offline with ─────────────
    let req = ferrum_kernel::SiteRequest {
        tenant,
        user: Some(a.clone()),
        method: "GET".into(),
        path: "/snapshot".into(),
        query: json!({"profile": counter1.to_string()}).as_object().cloned().unwrap(),
        headers: Default::default(),
        body: vec![],
        client_ip: "it".into(),
    };
    let snapshot = |req: ferrum_kernel::SiteRequest| {
        let k = t.k.clone();
        async move { ferrum_kernel::Site::handle(&ferrum_app_pos::site::PosSite, &k, req).await.map(|r| serde_json::from_slice::<Value>(&r.body).expect("JSON")) }
    };
    let book = snapshot(req.clone()).await.expect("snapshot");
    let shown = |item: Uuid| book["catalog"].as_array().unwrap().iter().find(|i| i["id"] == json!(item.to_string())).cloned().expect("in the catalog");
    let price = |item: Uuid| book["prices"].as_array().unwrap().iter().find(|p| p["item"] == json!(item.to_string())).cloned().expect("priced");
    assert_eq!(book["catalog"].as_array().unwrap().len(), 4, "{book}");
    assert_eq!((dec(&price(pen)["rate"]), shown(pen)["barcode"].clone()), (n("9.99"), json!("8901234567890")));
    assert!(book["barcodes"].as_array().unwrap().iter().any(|b| b["barcode"] == json!("BOX-WIDGET")), "{book}");
    assert_eq!(book["truncated"], json!(false));
    // The till's pricing, from the snapshot, totals a cart exactly as the server does.
    let basket = json!({"snapshot": book.clone(), "basket": {"lines": [{"item": pen.to_string(), "qty": "3"}, {"item": widget.to_string(), "qty": "2"}],
                                                             "at": format!("{} 12:00", a.today())}});
    let offline: Value = serde_json::from_str(&ferrum_erp_pricing::price_json(&basket.to_string())).expect("priced");
    let online =
        t.k.preview(
            &a,
            "PosInvoice",
            obj(json!({"pos_profile": counter1.to_string(), "items": [{"item": pen.to_string(), "qty": "3"}, {"item": widget.to_string(), "qty": "2"}]})),
        )
        .await
        .expect("server totals");
    let dec = |v: &Value| v.as_str().unwrap().parse::<rust_decimal::Decimal>().unwrap();
    let till = &offline["totals"];
    assert_eq!((dec(&till["grand_total"]), dec(&till["rounded_total"])), (dec(&online["grand_total"]), dec(&online["rounded_total"])), "{offline} {online:?}");
    assert_eq!(dec(&till["rounded_total"]), rust_decimal::Decimal::new(25295, 2), "3 × 9.99 + 2 × 100 = 229.97, VAT 10% 23.00, 252.97 → 252.95");
    // An item without a price in the register's price list is left out (sold online only), and named.
    let unpriced = uid(&t.insert(&a, "Item", item("NOPRICE", json!({}))).await);
    let again = snapshot(req.clone()).await.expect("snapshot");
    assert_eq!(again["catalog"].as_array().unwrap().len(), 4, "{again}");
    assert_eq!(again["unpriced"][0]["id"], json!(unpriced.to_string()), "{again}");
    t.k.update(&a, "Item", unpriced, obj(json!({"disabled": true})), None).await.expect("disable it again");
    let refused = ferrum_kernel::SiteRequest { query: json!({"profile": "nonsense"}).as_object().cloned().unwrap(), ..req.clone() };
    assert!(snapshot(refused).await.is_err(), "a register is required");
    let clash = t.k.insert(&a, "ItemBarcode", obj(json!({"barcode": "8901234567890", "item": widget.to_string()}))).await;
    assert!(matches!(clash, Err(Error::Validation(ref e)) if e.iter().any(|f| f.field == "barcode")), "a scan must find one item: {clash:?}");
    t.insert(
        &a,
        "LoyaltyProgram",
        json!({"program_name": "Rewards", "company": cid.to_string(), "conversion_factor": "0.5", "expiry_days": 365, "expense_account": loyalty_account.to_string(),
               "tiers": [{"tier_name": "Base", "min_spent": "0", "collection_factor": "10"}, {"tier_name": "Silver", "min_spent": "100", "collection_factor": "5"}]}),
    )
    .await;
    let alice = uid(&t.insert(&a, "Customer", json!({"customer_name": "Alice"})).await);
    let bob = uid(&t.insert(&a, "Customer", json!({"customer_name": "Bob"})).await);
    let carol = uid(&t.insert(&a, "Customer", json!({"customer_name": "Carol", "credit_limit": "5"})).await);

    let cashier = t.user("cashier@shop.test", "Cashier").await;
    let manager = t.user("manager@shop.test", "POS Manager").await;
    let other = t.user("other@shop.test", "Cashier").await;

    // ───────────── opening the session ─────────────
    let open = t
        .insert(
            &cashier,
            "PosOpeningEntry",
            json!({"pos_profile": counter1.to_string(), "balance_details": [{"mode_of_payment": cash["id"], "opening_amount": "500"}]}),
        )
        .await;
    assert_eq!(open["user"], json!("cashier@shop.test"));
    let s1 = uid(&t.submit(&cashier, "PosOpeningEntry", uid(&open)).await);
    assert_eq!(t.get("PosOpeningEntry", s1).await["status"], json!("Open"));
    let twice = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter1.to_string()})).await;
    let twice = t.k.submit(&cashier, "PosOpeningEntry", uid(&twice), None).await;
    assert!(matches!(twice, Err(Error::Invalid(ref m)) if m.contains("already has an open session")), "{twice:?}");
    let for_someone = t.k.insert(&cashier, "PosOpeningEntry", obj(json!({"pos_profile": counter2.to_string(), "user": "other@shop.test"}))).await;
    assert!(for_someone.is_err(), "only a manager opens sessions for others");

    // ───────────── scanning ─────────────
    let scan = |code: &'static str| {
        let (t, cashier) = (&t, &cashier);
        async move { t.report(cashier, "pos_item_lookup", &[("pos_profile", counter1.to_string()), ("code", code.to_string())]).await["rows"].clone() }
    };
    let box_scan = scan("BOX-WIDGET").await;
    assert_eq!(box_scan[0]["item"], json!(widget.to_string()));
    assert_eq!((dec(&box_scan[0]["qty"]), dec(&box_scan[0]["rate"]), dec(&box_scan[0]["actual_qty"])), (n("2"), n("100"), n("50")));
    let pen_scan = scan("8901234567890").await;
    assert_eq!((pen_scan[0]["item_code"].clone(), dec(&pen_scan[0]["qty"]), dec(&pen_scan[0]["rate"])), (json!("PEN"), n("1"), n("9.99")));
    assert_eq!(scan("GUM").await[0]["item"], json!(gum.to_string()), "item codes scan too");
    assert_eq!(scan("NOPE").await.as_array().unwrap().len(), 0);
    let search = t.report(&cashier, "pos_item_lookup", &[("pos_profile", counter1.to_string()), ("search", "pe".into())]).await;
    assert!(search["rows"].as_array().unwrap().iter().any(|r| r["item_code"] == json!("PEN")));

    // ───────────── a split payment with change, created offline-safe ─────────────
    let sale_id = Uuid::now_v7();
    let sale_a = json!({"id": sale_id.to_string(), "pos_profile": counter1.to_string(), "posting_time": "10:15:00",
        "items": [line(widget, "2"), line(pen, "1")], "payments": [pay(&card, "100"), pay(&cash, "150")]});
    let key = sale_id.to_string();
    let (draft, replayed) = t.k.insert_idempotent(&cashier, "PosInvoice", obj(sale_a.clone()), &key, "h-sale-a").await.expect("create");
    assert!(!replayed);
    let (again, replayed) = t.k.insert_idempotent(&cashier, "PosInvoice", obj(sale_a.clone()), &key, "h-sale-a").await.expect("replay");
    assert!(replayed, "an offline replay returns the original");
    assert_eq!(again["id"], draft["id"]);
    // After the idempotency window the client-generated id still refuses a second sale.
    let late = t.k.insert(&cashier, "PosInvoice", obj(sale_a.clone())).await;
    assert!(matches!(late, Err(Error::Conflict(_))), "{late:?}");
    assert_eq!(t.count("select count(*) from e_pos_invoice where tenant_id = $1 and id = $2", Some(sale_id)).await, 1);
    assert_eq!(dec(&draft["net_total"]), n("209.99"));
    assert_eq!(dec(&draft["total_taxes"]), n("21.00"));
    assert_eq!((dec(&draft["grand_total"]), dec(&draft["rounded_total"])), (n("230.99"), n("231.00")), "cash rounding to 0.05");
    assert_eq!((dec(&draft["paid_amount"]), dec(&draft["change_amount"])), (n("250"), n("19")));
    assert_eq!(draft["cashier"], json!("cashier@shop.test"));
    assert_eq!(draft["pos_opening_entry"], json!(s1.to_string()), "the cashier's open session is found");
    let cogs_before = t.gl("Cost of Goods Sold").await;
    let sale_a = t.submit(&cashier, "PosInvoice", sale_id).await;
    assert_eq!(sale_a["status"], json!("Paid"));
    assert!(sale_a["number"].as_str().unwrap().starts_with("C1-"), "numbered per register: {}", sale_a["number"]);
    assert_eq!(t.stock(widget, stores).await.0, n("48"), "stock leaves at once");
    assert_eq!(t.stock(pen, stores).await.0, n("99"));
    assert_eq!(t.gl("Cost of Goods Sold").await - cogs_before, n("124"), "valued like a delivery: 2 × 60 + 4");
    assert_eq!(t.gl("Sales").await, Decimal::ZERO, "revenue waits for the closing");
    let resubmit = t.k.submit(&cashier, "PosInvoice", sale_id, None).await;
    assert!(resubmit.is_err(), "a replayed submit cannot sell twice");

    // ───────────── refusals ─────────────
    let simple = |items: Value, pays: Value| json!({"pos_profile": counter1.to_string(), "items": items, "payments": pays});
    let short = t.refused(&cashier, simple(json!([line(widget, "1")]), json!([pay(&cash, "50")]))).await;
    assert!(matches!(short, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("insufficient"))), "{short:?}");
    let over = t.refused(&cashier, simple(json!([line(widget, "1")]), json!([pay(&card, "120")]))).await;
    assert!(matches!(over, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("only cash can be overpaid"))), "{over:?}");
    let too_many =
        t.refused(&cashier, simple(json!([{"item": phone.to_string(), "qty": "3", "serial_no": "SN-1\nSN-2\nSN-3"}]), json!([pay(&card, "1650")]))).await;
    assert!(matches!(too_many, Error::Invalid(ref m) if m.contains("not enough stock")), "{too_many:?}");
    let early =
        t.k.insert(&cashier, "PosInvoice", obj(json!({"pos_profile": counter1.to_string(), "posting_date": "2020-01-01", "items": [line(pen, "1")]}))).await;
    assert!(matches!(early, Err(Error::Validation(ref e)) if e.iter().any(|f| f.field == "posting_date")), "outside the session: {early:?}");
    let not_mine =
        t.k.insert(&other, "PosInvoice", obj(json!({"pos_profile": counter1.to_string(), "pos_opening_entry": s1.to_string(), "items": [line(pen, "1")]})))
            .await;
    assert!(matches!(not_mine, Err(Error::Forbidden(_))), "{not_mine:?}");
    let walk_in_credit = t.k.insert(&cashier, "PosInvoice", obj(simple(json!([line(pen, "1")]), json!([pay(&credit, "11")])))).await;
    assert!(walk_in_credit.is_err(), "the walk-in customer cannot buy on account");
    let carol_sale = json!({"pos_profile": counter1.to_string(), "customer": carol.to_string(), "items": [line(pen, "1")], "payments": [pay(&credit, "11")]});
    let limit = t.refused(&cashier, carol_sale).await;
    assert!(matches!(limit, Error::Invalid(ref m) if m.contains("credit limit")), "{limit:?}");

    // ───────────── discounts and prices ─────────────
    let mut fifteen = simple(json!([{"item": widget.to_string(), "qty": "1", "discount_percent": "15"}]), json!([pay(&cash, "93.50")]));
    let refused = t.k.insert(&cashier, "PosInvoice", obj(fifteen.clone())).await;
    assert!(matches!(refused, Err(Error::Validation(ref e)) if e.iter().any(|f| f.message.contains("exceeds the 10% allowed"))), "{refused:?}");
    let repriced = t.k.insert(&cashier, "PosInvoice", obj(simple(json!([{"item": widget.to_string(), "qty": "1", "manual_rate": "80"}]), json!([])))).await;
    assert!(matches!(repriced, Err(Error::Validation(ref e)) if e.iter().any(|f| f.field == "manual_rate")), "{repriced:?}");
    let ten = t.sell(&cashier, simple(json!([{"item": widget.to_string(), "qty": "1", "discount_percent": "10"}]), json!([pay(&card, "99")]))).await;
    assert_eq!(dec(&ten["rounded_total"]), n("99"));
    fifteen["pos_opening_entry"] = json!(s1.to_string());
    let by_manager = t.sell(&manager, fifteen).await;
    assert_eq!(dec(&by_manager["rounded_total"]), n("93.50"), "a POS manager may give more");
    assert_eq!(by_manager["cashier"], json!("cashier@shop.test"));

    // ───────────── write-off, loyalty, a sale on account ─────────────
    let small = t.sell(&cashier, simple(json!([line(pen, "1")]), json!([pay(&cash, "10.95")]))).await;
    assert_eq!((dec(&small["rounded_total"]), dec(&small["write_off_amount"])), (n("11.00"), n("0.05")));
    let alice_1 = t
        .sell(
            &cashier,
            json!({"pos_profile": counter1.to_string(), "customer": alice.to_string(), "items": [line(widget, "1")], "payments": [pay(&cash, "110")]}),
        )
        .await;
    assert_eq!(alice_1["loyalty_points_earned"], json!(11), "110 at one point per 10");
    let greedy =
        t.k.insert(
            &cashier,
            "PosInvoice",
            obj(json!({"pos_profile": counter1.to_string(), "customer": alice.to_string(), "items": [line(pen, "1")],
                       "payments": [{"mode_of_payment": points["id"], "loyalty_points": 30}]})),
        )
        .await
        .unwrap();
    let greedy = t.k.submit(&cashier, "PosInvoice", uid(&greedy), None).await;
    assert!(greedy.is_err(), "30 points are not available: {greedy:?}");
    let drafts: Vec<Uuid> =
        t.k.list(&t.admin, "PosInvoice", &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"docstatus": 0})).unwrap(), ..Default::default() })
            .await
            .unwrap()
            .rows
            .iter()
            .map(uid)
            .collect();
    for d in drafts {
        t.k.delete(&t.admin, "PosInvoice", d, None).await.unwrap();
    }
    let alice_2 = t
        .sell(
            &cashier,
            json!({"pos_profile": counter1.to_string(), "customer": alice.to_string(), "items": [line(pen, "1")],
                   "payments": [{"mode_of_payment": points["id"], "loyalty_points": 4}, pay(&cash, "9")]}),
        )
        .await;
    assert_eq!(dec(&alice_2["payments"][0]["amount"]), n("2"), "4 points at 0.5");
    assert_eq!(alice_2["loyalty_points_earned"], json!(1), "9 paid at the silver rate of one point per 5");
    let alice_points = t.count("select coalesce(sum(points), 0)::bigint from e_loyalty_point_entry where tenant_id = $1 and customer = $2", Some(alice)).await;
    assert_eq!(alice_points, 11 - 4 + 1);
    let on_account = t
        .sell(&cashier, json!({"pos_profile": counter1.to_string(), "customer": bob.to_string(), "items": [line(pen, "1")], "payments": [pay(&credit, "11")]}))
        .await;
    assert_eq!(on_account["status"], json!("Unpaid"));

    // ───────────── negative stock where the register allows it ─────────────
    let s2 = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter2.to_string()})).await;
    let s2 = uid(&t.submit(&cashier, "PosOpeningEntry", uid(&s2)).await);
    let gum_sale = t.sell(&cashier, json!({"pos_profile": counter2.to_string(), "items": [line(gum, "8")], "payments": [pay(&cash, "17.60")]})).await;
    assert_eq!(gum_sale["number"].as_str().unwrap().split('-').next(), Some("C2"));
    assert_eq!(t.stock(gum, stores).await.0, n("-3"));

    // ───────────── two tills offline sell the last one (FEO-026) ─────────────
    let mints = uid(&t.insert(&a, "Item", item("MINTS", json!({}))).await);
    t.insert(&a, "ItemPrice", json!({"item": mints.to_string(), "price_list": selling["id"], "rate": "3", "valid_from": "2020-01-01"})).await;
    let last = t
        .insert(&a, "StockEntry", json!({"company": cid.to_string(), "purpose": "Opening Stock", "items": [{"item": mints.to_string(), "qty": "1", "basic_rate": "1", "target_warehouse": stores.to_string()}]}))
        .await;
    t.submit(&a, "StockEntry", uid(&last)).await;
    let till_sale = |key: Uuid, offline: bool| json!({"id": key.to_string(), "pos_profile": counter1.to_string(), "items": [line(mints, "1")], "payments": [pay(&cash, "3.30")], "sold_offline": offline});
    // Online, the register sells only what it has.
    let online = t.refused(&cashier, json!({"pos_profile": counter1.to_string(), "items": [line(mints, "2")], "payments": [pay(&cash, "6.60")]})).await;
    assert!(matches!(online, Error::Invalid(ref m) if m.contains("not enough stock")), "{online:?}");
    // Two tills, both offline, each sold the last packet; they arrive one after the other, each under its key.
    let send = |key: Uuid| {
        let (k, cashier, body) = (t.k.clone(), cashier.clone(), obj(till_sale(key, true)));
        async move { k.insert_idempotent_with(&cashier, "PosInvoice", body, &format!("till.{key}"), &format!("till.{key}"), true).await }
    };
    let (first, second) = (Uuid::now_v7(), Uuid::now_v7());
    send(first).await.expect("the first arrives");
    let (b, again) = send(second).await.expect("the second arrives too: the goods are gone and paid for");
    assert!(!again && b["docstatus"] == json!(1), "{b:?}");
    assert_eq!(t.stock(mints, stores).await.0, n("-1"), "the warehouse shows what left it");
    let shortfalls = |status: &'static str| {
        let t = &t;
        async move {
            t.k.list(
                &t.admin,
                "PosStockShortfall",
                &ferrum_kernel::ListQuery { filters: vec![ferrum_kernel::query::Filter::eq("status", status)], ..Default::default() },
            )
            .await
            .unwrap()
            .rows
        }
    };
    let open = shortfalls("Open").await;
    assert_eq!(open.len(), 1, "one shortfall, the second sale's: {open:?}");
    assert_eq!((open[0]["pos_invoice"].as_str(), dec(&open[0]["qty_short"])), (Some(second.to_string().as_str()), n("1")));
    // Sent again (its answer lost), nothing is sold or recorded twice.
    let (_, again) = send(second).await.expect("the same answer");
    assert!(again, "a receipt");
    assert_eq!((shortfalls("Open").await.len(), t.stock(mints, stores).await.0), (1, n("-1")), "no second effect");
    // Put right by a manager, who says how; not by a cashier.
    let sid: Uuid = open[0]["id"].as_str().unwrap().parse().unwrap();
    assert!(t.k.run_action(&cashier, "PosStockShortfall", sid, "resolve", json!({"resolution": "found it"})).await.is_err(), "a cashier does not");
    assert!(t.k.run_action(&manager, "PosStockShortfall", sid, "resolve", json!({"resolution": " "})).await.is_err(), "it says how");
    t.k.run_action(&manager, "PosStockShortfall", sid, "resolve", json!({"resolution": "Counted: a box was in the back store, moved in"}))
        .await
        .expect("put right");
    let done = t.get("PosStockShortfall", sid).await;
    assert_eq!((done["status"].as_str(), done["resolved_by"].as_str()), (Some("Put Right"), Some("manager@shop.test")));
    // A register that refuses such sales refuses them, as online.
    t.k.update(&a, "PosProfile", counter1, obj(json!({"offline_shortfall": "Refuse"})), None).await.expect("refuse");
    let refused_offline = t.refused(&cashier, till_sale(Uuid::now_v7(), true)).await;
    assert!(matches!(refused_offline, Error::Invalid(ref m) if m.contains("not enough stock")), "{refused_offline:?}");
    t.k.update(&a, "PosProfile", counter1, obj(json!({"offline_shortfall": "Record and reconcile"})), None).await.expect("back");
    // Voided, both give their cash and their packet back; what was put right stays on record.
    for sale in [first, second] {
        t.k.cancel(&manager, "PosInvoice", sale, None).await.expect("voided");
    }
    assert_eq!(t.stock(mints, stores).await.0, n("1"));

    // ───────────── a return ─────────────
    let ret = |qty: &str, refund: Value| {
        json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": sale_id.to_string(),
               "items": [{"item": widget.to_string(), "qty": qty}], "payments": refund})
    };
    let excess = t.refused(&cashier, ret("-3", json!([pay(&cash, "-330")]))).await;
    assert!(matches!(excess, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("can still come back"))), "{excess:?}");
    let as_credit = t
        .refused(
            &cashier,
            json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": alice_1["id"], "items": [line(widget, "-1")],
                   "payments": [pay(&credit, "-110")]}),
        )
        .await;
    assert!(
        matches!(as_credit, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("paid in full"))),
        "cash paid, so no refund on account: {as_credit:?}"
    );
    let widget_value = t.stock(widget, stores).await.1;
    let returned = t.sell(&cashier, ret("-1", json!([pay(&cash, "-110")]))).await;
    assert_eq!((returned["status"].clone(), dec(&returned["rounded_total"])), (json!("Return"), n("-110")));
    assert_eq!(t.stock(widget, stores).await.1 - widget_value, n("60"), "back at the cost it left at");
    assert_eq!(dec(&returned["items"][0]["price_list_rate"]), n("100"), "priced from the sale");
    let still = t.refused(&cashier, ret("-2", json!([pay(&cash, "-220")]))).await;
    assert!(matches!(still, Error::Validation(_)), "one widget of two already came back: {still:?}");

    // ───────────── a void before closing ─────────────
    let void = t.sell(&cashier, simple(json!([line(pen, "2")]), json!([pay(&cash, "22")]))).await;
    let denied = t.k.cancel(&cashier, "PosInvoice", uid(&void), None).await;
    assert!(matches!(denied, Err(Error::Forbidden(_))), "cashiers cannot void: {denied:?}");
    let pen_before = t.stock(pen, stores).await.0;
    t.k.cancel(&manager, "PosInvoice", uid(&void), None).await.expect("manager voids");
    assert_eq!(t.stock(pen, stores).await.0 - pen_before, n("2"));

    // ───────────── cash in and out of the drawer ─────────────
    let float = t
        .insert(
            &cashier,
            "PosCashMovement",
            json!({"pos_opening_entry": s1.to_string(), "movement_type": "Cash In", "amount": "50", "account": bank.to_string(), "reason": "Float top-up"}),
        )
        .await;
    t.submit(&cashier, "PosCashMovement", uid(&float)).await;
    let petty = t
        .insert(&cashier, "PosCashMovement", json!({"pos_opening_entry": s1.to_string(), "movement_type": "Cash Out", "amount": "20", "account": admin_expenses.to_string(), "reason": "Milk for the staff room"}))
        .await;
    t.submit(&cashier, "PosCashMovement", uid(&petty)).await;

    // ───────────── X report, then closing with a shortage ─────────────
    let x = t.report(&cashier, "pos_sales_summary", &[("company", cid.to_string()), ("pos_opening_entry", s1.to_string())]).await;
    assert_eq!(x["meta"]["session"]["report"], json!("X"));
    let recon = x["meta"]["session"]["reconciliation"].as_array().unwrap().clone();
    let expected_cash = dec(&recon.iter().find(|r| r["mode_of_payment"] == json!("Cash")).unwrap()["expected"]);
    // 500 float + 131 + 93.50 + 10.95 + 110 + 9 - 110 refund + 50 - 20 (the void gave its cash back).
    assert_eq!(expected_cash, n("774.45"));
    let sales = [&sale_a, &ten, &by_manager, &small, &alice_1, &alice_2, &on_account, &returned];
    let net: Decimal = sales.iter().map(|s| dec(&s["net_total"])).sum();
    let taxes: Decimal = sales.iter().map(|s| dec(&s["total_taxes"])).sum();
    let rounding: Decimal = sales.iter().map(|s| dec(&s["rounding_adjustment"])).sum();

    let closing = t
        .insert(
            &cashier,
            "PosClosingEntry",
            json!({"pos_opening_entry": s1.to_string(), "payments": [{"mode_of_payment": card["id"], "closing_amount": "199"}],
                   "denominations": [{"denomination": "500", "count": 1}, {"denomination": "100", "count": 2}, {"denomination": "50", "count": 1},
                                     {"denomination": "20", "count": 1}, {"denomination": "2", "count": 1}, {"denomination": "0.05", "count": 9}]}),
        )
        .await;
    let cash_row = closing["payments"].as_array().unwrap().iter().find(|r| r["mode_of_payment"] == cash["id"]).unwrap().clone();
    assert_eq!((dec(&cash_row["expected_amount"]), dec(&cash_row["closing_amount"]), dec(&cash_row["difference"])), (n("774.45"), n("772.45"), n("-2")));
    let refused = t.k.submit(&cashier, "PosClosingEntry", uid(&closing), None).await;
    assert!(matches!(refused, Err(Error::Forbidden(_))), "a manager closes: {refused:?}");
    let draft_left = t.insert(&cashier, "PosInvoice", simple(json!([line(pen, "1")]), json!([pay(&cash, "11")]))).await;
    let blocked = t.k.submit(&manager, "PosClosingEntry", uid(&closing), None).await;
    assert!(matches!(blocked, Err(Error::Invalid(ref m)) if m.contains("unfinished")), "{blocked:?}");
    t.k.delete(&cashier, "PosInvoice", uid(&draft_left), None).await.expect("drop the held sale");

    let moves_before = t.count("select count(*) from stock_move where tenant_id = $1 and $2::uuid is null", None).await;
    let closed = t.submit(&manager, "PosClosingEntry", uid(&closing)).await;
    let c1 = uid(&closed);
    let check_consolidation = |closing: Uuid| {
        let t = &t;
        async move {
            let made =
                t.count("select count(distinct consolidated_invoice) from e_pos_invoice where tenant_id = $1 and pos_closing_entry = $2", Some(closing)).await;
            assert_eq!(made, 4, "walk-in sales, Alice's sales, Bob's sale on account, the walk-in credit note");
            assert_eq!(t.gl("Sales").await, -net, "revenue equals the register's net sales");
            assert_eq!(t.gl("Output Tax").await, -taxes, "tax equals the register's taxes");
            assert_eq!(t.gl("Debtors").await, n("11"), "only Bob's sale on account stays receivable");
            assert_eq!(t.gl("Loyalty Redemptions").await, n("2"), "redeemed points");
            // Cash: takings net of change and refunds, float in, petty cash out, the shortage.
            assert_eq!(t.gl("Cash").await, n("774.45") - n("500") - n("2"));
            assert_eq!(t.gl("Primary Bank").await, n("100") + n("99") - n("50"), "card takings less the float taken from the bank");
            assert_eq!(t.gl("Round Off").await, -rounding + n("0.05") + n("2"), "cash rounding, the write-off and the shortage");
            assert_eq!(t.count("select count(*) from stock_move where tenant_id = $1 and $2::uuid is null", None).await, moves_before, "no stock moved twice");
            t.books_balance(cid).await;
        }
    };
    check_consolidation(c1).await;
    assert_eq!(t.get("PosOpeningEntry", s1).await["status"], json!("Closed"));
    let sale_a_now = t.get("PosInvoice", sale_id).await;
    assert_eq!(sale_a_now["status"], json!("Consolidated"));
    let si = t.get("SalesInvoice", sale_a_now["consolidated_invoice"].as_str().unwrap().parse().unwrap()).await;
    assert_eq!(si["status"], json!("Paid"));
    assert_eq!(
        dec(&si["rounded_total"]),
        dec(&sale_a["rounded_total"]) + dec(&ten["rounded_total"]) + dec(&by_manager["rounded_total"]) + dec(&small["rounded_total"])
    );
    let bob_si = t.get("SalesInvoice", t.get("PosInvoice", uid(&on_account)).await["consolidated_invoice"].as_str().unwrap().parse().unwrap()).await;
    assert_eq!((bob_si["status"].clone(), dec(&bob_si["outstanding_amount"])), (json!("Unpaid"), n("11")));

    let after =
        t.k.insert(&cashier, "PosInvoice", obj(json!({"pos_profile": counter1.to_string(), "pos_opening_entry": s1.to_string(), "items": [line(pen, "1")]})))
            .await;
    assert!(matches!(after, Err(Error::Validation(ref e)) if e.iter().any(|f| f.message.contains("closed"))), "{after:?}");
    let void_late = t.k.cancel(&manager, "PosInvoice", uid(&ten), None).await;
    assert!(matches!(void_late, Err(Error::Invalid(ref m)) if m.contains("consolidated")), "{void_late:?}");
    let z = t.report(&manager, "pos_sales_summary", &[("company", cid.to_string()), ("pos_opening_entry", s1.to_string())]).await;
    assert_eq!(z["meta"]["session"]["report"], json!("Z"));
    assert!(z["meta"]["session"]["reconciliation"].as_array().unwrap().iter().all(|r| r["mode"].is_string()), "a till matches rows to methods by id");
    let rec = t.report(&manager, "pos_payment_reconciliation", &[("company", cid.to_string())]).await;
    assert_eq!(dec(&rec["totals"]["difference"]), n("-2"));

    // ───────────── undo the closing and close again ─────────────
    t.k.cancel(&manager, "PosClosingEntry", c1, None).await.expect("cancel the closing");
    assert_eq!(t.gl("Sales").await, Decimal::ZERO, "consolidation reversed");
    assert_eq!(t.gl("Debtors").await, Decimal::ZERO);
    assert_eq!(t.gl("Cash").await, n("30"), "only the cash movements stay booked: 50 in, 20 out");
    assert_eq!(t.get("PosOpeningEntry", s1).await["status"], json!("Open"));
    assert_eq!(t.get("PosInvoice", sale_id).await["status"], json!("Paid"));
    assert_eq!(t.get("PosInvoice", uid(&on_account)).await["status"], json!("Unpaid"));
    t.books_balance(cid).await;
    let again = t
        .insert(
            &manager,
            "PosClosingEntry",
            json!({"pos_opening_entry": s1.to_string(), "payments": [{"mode_of_payment": cash["id"], "closing_amount": "772.45"}]}),
        )
        .await;
    let c2 = uid(&t.submit(&manager, "PosClosingEntry", uid(&again)).await);
    check_consolidation(c2).await;

    // ───────────── next day's session: a return of an already consolidated sale ─────────────
    let s3 = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter1.to_string()})).await;
    let s3 = uid(&t.submit(&cashier, "PosOpeningEntry", uid(&s3)).await);
    let late_return = t
        .sell(
            &cashier,
            json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": sale_id.to_string(),
                   "items": [{"item": pen.to_string(), "qty": "-1"}], "payments": [pay(&cash, "-11")]}),
        )
        .await;
    assert_eq!(dec(&late_return["rounded_total"]), n("-11.00"), "9.99 + 1.00 tax, rounded like the sale");
    // Loyalty through returns and voids: earn 4 at silver, a return takes 2 back, voiding the
    // return gives them back, voiding the sale takes its 4.
    let alice_points = || t.count("select coalesce(sum(points), 0)::bigint from e_loyalty_point_entry where tenant_id = $1 and customer = $2", Some(alice));
    let x = t
        .sell(&cashier, json!({"pos_profile": counter1.to_string(), "customer": alice.to_string(), "items": [line(pen, "2")], "payments": [pay(&cash, "22")]}))
        .await;
    assert_eq!((x["loyalty_points_earned"].clone(), alice_points().await), (json!(4), 12));
    let r1 = t
        .sell(
            &cashier,
            json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": x["id"], "items": [line(pen, "-1")], "payments": [pay(&cash, "-11")]}),
        )
        .await;
    assert_eq!(alice_points().await, 10, "half the sale came back, half its points go");
    let blocked_void = t.k.cancel(&manager, "PosInvoice", uid(&x), None).await;
    assert!(matches!(blocked_void, Err(Error::Invalid(ref m)) if m.contains("return")), "{blocked_void:?}");
    t.k.cancel(&manager, "PosInvoice", uid(&r1), None).await.expect("void the return");
    assert_eq!(alice_points().await, 12);
    t.k.cancel(&manager, "PosInvoice", uid(&x), None).await.expect("void the sale");
    assert_eq!(alice_points().await, 8);
    // A return of a sale paid partly with points refunds the points as points, the rest in cash.
    let points_back = json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": alice_2["id"], "items": [line(pen, "-1")]});
    let mut all_cash = points_back.clone();
    all_cash["payments"] = json!([pay(&cash, "-11")]);
    let cashed = t.refused(&cashier, all_cash).await;
    assert!(matches!(cashed, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("at most 9"))), "points never come back as cash: {cashed:?}");
    let mut split = points_back;
    split["payments"] = json!([{"mode_of_payment": points["id"], "loyalty_points": 4}, pay(&cash, "-9")]);
    let r2 = t.sell(&cashier, split).await;
    assert_eq!(dec(&r2["payments"][0]["amount"]), n("-2"));
    assert_eq!(alice_points().await, 8 - 1 + 4, "the point earned on the sale goes, the 4 redeemed come back");
    let close3 = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": s3.to_string()})).await;
    t.submit(&manager, "PosClosingEntry", uid(&close3)).await;
    let cn = t.get("SalesInvoice", t.get("PosInvoice", uid(&late_return)).await["consolidated_invoice"].as_str().unwrap().parse().unwrap()).await;
    assert_eq!(cn["is_return"], json!(true));
    assert_eq!(cn["return_against"], t.get("PosInvoice", sale_id).await["consolidated_invoice"], "against the invoice that consolidated the sale");
    assert_eq!(dec(&cn["rounded_total"]), n("-11"));
    let blocked = t.k.cancel(&manager, "PosClosingEntry", c2, None).await;
    assert!(matches!(blocked, Err(Error::Invalid(ref m)) if m.contains("cancel it first")), "a later credit note depends on it: {blocked:?}");
    assert_eq!(t.gl("Loyalty Redemptions").await, Decimal::ZERO, "the refunded points undo the redemption");
    let bob_now: Uuid = t.get("PosInvoice", uid(&on_account)).await["consolidated_invoice"].as_str().unwrap().parse().unwrap();
    assert_ne!(bob_now, uid(&bob_si), "the redone closing made a new invoice");
    let alone = t.k.cancel(&t.admin, "SalesInvoice", bob_now, None).await;
    assert!(matches!(alone, Err(Error::Invalid(ref m)) if m.contains("POS closing")), "consolidated invoices go with their closing: {alone:?}");
    t.books_balance(cid).await;

    // ───────────── counter 2 closes with its negative-stock sale ─────────────
    let close2 = t.insert(&cashier, "PosClosingEntry", json!({"pos_opening_entry": s2.to_string()})).await;
    t.submit(&manager, "PosClosingEntry", uid(&close2)).await;
    assert_eq!(t.get("PosInvoice", uid(&gum_sale)).await["status"], json!("Consolidated"));
    t.books_balance(cid).await;

    // ───────────── reports ─────────────
    let p = [("company", cid.to_string())];
    let daily = t.report(&manager, "pos_daily_sales", &p).await;
    assert_eq!(dec(&daily["totals"]["net_amount"]), net - n("9.99") - n("9.99") + n("16"), "all sales less returns, gum included");
    let top = t.report(&manager, "pos_top_items", &p).await;
    assert_eq!(top["rows"][0]["item_code"], json!("WIDGET"));
    let hourly = t.report(&manager, "pos_hourly_sales", &p).await;
    assert!(hourly["rows"].as_array().unwrap().iter().any(|r| r["hour"] == json!("10:00")));
    let rets = t.report(&manager, "pos_returns", &p).await;
    assert_eq!(rets["totals"]["count"], json!(3), "the voided return does not count");
    let mine = t.report(&other, "pos_sales_summary", &p).await;
    assert_eq!(mine["rows"].as_array().unwrap().len(), 0, "a cashier sees only their own takings");
    // K0-7, a report's groupings and columns: someone who runs the reports but whose rule hides an item's group cannot
    // group or browse by it, gets the item grouping by default, and sees no Item Group column or value.
    let rule = |v: Value| serde_json::from_value::<ferrum_meta::PermissionDef>(v).unwrap();
    for r in [
        json!({"entity": "PosInvoice", "read": true}),
        json!({"entity": "Company", "read": true}),
        json!({"entity": "PosProfile", "read": true}),
        json!({"entity": "Item", "read": true, "hide": ["item_group"]}),
    ] {
        t.k.set_role_permission(&t.admin, "Shop Analyst", &rule(r)).await.expect("the analyst's rules");
    }
    let analyst = t.user("analyst@shop.test", "Shop Analyst").await;
    let run = |who: &Ctx, name: &'static str, params: Vec<(&'static str, String)>| {
        let (k, who) = (t.k.clone(), who.clone());
        async move {
            let p: HashMap<String, String> = params.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            ferrum_domain::reports::run(&k, &who, name, &p).await
        }
    };
    // a_report_refuses_grouping_by_a_field_the_caller_cannot_read: their totals by group would tell the groups.
    let by_group = vec![("company", cid.to_string()), ("group_by", "Item Group".to_string())];
    let refused = run(&analyst, "pos_daily_sales", by_group.clone()).await;
    assert!(
        matches!(refused, Err(Error::Forbidden(ref m)) if m.contains("item_group")),
        "a_report_refuses_grouping_by_a_field_the_caller_cannot_read: {refused:?}"
    );
    run(&manager, "pos_daily_sales", by_group).await.expect("a manager reads an item's group, and groups by it");
    let browse = vec![("pos_profile", counter1.to_string()), ("item_group", products["id"].as_str().unwrap().to_string())];
    let refused = run(&analyst, "pos_item_lookup", browse).await;
    assert!(
        matches!(refused, Err(Error::Forbidden(ref m)) if m.contains("item_group")),
        "a_report_refuses_grouping_by_a_field_the_caller_cannot_read: browsing: {refused:?}"
    );
    // a_report_s_default_falls_back_to_a_readable_grouping, a_report_leaves_out_columns_the_caller_cannot_read: by item,
    // the same sales, no group column and no group in a row.
    let theirs = run(&analyst, "pos_daily_sales", vec![("company", cid.to_string())]).await.expect("by item");
    let names: Vec<&str> = theirs["columns"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(names.contains(&"item_code") && !names.contains(&"item_group"), "a_report_leaves_out_columns_the_caller_cannot_read: {names:?}");
    assert!(theirs["rows"].as_array().unwrap().iter().all(|r| r.get("item_group").is_none()), "a_report_leaves_out_columns_the_caller_cannot_read: {theirs}");
    assert_eq!(
        dec(&theirs["totals"]["net_amount"]),
        dec(&daily["totals"]["net_amount"]),
        "a_report_s_default_falls_back_to_a_readable_grouping: the same sales"
    );
    let looked = run(&analyst, "pos_item_lookup", vec![("pos_profile", counter1.to_string()), ("code", "WIDGET".to_string())]).await.expect("a scan");
    assert!(
        looked["rows"].as_array().unwrap().iter().all(|r| r["item_group"].is_null()),
        "a_report_leaves_out_columns_the_caller_cannot_read: a scan: {looked}"
    );

    // ───────────── loyalty expiry ─────────────
    let before = t.count("select coalesce(sum(points), 0)::bigint from e_loyalty_point_entry where tenant_id = $1 and customer = $2", Some(alice)).await;
    let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
    sqlx::query("update e_loyalty_point_entry set expiry_date = current_date - 1 where tenant_id = $1 and customer = $2 and remaining > 0")
        .bind(tenant)
        .bind(alice)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    ferrum_app_pos::maintenance(&t.k, t.tenant).await.expect("expiry");
    ferrum_app_pos::maintenance(&t.k, t.tenant).await.expect("expiry is idempotent");
    let after = t.count("select coalesce(sum(points), 0)::bigint from e_loyalty_point_entry where tenant_id = $1 and customer = $2", Some(alice)).await;
    assert_eq!((before, after), (11, 0), "every unused point expires");
    let program = t.find_one("LoyaltyProgram", json!({"program_name": "Rewards"})).await;
    let typed = json!({"loyalty_program": program["id"], "customer": alice.to_string(), "company": cid.to_string(), "entry_type": "Earn", "points": 1000,
                       "posting_date": chrono::Utc::now().date_naive().to_string()});
    let edit = t.k.insert(&t.admin, "LoyaltyPointEntry", obj(typed)).await;
    assert!(matches!(edit, Err(Error::Forbidden(_))), "points are never typed in, not even by an administrator: {edit:?}");

    // ───────────── the returns desk: another cashier takes goods back ─────────────
    // `other` opens a session and brings back what `cashier` sold on the first day, which only the
    // desk's lookups can find: a cashier's rights show only their own sales.
    let s4 = t.insert(&other, "PosOpeningEntry", json!({"pos_profile": counter1.to_string()})).await;
    let s4 = uid(&t.submit(&other, "PosOpeningEntry", uid(&s4)).await);
    let ask = |who: &Ctx, path: &str, query: Value| ferrum_kernel::SiteRequest {
        tenant,
        user: Some(who.clone()),
        method: "GET".into(),
        path: path.into(),
        query: query.as_object().cloned().unwrap(),
        headers: Default::default(),
        body: vec![],
        client_ip: "it".into(),
    };
    let find = |q: Value| {
        let (t, other) = (&t, &other);
        let mut query = json!({"profile": counter1.to_string()});
        query["q"] = q;
        async move { ferrum_app_pos::returns::search(&t.k, other, &ask(other, "/returns", query)).await.expect("search")["rows"].clone() }
    };
    let own_only =
        t.k.list(&other, "PosInvoice", &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"id": small["id"]})).unwrap(), ..Default::default() })
            .await
            .unwrap();
    assert!(own_only.rows.is_empty(), "the generic list shows a cashier only their own sales");
    let hit = find(small["number"].clone()).await;
    assert_eq!(hit.as_array().unwrap().len(), 1, "{hit}");
    assert_eq!(
        (hit[0]["id"].clone(), dec(&hit[0]["left_qty"]), hit[0]["blocked"].clone(), hit[0]["cashier"].clone()),
        (small["id"].clone(), n("1"), Value::Null, json!("cashier@shop.test"))
    );
    assert_eq!(
        find(json!("alice")).await.as_array().unwrap().len(),
        2,
        "by customer: her two sales still standing (the voided one and the returns do not count)"
    );
    assert_eq!(find(json!("no-such-receipt")).await.as_array().unwrap().len(), 0);
    let no_profile = ferrum_app_pos::returns::search(&t.k, &other, &ask(&other, "/returns", json!({}))).await;
    assert!(no_profile.is_err(), "a register is required");

    // The sheet: what is left on each line and the room each payment method leaves.
    let sheet = |who: &Ctx, sale: &Doc| {
        let req = ask(who, &format!("/returns/{}", sale["id"].as_str().unwrap()), json!({"profile": counter1.to_string()}));
        let (t, who, sale) = (&t, who.clone(), uid(sale));
        async move { ferrum_app_pos::returns::sheet(&t.k, &who, &req, sale).await.expect("sheet") }
    };
    let on = sheet(&other, &small).await;
    assert_eq!(
        (on["blocked"].clone(), on["lines"][0]["left"].clone(), on["sale"]["number"].clone()),
        (Value::Null, json!("1"), small["number"].clone()),
        "{on}"
    );
    let room = &on["refundable"];
    assert_eq!(
        (dec(&room["money"]), dec(&room["credit"]), dec(&room["loyalty"])),
        (n("11.00"), Decimal::ZERO, Decimal::ZERO),
        "10.95 taken and 0.05 written off, all of it money"
    );
    assert_eq!(on["loyalty"], Value::Null);
    let cash_row = on["methods"].as_array().unwrap().iter().find(|m| m["name"] == json!("Cash")).unwrap().clone();
    assert_eq!((cash_row["usable"].clone(), cash_row["kind"].clone()), (json!(true), json!("Cash")));
    assert_eq!(dec(&on["paid_with"][0]["paid"]), n("10.95"));
    assert_eq!(on["receipt"]["payments"][0]["_titles"]["mode_of_payment"], json!("Cash"), "a copy of the receipt names its payment methods");

    // Through the register's own endpoint, as the server routes it: JSON, and nothing for the signed out.
    let kernel = &t.k;
    let routed = |who: Option<&Ctx>, path: &str, query: Value| {
        let req = ferrum_kernel::SiteRequest { user: who.cloned(), ..ask(&other, path, query) };
        async move { ferrum_kernel::Site::handle(&ferrum_app_pos::site::PosSite, kernel, req).await }
    };
    let by_route = routed(Some(&other), "/returns", json!({"profile": counter1.to_string(), "q": small["number"]})).await.expect("routed search");
    assert_eq!(by_route.status, 200);
    let body: Value = serde_json::from_slice(&by_route.body).unwrap();
    assert_eq!(body["rows"][0]["id"], small["id"]);
    let by_route =
        routed(Some(&other), &format!("/returns/{}", small["id"].as_str().unwrap()), json!({"profile": counter1.to_string()})).await.expect("routed sheet");
    assert_eq!(serde_json::from_slice::<Value>(&by_route.body).unwrap()["sale"]["number"], small["number"]);
    assert!(routed(Some(&other), "/returns/not-a-sale", json!({"profile": counter1.to_string()})).await.is_err());
    assert!(routed(None, "/returns", json!({"profile": counter1.to_string()})).await.is_err(), "the lookups are for people signed in");

    // The whole bill comes back, written-off part included, with the reason kept.
    let ret_small = json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": small["id"], "return_reason": "Wrong colour",
        "items": [{"item": pen.to_string(), "qty": "-1"}], "payments": [pay(&cash, "-11")]});
    let back = t.sell(&other, ret_small.clone()).await;
    assert_eq!((back["status"].clone(), dec(&back["rounded_total"]), back["return_reason"].clone()), (json!("Return"), n("-11.00"), json!("Wrong colour")));
    assert_eq!(back["cashier"], json!("other@shop.test"));
    let gone = sheet(&other, &small).await;
    assert_eq!((dec(&gone["lines"][0]["left"]), dec(&gone["refundable"]["money"])), (Decimal::ZERO, Decimal::ZERO));
    assert!(gone["blocked"].as_str().unwrap().contains("already been returned"), "{gone}");
    assert!(find(small["number"].clone()).await[0]["blocked"].is_string());
    let again = t.refused(&other, ret_small).await;
    assert!(matches!(again, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("can still come back"))), "{again:?}");

    // A line carries a note; a sale in another cashier's open session cannot be returned here yet.
    let noted = t
        .sell(&other, json!({"pos_profile": counter1.to_string(), "items": [{"item": pen.to_string(), "qty": "1", "note": "Gift: wrap it"}], "payments": [pay(&cash, "11")]}))
        .await;
    assert_eq!(noted["items"][0]["note"], json!("Gift: wrap it"));
    let s5 = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter1.to_string()})).await;
    t.submit(&cashier, "PosOpeningEntry", uid(&s5)).await;
    let elsewhere = t.sell(&cashier, simple(json!([line(pen, "1")]), json!([pay(&cash, "11")]))).await;
    let blocked = find(elsewhere["number"].clone()).await;
    assert!(blocked[0]["blocked"].as_str().unwrap().contains("another open session"), "{blocked}");
    let too_early = t
        .refused(
            &other,
            json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": elsewhere["id"], "items": [line(pen, "-1")], "payments": [pay(&cash, "-11")]}),
        )
        .await;
    assert!(matches!(too_early, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("another register's open session"))), "{too_early:?}");

    // Points go back as points: the sheet says how many and what one is worth.
    let earned = t
        .sell(
            &other,
            json!({"pos_profile": counter1.to_string(), "customer": alice.to_string(), "items": [line(widget, "1")], "payments": [pay(&cash, "110")]}),
        )
        .await;
    assert!(earned["loyalty_points_earned"].as_i64().unwrap() >= 2, "{earned:?}");
    let with_points = t
        .sell(
            &other,
            json!({"pos_profile": counter1.to_string(), "customer": alice.to_string(), "items": [line(pen, "1")],
                   "payments": [{"mode_of_payment": points["id"], "loyalty_points": 2}, pay(&cash, "10")]}),
        )
        .await;
    assert_eq!(dec(&with_points["payments"][0]["amount"]), n("1.00"));
    let paid_in_points = sheet(&other, &with_points).await;
    assert_eq!((paid_in_points["loyalty"]["points_left"].clone(), dec(&paid_in_points["loyalty"]["factor"])), (json!(2), n("0.5")), "{paid_in_points}");
    let room = &paid_in_points["refundable"];
    assert_eq!((dec(&room["money"]), dec(&room["loyalty"])), (n("10"), n("1.00")));
    let pen_back = |refund: Value| json!({"pos_profile": counter1.to_string(), "is_return": true, "return_against": with_points["id"], "items": [line(pen, "-1")], "payments": refund});
    let all_cash = t.refused(&other, pen_back(json!([pay(&cash, "-11")]))).await;
    assert!(matches!(all_cash, Error::Validation(ref e) if e.iter().any(|f| f.message.contains("at most 10"))), "{all_cash:?}");
    t.sell(&other, pen_back(json!([{"mode_of_payment": points["id"], "loyalty_points": 2}, pay(&cash, "-10")]))).await;
    assert_eq!(dec(&sheet(&other, &with_points).await["refundable"]["loyalty"]), Decimal::ZERO);

    // The reason shows in the returns report, and the books still balance when the session closes.
    let rets = t.report(&manager, "pos_returns", &p).await;
    assert!(rets["rows"].as_array().unwrap().iter().any(|r| r["reason"] == json!("Wrong colour")), "{rets}");
    let close4 = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": s4.to_string()})).await;
    t.submit(&manager, "PosClosingEntry", uid(&close4)).await;
    t.books_balance(cid).await;

    // ───────────── a shift across a month's end: each day's sales in that day's books ─────────────
    // Opened on the last day of last month, a sale before midnight and one after, closed today.
    let first = a.today().with_day(1).unwrap();
    let last = first.pred_opt().unwrap();
    let on_day = |day: chrono::NaiveDate, items: Value, pays: Value| json!({"pos_profile": counter2.to_string(), "posting_date": day.to_string(), "items": items, "payments": pays});
    let night = t.insert(&other, "PosOpeningEntry", json!({"pos_profile": counter2.to_string(), "posting_date": last.to_string()})).await;
    let night = uid(&t.submit(&other, "PosOpeningEntry", uid(&night)).await);
    let before_midnight = t.sell(&other, on_day(last, json!([line(pen, "1")]), json!([pay(&cash, "11")]))).await;
    let after_midnight = t.sell(&other, on_day(first, json!([line(widget, "1")]), json!([pay(&card, "110")]))).await;
    let close6 = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": night.to_string()})).await;
    let close6 = uid(&t.submit(&manager, "PosClosingEntry", uid(&close6)).await);
    for sale in [&before_midnight, &after_midnight] {
        let si = t.get("SalesInvoice", t.get("PosInvoice", uid(sale)).await["consolidated_invoice"].as_str().unwrap().parse().unwrap()).await;
        assert_eq!(si["posting_date"], sale["posting_date"], "its revenue and tax are dated on the day it was sold: {}", si["number"]);
    }
    // Revenue and tax per month in the books (this closing's postings) are the register's per month; and the walk-in
    // customer owes nothing at either month's end: what each day took is settled on that day.
    let per_month = |account: &'static str| {
        let t = &t;
        async move {
            let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
            sqlx::query_as::<_, (String, Decimal)>(
                "select to_char(l.posting_date, 'YYYY-MM'), sum(l.credit - l.debit) from journal_line l \
                 join journal_entry e on e.tenant_id = l.tenant_id and e.id = l.entry_id join e_account a on a.tenant_id = l.tenant_id and a.id = l.account_id \
                 where l.tenant_id = $1 and a.account_name = $3 and (e.source_id = $2 or e.source_id in \
                 (select consolidated_invoice from e_pos_invoice where tenant_id = $1 and pos_closing_entry = $2)) group by 1 order by 1",
            )
            .bind(tenant)
            .bind(close6)
            .bind(account)
            .fetch_all(&mut *tx)
            .await
            .unwrap()
        }
    };
    let month_of = |sale: &Doc| sale["posting_date"].as_str().unwrap()[..7].to_string();
    for (account, field) in [("Output Tax", "total_taxes"), ("Sales", "net_total")] {
        let sold: Vec<(String, Decimal)> = [&before_midnight, &after_midnight].into_iter().map(|s| (month_of(s), dec(&s[field]))).collect();
        assert_eq!(per_month(account).await, sold, "{account} per month, in the books and at the register");
    }
    assert!(per_month("Debtors").await.iter().all(|m| m.1.is_zero()), "{:?}", per_month("Debtors").await);
    // A month closed meanwhile takes no more of its sales: the closing that would book them is refused, as their stock
    // would have been.
    let late = t.insert(&other, "PosOpeningEntry", json!({"pos_profile": counter2.to_string(), "posting_date": last.to_string()})).await;
    let late = uid(&t.submit(&other, "PosOpeningEntry", uid(&late)).await);
    t.sell(&other, on_day(last, json!([line(pen, "1")]), json!([pay(&cash, "11")]))).await;
    let month = last.with_day(1).unwrap();
    let fy = uid(if last >= year_start { &this_year } else { &year_before });
    t.k.run_action(&a, "FiscalYear", fy, "close_period", json!({"period_start": month.to_string()})).await.expect("the month closed");
    let close7 = uid(&t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": late.to_string()})).await);
    let refused = t.k.submit(&manager, "PosClosingEntry", close7, None).await;
    assert!(matches!(refused, Err(Error::Invalid(ref m)) if m.contains("accounting period")), "{refused:?}");
    t.k.run_action(&a, "FiscalYear", fy, "reopen_period", json!({"period_start": month.to_string()})).await.expect("reopened");
    t.submit(&manager, "PosClosingEntry", close7).await;
    t.books_balance(cid).await;

    // ───────────── tips: on top of the sale, owed and never income, booked at the closing ─────────────
    let liabilities = account("Current Liabilities").await;
    let owed = |name: &str| json!({"account_name": name, "company": cid.to_string(), "parent_account": liabilities.to_string(), "root_type": "Liability"});
    let tips = uid(&t.insert(&a, "Account", owed("Tips Payable")).await);
    let tips2 = uid(&t.insert(&a, "Account", owed("Tips Payable 2")).await);
    let bar = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Tips Bar", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"], "customer": walk_in.to_string(),
                   "invoice_prefix": "TB", "payments": [{"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true},
                   {"mode_of_payment": card["id"], "allow_in_returns": true}, {"mode_of_payment": credit["id"], "allow_in_returns": true},
                   {"mode_of_payment": points["id"], "allow_in_returns": true}]}),
        )
        .await);
    let opened = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": bar.to_string()})).await;
    let tb = uid(&t.submit(&cashier, "PosOpeningEntry", uid(&opened)).await);
    let at_bar = |customer: Option<Uuid>, qty: &str, pays: Value, tip: &str| {
        let mut v = json!({"pos_profile": bar.to_string(), "items": [line(widget, qty)], "payments": pays, "tip_amount": tip});
        if let Some(c) = customer {
            v["customer"] = json!(c.to_string());
        }
        v
    };
    let refused = |v: Value| {
        let (t, cashier, a) = (&t, &cashier, &a);
        async move {
            match t.k.insert(cashier, "PosInvoice", obj(v)).await {
                Err(e) => format!("{e:?}"),
                Ok(d) => {
                    let e = t.k.submit(cashier, "PosInvoice", uid(&d), None).await.expect_err("the sale should be refused");
                    t.k.delete(a, "PosInvoice", uid(&d), None).await.expect("drop the draft");
                    format!("{e:?}")
                }
            }
        }
    };
    // tip_needs_the_registers_account: a register without a Tips Account takes no tip.
    let e = refused(at_bar(None, "1", json!([pay(&cash, "120")]), "10")).await;
    assert!(e.contains("this register takes no tips"), "tip_needs_the_registers_account: {e}");
    t.k.update(&a, "PosProfile", bar, obj(json!({"tip_account": tips.to_string()})), None).await.expect("the register takes tips");
    // tip_is_on_top_of_the_total: 110 and a tip of 10, paid with 130 in cash: 10 change; the total, taxes and points are the
    // sale's alone, as on the same sale without a tip.
    let plain = t.sell(&cashier, at_bar(Some(alice), "1", json!([pay(&cash, "110")]), "0")).await;
    let tipped = t.sell(&cashier, at_bar(Some(alice), "1", json!([pay(&cash, "130")]), "10")).await;
    assert_eq!(
        (
            dec(&tipped["rounded_total"]),
            dec(&tipped["change_amount"]),
            dec(&tipped["total_taxes"]),
            tipped["loyalty_points_earned"].clone(),
            tipped["tip_account"].clone()
        ),
        (dec(&plain["rounded_total"]), n("10"), dec(&plain["total_taxes"]), plain["loyalty_points_earned"].clone(), json!(tips.to_string())),
        "tip_is_on_top_of_the_total: {tipped:?}"
    );
    assert!(plain["tip_account"].is_null(), "no tip, no tips account: {plain:?}");
    // tip_must_be_covered: 125 in cash for 110 and a tip of 10, with no write-off allowance: refused.
    let e = refused(at_bar(None, "1", json!([pay(&cash, "115")]), "10")).await;
    assert!(e.contains("insufficient payment"), "tip_must_be_covered: {e}");
    // tip_is_paid_in_money: on account (or in points), the tip would become money owed to staff out of a debt: refused.
    let e = refused(at_bar(Some(bob), "1", json!([pay(&credit, "120")]), "10")).await;
    assert!(e.contains("a tip is paid in cash or by card"), "tip_is_paid_in_money: {e}");
    // no_tip_on_a_return.
    let back = json!({"pos_profile": bar.to_string(), "is_return": true, "return_against": plain["id"], "items": [line(widget, "-1")], "payments": [pay(&cash, "-110")], "tip_amount": "10"});
    let e = refused(back).await;
    assert!(e.contains("a return carries no tip"), "no_tip_on_a_return: {e}");
    // tip_on_a_credit_sale_leaves_the_invoice_open: 110 on account and a 10 tip in cash.
    let on_account = t.sell(&cashier, at_bar(Some(bob), "1", json!([pay(&credit, "110"), pay(&cash, "10")]), "10")).await;
    // return_never_refunds_the_tip: paid 120 by card with a 10 tip, a full return gives back 110 at most.
    let by_card = t.sell(&cashier, at_bar(None, "1", json!([pay(&card, "120")]), "10")).await;
    let back = |pays: Value| json!({"pos_profile": bar.to_string(), "is_return": true, "return_against": by_card["id"], "items": [line(widget, "-1")], "payments": pays});
    let e = refused(back(json!([pay(&card, "-120")]))).await;
    assert!(e.contains("refunds of 120 must equal the return total of 110") || e.contains("at most 110"), "return_never_refunds_the_tip: {e}");
    t.sell(&cashier, back(json!([pay(&card, "-110")]))).await;
    // points_do_not_come_back_as_cash_through_a_tip: 4 points (2.00) and 118 by card for 110 and a 10 tip; the card's tip comes off
    // what it may give back, so a full return gives at most 108 in money and the points go back as points.
    let mixed = t.sell(&cashier, at_bar(Some(alice), "1", json!([{"mode_of_payment": points["id"], "loyalty_points": 4}, pay(&card, "118")]), "10")).await;
    let back = |pays: Value| json!({"pos_profile": bar.to_string(), "is_return": true, "return_against": mixed["id"], "items": [line(widget, "-1")], "payments": pays});
    let e = refused(back(json!([pay(&card, "-110")]))).await;
    assert!(e.contains("at most 108 can be refunded"), "points_do_not_come_back_as_cash_through_a_tip: {e}");
    t.sell(&cashier, back(json!([{"mode_of_payment": points["id"], "loyalty_points": 4}, pay(&card, "-108")]))).await;
    // void_takes_the_tip_with_it: a tipped sale voided before the closing books no tip.
    let voided = t.sell(&cashier, at_bar(None, "1", json!([pay(&cash, "120")]), "10")).await;
    let why = t.find_one("PosReason", json!({"reason": "Scanned in error"})).await;
    t.k.run_action(&manager, "PosInvoice", uid(&voided), "void", json!({"reason": why["id"]})).await.expect("void_takes_the_tip_with_it: voided");
    // tip_account_is_fixed_at_the_sale: the register's account changes after the sales; the closing credits the one each sale took.
    t.k.update(&a, "PosProfile", bar, obj(json!({"tip_account": tips2.to_string()})), None).await.expect("another tips account");
    // closing_books_the_tip_as_owed_not_income: four tips of 10 (the voided sale's is not one), owed in the tips account on the
    // sales' day; the invoices settled for what paid for the goods; income moved by the goods only; the drawer expected the tips.
    let (tips_before, sales_before) = (t.gl("Tips Payable").await, t.gl("Sales").await);
    let closing = t.insert(&cashier, "PosClosingEntry", json!({"pos_opening_entry": tb.to_string()})).await;
    let cash_row = closing["payments"].as_array().unwrap().iter().find(|r| r["mode_of_payment"] == cash["id"]).cloned().unwrap_or_default();
    assert_eq!(dec(&cash_row["expected_amount"]), n("240"), "closing_books_the_tip_as_owed_not_income: 110 + 120 + 10 in the drawer: {closing:?}");
    let closed = t.submit(&manager, "PosClosingEntry", uid(&closing)).await;
    assert_eq!(dec(&closed["tips"]), n("40"), "closing_books_the_tip_as_owed_not_income: the shift's tips");
    assert_eq!(t.gl("Tips Payable").await - tips_before, n("-40"), "closing_books_the_tip_as_owed_not_income: owed, a credit of 40");
    assert_eq!(t.gl("Sales").await - sales_before, n("-300"), "closing_books_the_tip_as_owed_not_income: income is the goods only (5 sold, 2 returned)");
    assert_eq!(t.gl("Tips Payable 2").await, Decimal::ZERO, "tip_account_is_fixed_at_the_sale");
    let si = |sale: &Doc| sale["consolidated_invoice"].as_str().map(|s| s.parse::<Uuid>().unwrap());
    let alice_si = t.get("SalesInvoice", si(&t.get("PosInvoice", uid(&tipped)).await).expect("invoiced")).await;
    assert_eq!(dec(&alice_si["outstanding_amount"]), Decimal::ZERO, "closing_books_the_tip_as_owed_not_income: settled for the goods, nothing outstanding");
    let bob_si = t.get("SalesInvoice", si(&t.get("PosInvoice", uid(&on_account)).await).expect("invoiced")).await;
    assert_eq!(dec(&bob_si["outstanding_amount"]), n("110"), "tip_on_a_credit_sale_leaves_the_invoice_open");
    let day: Vec<chrono::NaiveDate> = {
        let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
        sqlx::query_scalar("select l.posting_date from journal_line l where l.tenant_id = $1 and l.account_id = $2")
            .bind(tenant)
            .bind(tips)
            .fetch_all(&mut *tx)
            .await
            .unwrap()
    };
    assert!(!day.is_empty() && day.iter().all(|d| d.to_string() == tipped["posting_date"].as_str().unwrap()), "on the sales' day: {day:?}");
    t.books_balance(cid).await;
    // cancelled_closing_takes_the_tip_back: the tips account is back where it was.
    t.k.cancel(&manager, "PosClosingEntry", uid(&closed), None).await.expect("cancelled_closing_takes_the_tip_back: cancelled");
    assert_eq!(t.gl("Tips Payable").await, tips_before, "cancelled_closing_takes_the_tip_back");
    t.books_balance(cid).await;

    // ───────────── pos-interapp: postings, reversals and settlements through ERP's operations, under the register's keys ─────────────
    let today = a.today();
    let lamp = uid(&t.insert(&a, "Item", item("LAMP", json!({}))).await);
    t.insert(&a, "ItemPrice", json!({"item": lamp.to_string(), "price_list": selling["id"], "rate": "120", "valid_from": "2020-01-01"})).await;
    let lamps_in = t
        .insert(
            &a,
            "StockEntry",
            json!({"company": cid.to_string(), "purpose": "Opening Stock", "posting_date": last.to_string(),
                   "items": [{"item": lamp.to_string(), "qty": "20", "basic_rate": "50", "target_warehouse": stores.to_string()}]}),
        )
        .await;
    t.submit(&a, "StockEntry", uid(&lamps_in)).await;
    let mut desks = Vec::new();
    for (name, prefix) in [("Ledger Desk", "LD"), ("Month Desk", "MD"), ("Closed Desk", "CD")] {
        let desk = t
            .insert(
                &a,
                "PosProfile",
                json!({"profile_name": name, "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
                       "customer": walk_in.to_string(), "invoice_prefix": prefix,
                       "payments": [{"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true}]}),
            )
            .await;
        desks.push(uid(&desk));
    }
    let (ledger_desk, month_desk, closed_desk) = (desks[0], desks[1], desks[2]);
    let opened_on = |profile: Uuid, day: chrono::NaiveDate| {
        let (t, cashier) = (&t, &cashier);
        async move {
            let s = t.insert(cashier, "PosOpeningEntry", json!({"pos_profile": profile.to_string(), "posting_date": day.to_string()})).await;
            uid(&t.submit(cashier, "PosOpeningEntry", uid(&s)).await)
        }
    };
    // A lamp is 120 and its VAT 12: 132.00, paid exactly in cash.
    let a_lamp = |profile: Uuid, day: chrono::NaiveDate| json!({"pos_profile": profile.to_string(), "posting_date": day.to_string(), "items": [line(lamp, "1")], "payments": [pay(&cash, "132")]});

    // a_cash_movement_posts_and_reverses_through_the_gate: a pay-out of 50.00 is one entry, under the gate's receipt
    // `pos:post:{movement}`; cancelled, it is reversed once (`pos:reverse:{movement}`) and the drawer's account is back.
    let s_ledger = opened_on(ledger_desk, today).await;
    let drawer_before = t.gl("Cash").await;
    let payout = t
        .insert(
            &cashier,
            "PosCashMovement",
            json!({"pos_opening_entry": s_ledger.to_string(), "movement_type": "Cash Out", "amount": "50", "account": admin_expenses.to_string(), "reason": "Window cleaner"}),
        )
        .await;
    let payout = uid(&t.submit(&cashier, "PosCashMovement", uid(&payout)).await);
    assert_eq!(t.entries(payout).await, vec![(today, n("50"), n("50"))], "a_cash_movement_posts_and_reverses_through_the_gate: one entry");
    assert_eq!(t.receipts(&format!("pos:post:{payout}")).await, 1, "a_cash_movement_posts_and_reverses_through_the_gate: the key of its posting");
    assert_eq!(t.gl("Cash").await - drawer_before, n("-50"), "a_cash_movement_posts_and_reverses_through_the_gate: out of the drawer");
    t.k.cancel(&manager, "PosCashMovement", payout, None).await.expect("a_cash_movement_posts_and_reverses_through_the_gate: cancelled");
    assert_eq!(t.reversals(payout).await, vec![today], "a_cash_movement_posts_and_reverses_through_the_gate: reversed 1, like the movement");
    assert_eq!(t.receipts(&format!("pos:reverse:{payout}")).await, 1, "a_cash_movement_posts_and_reverses_through_the_gate: the key of its reversal");
    assert_eq!(t.gl("Cash").await, drawer_before, "a_cash_movement_posts_and_reverses_through_the_gate: the drawer's account back to its balance");

    // a_closing_settles_its_invoices_through_erp_once: three cash sales of 132.00 make one invoice; the closing settles it
    // through ERP's allocate, once, under `pos:alloc:{closing}:{invoice}:{day}`, and posts one balanced entry that day.
    let mut three = Vec::new();
    for _ in 0..3 {
        three.push(uid(&t.sell(&cashier, a_lamp(ledger_desk, today)).await));
    }
    let closing = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": s_ledger.to_string()})).await;
    let settling = uid(&t.submit(&manager, "PosClosingEntry", uid(&closing)).await);
    let invoice_of = |sale: Uuid| {
        let t = &t;
        async move { t.get("PosInvoice", sale).await["consolidated_invoice"].as_str().map(|s| s.parse::<Uuid>().unwrap()) }
    };
    let si = invoice_of(three[0]).await.expect("a_closing_settles_its_invoices_through_erp_once: consolidated");
    for sale in &three {
        assert_eq!(invoice_of(*sale).await, Some(si), "a_closing_settles_its_invoices_through_erp_once: one invoice for the three");
    }
    let inv = t.get("SalesInvoice", si).await;
    assert_eq!(
        (inv["status"].clone(), dec(&inv["outstanding_amount"])),
        (json!("Paid"), n("0.00")),
        "a_closing_settles_its_invoices_through_erp_once: {inv:?}"
    );
    let settled_once = vec![("PosClosingEntry".to_string(), si, today, n("396"), false)];
    assert_eq!(t.allocations(settling).await, settled_once, "a_closing_settles_its_invoices_through_erp_once: one live allocation");
    assert_eq!(t.receipts(&format!("pos:alloc:{settling}:{si}:{today}")).await, 1, "a_closing_settles_its_invoices_through_erp_once: the allocation's key");
    assert_eq!(t.entries(settling).await, vec![(today, n("396.00"), n("396.00"))], "a_closing_settles_its_invoices_through_erp_once: one entry, balanced");
    assert_eq!(t.receipts(&format!("pos:post:{settling}:{today}")).await, 1, "a_closing_settles_its_invoices_through_erp_once: the day's key");
    let again = t.k.submit(&manager, "PosClosingEntry", settling, None).await;
    assert!(again.is_err(), "a_closing_settles_its_invoices_through_erp_once: submitted once: {again:?}");
    assert_eq!(t.allocations(settling).await, settled_once, "a_closing_settles_its_invoices_through_erp_once: still one allocation");

    // cancelling_a_closing_gives_the_invoices_back_on_one_day: in an open period, the allocation's reversal (ERP's
    // unallocate) and the journal's reversal are both dated the closing's posting date.
    t.k.cancel(&manager, "PosClosingEntry", settling, None).await.expect("cancelling_a_closing_gives_the_invoices_back_on_one_day: cancelled");
    let undone = |allocs: Vec<(String, Uuid, chrono::NaiveDate, Decimal, bool)>| -> Vec<(chrono::NaiveDate, Decimal, bool)> {
        allocs.into_iter().map(|a| (a.2, a.3, a.4)).collect()
    };
    assert_eq!(
        undone(t.allocations(settling).await),
        vec![(today, n("396"), false), (today, n("-396"), true)],
        "cancelling_a_closing_gives_the_invoices_back_on_one_day: 396.00 given back to the invoice"
    );
    assert_eq!(t.reversals(settling).await, vec![today], "cancelling_a_closing_gives_the_invoices_back_on_one_day: the entry reversed that day");
    assert_eq!(
        (t.receipts(&format!("pos:unalloc:{settling}")).await, t.receipts(&format!("pos:reverse:{settling}")).await),
        (1, 1),
        "cancelling_a_closing_gives_the_invoices_back_on_one_day: the keys"
    );
    // The day is the one ERP answered, for both: two closings of sales made on the last day of last month, one dated in
    // that month, one dated in this month but not today; the month is closed, then both are cancelled. The first's
    // reversals are dated today (its period is closed); the second's on its own posting date, its entry's original day
    // being closed (were the journal reversed with today instead of ERP's answer, it would be dated today).
    let ahead_on = if today.day() == 1 { today.succ_opt().unwrap() } else { today.with_day(1).unwrap() };
    assert_ne!(ahead_on, today);
    let (s_month, s_closed) = (opened_on(month_desk, last).await, opened_on(closed_desk, last).await);
    for desk in [month_desk, closed_desk] {
        for _ in 0..3 {
            t.sell(&cashier, a_lamp(desk, last)).await;
        }
    }
    let ahead = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": s_month.to_string(), "posting_date": ahead_on.to_string()})).await;
    let ahead = uid(&t.submit(&manager, "PosClosingEntry", uid(&ahead)).await);
    let behind = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": s_closed.to_string(), "posting_date": last.to_string()})).await;
    let behind = uid(&t.submit(&manager, "PosClosingEntry", uid(&behind)).await);
    for c in [ahead, behind] {
        assert_eq!(t.entries(c).await, vec![(last, n("396"), n("396"))], "the sales' day, whatever the closing's date");
    }
    t.k.run_action(&a, "FiscalYear", fy, "close_period", json!({"period_start": month.to_string()})).await.expect("last month closed");
    t.k.cancel(&manager, "PosClosingEntry", behind, None).await.expect("cancelling_a_closing_gives_the_invoices_back_on_one_day: in a closed period");
    assert_eq!(
        (undone(t.allocations(behind).await), t.reversals(behind).await),
        (vec![(last, n("396"), false), (today, n("-396"), true)], vec![today]),
        "cancelling_a_closing_gives_the_invoices_back_on_one_day: the closing's period closed, both today"
    );
    t.k.cancel(&manager, "PosClosingEntry", ahead, None).await.expect("cancelling_a_closing_gives_the_invoices_back_on_one_day: ahead");
    assert_eq!(
        (undone(t.allocations(ahead).await), t.reversals(ahead).await),
        (vec![(last, n("396"), false), (ahead_on, n("-396"), true)], vec![ahead_on]),
        "cancelling_a_closing_gives_the_invoices_back_on_one_day: the SAME day for both, the one ERP answered"
    );
    t.k.run_action(&a, "FiscalYear", fy, "reopen_period", json!({"period_start": month.to_string()})).await.expect("reopened");

    // a_reversal_is_dated_like_its_original: a pay-in dated the last day of last month (open again), cancelled today. Point
    // of Sale calls reverse_entries with today as `on` and `as_original`, so ERP dates the reversal like the movement; without
    // `as_original` it would be dated today. (A void's `on` is the sale's own day while its period is open, so it cannot
    // tell the two apart; the movement can.)
    let late_in = t
        .insert(
            &cashier,
            "PosCashMovement",
            json!({"pos_opening_entry": s_month.to_string(), "movement_type": "Cash In", "amount": "25", "posting_date": last.to_string(),
                   "account": admin_expenses.to_string(), "reason": "Float from the office"}),
        )
        .await;
    let late_in = uid(&t.submit(&cashier, "PosCashMovement", uid(&late_in)).await);
    assert_eq!(t.entries(late_in).await, vec![(last, n("25"), n("25"))], "a_reversal_is_dated_like_its_original: posted on its own day");
    t.k.cancel(&manager, "PosCashMovement", late_in, None).await.expect("a_reversal_is_dated_like_its_original: cancelled");
    assert_ne!(last, today);
    assert_eq!(t.reversals(late_in).await, vec![last], "a_reversal_is_dated_like_its_original: dated like the movement, not today");
    let kept = t.receipt(&format!("pos:reverse:{late_in}")).await.expect("a_reversal_is_dated_like_its_original: the reversal's receipt");
    assert!(kept.to_string().contains("\"reversed\":1"), "a_reversal_is_dated_like_its_original: reverse_entries reversed one: {kept}");

    // a_sale_s_cost_of_goods_is_rounded_by_erp: bolts cost 100.00 for three (four at 33, two at 34: 33.333… each); three
    // lines of one bolt are valued finer than the currency, and ERP merges and rounds them: 100.00, one debit, one credit.
    let bolt = uid(&t.insert(&a, "Item", item("BOLT", json!({}))).await);
    t.insert(&a, "ItemPrice", json!({"item": bolt.to_string(), "price_list": selling["id"], "rate": "10", "valid_from": "2020-01-01"})).await;
    let bolts_in = t
        .insert(
            &a,
            "StockEntry",
            json!({"company": cid.to_string(), "purpose": "Opening Stock", "items": [
                {"item": bolt.to_string(), "qty": "4", "basic_rate": "33", "target_warehouse": stores.to_string()},
                {"item": bolt.to_string(), "qty": "2", "basic_rate": "34", "target_warehouse": stores.to_string()}]}),
        )
        .await;
    t.submit(&a, "StockEntry", uid(&bolts_in)).await;
    let bolts = t
        .sell(
            &cashier,
            json!({"pos_profile": ledger_desk.to_string(), "items": [line(bolt, "1"), line(bolt, "1"), line(bolt, "1")], "payments": [pay(&cash, "33")]}),
        )
        .await;
    assert_eq!(
        t.lines_of(uid(&bolts)).await,
        vec![("Cost of Goods Sold".to_string(), n("0"), n("100.00")), ("Stock In Hand".to_string(), n("100.00"), n("0"))],
        "a_sale_s_cost_of_goods_is_rounded_by_erp"
    );
    assert_eq!(t.receipts(&format!("pos:post:{}", uid(&bolts))).await, 1, "a_sale_s_cost_of_goods_is_rounded_by_erp: the sale's key");

    // without_erp_s_operations_a_closing_says_what_is_missing: last, as it starts the database again.
    older_accounting().await;
}

/// without_erp_s_operations_a_closing_says_what_is_missing: a workspace whose ERP `accounting` is 0.4.3, older than the
/// operations Point of Sale uses: a sale of a service posts nothing, and its closing is refused, naming what is missing.
async fn older_accounting() {
    let url = std::env::var("FERRUM_POS_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_pos_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 10, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists vault cascade; drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    ferrum_kernel::vault::open(&db, opener(&url), false).await.expect("the vault");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    let mut erp = ferrum_app_erp::packages().expect("ERP's packages");
    for p in erp.iter_mut().filter(|p| p.name() == "accounting") {
        p.manifest.version = "0.4.3".to_string();
    }
    packages.extend(erp);
    packages.extend(ferrum_app_hr::packages().expect("HR's packages"));
    packages.extend(ferrum_app_pos::packages().expect("app packages"));
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    let erp_packages: Vec<String> = ferrum_app_erp::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("erp", &[], ferrum_app_erp::register);
    hooks.own("erp", &erp_packages);
    let pos_packages: Vec<String> = ferrum_app_pos::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("pos", &pos_packages, ferrum_app_pos::register);
    hooks.own("pos", &pos_packages);
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: "older".into(),
            name: "Older Shop".into(),
            admin_email: "admin@older.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["pos".into()],
            settings: Some(json!({"fiscal_year_start_month": 4})),
        })
        .await
        .expect("tenant");
    let session = k.login("older", "admin@older.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let t = T { k: k.clone(), tenant, admin };
    let a = t.admin.clone();
    let inr = t.find_one("Currency", json!({"code": "INR"})).await;
    let cid = uid(&t.insert(&a, "Company", json!({"company_name": "Older Shop", "abbr": "OS", "default_currency": inr["id"]})).await);
    let stores = uid(&t.find_one("Warehouse", json!({"warehouse_name": "Stores", "company": cid.to_string()})).await);
    let products = t.find_one("ItemGroup", json!({"group_name": "Products"})).await;
    let nos = t.find_one("Uom", json!({"uom_name": "Nos"})).await;
    let selling = t.find_one("PriceList", json!({"price_list_name": "Standard Selling"})).await;
    let cash = t.find_one("ModeOfPayment", json!({"mode_name": "Cash"})).await;
    let walk_in = uid(&t.find_one("Customer", json!({"customer_name": "Walk-in Customer"})).await);
    // A service: no stock moves, so its sale posts nothing; only the closing needs ERP's operations.
    let fitting = uid(&t
        .insert(
            &a,
            "Item",
            json!({"item_code": "FITTING", "item_name": "fitting", "item_group": products["id"], "stock_uom": nos["id"], "is_stock_item": false}),
        )
        .await);
    t.insert(&a, "ItemPrice", json!({"item": fitting.to_string(), "price_list": selling["id"], "rate": "100", "valid_from": "2020-01-01"})).await;
    let till = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Old Till", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
                   "customer": walk_in.to_string(), "invoice_prefix": "OT", "payments": [{"mode_of_payment": cash["id"], "is_default": true}]}),
        )
        .await);
    let cashier = t.user("cashier@older.test", "Cashier").await;
    let manager = t.user("manager@older.test", "POS Manager").await;
    let open = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": till.to_string()})).await;
    let open = uid(&t.submit(&cashier, "PosOpeningEntry", uid(&open)).await);
    t.sell(&cashier, json!({"pos_profile": till.to_string(), "items": [line(fitting, "1")], "payments": [pay(&cash, "110")]})).await;
    let closing = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": open.to_string()})).await;
    let refused = t.k.submit(&manager, "PosClosingEntry", uid(&closing), None).await;
    assert!(
        matches!(refused, Err(Error::Invalid(ref m)) if m.contains("Point of Sale needs ERP's accounting.company.allocate (ERP 0.44 or later)")),
        "without_erp_s_operations_a_closing_says_what_is_missing: {refused:?}"
    );
}
