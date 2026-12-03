//! The till's Clock in and Clock out (POS-CLOCK, package `pos_hr`): the register's `clock` action records the caller's own
//! check-in through HR's declared operation. Against a real PostgreSQL (the same database as `pos_it`, reset first; cargo
//! runs test binaries one after the other).

use chrono::{Duration, SecondsFormat, Utc};
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, HookRegistry, Kernel, KernelSettings, ListQuery, SiteRequest};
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
    async fn insert(&self, entity: &str, v: Value) -> Doc {
        self.k.insert(&self.admin, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}"))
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
    async fn checkins(&self) -> Vec<Doc> {
        self.k.list(&self.admin, "EmployeeCheckin", &ListQuery::default()).await.unwrap().rows
    }
    async fn clock_available(&self, ctx: &Ctx) -> Value {
        let req = SiteRequest {
            tenant: self.tenant,
            user: Some(ctx.clone()),
            method: "GET".into(),
            path: "/clock".into(),
            query: Default::default(),
            headers: Default::default(),
            body: vec![],
            client_ip: "it".into(),
        };
        let res = ferrum_kernel::Site::handle(&ferrum_app_pos::site::PosSite, &self.k, req).await.expect("/clock");
        serde_json::from_slice(&res.body).unwrap()
    }
}

