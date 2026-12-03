//! The stores dashboard (S8-A-POS): the package's Studio items install with Studio, and each figure is read with the
//! viewer's own rights. Against a real PostgreSQL (the same database as `pos_it`, reset first).

use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use serde_json::{Value, json};
use uuid::Uuid;

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
}

fn uid(doc: &Doc) -> Uuid {
    doc["id"].as_str().unwrap().parse().unwrap()
}

fn opener(url: &str) -> ferrum_kernel::vault::Opener {
    ferrum_kernel::vault::Opener {
        database_url: url.to_string(),
        file: "/nonexistent/root.key".into(),
        kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
        ..Default::default()
    }
}

#[test]
fn stores() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

/// The ids of a dashboard's items the viewer was given.
fn ids(d: &Value) -> Vec<String> {
    d["items"].as_array().into_iter().flatten().filter_map(|i| i["i"].as_str().map(str::to_string)).collect()
}

fn item<'a>(d: &'a Value, i: &str) -> &'a Value {
    d["items"].as_array().and_then(|a| a.iter().find(|x| x["i"] == i)).unwrap_or_else(|| panic!("no item {i}: {d}"))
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
    let studio_pkgs = ferrum_studio::packages().expect("studio packages");
    packages.extend(studio_pkgs.clone());
    // pos_items_install: a bad Studio item fails the catalog here, naming it.
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    let erp_packages: Vec<String> = ferrum_app_erp::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("erp", &[], ferrum_app_erp::register);
    hooks.own("erp", &erp_packages);
    let pos_packages: Vec<String> = ferrum_app_pos::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("pos", &pos_packages, ferrum_app_pos::register);
    hooks.own("pos", &pos_packages);
    let studio: Vec<String> = studio_pkgs.iter().map(|p| p.name().to_string()).collect();
    hooks.app("studio", &studio, ferrum_studio::register).own("studio", &studio);
    // The dashboard's built-in report chart reads the app's own report, so the app's reports are registered as the server does.
    for source in ferrum_app_pos::reports() {
        ferrum_domain::reports::add_source(source);
    }
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    // ...and Studio's own save checks run on every item as the workspace installs them.
    let tenant = k
        .create_tenant(NewTenant {
            slug: "corner".into(),
            name: "Corner Shop".into(),
            admin_email: "admin@corner.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["pos".into(), "studio".into()],
            settings: Some(json!({"fiscal_year_start_month": 4})),
        })
        .await
        .expect("pos_items_install: the workspace installs the dashboard's items");
    let session = k.login("corner", "admin@corner.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let insert = |ctx: &Ctx, entity: &'static str, v: Value| {
        let (k, ctx) = (k.clone(), ctx.clone());
        async move { k.insert(&ctx, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}")) }
    };
    let find_one = |entity: &'static str, filters: Value| {
        let (k, admin) = (k.clone(), admin.clone());
        async move {
            let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&filters).unwrap(), ..Default::default() };
            let rows = k.list(&admin, entity, &q).await.unwrap().rows;
            assert_eq!(rows.len(), 1, "{entity} {filters}");
            rows[0].clone()
        }
    };
    let user = |email: &'static str, roles: &'static [&'static str]| {
        let (k, admin) = (k.clone(), admin.clone());
        async move {
            let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
            let id = k.create_user(&admin, email, email, Some("Correct-Horse-9"), &roles, false).await.expect("user");
            k.load_ctx(tenant, id, None, "it".into()).await.expect("ctx")
        }
    };

    // ───────────── a shop with one register, and two sales paid in cash ─────────────
    let inr = find_one("Currency", json!({"code": "INR"})).await;
    let company = insert(&admin, "Company", json!({"company_name": "Corner Shop", "abbr": "CS", "default_currency": inr["id"]})).await;
    let cid = uid(&company);
    let stores = uid(&find_one("Warehouse", json!({"warehouse_name": "Stores", "company": cid.to_string()})).await);
    let products = find_one("ItemGroup", json!({"group_name": "Products"})).await;
    let nos = find_one("Uom", json!({"uom_name": "Nos"})).await;
    let selling = find_one("PriceList", json!({"price_list_name": "Standard Selling"})).await;
    let mug = uid(&insert(&admin, "Item", json!({"item_code": "MUG", "item_name": "Mug", "item_group": products["id"], "stock_uom": nos["id"]})).await);
    insert(&admin, "ItemPrice", json!({"item": mug.to_string(), "price_list": selling["id"], "rate": "250", "valid_from": "2020-01-01"})).await;
    let cash = find_one("ModeOfPayment", json!({"mode_name": "Cash"})).await;
    let walk_in = uid(&find_one("Customer", json!({"customer_name": "Walk-in Customer"})).await);
    let counter = uid(&insert(
        &admin,
        "PosProfile",
        json!({"profile_name": "Counter", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
               "customer": walk_in.to_string(), "invoice_prefix": "CS", "allow_negative_stock": true,
               "payments": [{"mode_of_payment": cash["id"], "is_default": true}]}),
    )
    .await);
    let cashier = user("cashier@corner.test", &["Cashier", "Studio User"]).await;
    let manager = user("manager@corner.test", &["POS Manager", "Studio User"]).await;
    let open = insert(&cashier, "PosOpeningEntry", json!({"pos_profile": counter.to_string()})).await;
    k.submit(&cashier, "PosOpeningEntry", uid(&open), None).await.expect("open the till");
    let mut total = rust_decimal::Decimal::ZERO;
    for qty in ["1", "2"] {
        let d = insert(
            &cashier,
            "PosInvoice",
            json!({"pos_profile": counter.to_string(), "items": [{"item": mug.to_string(), "qty": qty}],
                                                    "payments": [{"mode_of_payment": cash["id"], "amount": "1000"}]}),
        )
        .await;
        let sold = k.submit(&cashier, "PosInvoice", uid(&d), None).await.unwrap_or_else(|e| panic!("submit: {e:?}"));
        total += sold["base_grand_total"].as_str().unwrap().parse::<rust_decimal::Decimal>().unwrap();
    }

    // pos_items_install: the package's dashboard is Studio's, standard, the till's.
    let mine = ferrum_studio::builder::list(&k, &admin, "Dashboard", None, None, Some("pos")).await.expect("list");
    assert_eq!(mine["rows"].as_array().map(|r| r.len()), Some(1), "pos_items_install: one shipped dashboard: {mine}");
    assert_eq!((mine["rows"][0]["is_standard"].clone(), mine["rows"][0]["package"].clone()), (json!(true), json!("pos")), "{mine}");
    let id: Uuid = mine["rows"][0]["id"].as_str().unwrap().parse().unwrap();

    // pos_items_install_and_show_with_a_pos_manager_rights: today's sales, their number, by register, by method, by hour.
    let read = ferrum_studio::builder::dashboard_read(&k, &manager, id, &serde_json::Map::new(), false).await.expect("the manager opens it");
    let got = ids(&read);
    for i in ["sales", "count", "returns", "stores", "methods", "hours"] {
        assert!(got.contains(&i.to_string()), "pos_items_install: {i} for the manager: {got:?}");
    }
    let sales: rust_decimal::Decimal = item(&read, "sales")["widget"]["value"].as_str().unwrap().parse().unwrap();
    assert_eq!(sales, total, "pos_items_install: today's sales: {read}");
    assert_eq!(item(&read, "count")["widget"]["value"].to_string().trim_matches('"').parse::<rust_decimal::Decimal>().ok(), Some(2.into()), "{read}");
    assert!(item(&read, "methods")["widget"].to_string().contains("Cash"), "by payment method: {read}");
    // Another register's filter leaves today's figure out of it.
    let other = ferrum_studio::builder::dashboard_read(&k, &manager, id, &obj(json!({"register": Uuid::now_v7().to_string()})), false).await.expect("filtered");
    let none = item(&other, "sales")["widget"]["value"].as_str().map(|v| v.parse::<rust_decimal::Decimal>().unwrap()).unwrap_or_default();
    assert_eq!(none, rust_decimal::Decimal::ZERO, "a register filter narrows the figure: {other}");

    // Narrower rights: a manager limited to one company (the platform's row scope, as a workspace sets it per person) counts that
    // company's sales only. The manager of the other company, who has no sale, counts none of Corner Shop's.
    let other = uid(&insert(&admin, "Company", json!({"company_name": "Other Shop", "abbr": "OS", "default_currency": inr["id"]})).await);
    let corner_manager = user("corner-manager@corner.test", &["POS Manager", "Studio User"]).await;
    let other_manager = user("other-manager@corner.test", &["POS Manager", "Studio User"]).await;
    k.set_user_scopes(&admin, corner_manager.user, "Company", &[cid], None).await.expect("scope");
    k.set_user_scopes(&admin, other_manager.user, "Company", &[other], None).await.expect("scope");
    let sum_of = |ctx: Ctx, i: &'static str| {
        let k = k.clone();
        async move {
            let r = ferrum_studio::builder::dashboard_read(&k, &ctx, id, &serde_json::Map::new(), false).await.expect("opens");
            let v = item(&r, i)["widget"]["value"].clone();
            v.to_string().trim_matches('"').parse::<rust_decimal::Decimal>().unwrap_or_default()
        }
    };
    let (own, none) = (
        sum_of(k.load_ctx(tenant, corner_manager.user, None, "it".into()).await.unwrap(), "sales").await,
        sum_of(k.load_ctx(tenant, other_manager.user, None, "it".into()).await.unwrap(), "sales").await,
    );
    assert_eq!(own, total, "a manager scoped to Corner Shop counts all of its sales");
    assert_eq!(none, rust_decimal::Decimal::ZERO, "a manager scoped to Other Shop counts none of Corner Shop's");
    assert_eq!(
        sum_of(k.load_ctx(tenant, other_manager.user, None, "it".into()).await.unwrap(), "count").await,
        rust_decimal::Decimal::ZERO,
        "nor their number"
    );

    // A cashier, who reads only their own sales, is not shown the stores dashboard at all.
    let theirs = ferrum_studio::builder::dashboard_read(&k, &cashier, id, &serde_json::Map::new(), false).await;
    assert!(theirs.is_err() && format!("{theirs:?}").contains("NotFound"), "{theirs:?}");

    // A manager of another app, given the dashboard but no right on the register's sales, sees no figure: left out, never a zero.
    let outsider = user("books@corner.test", &["Studio User"]).await;
    let sharing = obj(json!({"sharing": "everyone"}));
    k.update(&admin, "Dashboard", id, sharing, None).await.expect("shared with everyone");
    let seen = ferrum_studio::builder::dashboard_read(&k, &outsider, id, &serde_json::Map::new(), false).await.expect("they open it");
    let left = ids(&seen);
    assert!(!left.contains(&"sales".to_string()) && !left.contains(&"stores".to_string()), "figures left out for someone who may not read sales: {left:?}");
}
