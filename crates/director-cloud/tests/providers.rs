//! Provider APIs against stand-ins on this machine that answer in the
//! shapes of the providers' published API descriptions (§149, §67).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get},
};
use director_cloud::{
    ObjectStore, Put, S3Config, S3Store, StoreError,
    provision::{Account, Machine, Offer, Provider, ProvisionError},
};
use serde_json::{Value, json};

/// What the stand-in holds and how it behaves.
#[derive(Default)]
struct Fake {
    servers: Vec<Value>,
    created: Vec<Value>,
    deleted: Vec<u64>,
    hourly: f64,
    /// Create the machine but fail to answer.
    lose_answer: bool,
    /// Create the machine, and let a gateway in front give up.
    gateway_gives_up: bool,
}

type Shared = Arc<Mutex<Fake>>;

fn authorised(h: &HeaderMap) -> bool {
    h.get("authorization").is_some_and(|v| v == "Bearer good")
}

async fn serve(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, app).await.expect("serve") });
    url
}

fn hetzner(f: Shared) -> Router {
    Router::new()
        .route(
            "/pricing",
            get(|| async {
                Json(json!({"pricing": {"currency": "EUR", "primary_ips": [
                    {"type": "ipv6", "prices": [{"location": "fsn1",
                        "price_hourly": {"gross": "0"}, "price_monthly": {"gross": "0"}}]},
                    {"type": "ipv4", "prices": [{"location": "fsn1",
                        "price_hourly": {"net": "0.0008", "gross": "0.0010"},
                        "price_monthly": {"net": "0.5", "gross": "0.6000"}}]}]}}))
            }),
        )
        .route(
            "/server_types",
            get(|State(f): State<Shared>, h: HeaderMap| async move {
                if !authorised(&h) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                let hourly = f.lock().expect("lock").hourly;
                let t = |name: &str, arch: &str, available: bool, deprecated: Value| {
                    json!({"name": name, "cores": 2.0, "memory": 4.0, "disk": 40,
                        "architecture": arch,
                        "prices": [{"location": "fsn1",
                            "price_hourly": {"net": "0.001", "gross": format!("{hourly:.4}")},
                            "price_monthly": {"net": "4", "gross": "5.0000"}}],
                        "locations": [
                            {"name": "fsn1", "available": available, "deprecation": deprecated},
                            {"name": "unpriced", "available": true, "deprecation": null}]})
                };
                Json(json!({"server_types": [
                    t("cx23", "x86", true, Value::Null),
                    t("cax11", "arm", true, Value::Null),
                    t("soldout", "x86", false, Value::Null),
                    t("old", "x86", true, json!({"announced": "2026-01-01"}))]}))
                .into_response()
            }),
        )
        .route(
            "/servers",
            get(
                |State(f): State<Shared>, Query(q): Query<BTreeMap<String, String>>| async move {
                    let want = q["label_selector"]
                        .strip_prefix("director=")
                        .expect("selector")
                        .to_owned();
                    let f = f.lock().expect("lock");
                    let servers: Vec<&Value> = f
                        .servers
                        .iter()
                        .filter(|s| s["labels"]["director"] == want.as_str())
                        .collect();
                    Json(json!({ "servers": servers }))
                },
            )
            .post(|State(f): State<Shared>, Json(b): Json<Value>| async move {
                let mut f = f.lock().expect("lock");
                let id = 100 + f.created.len() as u64;
                let s = json!({"id": id, "name": b["name"], "status": "running",
                    "labels": b["labels"],
                    "public_net": {"ipv4": {"ip": "192.0.2.7"}, "ipv6": null}});
                f.created.push(b);
                f.servers.push(s.clone());
                if f.gateway_gives_up {
                    return StatusCode::GATEWAY_TIMEOUT.into_response();
                }
                if f.lose_answer {
                    return (StatusCode::CREATED, "half an ans").into_response();
                }
                (
                    StatusCode::CREATED,
                    Json(json!({"server": s, "root_password": null})),
                )
                    .into_response()
            }),
        )
        .route("/servers/{id}", delete(remove))
        .with_state(f)
}