/// A workspace with Point of Sale and HR, `with_connector` saying whether the till's connector with HR is installed;
/// `hr_version` forces HR's `hr` package to an older release in the catalog.
async fn boot(slug: &str, with_connector: bool, hr_version: Option<&str>) -> T {
    let url = std::env::var("FERRUM_POS_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_pos_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 10, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists vault cascade; drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    ferrum_kernel::vault::open(&db, opener(&url), false).await.expect("the vault");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(ferrum_app_erp::packages().expect("ERP's packages"));
    let mut hr = ferrum_app_hr::packages().expect("HR's packages");
    if let Some(v) = hr_version {
        for p in hr.iter_mut().filter(|p| p.name() == "hr") {
            p.manifest.version = v.to_string();
        }
    }
    let hr_names: Vec<String> = hr.iter().map(|p| p.name().to_string()).collect();
    packages.extend(hr);
    packages.extend(ferrum_app_pos::packages().expect("app packages"));
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    let erp_packages: Vec<String> = ferrum_app_erp::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("erp", &[], ferrum_app_erp::register);
    hooks.own("erp", &erp_packages);
    hooks.app("hr", &hr_names, ferrum_app_hr::register).own("hr", &hr_names);
    let pos_packages: Vec<String> = ferrum_app_pos::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("pos", &pos_packages, ferrum_app_pos::register);
    hooks.own("pos", &pos_packages);
    let k = Kernel::boot(db, catalog, hooks, KernelSettings::default(), None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let mut installed = vec!["pos".to_string(), "hr".to_string()];
    if with_connector {
        installed.push("pos_hr".into());
    }
    let tenant = k
        .create_tenant(NewTenant {
            slug: slug.into(),
            name: "Corner Shop".into(),
            admin_email: "admin@corner.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: installed,
            settings: Some(json!({"fiscal_year_start_month": 4})),
        })
        .await
        .expect("tenant");
    let session = k.login(slug, "admin@corner.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    T { k, tenant, admin }
}

/// The shop: a company, a register "Front till" that admits Asha and Ravi, and Asha an employee whose sign-in is hers.
async fn shop(t: &T) -> (Uuid, Uuid) {
    let inr = t.find_one("Currency", json!({"code": "INR"})).await;
    let company = t.insert("Company", json!({"company_name": "Corner Shop", "abbr": "CS", "default_currency": inr["id"]})).await;
    let cid = uid(&company);
    let stores = uid(&t.find_one("Warehouse", json!({"warehouse_name": "Stores", "company": cid.to_string()})).await);
    let selling = t.find_one("PriceList", json!({"price_list_name": "Standard Selling"})).await;
    let cash = t.find_one("ModeOfPayment", json!({"mode_name": "Cash"})).await;
    let walk_in = uid(&t.find_one("Customer", json!({"customer_name": "Walk-in Customer"})).await);
    let till = uid(&t
        .insert(
            "PosProfile",
            json!({"profile_name": "Front till", "company": cid.to_string(), "warehouse": stores.to_string(), "price_list": selling["id"],
                   "customer": walk_in.to_string(), "invoice_prefix": "CS", "payments": [{"mode_of_payment": cash["id"], "is_default": true}],
                   "users": [{"user": "asha@corner.test"}, {"user": "ravi@corner.test"}]}),
        )
        .await);
    let asha = uid(&t
        .insert(
            "Employee",
            json!({"first_name": "Asha", "company": cid.to_string(), "user": "asha@corner.test", "date_of_joining": "2026-01-05", "status": "Active"}),
        )
        .await);
    (till, asha)
}

#[test]
fn clock() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    let t = boot("corner", true, None).await;
    let (till, asha_employee) = shop(&t).await;
    let asha = t.user("asha@corner.test", &["Cashier"]).await;
    let ravi = t.user("ravi@corner.test", &["Cashier"]).await;
    let vijay = t.user("vijay@corner.test", &["Cashier"]).await;
    assert_eq!(t.clock_available(&asha).await, json!({"available": true}), "the till draws the clock where the connector is");

    // a_cashier_clocks_in_at_the_till_once: Asha's own check-in, made at the register; the same press again (another gate
    // key, the same moment) answers the first; clocking out later is a second.
    let at = (Utc::now() - Duration::minutes(1)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let inn = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": at})).await.expect("a_cashier_clocks_in_at_the_till_once: in");
    let rows = t.checkins().await;
    assert_eq!(rows.len(), 1, "a_cashier_clocks_in_at_the_till_once: one check-in: {rows:?}");
    assert_eq!(
        (rows[0]["employee"].clone(), rows[0]["log_type"].clone(), rows[0]["device_id"].clone()),
        (json!(asha_employee.to_string()), json!("IN"), json!("Front till")),
        "a_cashier_clocks_in_at_the_till_once: {rows:?}"
    );
    assert_eq!(inn["checkin"], json!(rows[0]["id"].clone()), "a_cashier_clocks_in_at_the_till_once: {inn}");
    assert_eq!(inn["employee_name"].as_str().map(|n| n.contains("Asha")), Some(true), "{inn}");
    let again = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": at})).await.expect("the same press");
    assert_eq!(again["checkin"], inn["checkin"], "a_cashier_clocks_in_at_the_till_once: the same press answers the first");
    assert_eq!(t.checkins().await.len(), 1, "a_cashier_clocks_in_at_the_till_once: still one row");
    let later = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let out = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "OUT", "at": later})).await.expect("out");
    assert_ne!(out["checkin"], inn["checkin"], "a_cashier_clocks_in_at_the_till_once: the OUT is its own check-in");
    assert_eq!(t.checkins().await.len(), 2, "a_cashier_clocks_in_at_the_till_once: two rows");

    // a_cashier_who_is_no_employee_is_told_so: Ravi works the register but HR has no employee for him.
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let none = t.k.run_action(&ravi, "PosProfile", till, "clock", json!({"log_type": "IN", "at": now})).await;
    assert!(
        none.as_ref().is_err_and(|e| messages(e).contains("you are not an employee of this workspace")),
        "a_cashier_who_is_no_employee_is_told_so: {none:?}"
    );
    assert_eq!(t.checkins().await.len(), 2, "a_cashier_who_is_no_employee_is_told_so: no row");

    // a_person_not_of_the_register_cannot_clock_there: Vijay is a cashier the register does not admit.
    let elsewhere = t.k.run_action(&vijay, "PosProfile", till, "clock", json!({"log_type": "IN", "at": now})).await;
    assert!(
        matches!(elsewhere, Err(Error::Forbidden(ref m)) if m.contains("this register is not yours")),
        "a_person_not_of_the_register_cannot_clock_there: {elsewhere:?}"
    );

    // clock_names_nobody_else: an employee named by the caller is not a parameter of the action.
    let other = json!({"log_type": "IN", "at": now, "employee": asha_employee.to_string()});
    let named =
        t.k.invoke(&ravi, ferrum_kernel::capability::Invocation::new("pos_hr.pos_profile.clock", json!({"id": till, "params": other})).key("named-1")).await;
    assert!(named.is_err(), "clock_names_nobody_else: {named:?}");
    assert_eq!(t.checkins().await.len(), 2, "clock_names_nobody_else: nothing recorded");

    // an_old_press_is_refused_in_hr_s_words: a press eight days back.
    let old = (Utc::now() - Duration::days(8)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let stale = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": old})).await;
    assert!(
        stale.as_ref().is_err_and(|e| messages(e).contains("Too old to record from a device: ask HR or file an attendance request")),
        "an_old_press_is_refused_in_hr_s_words: {stale:?}"
    );
    // The till's own checks: a moment that is not one, half a position.
    let bad = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": "nine"})).await;
    assert!(bad.as_ref().is_err_and(|e| messages(e).contains("is not a moment")), "{bad:?}");
    let half = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": now, "latitude": "12.9"})).await;
    assert!(half.as_ref().is_err_and(|e| messages(e).contains("give both latitude and longitude")), "{half:?}");

    // clock_without_hr_unavailable: without the connector the register has no clock, and the till does not draw it.
    let t = boot("plain", false, None).await;
    let (till, _) = shop(&t).await;
    let asha = t.user("asha@corner.test", &["Cashier"]).await;
    assert_eq!(t.clock_available(&asha).await, json!({"available": false}), "clock_without_hr_unavailable: not drawn");
    let absent = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": now})).await;
    assert!(absent.is_err(), "clock_without_hr_unavailable: no action: {absent:?}");
    // ...and with an HR older than the check-in it uses, the till says it is not available.
    let t = boot("older", true, Some("0.14.0")).await;
    let (till, _) = shop(&t).await;
    let asha = t.user("asha@corner.test", &["Cashier"]).await;
    let old_hr = t.k.run_action(&asha, "PosProfile", till, "clock", json!({"log_type": "IN", "at": now})).await;
    assert!(
        old_hr.as_ref().is_err_and(|e| messages(e).contains("Clock in is not available here: it needs HR 0.27 or later")),
        "clock_without_hr_unavailable: an older HR: {old_hr:?}"
    );
}
