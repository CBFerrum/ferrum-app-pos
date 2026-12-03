//! The till's tier-1 gaps (0.7.0), against a real PostgreSQL (the same database as `pos_it`, reset first; cargo runs
//! test binaries one after the other): a buyer's tax registration, the receipt and its copies, promotions and the
//! offline snapshot, returns and cash management.

use ferrum_app_erp::localization::{Localization, TaxId, field_tax_ids};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, HookRegistry, Kernel, KernelSettings, ListQuery, SiteRequest};
use ferrum_meta::Catalog;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
}

fn n(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn dec(v: &Value) -> Decimal {
    match v {
        Value::String(s) => n(s),
        Value::Number(x) => n(&x.to_string()),
        _ => Decimal::ZERO,
    }
}

fn uid(doc: &Doc) -> Uuid {
    doc["id"].as_str().unwrap().parse().unwrap()
}

fn messages(e: &Error) -> String {
    match e {
        Error::Validation(v) => v.iter().map(|f| format!("{}: {}", f.field, f.message)).collect::<Vec<_>>().join("; "),
        other => format!("{other:?}"),
    }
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
    async fn sell(&self, ctx: &Ctx, v: Value) -> Doc {
        let d = self.insert(ctx, "PosInvoice", v).await;
        self.k.submit(ctx, "PosInvoice", uid(&d), None).await.unwrap_or_else(|e| panic!("submit: {e:?}"))
    }
    /// The error a sale meets, saving or submitting (a refused draft is dropped).
    async fn refused(&self, ctx: &Ctx, v: Value) -> Error {
        let d = match self.k.insert(ctx, "PosInvoice", obj(v)).await {
            Ok(d) => d,
            Err(e) => return e,
        };
        let e = self.k.submit(ctx, "PosInvoice", uid(&d), None).await.expect_err("the sale should be refused");
        self.k.delete(&self.admin, "PosInvoice", uid(&d), None).await.expect("drop the draft");
        e
    }
    async fn find_one(&self, entity: &str, filters: Value) -> Doc {
        let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&filters).unwrap(), ..Default::default() };
        let page = self.k.list(&self.admin, entity, &q).await.unwrap();
        assert_eq!(page.rows.len(), 1, "{entity} {filters}");
        page.rows[0].clone()
    }
    async fn user(&self, email: &str, roles: &[&str]) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &roles, false).await.expect("user");
        self.k.load_ctx(self.tenant, id, None, "it".into()).await.expect("ctx")
    }
    /// A request to the register's own endpoints.
    async fn site(&self, ctx: &Ctx, method: &str, path: &str, query: Value, body: Value) -> Result<Value, Error> {
        let req = SiteRequest {
            tenant: self.tenant,
            user: Some(ctx.clone()),
            method: method.into(),
            path: path.into(),
            query: query.as_object().cloned().unwrap_or_default(),
            headers: Default::default(),
            body: if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() },
            client_ip: "it".into(),
        };
        let res = ferrum_kernel::Site::handle(&ferrum_app_pos::site::PosSite, &self.k, req).await?;
        Ok(serde_json::from_slice(&res.body).unwrap_or(Value::Null))
    }
    /// An action of a record, as a person's request runs it.
    async fn act(&self, ctx: &Ctx, entity: &str, id: Uuid, action: &str, params: Value) -> Result<Value, Error> {
        self.k.run_action(ctx, entity, id, action, params).await
    }
    /// The paper of a receipt event an action answered (`{event}`), as the register's read-only route gives it.
    async fn paper(&self, ctx: &Ctx, answered: &Value) -> Result<String, Error> {
        let path = format!("/paper/{}", answered["event"].as_str().unwrap_or_default());
        self.page(ctx, "GET", &path, Value::Null, Value::Null).await.map(|(html, _)| html)
    }
}

impl T {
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
    /// The drawer openings recorded for a sale.
    async fn drawers(&self, sale: &Value) -> Vec<Doc> {
        let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"pos_invoice": sale})).unwrap(), ..Default::default() };
        self.k.list(&self.admin, "PosDrawerEvent", &q).await.unwrap().rows
    }
    /// Jobs of `kind` queued under `key`.
    async fn jobs(&self, kind: &str, key: &str) -> i64 {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar("select count(*) from job where tenant_id = $1 and kind = $2 and dedupe_key = $3")
            .bind(self.tenant)
            .bind(kind)
            .bind(key)
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
    /// What a fiscal device answered for a sale, as its add-on would set it.
    async fn fiscal(&self, sale: &Value, answer: Value) {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query("update e_pos_invoice set fiscal = $3 where tenant_id = $1 and id = $2")
            .bind(self.tenant)
            .bind(sale.as_str().unwrap().parse::<Uuid>().unwrap())
            .bind(answer)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    /// A request answered with a page (a receipt), as its text.
    async fn page(&self, ctx: &Ctx, method: &str, path: &str, query: Value, body: Value) -> Result<(String, Vec<(String, String)>), Error> {
        let req = SiteRequest {
            tenant: self.tenant,
            user: Some(ctx.clone()),
            method: method.into(),
            path: path.into(),
            query: query.as_object().cloned().unwrap_or_default(),
            headers: Default::default(),
            body: if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() },
            client_ip: "it".into(),
        };
        let res = ferrum_kernel::Site::handle(&ferrum_app_pos::site::PosSite, &self.k, req).await?;
        Ok((String::from_utf8_lossy(&res.body).to_string(), res.headers))
    }
}

fn pay(mode: &Doc, amount: &str) -> Value {
    json!({"mode_of_payment": mode["id"], "amount": amount})
}

/// A made-up country (installed with the till's own package): its registrations are the customer's tax id, and one
/// starting `TL` is a registered business.
struct Testland;