async fn remove(State(f): State<Shared>, Path(id): Path<u64>) -> Response {
    let mut f = f.lock().expect("lock");
    f.servers.retain(|s| s["id"] != id);
    f.deleted.push(id);
    StatusCode::NO_CONTENT.into_response()
}

fn digitalocean(f: Shared) -> Router {
    Router::new()
        .route(
            "/sizes",
            get(|| async {
                let s = |slug: &str, available: bool| {
                    json!({"slug": slug, "memory": 1024, "vcpus": 1, "disk": 25,
                        "price_monthly": 6.0, "price_hourly": 0.00893,
                        "regions": ["ams3", "nyc3"], "available": available})
                };
                Json(json!({"sizes": [s("s-1vcpu-1gb", true), s("gone", false)], "meta": {}}))
            }),
        )
        .route(
            "/droplets",
            get(
                |State(f): State<Shared>, Query(q): Query<BTreeMap<String, String>>| async move {
                    let f = f.lock().expect("lock");
                    let d: Vec<&Value> = f
                        .servers
                        .iter()
                        .filter(|s| s["tags"][0] == q["tag_name"].as_str())
                        .collect();
                    Json(json!({ "droplets": d }))
                },
            )
            .post(|State(f): State<Shared>, Json(b): Json<Value>| async move {
                let mut f = f.lock().expect("lock");
                let s = json!({"id": 7, "status": "active", "tags": b["tags"],
                    "networks": {"v4": [
                        {"ip_address": "10.0.0.2", "type": "private"},
                        {"ip_address": "192.0.2.8", "type": "public"}]}});
                f.created.push(b);
                f.servers.push(s.clone());
                (StatusCode::ACCEPTED, Json(json!({ "droplet": s })))
            }),
        )
        .route("/droplets/{id}", delete(remove))
        .with_state(f)
}

fn machine(offer: &Offer) -> Machine {
    Machine {
        name: "box".into(),
        offer: offer.clone(),
        label: "director-box-1a2b".into(),
        id: None,
        address: None,
        requested_at: chrono::Utc::now(),
        deleted_at: None,
        ends: None,
    }
}

#[tokio::test]
async fn hetzner_is_asked_priced_found_and_deleted() {
    let f: Shared = Arc::new(Mutex::new(Fake {
        hourly: 0.008,
        ..Fake::default()
    }));
    let url = serve(hetzner(f.clone())).await;
    let a = Account::local(Provider::Hetzner, "good", &url).expect("account");
    let offers = a.offers().await.expect("offers");
    // Sold out, deprecated and unpriced sizes are not offered.
    let names: Vec<_> = offers
        .iter()
        .map(|o| (o.size.as_str(), o.arch.as_str(), o.region.as_str()))
        .collect();
    assert_eq!(
        names,
        [("cax11", "aarch64", "fsn1"), ("cx23", "x86_64", "fsn1")]
    );
    // The address costs extra and is part of the price.
    let o = &offers[1];
    assert!((o.price.monthly - 5.6).abs() < 1e-9 && (o.price.hourly - 0.009).abs() < 1e-9);
    assert_eq!((o.cpus, o.memory_mb, o.disk_gb), (2, 4096, 40));

    let m = machine(o);
    assert_eq!(a.create(&m, "#cloud-config\n{}").await.expect("id"), 100);
    let sent = f.lock().expect("lock").created[0].clone();
    assert_eq!(sent["labels"]["director"], m.label.as_str());
    assert_eq!(sent["location"], "fsn1");
    let s = a.find(&m.label).await.expect("find").expect("there");
    assert_eq!(s.address.as_deref(), Some("192.0.2.7"));
    a.delete(&m).await.expect("delete");
    assert!(a.find(&m.label).await.expect("find").is_none());
    // Deleting again is fine and deletes nothing else.
    a.delete(&m).await.expect("delete");
    assert_eq!(f.lock().expect("lock").deleted, [100]);
}

