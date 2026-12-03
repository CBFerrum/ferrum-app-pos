//! The receipt printer behind an IoT Edge gateway (S14-10, the gateway route): the till's bytes go to the printer as one
//! command of the platform's ledger, and what the ledger hears back settles the original. Against a real PostgreSQL (the
//! same database as `pos_it`, reset first; cargo runs test binaries one after the other).

use chrono::Utc;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, EventSink, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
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

fn opener(url: &str) -> ferrum_kernel::vault::Opener {
    ferrum_kernel::vault::Opener {
        database_url: url.to_string(),
        file: "/nonexistent/root.key".into(),
        kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
        ..Default::default()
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
    async fn find_one(&self, entity: &str, filters: Value) -> Doc {
        let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&filters).unwrap(), ..Default::default() };
        let rows = self.k.list(&self.admin, entity, &q).await.unwrap().rows;
        assert_eq!(rows.len(), 1, "{entity} {filters}");
        rows[0].clone()
    }
    async fn user(&self, email: &str, roles: &[&str]) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &roles, false).await.expect("user");
        self.k.load_ctx(self.tenant, id, None, "it".into()).await.expect("ctx")
    }
    async fn act(&self, ctx: &Ctx, entity: &str, id: Uuid, action: &str, params: Value) -> Result<Value, Error> {
        self.k.run_action(ctx, entity, id, action, params).await
    }
    async fn sql_i64(&self, q: &'static str, a: &str) -> i64 {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        sqlx::query_scalar(q).bind(self.tenant).bind(a.to_string()).fetch_one(&mut *tx).await.unwrap()
    }
    /// What the ledger tells its subscribers when a command moves, delivered to Point of Sale's sink as the outbox does.
    async fn heard(&self, id: i64, command: &str, state: &str, workflow: &str) {
        let ev = ferrum_kernel::outbox::Event {
            id,
            tenant_id: self.tenant,
            topic: format!("ops.command.{}", state.to_lowercase()),
            entity: None,
            record_id: command.parse().ok(),
            payload: json!({"command": command, "state": state, "workflow_id": workflow}),
            attempts: 0,
            correlation_id: None,
            traceparent: None,
            actor: None,
            legal_entity: None,
            source_version: None,
            schema_version: 1,
            depth: 0,
            lease: Utc::now(),
            zone: None,
        };
        ferrum_app_pos::GatewayReceipts.on_event(&self.k, &ev).await.expect("the sink takes it");
    }
}