impl Localization for Testland {
    fn package(&self) -> &'static str {
        "pos"
    }
    fn tax_ids(&self, ctx: &Ctx, entity: &str, record: &Doc) -> Vec<TaxId> {
        field_tax_ids(ctx, entity, record, &["tax_id"])
    }
    fn registered(&self, _ctx: &Ctx, entity: &str, record: &Doc) -> Option<bool> {
        (entity == "Customer").then(|| record.get("tax_id").and_then(Value::as_str).is_some_and(|t| t.starts_with("TL")))
    }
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
fn slice() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    ferrum_app_erp::localization::add(Arc::new(Testland));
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
    let pos_packages: Vec<String> = ferrum_app_pos::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    // The test keeps Point of Sale's handle too, to check what it signs with.
    let mut pos_vault = None;
    hooks.app("pos", &pos_packages, |h| {
        ferrum_app_pos::register(h);
        pos_vault = Some(h.vault());
    });
    let pos_vault = pos_vault.expect("Point of Sale's handle");
    hooks.own("pos", &pos_packages);
    for source in ferrum_app_erp::reports() {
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

    // ───────────── the shop ─────────────
    let inr = t.find_one("Currency", json!({"code": "INR"})).await;
    let company = t.insert(&a, "Company", json!({"company_name": "Corner Shop", "abbr": "CS", "default_currency": inr["id"], "tax_id": "TL-SELLER-1"})).await;
    let cid = uid(&company);
    let output_tax = uid(&t.find_one("Account", json!({"account_name": "Output Tax", "company": cid.to_string()})).await);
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
    let item = |code: &str| json!({"item_code": code, "item_name": code.to_lowercase(), "item_group": products["id"], "stock_uom": nos["id"]});
    let widget = uid(&t.insert(&a, "Item", item("WIDGET")).await);
    let gadget = uid(&t.insert(&a, "Item", item("GADGET")).await);
    for (i, rate) in [(widget, "100"), (gadget, "40")] {
        t.insert(&a, "ItemPrice", json!({"item": i.to_string(), "price_list": selling["id"], "rate": rate, "valid_from": "2020-01-01"})).await;
    }
    let opening = t
        .insert(
            &a,
            "StockEntry",
            json!({"company": cid.to_string(), "purpose": "Opening Stock",
                   "items": [{"item": widget.to_string(), "qty": "100", "basic_rate": "60", "target_warehouse": stores.to_string()},
                             {"item": gadget.to_string(), "qty": "100", "basic_rate": "20", "target_warehouse": stores.to_string()}]}),
        )
        .await;
    t.k.submit(&a, "StockEntry", uid(&opening), None).await.expect("opening stock");
    let mode = |name: &'static str| {
        let t = &t;
        async move { t.find_one("ModeOfPayment", json!({"mode_name": name})).await }
    };
    let (cash, card) = (mode("Cash").await, mode("Card").await);
    let walk_in = uid(&t.find_one("Customer", json!({"customer_name": "Walk-in Customer"})).await);
    let counter = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Counter", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
                   "customer": walk_in.to_string(), "invoice_prefix": "CT",
                   "payments": [{"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true}, {"mode_of_payment": card["id"], "allow_in_returns": true}],
                   "allow_discount_change": true, "max_discount": "10"}),
        )
        .await);
    let cashier = t.user("cashier@shop.test", &["Cashier"]).await;
    let manager = t.user("manager@shop.test", &["POS Manager"]).await;
    let open = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter.to_string()})).await;
    t.k.submit(&cashier, "PosOpeningEntry", uid(&open), None).await.expect("open the till");
    let sale = |items: Value, pays: Value| json!({"pos_profile": counter.to_string(), "items": items, "payments": pays});
    let widgets = |qty: &str| json!([{"item": widget.to_string(), "qty": qty}]);

    // ───────────── 1. the buyer's tax registration ─────────────
    // A number the countries do not take for a business is refused, in words.
    let mut s0 = sale(widgets("1"), json!([pay(&card, "110")]));
    s0["buyer_tax_id"] = json!("XX-9");
    let e = t.refused(&cashier, s0).await;
    assert!(messages(&e).contains("not a registration the country rules accept"), "{e:?}");
    // A registered buyer: the customer is made (the register's default is to find or create), and the sale is a tax invoice of its own.
    let mut s1 = sale(widgets("1"), json!([pay(&card, "110")]));
    s1["buyer_tax_id"] = json!(" TL-555 ");
    s1["buyer_name"] = json!("Acme Ltd");
    let one = t.sell(&cashier, s1).await;
    let acme = t.find_one("Customer", json!({"tax_id": "TL-555"})).await;
    assert_eq!((acme["customer_name"].clone(), one["customer"].clone()), (json!("Acme Ltd"), acme["id"].clone()), "found or made: {one:?}");
    assert_eq!(
        (one["tax_invoice"].clone(), one["invoiced_at_sale"].clone(), one["buyer_tax_id"].clone()),
        (json!(true), json!(true), json!("TL-555")),
        "{one:?}"
    );
    let invoice = t.k.get(&a, "SalesInvoice", one["consolidated_invoice"].as_str().unwrap().parse().unwrap(), false).await.expect("its sales invoice");
    assert_eq!(invoice["customer"], acme["id"], "the buyer's own invoice, made when it was sold");
    let regs = &invoice["tax_registrations"];
    assert!(regs["seller"].to_string().contains("TL-SELLER-1") && regs["buyer"].to_string().contains("TL-555"), "both registrations on it: {regs}");
    assert_eq!(regs["buyer_registered"], json!(true));
    // Again with the same number (spaced and in lower case): the same customer, none made twice.
    let mut s2 = sale(widgets("1"), json!([pay(&card, "110")]));
    s2["buyer_tax_id"] = json!("tl-555");
    let two = t.sell(&cashier, s2).await;
    assert_eq!(two["customer"], acme["id"]);
    // Two tills at once with a number nobody holds: one customer.
    let both = |n: &str| {
        let mut v = sale(widgets("1"), json!([pay(&card, "110")]));
        v["buyer_tax_id"] = json!("TL-777");
        v["buyer_name"] = json!(n.to_string());
        v
    };
    let (x, y) = tokio::join!(t.k.insert(&cashier, "PosInvoice", obj(both("First"))), t.k.insert(&cashier, "PosInvoice", obj(both("Second"))));
    let (x, y) = (x.expect("first"), y.expect("second"));
    let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"tax_id": "TL-777"})).unwrap(), ..Default::default() };
    assert_eq!(t.k.list(&a, "Customer", &q).await.unwrap().rows.len(), 1, "two drafts naming a new number made one customer");
    for d in [&x, &y] {
        let _ = t.k.delete(&cashier, "PosInvoice", uid(d), None).await;
    }
    // Find Only: a number nobody holds is refused, one somebody holds still sells.
    t.k.update(&a, "PosProfile", counter, obj(json!({"buyer_customer": "Find Only"})), None).await.expect("register setting");
    let mut s3 = sale(widgets("1"), json!([pay(&card, "110")]));
    s3["buyer_tax_id"] = json!("TL-888");
    assert!(messages(&t.refused(&cashier, s3).await).contains("no customer holds TL-888"));
    let mut s4 = sale(widgets("1"), json!([pay(&card, "110")]));
    s4["buyer_tax_id"] = json!("TL-555");
    t.sell(&cashier, s4).await;
    // A register that does not invoice at once: the buyer is the customer, the invoice waits for closing.
    t.k.update(&a, "PosProfile", counter, obj(json!({"buyer_customer": "Find or Create", "registered_buyer": "Simplified Receipt"})), None)
        .await
        .expect("setting");
    let mut s5 = sale(widgets("1"), json!([pay(&card, "110")]));
    s5["buyer_tax_id"] = json!("TL-555");
    let five = t.sell(&cashier, s5).await;
    assert_eq!((five["tax_invoice"].clone(), five["invoiced_at_sale"].clone()), (json!(false), json!(false)), "{five:?}");
    // A workspace upgraded from a build that had none of these settings: absent means the defaults.
    let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
    sqlx::query("update e_pos_profile set buyer_customer = null, registered_buyer = null where tenant_id = $1").bind(tenant).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let mut s6 = sale(widgets("1"), json!([pay(&card, "110")]));
    s6["buyer_tax_id"] = json!("TL-999");
    let six = t.sell(&cashier, s6).await;
    assert_eq!((six["tax_invoice"].clone(), six["invoiced_at_sale"].clone()), (json!(true), json!(true)), "defaults: find or create, tax invoice: {six:?}");
    // The threshold: off by default; above it a named buyer is needed (a customer other than the walk-in, or a registration).
    t.sell(&cashier, sale(widgets("10"), json!([pay(&card, "1100")]))).await;
    t.k.update(&a, "PosProfile", counter, obj(json!({"named_buyer_above": "150"})), None).await.expect("threshold");
    let e = t.refused(&cashier, sale(widgets("2"), json!([pay(&card, "220")]))).await;
    assert!(messages(&e).contains("without a named buyer"), "{e:?}");
    t.sell(&cashier, sale(widgets("1"), json!([pay(&card, "110")]))).await;
    let mut named = sale(widgets("2"), json!([pay(&card, "220")]));
    named["customer"] = json!(acme["id"]);
    t.sell(&cashier, named).await;
    let mut regd = sale(widgets("2"), json!([pay(&card, "220")]));
    regd["buyer_tax_id"] = json!("TL-555");
    t.sell(&cashier, regd).await;
    println!("item 1 ok");

    // ───────────── 2. the receipt shows the tax breakdown ─────────────
    t.k.update(&a, "PosProfile", counter, obj(json!({"named_buyer_above": null, "registered_buyer": "Tax Invoice"})), None).await.expect("setting");
    let current = uid(&t.find_one("Account", json!({"account_name": "Current Liabilities", "company": cid.to_string()})).await);
    let owed = t
        .insert(
            &a,
            "Account",
            json!({"account_name": "Gift Cards", "company": cid.to_string(), "parent_account": current.to_string(), "root_type": "Liability"}),
        )
        .await;
    let gift = t
        .insert(
            &a,
            "StoredValueKind",
            json!({"kind_name": "Gift Card", "company": cid.to_string(), "liability_account": owed["id"], "tax_charged": "When Redeemed"}),
        )
        .await;
    let mut card_item = item("GIFT");
    card_item["is_stock_item"] = json!(false);
    card_item["stored_value_kind"] = gift["id"].clone();
    let card_item = uid(&t.insert(&a, "Item", card_item).await);
    t.insert(&a, "ItemPrice", json!({"item": card_item.to_string(), "price_list": selling["id"], "rate": "500", "valid_from": "2020-01-01"})).await;
    let giftcard = t.insert(&a, "ModeOfPayment", json!({"mode_name": "Gift Card", "mode_type": "Stored Value", "stored_value_kind": gift["id"]})).await;
    t.k.update(
        &a,
        "PosProfile",
        counter,
        obj(json!({"receipt_header": "Welcome to the corner shop", "receipt_footer": "Goods can be returned within 30 days",
                   "payments": [{"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true}, {"mode_of_payment": card["id"], "allow_in_returns": true},
                                {"mode_of_payment": giftcard["id"], "allow_in_returns": true}]})),
        None,
    )
    .await
    .expect("the register takes gift cards");
    t.sell(&cashier, sale(json!([{"item": card_item.to_string(), "qty": "1", "stored_value_code": "GIFT-0000-0000-0001"}]), json!([pay(&cash, "500")]))).await;
    let mut by_card = pay(&giftcard, "110");
    by_card["stored_value_code"] = json!("GIFT-0000-0000-0001");
    let mut mixed = sale(
        json!([{"item": widget.to_string(), "qty": "2", "discount_percent": "5"}, {"item": gadget.to_string(), "qty": "1"}]),
        json!([by_card, pay(&cash, "200")]),
    );
    mixed["buyer_tax_id"] = json!("TL-555");
    let paid = t.sell(&cashier, mixed).await;
    let sid = uid(&paid);
    let session = uid(&open);
    // first_receipt_once: an action of the cashier's own open session answers an Original event, once; its paper is a read.
    let print = |key: String| Invocation::new("pos.pos_opening_entry.print_receipt", json!({"id": session, "params": {"sale": sid}})).key(key);
    let first = t.k.invoke(&cashier, print(format!("print:{sid}"))).await.expect("first_receipt_once: printed");
    assert_eq!(first.result["kind"], json!("Original"), "first_receipt_once: {first:?}");
    let html = t.paper(&cashier, &first.result).await.expect("the first receipt");
    for must in [
        "TAX INVOICE",
        "Welcome to the corner shop",
        "TL-SELLER-1",
        "TL-555",
        "Acme Ltd",
        "VAT 10%",
        "Left on the card",
        "Change",
        "Goods can be returned within 30 days",
        "<svg",
    ] {
        assert!(html.contains(must), "the receipt says {must}: {html}");
    }
    assert!(!html.contains("0000-0000") && !html.contains("0000 0000"), "never the card's code: {html}");
    assert!(!html.contains("COPY"), "the first one is not a copy");
    let again = t.act(&cashier, "PosOpeningEntry", session, "print_receipt", json!({"sale": sid})).await;
    assert!(format!("{again:?}").contains("printed already"), "a second first receipt is a copy: {again:?}");
    let repeat = t.k.invoke(&cashier, print(format!("print:{sid}"))).await.expect("first_receipt_once: the same key");
    assert!(repeat.repeated && repeat.result["event"] == first.result["event"], "first_receipt_once: answered with the same event: {repeat:?}");
    // paper_is_for_who_asked: the event's cashier and a manager have its page; another cashier does not even find it.
    let other = t.user("other@shop.test", &["Cashier"]).await;
    t.paper(&manager, &first.result).await.expect("paper_is_for_who_asked: a manager reads it");
    let theirs = t.paper(&other, &first.result).await;
    assert!(matches!(theirs, Err(Error::NotFound(_))), "paper_is_for_who_asked: another cashier: {theirs:?}");
    // The workspace's own wording: a copy of the template it edits.
    let mut mine = t.k.document_template(&a, "pos.receipt").await.expect("the template")["template"].clone();
    mine["languages"]["en"]["body"] = json!(mine["languages"]["en"]["body"].as_str().unwrap().replace("RECEIPT", "SALES SLIP"));
    t.k.save_document_template(&a, &serde_json::from_value(mine).unwrap()).await.expect("edit it");
    let plain = t.sell(&cashier, sale(widgets("1"), json!([pay(&cash, "110")]))).await;
    let printed = t.act(&cashier, "PosOpeningEntry", session, "print_receipt", json!({"sale": uid(&plain)})).await.expect("printed");
    let slip = t.paper(&cashier, &printed).await.unwrap();
    assert!(slip.contains("SALES SLIP") && !slip.contains(">RECEIPT"), "a simplified receipt, in the workspace's words: {slip}");
    println!("item 2 ok");

    // ───────────── 3. reprints, gift receipts, receipts by message ─────────────
    // Each is an action of the caller's own open session naming the sale; its paper is the register's read-only route.
    let at = |extra: Value| {
        let mut v = json!({"sale": sid.to_string()});
        v.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
        v
    };
    let reprint = |who: &Ctx, sess: Uuid, extra: Value| {
        let (t, who, params) = (&t, who.clone(), at(extra));
        async move { t.act(&who, "PosOpeningEntry", sess, "reprint", params).await }
    };
    let copy_please = json!({"kind": "copy", "reason": "Customer asked for a copy"});
    // The business's own reasons for a copy (seeded): one must be given.
    let e = reprint(&cashier, session, json!({"kind": "copy"})).await.unwrap_err();
    assert!(messages(&e).contains("choose one of the business's reasons"), "{e:?}");
    // copy_counted_once: a copy is counted on the sale and numbered on its event, and its paper says so; a gift counts nothing.
    let done = reprint(&cashier, session, copy_please.clone()).await.expect("a copy");
    assert_eq!((done["kind"].clone(), done["copy_no"].clone()), (json!("Copy"), json!(1)), "copy_counted_once: {done}");
    assert_eq!(t.k.get(&a, "PosInvoice", sid, false).await.unwrap()["reprints"], json!(1), "copy_counted_once: counted once");
    let copy = t.paper(&cashier, &done).await.expect("its paper");
    assert!(copy.contains("COPY 1") && copy.contains("TAX INVOICE"), "marked as a copy: {copy}");
    let done2 = reprint(&cashier, session, copy_please.clone()).await.expect("another");
    let copy2 = t.paper(&cashier, &done2).await.unwrap();
    assert!(copy2.contains("COPY 2"), "counted: {copy2}");
    let sold = t.k.get(&a, "PosInvoice", sid, false).await.unwrap();
    assert_eq!(sold["reprints"], json!(2));
    let events =
        t.k.list(
            &a,
            "PosReceiptEvent",
            &ListQuery {
                filters: ferrum_kernel::query::parse_filters(&json!({"pos_invoice": sid.to_string(), "kind": "Copy"})).unwrap(),
                sort: Some("copy_no asc".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .rows;
    assert_eq!(
        events.iter().map(|e| (e["copy_no"].clone(), e["cashier"].clone())).collect::<Vec<_>>(),
        vec![(json!(1), json!("cashier@shop.test")), (json!(2), json!("cashier@shop.test"))]
    );
    assert!(events[0]["printed_at"].is_string(), "when: {:?}", events[0]);
    // A gift receipt has no prices, and is not a copy of the receipt.
    let gift = reprint(&cashier, session, json!({"kind": "gift", "reason": "Customer asked for a copy"})).await.expect("gift");
    assert_eq!((gift["kind"].clone(), gift["copy_no"].clone()), (json!("Gift"), Value::Null), "copy_counted_once: a gift is not numbered");
    let gift_receipt = t.paper(&cashier, &gift).await.unwrap();
    assert!(
        gift_receipt.contains("GIFT RECEIPT") && gift_receipt.contains("widget") && !gift_receipt.contains("253") && !gift_receipt.contains("₹"),
        "no prices: {gift_receipt}"
    );
    assert_eq!(t.k.get(&a, "PosInvoice", sid, false).await.unwrap()["reprints"], json!(2), "copy_counted_once: a gift counts nothing");
    // reprint_needs_the_right_or_an_approval: without the right to reprint a person needs another's approval, once.
    t.insert(&a, "PosRoleLimit", json!({"role": "Cashier", "discount_percent": "10", "reprint": false})).await;
    let e = reprint(&cashier, session, copy_please.clone()).await.unwrap_err();
    assert!(format!("{e:?}").contains("may not reprint"), "reprint_needs_the_right_or_an_approval: {e:?}");
    t.act(&manager, "PosProfile", counter, "set_pin", json!({"pin": "4321"})).await.expect("a pin");
    let approved = t
        .act(
            &cashier,
            "PosOpeningEntry",
            session,
            "approve",
            json!({"approver": "manager@shop.test", "pin": "4321", "act": "Reprint", "reason": "Asked", "sale": sid.to_string()}),
        )
        .await
        .expect("approved");
    let with = json!({"kind": "copy", "reason": "Customer asked for a copy", "approval": approved["approval"]});
    let third = reprint(&cashier, session, with.clone()).await.expect("with the approval");
    assert!(t.paper(&cashier, &third).await.unwrap().contains("COPY 3"));
    let e = reprint(&cashier, session, with).await.unwrap_err();
    assert!(format!("{e:?}").contains("may not reprint"), "reprint_needs_the_right_or_an_approval: an approval is for one copy: {e:?}");
    let limit = t.find_one("PosRoleLimit", json!({"role": "Cashier"})).await;
    t.k.delete(&a, "PosRoleLimit", uid(&limit), None).await.unwrap();
    // colleague_with_the_right_reprints_anothers_sale: in their own open session, a colleague who may reprint gives a copy of
    // another cashier's sale, as before.
    let theirs_open = t.insert(&other, "PosOpeningEntry", json!({"pos_profile": counter.to_string()})).await;
    let theirs_open = uid(&t.k.submit(&other, "PosOpeningEntry", uid(&theirs_open), None).await.expect("the colleague's session"));
    let fourth = reprint(&other, theirs_open, copy_please.clone()).await.expect("colleague_with_the_right_reprints_anothers_sale");
    assert_eq!(fourth["copy_no"], json!(4), "colleague_with_the_right_reprints_anothers_sale: {fourth}");
    assert!(t.paper(&other, &fourth).await.expect("their own copy's paper").contains("COPY 4"));
    // receipt_acts_only_in_your_own_open_session: another cashier does not find this session; a manager, who may write it, is
    // refused; a closed session refuses in its own words.
    let found = reprint(&other, session, copy_please.clone()).await;
    assert!(matches!(found, Err(Error::NotFound(_))), "receipt_acts_only_in_your_own_open_session: another's session: {found:?}");
    let managed = reprint(&manager, session, copy_please.clone()).await;
    assert!(
        matches!(managed, Err(Error::Forbidden(ref m)) if m.contains("your own session")),
        "receipt_acts_only_in_your_own_open_session: a manager: {managed:?}"
    );
    let closing = t.insert(&other, "PosClosingEntry", json!({"pos_opening_entry": theirs_open.to_string()})).await;
    t.k.submit(&manager, "PosClosingEntry", uid(&closing), None).await.expect("the colleague's session closes");
    let closed = reprint(&other, theirs_open, copy_please.clone()).await;
    assert!(
        matches!(closed, Err(Error::Invalid(ref m)) if m == "This session is not open: receipts are given in an open session"),
        "receipt_acts_only_in_your_own_open_session: a closed one: {closed:?}"
    );
    // send_receipt_keeps_the_address_out: by message, to an address the buyer gives, for this receipt only. The address is a
    // secret parameter: it is in the message log, not on the sale, its events, the action's audit entry or its kept receipt.
    let send = |to: &str, consent: &str| json!({"id": session, "params": {"sale": sid, "to": to, "consent": consent}});
    let sent = t.k.invoke(&cashier, Invocation::new("pos.pos_opening_entry.send_receipt", send("buyer@example.test", "once")).key("send-1")).await;
    let sent = sent.expect("sent");
    assert!(sent.result["channels"].as_array().is_some_and(|x| !x.is_empty()), "{sent:?}");
    let log = t.k.message_log(&a, Some(("PosInvoice", sid)), None, 10).await.unwrap();
    assert!(log.iter().any(|m| m["template"] == "pos.receipt_sent"), "in the message log: {log:?}");
    let msg = t.find_one("PosReceiptEvent", json!({"kind": "Message"})).await;
    assert_eq!(msg["consent"], json!("This Receipt Only"));
    assert!(!format!("{msg:?}").contains("buyer@example"), "the address is in the log, not in the event: {msg:?}");
    {
        let mut tx = t.k.db.pool.begin().await.unwrap();
        sqlx::query("select set_config('ferrum.system', 'on', true)").execute(&mut *tx).await.unwrap();
        let audited: Vec<Value> = sqlx::query_scalar("select diff from audit_event where tenant_id = $1 and action = 'action:send_receipt'")
            .bind(t.tenant)
            .fetch_all(&mut *tx)
            .await
            .unwrap();
        assert!(!audited.is_empty() && audited.iter().all(|d| !d.to_string().contains("buyer@example")), "send_receipt_keeps_the_address_out: {audited:?}");
        let kept: Value = sqlx::query_scalar("select result from logic_effect where tenant_id = $1 and effect_key = 'send-1'")
            .bind(t.tenant)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert!(!kept.to_string().contains("buyer@example"), "send_receipt_keeps_the_address_out: the receipt keeps {kept}");
    }
    // paper_is_for_who_asked: a message has no paper.
    let none = t.paper(&cashier, &json!({"event": msg["id"]})).await;
    assert!(matches!(none, Err(Error::NotFound(_))), "paper_is_for_who_asked: a message: {none:?}");
    // A buyer who opts in, a customer of the shop's own: the address goes on their record.
    let email = t.k.get(&a, "Customer", acme_id(&acme), false).await.unwrap();
    assert!(email.get("email").is_none_or(|v| v.is_null()));
    t.act(&cashier, "PosOpeningEntry", session, "send_receipt", at(json!({"to": "acme@buyer.test", "consent": "opt_in"}))).await.expect("sent");
    assert_eq!(t.k.get(&a, "Customer", acme_id(&acme), false).await.unwrap()["email"], json!("acme@buyer.test"));
    // site_no_longer_writes: the register's site has no route that writes.
    for (method, path) in [("POST", "/exchange".to_string()), ("POST", "/reprint".into()), ("POST", "/send".into()), ("GET", format!("/receipt/{sid}"))] {
        let gone = t.site(&cashier, method, &path, json!({"profile": counter.to_string()}), at(json!({"kind": "copy"}))).await;
        assert!(matches!(gone, Err(Error::NotFound(_))), "site_no_longer_writes: {method} {path}: {gone:?}");
    }
    println!("item 3 ok");

    // ───────────── 4. promotions offline in the till ─────────────
    let p10 = uid(&t.insert(&a, "Promotion", json!({"title": "10 off over 150", "gives": "Percent Off the Document", "percent": "10", "min_amount": "150", "priority": 1, "channels": "Point of Sale"})).await);
    t.insert(&a, "Promotion", json!({"title": "3 gadgets for 2", "gives": "Buy and Get", "buy_qty": "2", "get_qty": "1", "get_at": "Free", "qualifying_items": [{"item": gadget.to_string()}], "priority": 5})).await;
    let used = |id: Uuid| {
        let t = &t;
        async move { t.k.get(&t.admin, "Promotion", id, false).await.unwrap()["used_count"].as_i64().unwrap_or(0) }
    };
    // Online the server's engine takes the promotions off the sale, and counts their use once.
    let two = t.sell(&cashier, sale(widgets("2"), json!([pay(&card, "198")]))).await;
    assert_eq!((dec(&two["rounded_total"]), two["applied_promotions"][0]["title"].clone()), (n("198"), json!("10 off over 150")), "{two:?}");
    assert_eq!(used(p10).await, 1);
    let free = t.sell(&cashier, sale(json!([{"item": gadget.to_string(), "qty": "3"}]), json!([pay(&card, "88")]))).await;
    assert_eq!(dec(&free["rounded_total"]), n("88"), "three for two: {free:?}");
    // What the till is given: one signed, versioned snapshot of prices, taxes and promotions.
    let snap = t.site(&cashier, "GET", "/snapshot", json!({"profile": counter.to_string()}), Value::Null).await.expect("snapshot");
    let version = snap["version"].as_str().unwrap().to_string();
    assert!(version.len() == 64 && snap["signature"].as_str().is_some_and(|s| s.len() == 64), "versioned and signed: {version} {}", snap["signature"]);
    // Signed with a key derived from Point of Sale's own key in the workspace for this register and version, never the
    // server's key.
    let purpose = format!("snapshot:{}", hex::encode(Sha256::digest(format!("{counter}:{version}"))));
    let key = pos_vault.derive(&k, ferrum_kernel::vault::Scope::Workspace(tenant), &purpose).await.expect("Point of Sale's key");
    assert_eq!(snap["signature"].as_str(), Some(hex::encode(key.bytes()).as_str()), "signed with Point of Sale's own key");
    assert_eq!(snap["promotions"].as_array().map(Vec::len), Some(2), "{snap}");
    // snapshot_without_the_addon_has_no_variants: without ERP's Stock Operations no item is a variant (the key is there,
    // null) and no template is named.
    assert!(snap["catalog"].as_array().is_some_and(|c| !c.is_empty() && c.iter().all(|i| i.get("variant_of") == Some(&Value::Null))), "{}", snap["catalog"]);
    assert_eq!(snap["templates"], json!([]), "{snap}");
    // ERP's pricing snapshot (schema 1): the price list's prices, the items with their units and rates, the tax rows;
    // and what the till shows.
    assert_eq!((snap["schema"].clone(), snap["channel"].clone()), (json!(1), json!("Point of Sale")), "{snap}");
    let wid = snap["items"].as_array().unwrap().iter().find(|i| i["id"] == json!(widget.to_string())).expect("the widget");
    let price = snap["prices"].as_array().unwrap().iter().find(|p| p["item"] == json!(widget.to_string())).expect("its price");
    assert_eq!(dec(&price["rate"]), n("100"), "{price}");
    assert!(wid["item_group"].is_string() && snap["taxes"].as_array().is_some_and(|x| !x.is_empty()), "{snap}");
    assert!(snap["catalog"].as_array().unwrap().iter().any(|i| i["id"] == json!(widget.to_string()) && i["name"].is_string()), "{snap}");
    // The till's basket, priced by the crate from what it was given, as the server prices it: 2 widgets, 10 off over 150.
    let basket = json!({"snapshot": snap.clone(), "basket": {"lines": [{"item": widget.to_string(), "qty": "2"}], "at": format!("{} 12:00", t.k.get(&a, "PosInvoice", uid(&two), false).await.unwrap()["posting_date"].as_str().unwrap())}});
    let priced: Value = serde_json::from_str(&ferrum_erp_pricing::price_json(&basket.to_string())).unwrap();
    assert_eq!((dec(&priced["totals"]["rounded_total"]), priced["applied"][0]["promotion"].clone()), (n("198"), json!(p10.to_string())), "{priced}");
    let again = t.site(&cashier, "GET", "/snapshot", json!({"profile": counter.to_string()}), Value::Null).await.unwrap();
    assert_eq!(again["version"], json!(version), "the same content is the same version");
    let offline = |items: Value, pays: Value, total: &str, snapshot: &str| {
        let mut v = sale(items, pays);
        v["sold_offline"] = json!(true);
        v["price_snapshot"] = json!(snapshot);
        v["till_total"] = json!(total);
        v
    };
    let diff_of = |sale_id: Uuid| {
        let t = &t;
        async move {
            let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"pos_invoice": sale_id.to_string()})).unwrap(), ..Default::default() };
            t.k.list(&t.admin, "PosPriceDifference", &q).await.unwrap().rows
        }
    };
    // Sold offline and priced the same by the till, the snapshot and the server: nothing to look at.
    let ok = t.sell(&cashier, offline(widgets("2"), json!([pay(&card, "198")]), "198", &version)).await;
    assert_eq!(dec(&ok["replay_total"]), n("198"), "the snapshot's engine and the server's agree: {ok:?}");
    assert!(diff_of(uid(&ok)).await.is_empty());
    // The promotions the snapshot gave are the sale's: ERP checked and kept them, under the sale's source, and counted
    // their use once; the Promotions Given report has the till's sales.
    let kept = ok["applied_promotions"].as_array().unwrap();
    assert_eq!(
        (kept.len(), kept[0]["title"].clone(), dec(&kept[0]["amount"]), kept[0]["source"].clone(), kept[0]["counted_elsewhere"].clone()),
        (1, json!("10 off over 150"), n("20"), json!(format!("pos:{}", uid(&ok))), json!(false)),
        "{ok:?}"
    );
    assert_eq!(used(p10).await, 2, "the online sale's and this one's");
    let day = ok["posting_date"].as_str().unwrap().to_string();
    let raw = [("company", cid.to_string()), ("from_date", day.clone()), ("to_date", day)].into_iter().map(|(a, b)| (a.to_string(), b)).collect();
    let report = ferrum_domain::reports::run(&t.k, &a, "promotions", &raw).await.expect("promotions report");
    let at_till: Decimal = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["promotion"] == json!("10 off over 150") && r["channel"] == json!("Point of Sale"))
        .map(|r| dec(&r["discount"]))
        .sum();
    assert_eq!(at_till, n("40"), "the online sale and the offline one: {report}");
    // The till's total is not what its snapshot gives: the sale stands as paid, a difference waits for a person.
    let wrong = t.sell(&cashier, offline(widgets("2"), json!([pay(&card, "198")]), "190", &version)).await;
    let d = diff_of(uid(&wrong)).await;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(
        (dec(&d[0]["till_total"]), dec(&d[0]["replay_total"]), dec(&d[0]["sale_total"]), d[0]["status"].clone()),
        (n("190"), n("198"), n("198"), json!("Open"))
    );
    t.k.run_action(&manager, "PosPriceDifference", uid(&d[0]), "review", json!({"resolution": "till was out of date"})).await.expect("reviewed");
    assert_eq!(diff_of(uid(&wrong)).await[0]["status"], json!("Reviewed"));
    // A free item and a basket the promotions treat differently still agree: three gadgets and a widget.
    let mix = json!([{"item": gadget.to_string(), "qty": "3"}, {"item": widget.to_string(), "qty": "1"}]);
    let combined = t.sell(&cashier, offline(mix, json!([pay(&card, "178.2")]), "178.2", &version)).await;
    assert_eq!((dec(&combined["rounded_total"]), dec(&combined["replay_total"])), (n("178.2"), n("178.2")), "{combined:?}");
    assert!(diff_of(uid(&combined)).await.is_empty());
    // A price changed after the snapshot: the server prices with what it holds now and says so; payments that
    // cover it are enough, nothing is changed on the quiet.
    let price = t.find_one("ItemPrice", json!({"item": widget.to_string()})).await;
    t.k.update(&a, "ItemPrice", uid(&price), obj(json!({"rate": "120"})), None).await.expect("a new price");
    let dearer = t.sell(&cashier, offline(widgets("1"), json!([pay(&cash, "150")]), "110", &version)).await;
    let d = diff_of(uid(&dearer)).await;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!((dec(&d[0]["till_total"]), dec(&d[0]["replay_total"]), dec(&d[0]["sale_total"])), (n("110"), n("110"), n("132")));
    // Paid what the till said and no more: the sale cannot be recorded at the new price, and waits as before.
    let e = t.refused(&cashier, offline(widgets("1"), json!([pay(&card, "110")]), "110", &version)).await;
    assert!(messages(&e).contains("insufficient payment"), "{e:?}");
    // A snapshot nobody kept: a difference that says so.
    let lost = t.sell(&cashier, offline(widgets("1"), json!([pay(&cash, "150")]), "132", &"f".repeat(64))).await;
    let d = diff_of(uid(&lost)).await;
    assert_eq!((d.len(), d[0]["snapshot_kept"].clone()), (1, json!(false)), "{d:?}");
    // A promotion that ran out since the snapshot: the sale is still taken, with a difference.
    t.k.update(&a, "Promotion", p10, obj(json!({"max_uses": "1"})), None).await.expect("used up");
    let ran_out = t.sell(&cashier, offline(widgets("2"), json!([pay(&cash, "300")]), "216", &version)).await;
    assert_eq!(diff_of(uid(&ran_out)).await.len(), 1);
    // The upkeep forgets what is old, and copes with a workspace that has none yet.
    ferrum_app_pos::maintenance(&t.k, t.tenant).await.expect("upkeep");
    println!("item 4 ok");

    // ───────────── 5. returns and exchanges ─────────────
    let assets = uid(&t.find_one("Account", json!({"account_name": "Current Assets", "company": cid.to_string()})).await);
    let clearing = t
        .insert(
            &a,
            "Account",
            json!({"account_name": "Exchange Clearing", "company": cid.to_string(), "parent_account": assets.to_string(), "root_type": "Asset"}),
        )
        .await;
    let swap = t
        .insert(
            &a,
            "ModeOfPayment",
            json!({"mode_name": "Exchange", "mode_type": "General", "accounts": [{"company": cid.to_string(), "account": clearing["id"]}]}),
        )
        .await;
    let policy = t.insert(&a, "PosReturnPolicy", json!({"policy_name": "Shop", "store_credit": giftcard["id"], "exchange_mode": swap["id"]})).await;
    let modes = |card_refunds: bool| {
        json!([{"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true}, {"mode_of_payment": card["id"], "allow_in_returns": card_refunds},
               {"mode_of_payment": giftcard["id"], "allow_in_returns": true}, {"mode_of_payment": swap["id"], "allow_in_returns": true}])
    };
    t.k.update(&a, "PosProfile", counter, obj(json!({"return_policy": policy["id"], "payments": modes(true)})), None).await.expect("a return policy");
    let bought = t.sell(&cashier, sale(widgets("2"), json!([pay(&card, "264")]))).await;
    let (bid, line_id) = (uid(&bought), bought["items"][0]["id"].clone());
    let plan = |_: Option<&str>| plan_for(&t, &cashier, counter, bid, &line_id);
    // One of the two widgets back: refunded to the card it was paid with.
    let p = plan(None).await;
    assert_eq!(
        (dec(&p["total"]), p["refunds"].as_array().map(Vec::len), p["refunds"][0]["name"].clone(), dec(&p["refunds"][0]["amount"])),
        (n("132"), Some(1), json!("Card"), n("132")),
        "{p}"
    );
    // The register stops refunding to cards: the share goes onto store credit (the policy's default), or out as cash when it says so.
    t.k.update(&a, "PosProfile", counter, obj(json!({"payments": modes(false)})), None).await.unwrap();
    let p = plan(None).await;
    assert_eq!((p["refunds"][0]["name"].clone(), dec(&p["refunds"][0]["amount"]), dec(&p["unplaced"])), (json!("Gift Card"), n("132"), n("0")), "{p}");
    t.k.update(&a, "PosReturnPolicy", uid(&policy), obj(json!({"unrefundable_to": "Cash"})), None).await.unwrap();
    let p = plan(None).await;
    assert_eq!((p["refunds"][0]["name"].clone(), dec(&p["refunds"][0]["amount"])), (json!("Cash"), n("132")), "{p}");
    // An exchange against the receipt is planned by the server as /exchange settles it: what goes out is priced for the
    // customer, the return pays for it, and only what is left over is refunded (or the customer pays the rest).
    let swap_plan = |out: Value| {
        let body = json!({"profile": counter.to_string(), "lines": [{"line": line_id.clone(), "qty": "1"}], "out": out});
        let (t, cashier, path) = (&t, &cashier, format!("/returns/{bid}/plan"));
        async move { t.site(cashier, "POST", &path, json!({"profile": counter.to_string()}), body).await }
    };
    let p = swap_plan(json!([{"item": gadget.to_string(), "qty": "1"}])).await.expect("an exchange plan");
    let x = &p["exchange"];
    assert_eq!(
        (dec(&p["total"]), dec(&x["out_total"]), dec(&x["carried"]), dec(&x["due"]), dec(&x["refund"])),
        (n("132"), n("44"), n("44"), n("0"), n("88")),
        "{p}"
    );
    assert_eq!(p["refunds"].as_array().unwrap().iter().map(|r| dec(&r["amount"])).sum::<Decimal>(), n("88"), "{p}");
    let p = swap_plan(json!([{"item": widget.to_string(), "qty": "2"}])).await.expect("the customer pays the rest");
    let x = &p["exchange"];
    assert_eq!((dec(&x["due"]), dec(&x["refund"])), (dec(&x["out_total"]) - n("132"), n("0")), "{p}");
    assert!(dec(&x["due"]) > Decimal::ZERO && p["refunds"].as_array().unwrap().iter().all(|r| dec(&r["amount"]).is_zero()), "{p}");
    // The plan is a proposal; the return follows it and is held to the same rules.
    let one_back = |sale_id: Uuid, line: &Value, pays: Value| json!({"pos_profile": counter.to_string(), "is_return": true, "return_against": sale_id.to_string(), "items": [{"item": widget.to_string(), "qty": "-1", "original_line": line}], "payments": pays});
    let returned = t.sell(&cashier, one_back(bid, &line_id, json!([pay(&cash, "-132")]))).await;
    assert_eq!(dec(&returned["rounded_total"]), n("-132"), "{returned:?}");
    // Found by its receipt number, scanned whole; the register's window says until when it comes back.
    let found = t.site(&cashier, "GET", "/returns", json!({"profile": counter.to_string(), "q": bought["number"]}), Value::Null).await.unwrap();
    assert_eq!(
        (found["rows"][0]["id"].clone(), found["rows"][0]["returns_until"].is_string(), found["window_days"].clone()),
        (bought["id"].clone(), true, json!(30)),
        "{found}"
    );
    // Past the window: the lookup says so, and the return is refused (the window is the register's policy, 30 days here).
    let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
    sqlx::query("update e_pos_invoice set posting_date = current_date - 40 where tenant_id = $1 and id = $2")
        .bind(tenant)
        .bind(bid)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let old = t.site(&cashier, "GET", "/returns", json!({"profile": counter.to_string(), "q": bought["number"]}), Value::Null).await.unwrap();
    assert!(old["rows"][0]["blocked"].as_str().is_some_and(|b| b.contains("past the days")), "found by its number whatever its age: {old}");
    let e = t.refused(&cashier, one_back(bid, &line_id, json!([pay(&cash, "-132")]))).await;
    assert!(messages(&e).contains("older than the 30 days"), "{e:?}");
    // Two tills return the last widget of a sale at once: one gets it, the other is told nothing is left (the sale is
    // locked while a return is checked, and what earlier returns took is read after the lock).
    t.k.update(&a, "PosProfile", counter, obj(json!({"payments": modes(true)})), None).await.unwrap();
    let last = t.sell(&cashier, sale(widgets("1"), json!([pay(&card, "132")]))).await;
    let (lid, lline) = (uid(&last), last["items"][0]["id"].clone());
    let (r1, r2) = (
        t.insert(&cashier, "PosInvoice", one_back(lid, &lline, json!([pay(&cash, "-132")]))).await,
        t.insert(&cashier, "PosInvoice", one_back(lid, &lline, json!([pay(&cash, "-132")]))).await,
    );
    let (x, y) = tokio::join!(t.k.submit(&cashier, "PosInvoice", uid(&r1), None), t.k.submit(&cashier, "PosInvoice", uid(&r2), None));
    let outcomes = [x, y];
    assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1, "one of two simultaneous returns of the same widget: {outcomes:?}");
    let loser = outcomes.iter().find_map(|r| r.as_ref().err()).unwrap();
    assert!(messages(loser).contains("can still come back"), "{loser:?}");
    let sheet = t.site(&cashier, "GET", &format!("/returns/{lid}"), json!({"profile": counter.to_string()}), Value::Null).await.unwrap();
    assert_eq!(dec(&sheet["lines"][0]["left"]), n("0"), "nothing left to return: {sheet}");
    println!("item 5 ok");

    // ───────────── 6. cash management ─────────────
    let current_assets = uid(&t.find_one("Account", json!({"account_name": "Current Assets", "company": cid.to_string()})).await);
    let expenses = uid(&t.find_one("Account", json!({"account_name": "Indirect Expenses", "company": cid.to_string()})).await);
    let safe = t
        .insert(
            &a,
            "Account",
            json!({"account_name": "Shop Safe", "company": cid.to_string(), "parent_account": current_assets.to_string(), "root_type": "Asset"}),
        )
        .await;
    let petty = t
        .insert(
            &a,
            "Account",
            json!({"account_name": "Petty Expenses", "company": cid.to_string(), "parent_account": expenses.to_string(), "root_type": "Expense"}),
        )
        .await;
    let over_short = t
        .insert(
            &a,
            "Account",
            json!({"account_name": "Till Over and Short", "company": cid.to_string(), "parent_account": expenses.to_string(), "root_type": "Expense"}),
        )
        .await;
    let kiosk = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Kiosk", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"], "customer": walk_in.to_string(), "invoice_prefix": "KS",
                   "payments": [{"mode_of_payment": cash["id"], "is_default": true, "allow_in_returns": true}, {"mode_of_payment": card["id"], "allow_in_returns": true}],
                   "blind_close": true, "safe_account": safe["id"], "cash_difference_account": over_short["id"]}),
        )
        .await);
    let kiosk_cashier = t.user("kiosk@shop.test", &["Cashier"]).await;
    let float = t
        .insert(
            &kiosk_cashier,
            "PosOpeningEntry",
            json!({"pos_profile": kiosk.to_string(), "balance_details": [{"mode_of_payment": cash["id"], "opening_amount": "500"}]}),
        )
        .await;
    let session = uid(&t.k.submit(&kiosk_cashier, "PosOpeningEntry", uid(&float), None).await.expect("open with a float"));
    t.sell(&kiosk_cashier, json!({"pos_profile": kiosk.to_string(), "items": [{"item": gadget.to_string(), "qty": "2"}, {"item": widget.to_string(), "qty": "1"}], "payments": [pay(&cash, "300")]})).await;
    let movement = |kind: &str, amount: &str, extra: Value| {
        let mut v = json!({"pos_opening_entry": session.to_string(), "movement_type": kind, "amount": amount});
        v.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
        v
    };
    // Paid in and paid out, with their reasons.
    let e = t.k.insert(&kiosk_cashier, "PosCashMovement", obj(movement("Cash Out", "20", json!({"account": petty["id"]})))).await.unwrap_err();
    assert!(format!("{e:?}").contains("reason"), "a reason is needed: {e:?}");
    for (kind, amount, account, reason) in [("Cash In", "50", &safe["id"], "float top-up"), ("Cash Out", "20", &petty["id"], "milk")] {
        let m = t.insert(&kiosk_cashier, "PosCashMovement", movement(kind, amount, json!({"account": account, "reason": reason}))).await;
        t.k.submit(&kiosk_cashier, "PosCashMovement", uid(&m), None).await.expect("moved");
    }
    // The drawer holds 500 + (the sale: 2 gadgets and a widget, 80 + 120 = 200 and 10% tax = 220) + 50 - 20 = 750.
    // A drop goes to the register's safe, and never takes more than the drawer holds.
    let e = t.k.insert(&kiosk_cashier, "PosCashMovement", obj(movement("Safe Drop", "5000", json!({})))).await;
    let e = match e {
        Ok(d) => t.k.submit(&kiosk_cashier, "PosCashMovement", uid(&d), None).await.unwrap_err(),
        Err(e) => e,
    };
    // Counting blind: the refusal says no figure the count is checked against.
    assert!(messages(&e).contains("cannot take more than the drawer holds") && !messages(&e).contains("750"), "{e:?}");
    let drop = t.insert(&kiosk_cashier, "PosCashMovement", movement("Safe Drop", "200", json!({}))).await;
    assert_eq!(drop["account"], safe["id"], "to the register's safe: {drop:?}");
    t.k.submit(&kiosk_cashier, "PosCashMovement", uid(&drop), None).await.expect("dropped");
    assert_eq!(t.gl("Shop Safe").await, n("200") - n("50"), "dropped in, and paid in out of it");
    // A movement takes the company's currency as it is made: its paper reads it.
    assert_eq!(t.k.get(&a, "PosCashMovement", uid(&drop), false).await.unwrap()["currency"], json!(inr["id"]), "the company's");
    let (slip, _) =
        (String::from_utf8_lossy(&t.k.render_document(&manager, "pos.cash_slip", uid(&drop), None, false).await.expect("a slip").bytes).to_string(), ());
    assert!(slip.contains("SAFE DROP") && slip.contains("200"), "{slip}");
    // Counting blind: the closing does not say what the drawer was expected to hold until it is counted.
    let close = t.insert(&kiosk_cashier, "PosClosingEntry", json!({"pos_opening_entry": session.to_string()})).await;
    assert!(close["payments"].as_array().unwrap().iter().all(|r| r["expected_amount"].is_null()), "nothing to see before counting: {close:?}");
    // Nor anything to work it out from: the shift's sales, refunds, taxes and movements, on the closing, on its paper,
    // or in a report the cashier runs (a manager's shows them).
    for f in ["grand_total", "net_total", "total_taxes", "refund_total", "paid_in", "paid_out", "safe_drops", "total_difference"] {
        assert!(close[f].is_null(), "{f} before counting: {close:?}");
    }
    assert_eq!(close["tax_rows"], json!([]));
    let paper = String::from_utf8_lossy(&t.k.render_document(&kiosk_cashier, "pos.shift_report", uid(&close), None, false).await.expect("an X report").bytes)
        .to_string();
    assert!(paper.contains("Counted blind") && !paper.contains("220") && !paper.contains("550"), "{paper}");
    let run = |who: &Ctx, name: &'static str, extra: Vec<(&'static str, String)>| {
        let mut raw: std::collections::HashMap<String, String> =
            [("company".to_string(), cid.to_string()), ("pos_profile".to_string(), kiosk.to_string())].into();
        raw.extend(extra.into_iter().map(|(a, b)| (a.to_string(), b)));
        let (k, who) = (t.k.clone(), who.clone());
        async move { ferrum_app_pos::reports()[0].run(&k, &who, name, &raw).await.expect(name) }
    };
    let x = run(&kiosk_cashier, "pos_sales_summary", vec![("pos_opening_entry", session.to_string())]).await;
    assert!(x["rows"].as_array().unwrap().is_empty() && dec(&x["meta"]["grand_total"]).is_zero(), "the cashier's X report: {x}");
    assert!(x["meta"]["session"]["reconciliation"].as_array().unwrap().iter().all(|r| r["expected"].is_null()), "{x}");
    for name in ["pos_daily_sales", "pos_top_items", "pos_hourly_sales"] {
        let out = run(&kiosk_cashier, name, vec![]).await;
        assert!(out["rows"].as_array().unwrap().is_empty(), "{name}: {out}");
    }
    let seen = run(&manager, "pos_sales_summary", vec![("pos_opening_entry", session.to_string())]).await;
    assert_eq!(dec(&seen["meta"]["grand_total"]), n("220"), "a manager's: {seen}");
    let e = t.k.submit(&manager, "PosClosingEntry", uid(&close), None).await.unwrap_err();
    assert!(messages(&e).contains("count every payment method"), "{e:?}");
    // The count: 545 where 550 was expected (500 + 220 + 50 - 20 - 200), and the card terminal's 0.
    let rows = close["payments"].as_array().unwrap().clone();
    let counted: Vec<Value> = rows
        .iter()
        .map(
            |r| json!({"id": r["id"], "mode_of_payment": r["mode_of_payment"], "closing_amount": if r["mode_of_payment"] == cash["id"] { "545" } else { "0" }}),
        )
        .collect();
    let close = t.k.update(&kiosk_cashier, "PosClosingEntry", uid(&close), obj(json!({"payments": counted})), None).await.expect("counted");
    let cash_row = close["payments"].as_array().unwrap().iter().find(|r| r["mode_of_payment"] == cash["id"]).unwrap().clone();
    assert_eq!((dec(&cash_row["expected_amount"]), dec(&cash_row["difference"])), (n("550"), n("-5")), "seen after the count: {cash_row}");
    assert_eq!(dec(&close["grand_total"]), n("220"), "every way counted: the figures come back");
    let closed = t.k.submit(&manager, "PosClosingEntry", uid(&close), None).await.expect("closed");
    assert_eq!(
        (dec(&closed["paid_in"]), dec(&closed["paid_out"]), dec(&closed["safe_drops"]), dec(&closed["total_difference"])),
        (n("50"), n("20"), n("200"), n("-5")),
        "{closed:?}"
    );
    assert_eq!(closed["blind"], json!(true));
    let tax = closed["tax_rows"].as_array().unwrap();
    assert_eq!((tax.len(), dec(&tax[0]["taxable_amount"]), dec(&tax[0]["tax_amount"])), (1, n("200"), n("20")), "the tax by rate: {tax:?}");
    // The shortage is posted to the account the register names, through the ledger.
    assert_eq!(t.gl("Till Over and Short").await, n("5"), "short by 5: an expense");
    // The shift report, as a paper and as a report source.
    let paper = String::from_utf8_lossy(&t.k.render_document(&manager, "pos.shift_report", uid(&closed), None, false).await.expect("the shift report").bytes)
        .to_string();
    for must in ["SHIFT REPORT", "Kiosk", "Dropped to the safe", "Paid in", "Over / short", "VAT 10%"] {
        assert!(paper.contains(must), "the shift report says {must}: {paper}");
    }
    let params: std::collections::HashMap<String, String> = [("company".to_string(), cid.to_string()), ("pos_profile".to_string(), kiosk.to_string())].into();
    let reports = ferrum_app_pos::reports();
    let out = reports[0].run(&t.k, &manager, "pos_shift_report", &params).await.expect("the report");
    let first = &out["rows"][0];
    assert_eq!((dec(&first["safe_drops"]), dec(&first["difference"]), dec(&first["paid_out"])), (n("200"), n("-5"), n("20")), "{out}");
    // A register that does not close blind, as every one did before: what was expected shows at once, and an empty count is as expected.
    let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
    sqlx::query("update e_pos_profile set blind_close = false, safe_account = null where tenant_id = $1 and id = $2")
        .bind(tenant)
        .bind(kiosk)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let again = t
        .insert(
            &kiosk_cashier,
            "PosOpeningEntry",
            json!({"pos_profile": kiosk.to_string(), "balance_details": [{"mode_of_payment": cash["id"], "opening_amount": "100"}]}),
        )
        .await;
    let session2 = uid(&t.k.submit(&kiosk_cashier, "PosOpeningEntry", uid(&again), None).await.expect("open again"));
    // A shift's tax by rate is its sales' own breakdowns: a book taxed at its own 0% beside a widget at 10% is two rows,
    // not all at the tax row's rate.
    let mut book = item("BOOK");
    book["is_stock_item"] = json!(false);
    book["tax_rates"] = json!([{"tax_account": output_tax.to_string(), "rate": "0"}]);
    let book = uid(&t.insert(&a, "Item", book).await);
    t.insert(&a, "ItemPrice", json!({"item": book.to_string(), "price_list": selling["id"], "rate": "50", "valid_from": "2020-01-01"})).await;
    let both = json!([{"item": widget.to_string(), "qty": "1"}, {"item": book.to_string(), "qty": "1"}]);
    t.sell(&kiosk_cashier, json!({"pos_profile": kiosk.to_string(), "items": both, "payments": [pay(&card, "182")]})).await;
    let open_close = t.insert(&kiosk_cashier, "PosClosingEntry", json!({"pos_opening_entry": session2.to_string()})).await;
    let rows_: Vec<(Value, Decimal, Decimal, Decimal)> = open_close["tax_rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["description"].clone(), dec(&r["rate"]), dec(&r["taxable_amount"]), dec(&r["tax_amount"])))
        .collect();
    assert_eq!(rows_, [(json!("VAT 10%"), n("0"), n("50"), n("0")), (json!("VAT 10%"), n("10"), n("120"), n("12"))], "{open_close:?}");
    assert!(open_close["payments"].as_array().unwrap().iter().any(|r| dec(&r["expected_amount"]) == n("100")), "{open_close:?}");
    t.k.submit(&manager, "PosClosingEntry", uid(&open_close), None).await.expect("an uncounted close, as before");
    println!("item 6 ok");

    // Erasure of a buyer: the name and registration they gave on their sales go, the sales stay as sold.
    let sold = t.k.get(&a, "PosInvoice", uid(&one), false).await.unwrap();
    assert_eq!((sold["buyer_name"].clone(), sold["buyer_tax_id"].clone()), (json!("Acme Ltd"), json!("TL-555")));
    let out = t.k.erase_personal_data(&a, "acme@buyer.test", "the buyer asked").await.expect("erased");
    let after = t.k.get(&a, "PosInvoice", uid(&one), false).await.unwrap();
    assert!(after["buyer_name"].is_null() && after["buyer_tax_id"].is_null(), "{out} {after:?}");
    assert_eq!((after["rounded_total"].clone(), after["customer"].clone()), (sold["rounded_total"].clone(), sold["customer"].clone()));

    // receipt_and_shift_report_show_the_tip: at a register that takes tips, the receipt shows the tip under the total and the
    // shift report the shift's tips.
    let liabilities = uid(&t.find_one("Account", json!({"account_name": "Current Liabilities", "company": cid.to_string()})).await);
    let tips = t
        .insert(
            &a,
            "Account",
            json!({"account_name": "Tips Payable", "company": cid.to_string(), "parent_account": liabilities.to_string(), "root_type": "Liability"}),
        )
        .await;
    let corner = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Tips Corner", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"], "customer": walk_in.to_string(),
                   "invoice_prefix": "TC", "payments": [{"mode_of_payment": cash["id"], "is_default": true}], "tip_account": tips["id"]}),
        )
        .await);
    let shift = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": corner.to_string()})).await;
    let shift = uid(&t.k.submit(&cashier, "PosOpeningEntry", uid(&shift), None).await.expect("a session at the corner"));
    let tipped = t.sell(&cashier, json!({"pos_profile": corner.to_string(), "items": widgets("1"), "payments": [pay(&cash, "500")], "tip_amount": "7"})).await;
    let printed = t.act(&cashier, "PosOpeningEntry", shift, "print_receipt", json!({"sale": tipped["id"]})).await.expect("printed");
    let receipt = t.paper(&cashier, &printed).await.expect("its page");
    assert!(receipt.contains("<td>Tip</td>") && receipt.contains("7.00"), "receipt_and_shift_report_show_the_tip: {receipt}");
    let close = t.insert(&cashier, "PosClosingEntry", json!({"pos_opening_entry": shift.to_string()})).await;
    assert_eq!(dec(&close["tips"]), n("7"), "receipt_and_shift_report_show_the_tip: {close:?}");
    let report = String::from_utf8_lossy(&t.k.render_document(&manager, "pos.shift_report", uid(&close), None, false).await.expect("the shift report").bytes)
        .to_string();
    assert!(report.contains("<td>Tips</td>") && report.contains("7.00"), "receipt_and_shift_report_show_the_tip: {report}");

    // a_closing_of_six_hundred_tipped_sales_posts_one_merged_entry_per_day: 300 sales yesterday and 300 today at one
    // register, each 1.10 with a tip of 1.00 in cash. The closing's lines (a payment and a tip a sale, more than the 500 an
    // entry takes unmerged) go to ERP merged: one entry a day, one tips line in each, each under its day's key.
    let today = a.today();
    let yesterday = today.pred_opt().unwrap();
    let years =
        t.k.list(
            &a,
            "FiscalYear",
            &ListQuery { filters: ferrum_kernel::query::parse_filters(&json!({"company": cid.to_string()})).unwrap(), ..Default::default() },
        )
        .await
        .unwrap()
        .rows;
    let day_of = |v: &Value| chrono::NaiveDate::parse_from_str(v.as_str().unwrap(), "%Y-%m-%d").unwrap();
    if !years.iter().any(|y| day_of(&y["start_date"]) <= yesterday && yesterday <= day_of(&y["end_date"])) {
        // Today is a year's first day: yesterday's year is made, as nothing posts into a year that is not there.
        let start = years.iter().map(|y| day_of(&y["start_date"])).min().unwrap();
        t.insert(
            &a,
            "FiscalYear",
            json!({"year_name": "The year before", "company": cid.to_string(), "start_date": (start - chrono::Months::new(12)).to_string(),
                   "end_date": start.pred_opt().unwrap().to_string()}),
        )
        .await;
    }
    let token = uid(&t.insert(&a, "Item", item("TOKEN")).await);
    t.insert(&a, "ItemPrice", json!({"item": token.to_string(), "price_list": selling["id"], "rate": "1", "valid_from": "2020-01-01"})).await;
    let tokens_in = t
        .insert(
            &a,
            "StockEntry",
            json!({"company": cid.to_string(), "purpose": "Opening Stock", "posting_date": yesterday.to_string(),
                   "items": [{"item": token.to_string(), "qty": "600", "basic_rate": "0.5", "target_warehouse": stores.to_string()}]}),
        )
        .await;
    t.k.submit(&a, "StockEntry", uid(&tokens_in), None).await.expect("tokens in stock");
    let jar = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Tip Jar", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"], "customer": walk_in.to_string(),
                   "invoice_prefix": "TJ", "payments": [{"mode_of_payment": cash["id"], "is_default": true}], "tip_account": tips["id"]}),
        )
        .await);
    let jar_shift = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": jar.to_string(), "posting_date": yesterday.to_string()})).await;
    let jar_shift = uid(&t.k.submit(&cashier, "PosOpeningEntry", uid(&jar_shift), None).await.expect("a session at the jar since yesterday"));
    for day in [yesterday, today] {
        for _ in 0..300 {
            t.sell(
                &cashier,
                json!({"pos_profile": jar.to_string(), "posting_date": day.to_string(), "items": [{"item": token.to_string(), "qty": "1"}],
                       "payments": [pay(&cash, "2.10")], "tip_amount": "1"}),
            )
            .await;
        }
    }
    let jar_close = t.insert(&manager, "PosClosingEntry", json!({"pos_opening_entry": jar_shift.to_string()})).await;
    let jar_close =
        t.k.submit(&manager, "PosClosingEntry", uid(&jar_close), None).await.expect("a_closing_of_six_hundred_tipped_sales_posts_one_merged_entry_per_day");
    assert_eq!(dec(&jar_close["tips"]), n("600"), "a_closing_of_six_hundred_tipped_sales_posts_one_merged_entry_per_day: the shift's tips");
    let jar_close = uid(&jar_close);
    let per_day: Vec<(chrono::NaiveDate, i64, i64, Decimal)> = {
        let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
        sqlx::query_as(
            "select e.posting_date, count(distinct e.id), count(l.*) filter (where l.account_id = $3), coalesce(sum(l.credit) filter (where l.account_id = $3), 0) \
             from journal_entry e join journal_line l on l.tenant_id = e.tenant_id and l.entry_id = e.id \
             where e.tenant_id = $1 and e.source_id = $2 and e.reversal_of is null group by 1 order by 1",
        )
        .bind(tenant)
        .bind(jar_close)
        .bind(uid(&tips))
        .fetch_all(&mut *tx)
        .await
        .unwrap()
    };
    assert_eq!(
        per_day,
        vec![(yesterday, 1, 1, n("300")), (today, 1, 1, n("300"))],
        "a_closing_of_six_hundred_tipped_sales_posts_one_merged_entry_per_day: (day, entries, tips lines, tips)"
    );
    for day in [yesterday, today] {
        let key = format!("pos:post:{jar_close}:{day}");
        let kept: i64 = {
            let mut tx = t.k.db.tenant_tx(tenant).await.unwrap();
            sqlx::query_scalar("select count(*) from idempotency_key where tenant_id = $1 and key = $2")
                .bind(tenant)
                .bind(&key)
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        };
        assert_eq!(kept, 1, "a_closing_of_six_hundred_tipped_sales_posts_one_merged_entry_per_day: the day's key {key}");
    }

    // ───────────── devices: the original to one printer, its drawer, No Sale, the fiscal seam (S14-10) ─────────────
    // A register's devices are records (a widget costs 132 with its tax by now). Printing the original names the printer: issued once under the sale's lock, then
    // settled by what the printer did (a print that never left gives the original back); a sale paid in cash opens that
    // printer's drawer once, recorded; opening it without a sale takes the right or another person's approval.
    let bench = uid(&t
        .insert(
            &a,
            "PosProfile",
            json!({"profile_name": "Bench", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"], "customer": walk_in.to_string(),
                   "invoice_prefix": "BN", "payments": [{"mode_of_payment": cash["id"], "is_default": true}, {"mode_of_payment": card["id"]}]}),
        )
        .await);
    let device = |name: &str, kind: &str, route: &str, drawer: &str| json!({"device_name": name, "profile": bench.to_string(), "kind": kind, "route": route, "cash_drawer": drawer});
    let printer = uid(&t.insert(&manager, "PosDevice", device("Front printer", "Receipt Printer", "Browser USB", "Pin 2")).await);
    let plain = uid(&t.insert(&manager, "PosDevice", device("Back printer", "Receipt Printer", "Browser Serial", "None")).await);
    // device_kinds_hold_together: a printer is not on a second screen, and only a printer opens a drawer.
    let odd = t.k.insert(&manager, "PosDevice", obj(device("Odd", "Receipt Printer", "Second Screen", "None"))).await;
    assert!(matches!(odd, Err(Error::Validation(ref v)) if v.iter().any(|f| f.field == "route")), "device_kinds_hold_together: {odd:?}");
    let scale = t.k.insert(&manager, "PosDevice", obj(device("Scale", "Scale", "Browser Serial", "Pin 5"))).await;
    assert!(matches!(scale, Err(Error::Validation(ref v)) if v.iter().any(|f| f.field == "cash_drawer")), "device_kinds_hold_together: {scale:?}");
    let opened = |who: &Ctx| {
        let (t, who) = (&t, who.clone());
        async move {
            let s = t.insert(&who, "PosOpeningEntry", json!({"pos_profile": bench.to_string()})).await;
            uid(&t.k.submit(&who, "PosOpeningEntry", uid(&s), None).await.expect("a session at the bench"))
        }
    };
    let (till, desk) = (opened(&cashier).await, opened(&manager).await);
    let at_bench = |pays: Value| json!({"pos_profile": bench.to_string(), "items": widgets("1"), "payments": pays});
    let print = |who: &Ctx, session: Uuid, sale: &Doc, device: Option<Uuid>| {
        let mut p = json!({"sale": sale["id"]});
        if let Some(d) = device {
            p["device"] = json!(d);
        }
        let (t, who) = (&t, who.clone());
        async move { t.act(&who, "PosOpeningEntry", session, "print_receipt", p).await }
    };
    let event_of = |answer: &Value| answer["event"].as_str().unwrap().parse::<Uuid>().unwrap();

    // receipt_issued_once_under_two_tills: the cashier's till and the manager's print the original of one sale at once: one
    // is issued, the other is told it was printed already.
    let sold = t.sell(&cashier, at_bench(json!([pay(&cash, "132")]))).await;
    let (one, two) = tokio::join!(print(&cashier, till, &sold, Some(printer)), print(&manager, desk, &sold, Some(printer)));
    let won: Vec<Value> = [&one, &two].into_iter().filter_map(|r| r.as_ref().ok().cloned()).collect();
    assert_eq!(won.len(), 1, "receipt_issued_once_under_two_tills: {one:?} {two:?}");
    assert!(
        [&one, &two].into_iter().any(|r| matches!(r, Err(Error::Invalid(m)) if m.contains("printed already"))),
        "receipt_issued_once_under_two_tills: {one:?} {two:?}"
    );
    let issued = won[0].clone();
    // drawer_only_with_cash: paid in cash, through a printer with a drawer: it opens, recorded once.
    assert_eq!((issued["state"].clone(), issued["drawer"].clone()), (json!("Issued"), json!(true)), "drawer_only_with_cash: {issued}");
    assert_eq!(t.drawers(&sold["id"]).await.len(), 1, "drawer_only_with_cash: recorded once");
    // the_printer_gets_lines: the issued original as text, the template's lines with their markers.
    // (Read as the manager: either till may have won.)
    let (lines, _) = t.page(&manager, "GET", &format!("/paper/{}", event_of(&issued)), json!({"format": "text"}), Value::Null).await.expect("the lines");
    assert!(lines.contains("[[c]]") && lines.contains("132.00") && lines.trim_end().ends_with("[[cut]]"), "the_printer_gets_lines: {lines}");
    // drawer_only_with_cash: paid by card, a printer with no drawer, or the browser's dialog: no drawer.
    let by_card = t.sell(&cashier, at_bench(json!([pay(&card, "132")]))).await;
    let r = print(&cashier, till, &by_card, Some(printer)).await.expect("by card");
    assert_eq!(r["drawer"], json!(false), "drawer_only_with_cash: by card {r}");
    let drawerless = t.sell(&cashier, at_bench(json!([pay(&cash, "132")]))).await;
    let r = print(&cashier, till, &drawerless, Some(plain)).await.expect("a printer without a drawer");
    assert_eq!(r["drawer"], json!(false), "drawer_only_with_cash: a printer without a drawer {r}");
    let dialog = t.sell(&cashier, at_bench(json!([pay(&cash, "132")]))).await;
    let r = print(&cashier, till, &dialog, None).await.expect("the dialog");
    assert_eq!((r["state"].clone(), r["drawer"].clone()), (json!("Printed"), json!(false)), "drawer_only_with_cash: the browser's dialog {r}");
    for s in [&by_card, &drawerless, &dialog] {
        assert!(t.drawers(&s["id"]).await.is_empty(), "drawer_only_with_cash: no drawer for {}", s["id"]);
    }
    // a_printer_of_this_register: another register's printer, or a scale, is refused.
    let elsewhere = uid(&t
        .insert(
            &manager,
            "PosDevice",
            json!({"device_name": "Corner printer", "profile": corner.to_string(), "kind": "Receipt Printer", "route": "Browser USB"}),
        )
        .await);
    let another = t.sell(&cashier, at_bench(json!([pay(&cash, "132")]))).await;
    let r = print(&cashier, till, &another, Some(elsewhere)).await;
    assert!(matches!(r, Err(Error::Validation(ref v)) if v.iter().any(|f| f.field == "device")), "a_printer_of_this_register: {r:?}");

    // not_sent_restores_original: nothing reached the printer: the sale has its original back, no drawer opened, and the
    // next press issues it again.
    let settled = t.act(&manager, "PosReceiptEvent", event_of(&issued), "settle", json!({"outcome": "not_sent"})).await.expect("not_sent_restores_original");
    assert_eq!((settled["state"].clone(), settled["original"].clone()), (json!("Not Printed"), json!(true)), "not_sent_restores_original: {settled}");
    assert_eq!(
        (t.find_one("PosInvoice", json!({"id": sold["id"]})).await["receipt_printed"].clone(), t.drawers(&sold["id"]).await.len()),
        (json!(false), 0),
        "not_sent_restores_original"
    );
    let again = print(&cashier, till, &sold, Some(printer)).await.expect("not_sent_restores_original: issued again");
    assert_eq!((again["state"].clone(), again["drawer"].clone()), (json!("Issued"), json!(true)), "not_sent_restores_original: {again}");
    // unknown_needs_person: a write that broke off is Unknown until a person says what came out, by the cashier who printed
    // it or a manager, once; not printed gives the original back and keeps the drawer's opening.
    let theirs = t.act(&other, "PosReceiptEvent", event_of(&again), "settle", json!({"outcome": "printed"})).await;
    assert!(matches!(theirs, Err(Error::Forbidden(_)) | Err(Error::NotFound(_))), "unknown_needs_person: not another cashier's: {theirs:?}");
    let unsure = t.act(&cashier, "PosReceiptEvent", event_of(&again), "settle", json!({"outcome": "unknown"})).await.expect("unknown_needs_person: unknown");
    assert_eq!(unsure["state"], json!("Unknown"), "unknown_needs_person: {unsure}");
    let lost =
        t.act(&cashier, "PosReceiptEvent", event_of(&again), "settle", json!({"outcome": "not_printed"})).await.expect("unknown_needs_person: not printed");
    assert_eq!(
        (lost["state"].clone(), t.find_one("PosInvoice", json!({"id": sold["id"]})).await["receipt_printed"].clone(), t.drawers(&sold["id"]).await.len()),
        (json!("Not Printed"), json!(false), 1),
        "unknown_needs_person: the original back, the drawer's opening kept"
    );
    let twice = t.act(&cashier, "PosReceiptEvent", event_of(&again), "settle", json!({"outcome": "printed"})).await;
    assert!(matches!(twice, Err(Error::Invalid(ref m)) if m.contains("settled already")), "unknown_needs_person: settled once: {twice:?}");
    let third = print(&cashier, till, &sold, Some(printer)).await.expect("issued a third time");
    assert_eq!(third["drawer"], json!(false), "the drawer opens once for a sale: {third}");
    let done = t.act(&cashier, "PosReceiptEvent", event_of(&third), "settle", json!({"outcome": "printed"})).await.expect("printed");
    assert_eq!(done["state"], json!("Printed"));
    let fourth = print(&cashier, till, &sold, Some(printer)).await;
    assert!(matches!(fourth, Err(Error::Invalid(ref m)) if m.contains("printed already")), "printed once: {fourth:?}");

    // no_sale_needs_right_or_approval: opening the drawer without a sale is beyond a cashier: refused alone, done once with
    // another person's approval and one of the business's reasons; a manager opens it on their own.
    let reason = t.insert(&a, "PosReason", json!({"reason": "Change for the float", "applies_to": "No Sale"})).await;
    let alone = t.act(&cashier, "PosOpeningEntry", till, "open_drawer", json!({"reason": reason["id"], "device": printer})).await;
    assert!(matches!(alone, Err(Error::Forbidden(ref m)) if m.contains("drawer")), "no_sale_needs_right_or_approval: alone: {alone:?}");
    let why = t.act(&manager, "PosOpeningEntry", desk, "open_drawer", json!({"device": printer})).await;
    assert!(matches!(why, Err(Error::Validation(ref v)) if v.iter().any(|f| f.field == "reason")), "no_sale_needs_right_or_approval: why: {why:?}");
    let ok = t
        .act(
            &cashier,
            "PosOpeningEntry",
            till,
            "approve",
            json!({"approver": "manager@shop.test", "pin": "4321", "act": "No Sale", "reason": "float", "sale": null}),
        )
        .await
        .expect("no_sale_needs_right_or_approval: approved");
    let open = json!({"reason": reason["id"], "approval": ok["approval"], "device": printer});
    let kicked = t.act(&cashier, "PosOpeningEntry", till, "open_drawer", open.clone()).await.expect("no_sale_needs_right_or_approval: opened");
    assert_eq!(kicked["kick"], json!(true), "no_sale_needs_right_or_approval: {kicked}");
    let kept = t.k.get(&a, "PosDrawerEvent", event_of(&kicked), false).await.expect("the drawer's opening");
    assert_eq!(
        (kept["kind"].clone(), kept["cashier"].clone(), kept["reason"].clone(), kept["approval"].clone(), kept["pos_opening_entry"].clone()),
        (json!("No Sale"), json!("cashier@shop.test"), json!("Change for the float"), ok["approval"].clone(), json!(till.to_string())),
        "no_sale_needs_right_or_approval: {kept:?}"
    );
    let reused = t.act(&cashier, "PosOpeningEntry", till, "open_drawer", open).await;
    assert!(reused.is_err(), "no_sale_needs_right_or_approval: an approval opens it once: {reused:?}");
    t.act(&manager, "PosOpeningEntry", desk, "open_drawer", json!({"reason": "Change for the float", "device": printer})).await.expect("a manager opens it");

    // fiscal_blocks_issue_until_set: at a register with a fiscal device, each sale is queued for it once, and its receipt
    // waits until the device's answer is on the sale; a device that prints its own receipt makes the original printed.
    t.k.update(&a, "PosProfile", bench, obj(json!({"fiscal_operation": "fiscal.device.sign"})), None).await.expect("a fiscal device");
    let signed = t.sell(&cashier, at_bench(json!([pay(&card, "132")]))).await;
    let key = format!("pos.fiscal:{}", signed["id"].as_str().unwrap());
    assert_eq!(t.jobs("pos.fiscalise", &key).await, 1, "fiscal_blocks_issue_until_set: queued once");
    let waiting = print(&cashier, till, &signed, Some(printer)).await;
    assert!(matches!(waiting, Err(Error::Invalid(ref m)) if m.contains("waiting for the fiscal device")), "fiscal_blocks_issue_until_set: {waiting:?}");
    t.fiscal(&signed["id"], json!({"signature": "SIG-1", "counter": 1, "qr": "FQ-1", "text": "FISCAL No. 1", "printed_by_device": false})).await;
    let r = print(&cashier, till, &signed, Some(printer)).await.expect("fiscal_blocks_issue_until_set: issued once answered");
    assert_eq!(r["state"], json!("Issued"), "fiscal_blocks_issue_until_set: {r}");
    let (lines, _) = t.page(&cashier, "GET", &format!("/paper/{}", event_of(&r)), json!({"format": "text"}), Value::Null).await.expect("the lines");
    assert!(lines.contains("FISCAL No. 1") && lines.contains("[[qr:FQ-1]]"), "fiscal_blocks_issue_until_set: the device's answer printed: {lines}");
    let on_device = t.sell(&cashier, at_bench(json!([pay(&card, "132")]))).await;
    t.fiscal(&on_device["id"], json!({"printed_by_device": true})).await;
    let r = print(&cashier, till, &on_device, Some(printer)).await.expect("printed by the device");
    assert_eq!(r["state"], json!("Printed"), "fiscal_blocks_issue_until_set: printed by the device: {r}");
    t.k.update(&a, "PosProfile", bench, obj(json!({"fiscal_operation": null})), None).await.expect("no fiscal device");

    // offline_cash_sale_records_its_drawer: a sale made offline and paid in cash opened the drawer before the till could ask:
    // recorded once as it arrives, with no printer named; offline by card, nothing.
    let mut off = at_bench(json!([pay(&cash, "132")]));
    off["sold_offline"] = json!(true);
    let off = t.sell(&cashier, off).await;
    let opened = t.drawers(&off["id"]).await;
    assert_eq!(
        opened.iter().map(|d| (d["kind"].clone(), d["device"].clone(), d["cashier"].clone())).collect::<Vec<_>>(),
        vec![(json!("Sale"), Value::Null, json!("cashier@shop.test"))],
        "offline_cash_sale_records_its_drawer: {opened:?}"
    );
    let mut by_card = at_bench(json!([pay(&card, "132")]));
    by_card["sold_offline"] = json!(true);
    let by_card = t.sell(&cashier, by_card).await;
    assert!(t.drawers(&by_card["id"]).await.is_empty(), "offline_cash_sale_records_its_drawer: by card, no drawer");
}

async fn plan_for(t: &T, who: &Ctx, profile: Uuid, sale: Uuid, line: &Value) -> Value {
    let body = json!({"profile": profile.to_string(), "lines": [{"line": line, "qty": "1"}]});
    t.site(who, "POST", &format!("/returns/{sale}/plan"), json!({"profile": profile.to_string()}), body).await.expect("a plan")
}

fn acme_id(c: &Doc) -> Uuid {
    uid(c)
}