#[tokio::test]
async fn nothing_is_created_when_the_price_rose_or_the_token_is_bad() {
    let f: Shared = Arc::new(Mutex::new(Fake {
        hourly: 0.008,
        ..Fake::default()
    }));
    let url = serve(hetzner(f.clone())).await;
    let a = Account::local(Provider::Hetzner, "good", &url).expect("account");
    let m = machine(&a.offers().await.expect("offers")[1]);
    f.lock().expect("lock").hourly = 0.009;
    assert!(matches!(
        a.create(&m, "").await,
        Err(ProvisionError::PriceRose { .. })
    ));
    let bad = Account::local(Provider::Hetzner, "stolen", &url).expect("account");
    assert!(matches!(
        bad.create(&m, "").await,
        Err(ProvisionError::Unauthorized { .. })
    ));
    assert!(f.lock().expect("lock").created.is_empty());
}

#[tokio::test]
async fn a_machine_whose_answer_was_lost_can_be_found_and_deleted() {
    for gateway_gives_up in [false, true] {
        let f: Shared = Arc::new(Mutex::new(Fake {
            hourly: 0.008,
            lose_answer: true,
            gateway_gives_up,
            ..Fake::default()
        }));
        let url = serve(hetzner(f.clone())).await;
        let a = Account::local(Provider::Hetzner, "good", &url).expect("account");
        let m = machine(&a.offers().await.expect("offers")[1]);
        let e = a.create(&m, "").await.expect_err("no id came back");
        assert!(matches!(e, ProvisionError::Unknown { .. }), "{e}");
        assert!(a.find(&m.label).await.expect("find").is_some());
        a.delete(&m).await.expect("delete");
        assert!(f.lock().expect("lock").servers.is_empty());
    }
}

#[tokio::test]
async fn digitalocean_uses_its_public_address_and_tags() {
    let f: Shared = Arc::default();
    let url = serve(digitalocean(f.clone())).await;
    let a = Account::local(Provider::DigitalOcean, "good", &url).expect("account");
    let offers = a.offers().await.expect("offers");
    assert_eq!(offers.len(), 2, "one available size in two regions");
    let m = machine(&offers[0]);
    assert_eq!(a.create(&m, "x").await.expect("id"), 7);
    let s = a.find(&m.label).await.expect("find").expect("there");
    assert_eq!(s.status, "running");
    assert_eq!(s.address.as_deref(), Some("192.0.2.8"));
    a.delete(&m).await.expect("delete");
    assert!(f.lock().expect("lock").servers.is_empty());
}

/// An S3 stand-in: path-style objects with ETags, conditional writes unless
/// `sloppy`, and lists two keys at a time.
#[derive(Default)]
struct Bucket {
    objects: BTreeMap<String, Vec<u8>>,
    sloppy: bool,
}

fn etag(b: &[u8]) -> String {
    format!("\"{}\"", blake3::hash(b).to_hex())
}