#[test]
fn gateway() {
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
    packages.extend(ferrum_ops::packages().expect("Operations' packages"));
    // HR's packages: the till's connector with HR (pos_hr) depends on them.
    packages.extend(ferrum_app_hr::packages().expect("HR's packages"));
    packages.extend(ferrum_app_pos::packages().expect("app packages"));
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    let erp_packages: Vec<String> = ferrum_app_erp::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("erp", &[], ferrum_app_erp::register);
    hooks.own("erp", &erp_packages);
    let ops: Vec<String> = ferrum_ops::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("ops", &ops, ferrum_ops::register).own("ops", &ops);
    let pos_packages: Vec<String> = ferrum_app_pos::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("pos", &pos_packages, ferrum_app_pos::register);
    hooks.own("pos", &pos_packages);
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: "corner".into(),
            name: "Corner Shop".into(),
            admin_email: "admin@corner.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["pos".into(), "ops".into()],
            settings: Some(json!({"fiscal_year_start_month": 4})),
        })
        .await
        .expect("tenant");
    let session = k.login("corner", "admin@corner.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let t = T { k: k.clone(), tenant, admin: admin.clone() };

    // ───────────── a shop with one register, and a printer on its network behind the gateway ─────────────
    let inr = t.find_one("Currency", json!({"code": "INR"})).await;
    let company = t.insert(&admin, "Company", json!({"company_name": "Corner Shop", "abbr": "CS", "default_currency": inr["id"]})).await;
    let cid = uid(&company);
    let stores = uid(&t.find_one("Warehouse", json!({"warehouse_name": "Stores", "company": cid.to_string()})).await);
    let products = t.find_one("ItemGroup", json!({"group_name": "Products"})).await;
    let nos = t.find_one("Uom", json!({"uom_name": "Nos"})).await;
    let selling = t.find_one("PriceList", json!({"price_list_name": "Standard Selling"})).await;
    let mug = uid(&t.insert(&admin, "Item", json!({"item_code": "MUG", "item_name": "Mug", "item_group": products["id"], "stock_uom": nos["id"]})).await);
    t.insert(&admin, "ItemPrice", json!({"item": mug.to_string(), "price_list": selling["id"], "rate": "250", "valid_from": "2020-01-01"})).await;
    let cash = t.find_one("ModeOfPayment", json!({"mode_name": "Cash"})).await;
    let walk_in = uid(&t.find_one("Customer", json!({"customer_name": "Walk-in Customer"})).await);
    let counter = uid(&t
        .insert(
            &admin,
            "PosProfile",
            json!({"profile_name": "Counter", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
                   "customer": walk_in.to_string(), "invoice_prefix": "CS", "allow_negative_stock": true,
                   "payments": [{"mode_of_payment": cash["id"], "is_default": true}]}),
        )
        .await);
    let site = uid(&t.insert(&admin, "Site", json!({"site_name": "Corner", "site_code": "corner"})).await);
    let edge_printer = uid(&t
        .insert(
            &admin,
            "Device",
            json!({"device_name": "Till printer", "device_code": "PRN-1", "kind": "Machine", "site": site, "operations": [{"operation": "receipt.print"}]}),
        )
        .await);
    // The ledger's own state, as a commissioned device behind an enrolled gateway leaves it (the ops suite proves how it
    // gets there): the printer in service, a gateway holding the site's domain.
    {
        let mut tx = k.db.tenant_tx(tenant).await.unwrap();
        sqlx::query("update e_device set lifecycle = 'Active' where tenant_id = $1 and id = $2")
            .bind(tenant)
            .bind(edge_printer)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("insert into op_authority (tenant_id, domain, site_id, epoch) values ($1, 'corner', $2, 1)")
            .bind(tenant)
            .bind(site)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    // gateway_route_names_its_device: a printer through the gateway names the IoT Edge device it is; a scale is not reached so.
    let unnamed =
        t.k.insert(&admin, "PosDevice", obj(json!({"device_name": "Net", "profile": counter.to_string(), "kind": "Receipt Printer", "route": "Gateway"})))
            .await;
    assert!(unnamed.as_ref().is_err_and(|e| messages(e).contains("gateway_device")), "gateway_route_names_its_device: {unnamed:?}");
    let wrong = t
        .k
        .insert(&admin, "PosDevice", obj(json!({"device_name": "Net", "profile": counter.to_string(), "kind": "Receipt Printer", "route": "Gateway", "gateway_device": Uuid::now_v7().to_string()})))
        .await;
    assert!(wrong.as_ref().is_err_and(|e| messages(e).contains("gateway_device")), "gateway_route_names_its_device: no such device: {wrong:?}");
    let scale = t
        .k
        .insert(&admin, "PosDevice", obj(json!({"device_name": "Weigh", "profile": counter.to_string(), "kind": "Scale", "route": "Gateway", "gateway_device": edge_printer.to_string()})))
        .await;
    assert!(scale.as_ref().is_err_and(|e| messages(e).contains("route")), "gateway_route_names_its_device: a scale: {scale:?}");
    let printer = uid(&t
        .insert(
            &admin,
            "PosDevice",
            json!({"device_name": "Net printer", "profile": counter.to_string(), "kind": "Receipt Printer", "route": "Gateway",
                   "gateway_device": edge_printer.to_string(), "cash_drawer": "Pin 2"}),
        )
        .await);

    let cashier = t.user("cashier@corner.test", &["Cashier"]).await;
    let other = t.user("other@corner.test", &["Cashier"]).await;
    let manager = t.user("manager@corner.test", &["POS Manager"]).await;
    let open = t.insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter.to_string()})).await;
    k.submit(&cashier, "PosOpeningEntry", uid(&open), None).await.expect("open the till");
    let till = uid(&open);
    let sell = |qty: &'static str| {
        let (k, cashier, cash) = (k.clone(), cashier.clone(), cash.clone());
        async move {
            let d = k
                .insert(
                    &cashier,
                    "PosInvoice",
                    obj(json!({"pos_profile": counter.to_string(), "items": [{"item": mug.to_string(), "qty": qty}], "payments": [{"mode_of_payment": cash["id"], "amount": "1000"}]})),
                )
                .await
                .expect("a sale");
            k.submit(&cashier, "PosInvoice", uid(&d), None).await.unwrap_or_else(|e| panic!("submit: {e:?}"))
        }
    };
    let event_of = |v: &Value| -> Uuid { v["event"].as_str().unwrap().parse().unwrap() };
    let workflow = |e: Uuid| format!("pos-receipt:{e}");
    let commands = |e: Uuid| {
        let t = &t;
        async move { t.sql_i64("select count(*) from op_command where tenant_id = $1 and workflow_id = $2", &format!("pos-receipt:{e}")).await }
    };
    let state_of = |e: Uuid| {
        let t = &t;
        async move { t.k.get(&t.admin, "PosReceiptEvent", e, false).await.unwrap()["state"].clone() }
    };
    let printed = |sale: &Doc| {
        let (t, sale) = (&t, uid(sale));
        async move { t.k.get(&t.admin, "PosInvoice", sale, false).await.unwrap()["receipt_printed"].clone() }
    };

    // ───────────── one original per sale over the gateway path ─────────────
    let one = sell("1").await;
    let issued = t.act(&cashier, "PosOpeningEntry", till, "print_receipt", json!({"sale": one["id"], "device": printer})).await.expect("issued to the printer");
    assert_eq!((issued["state"].clone(), issued["drawer"].clone()), (json!("Issued"), json!(true)), "{issued}");
    let ev = event_of(&issued);

    // gateway_print_is_one_command: the till's bytes become one command of the ledger, to the IoT Edge device the printer
    // is, under the event's key; sent again (a lost answer), the same command is answered and nothing more is written.
    let hex = "1b401b61014d55470a1b70003c781d5600";
    let sent = t.act(&cashier, "PosReceiptEvent", ev, "send_to_gateway", json!({"hex": hex})).await.expect("gateway_print_is_one_command: sent");
    assert_eq!(sent["state"], json!("Queued"), "gateway_print_is_one_command: {sent}");
    let again = t.act(&cashier, "PosReceiptEvent", ev, "send_to_gateway", json!({"hex": hex})).await.expect("gateway_print_is_one_command: again");
    assert_eq!(again["command"], sent["command"], "gateway_print_is_one_command: the same command: {again}");
    assert_eq!(commands(ev).await, 1, "gateway_print_is_one_command: one command in the ledger");
    let row: (String, Value, String) = {
        let mut tx = k.db.tenant_tx(tenant).await.unwrap();
        sqlx::query_as("select operation, payload, issued_kind from op_command where tenant_id = $1 and workflow_id = $2")
            .bind(tenant)
            .bind(workflow(ev))
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    };
    assert_eq!(row, ("receipt.print".to_string(), json!({"hex": hex}), "engine".to_string()), "gateway_print_is_one_command: {row:?}");
    // Two tills: the sale's original is issued once, whatever the route.
    let twice = t.act(&manager, "PosOpeningEntry", till, "print_receipt", json!({"sale": one["id"], "device": printer})).await;
    assert!(twice.is_err(), "one original per sale: {twice:?}");
    // Not another cashier's receipt, not bytes that are not hex, not a printer reached from the browser.
    let theirs = t.act(&other, "PosReceiptEvent", ev, "send_to_gateway", json!({"hex": hex})).await;
    assert!(matches!(theirs, Err(Error::Forbidden(_)) | Err(Error::NotFound(_))), "send_only_by_the_issuer: {theirs:?}");
    // The person cannot say "never sent" for what the ledger holds: only what it hears back can.
    let claimed = t.act(&cashier, "PosReceiptEvent", ev, "settle", json!({"outcome": "not_sent"})).await;
    assert!(claimed.is_err(), "the ledger says whether it was sent: {claimed:?}");

    // gateway_outcome_settles_once: the printer took it: Printed; heard again, or late, nothing moves back.
    let command = sent["command"].as_str().unwrap().to_string();
    t.heard(9_000_001, &command, "Completed", &workflow(ev)).await;
    assert_eq!(state_of(ev).await, json!("Printed"), "gateway_outcome_settles_once: completed");
    t.heard(9_000_001, &command, "Completed", &workflow(ev)).await;
    t.heard(9_000_002, &command, "Expired", &workflow(ev)).await;
    assert_eq!((state_of(ev).await, printed(&one).await), (json!("Printed"), json!(true)), "gateway_outcome_settles_once: a late report never regresses");
    let after = t.act(&cashier, "PosOpeningEntry", till, "print_receipt", json!({"sale": one["id"], "device": printer})).await;
    assert!(after.is_err(), "gateway_outcome_settles_once: printed once: {after:?}");

    // gateway_expired_gives_the_original_back: the shop was offline and the command lapsed: nothing reached the printer, so
    // the sale has its original back and the drawer's opening goes; the next press is a new command.
    let two = sell("2").await;
    let r = t.act(&cashier, "PosOpeningEntry", till, "print_receipt", json!({"sale": two["id"], "device": printer})).await.expect("issued");
    let ev2 = event_of(&r);
    let s2 = t.act(&cashier, "PosReceiptEvent", ev2, "send_to_gateway", json!({"hex": hex})).await.expect("sent");
    t.heard(9_000_003, s2["command"].as_str().unwrap(), "Expired", &workflow(ev2)).await;
    assert_eq!((state_of(ev2).await, printed(&two).await), (json!("Not Printed"), json!(false)), "gateway_expired_gives_the_original_back");
    let drawers = t.sql_i64("select count(*) from e_pos_drawer_event where tenant_id = $1 and pos_invoice::text = $2", two["id"].as_str().unwrap()).await;
    assert_eq!(drawers, 0, "gateway_expired_gives_the_original_back: no drawer opened");
    let r = t.act(&cashier, "PosOpeningEntry", till, "print_receipt", json!({"sale": two["id"], "device": printer})).await.expect("issued again");
    let ev3 = event_of(&r);
    assert_ne!(ev3, ev2, "a new original");
    let s3 = t.act(&cashier, "PosReceiptEvent", ev3, "send_to_gateway", json!({"hex": hex})).await.expect("sent again");
    assert_ne!(s3["command"], s2["command"], "a new command for the new original");

    // gateway_unknown_waits_for_a_person: the gateway lost touch mid-send: Unknown, until the ledger hears more or a person
    // says; a person cannot claim it never left, only whether it printed.
    t.heard(9_000_004, s3["command"].as_str().unwrap(), "OutcomeUnknown", &workflow(ev3)).await;
    assert_eq!(state_of(ev3).await, json!("Unknown"), "gateway_unknown_waits_for_a_person");
    let no = t.act(&cashier, "PosReceiptEvent", ev3, "settle", json!({"outcome": "not_sent"})).await;
    assert!(no.is_err(), "gateway_unknown_waits_for_a_person: not_sent is the ledger's: {no:?}");
    t.act(&cashier, "PosReceiptEvent", ev3, "settle", json!({"outcome": "printed"})).await.expect("the cashier saw it come out");
    assert_eq!(state_of(ev3).await, json!("Printed"), "gateway_unknown_waits_for_a_person");

    // Refused: bytes that are not hex, too many of them, a receipt issued to the browser's dialog.
    let three = sell("1").await;
    let r = t.act(&cashier, "PosOpeningEntry", till, "print_receipt", json!({"sale": three["id"], "device": printer})).await.expect("issued");
    let ev4 = event_of(&r);
    for bad in ["1b4", "zz", ""] {
        let e = t.act(&cashier, "PosReceiptEvent", ev4, "send_to_gateway", json!({"hex": bad})).await;
        assert!(e.as_ref().is_err_and(|e| messages(e).contains("hex")), "{bad}: {e:?}");
    }
    let long = "00".repeat(65_537);
    let e = t.act(&cashier, "PosReceiptEvent", ev4, "send_to_gateway", json!({"hex": long})).await;
    assert!(e.as_ref().is_err_and(|e| messages(e).contains("hex")), "at most 64 KB: {e:?}");
    assert_eq!(commands(ev4).await, 0, "nothing issued for a refusal");
    let four = sell("1").await;
    let r = t.act(&cashier, "PosOpeningEntry", till, "print_receipt", json!({"sale": four["id"]})).await.expect("the dialog");
    let e = t.act(&cashier, "PosReceiptEvent", event_of(&r), "send_to_gateway", json!({"hex": hex})).await;
    assert!(e.is_err(), "a receipt printed through the dialog goes to no gateway: {e:?}");
}