fn s3(b: Arc<Mutex<Bucket>>) -> Router {
    type B = State<Arc<Mutex<Bucket>>>;
    Router::new()
        .route(
            "/bucket/",
            get(
                |State(b): B, Query(q): Query<BTreeMap<String, String>>| async move {
                    let b = b.lock().expect("lock");
                    let after = q.get("continuation-token").cloned().unwrap_or_default();
                    let keys: Vec<&String> = b
                        .objects
                        .keys()
                        .filter(|k| k.starts_with(&q["prefix"]) && **k > after)
                        .collect();
                    let page = &keys[..keys.len().min(2)];
                    let more = keys.len() > page.len();
                    let mut x = String::from("<ListBucketResult>");
                    for k in page {
                        x.push_str(&format!("<Contents><Key>{k}</Key></Contents>"));
                    }
                    x.push_str(&format!("<IsTruncated>{more}</IsTruncated>"));
                    if let (true, Some(l)) = (more, page.last()) {
                        x.push_str(&format!(
                            "<NextContinuationToken>{l}</NextContinuationToken>"
                        ));
                    }
                    x + "</ListBucketResult>"
                },
            ),
        )
        .route(
            "/bucket/{*key}",
            get(|State(b): B, Path(k): Path<String>| async move {
                match b.lock().expect("lock").objects.get(&k) {
                    Some(v) => ([("etag", etag(v))], v.clone()).into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            })
            .put(
                |State(b): B, Path(k): Path<String>, h: HeaderMap, body: axum::body::Bytes| async move {
                    if !h["authorization"]
                        .to_str()
                        .expect("text")
                        .starts_with("AWS4-HMAC-SHA256 Credential=id/")
                    {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    let mut b = b.lock().expect("lock");
                    let now = b.objects.get(&k).map(|v| etag(v));
                    let holds = match (h.get("if-none-match"), h.get("if-match")) {
                        (Some(_), _) => now.is_none(),
                        (_, Some(t)) => now.as_deref() == t.to_str().ok(),
                        _ => true,
                    };
                    if !holds && !b.sloppy {
                        return StatusCode::PRECONDITION_FAILED.into_response();
                    }
                    let tag = etag(&body);
                    b.objects.insert(k, body.to_vec());
                    [("etag", tag)].into_response()
                },
            )
            .delete(|State(b): B, Path(k): Path<String>| async move {
                b.lock().expect("lock").objects.remove(&k);
                StatusCode::NO_CONTENT
            }),
        )
        .with_state(b)
}

fn bucket(url: &str) -> S3Store {
    S3Store::new(
        S3Config {
            endpoint: url.into(),
            region: "auto".into(),
            bucket: "bucket".into(),
            path_style: true,
        },
        director_cloud::Credentials {
            access_key: "id".into(),
            secret_key: "secret".into(),
        },
    )
    .expect("store")
}

#[tokio::test]
async fn s3_storage_keeps_conditional_writes_and_lists_every_page() {
    let b = Arc::new(Mutex::new(Bucket::default()));
    let s = bucket(&serve(s3(b.clone())).await);
    s.check().await.expect("conditional writes hold");
    assert!(b.lock().expect("lock").objects.is_empty(), "no leftovers");

    let t1 = s
        .put("p/x/head", b"1".to_vec(), Put::IfAbsent)
        .await
        .expect("first");
    assert!(matches!(
        s.put("p/x/head", b"2".to_vec(), Put::IfAbsent).await,
        Err(StoreError::Conflict)
    ));
    let t2 = s
        .put("p/x/head", b"2".to_vec(), Put::IfMatch(t1.clone()))
        .await
        .expect("second");
    assert!(matches!(
        s.put("p/x/head", b"3".to_vec(), Put::IfMatch(t1)).await,
        Err(StoreError::Conflict)
    ));
    let (v, t) = s.get("p/x/head").await.expect("get").expect("there");
    assert_eq!((v.as_slice(), t), (b"2".as_slice(), t2));
    assert!(s.get("p/x/none").await.expect("get").is_none());
    for i in 0..5 {
        s.put(&format!("p/x/o/{i}"), vec![i], Put::Any)
            .await
            .expect("put");
    }
    assert_eq!(s.list("p/x/o/").await.expect("list").len(), 5);
}

#[tokio::test]
async fn s3_storage_that_ignores_conditions_is_refused() {
    let b = Arc::new(Mutex::new(Bucket {
        sloppy: true,
        ..Bucket::default()
    }));
    let s = bucket(&serve(s3(b)).await);
    let e = s.check().await.expect_err("sloppy").to_string();
    assert!(e.contains("ignores conditional writes"), "{e}");
}
