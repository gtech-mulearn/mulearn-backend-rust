//! A fake of Razorpay's REST API on an ephemeral local port: orders,
//! plans, subscriptions and payments in memory, the test key checked on
//! every call. Test donations never reach Razorpay.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use serde_json::{Value, json};

use crate::common::RAZORPAY;

type Answer = (StatusCode, Json<Value>);

#[derive(Default)]
struct Books {
    orders: HashMap<String, Value>,
    subscriptions: HashMap<String, Value>,
    payments: HashMap<String, Value>,
    /// `(method and path, body)` of every call, oldest first.
    calls: Vec<(String, Value)>,
    next: u32,
}

impl Books {
    fn id(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}_{}{}", uuid::Uuid::new_v4().simple().to_string().get(..8).unwrap_or_default(), self.next)
    }
}

/// The running fake.
#[derive(Clone)]
pub struct FakeRazorpay {
    /// Its origin.
    pub url: String,
    books: Arc<Mutex<Books>>,
    down: Arc<AtomicBool>,
}

fn refused(status: StatusCode, code: &str, text: &str) -> Answer {
    (status, Json(json!({"error": {"code": code, "description": text}})))
}

/// The test key, or Razorpay's refusal.
fn authorised(headers: &HeaderMap) -> Result<(), Answer> {
    let expected =
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", RAZORPAY.0, RAZORPAY.1)));
    if headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(expected.as_str()) {
        Ok(())
    } else {
        Err(refused(StatusCode::UNAUTHORIZED, "BAD_REQUEST_ERROR", "Authentication failed"))
    }
}

impl FakeRazorpay {
    fn open(&self, headers: &HeaderMap, call: String, body: Value) -> Result<std::sync::MutexGuard<'_, Books>, Answer> {
        authorised(headers)?;
        if self.down.load(Ordering::SeqCst) {
            return Err(refused(StatusCode::SERVICE_UNAVAILABLE, "SERVER_ERROR", "We are facing some trouble"));
        }
        let mut books = self.books.lock().unwrap();
        books.calls.push((call, body));
        Ok(books)
    }
}

async fn create_order(State(f): State<FakeRazorpay>, headers: HeaderMap, Json(body): Json<Value>) -> Answer {
    let mut books = match f.open(&headers, "POST orders".into(), body.clone()) {
        Ok(b) => b,
        Err(a) => return a,
    };
    if body["amount"].as_i64().unwrap_or(0) < 100 {
        return refused(StatusCode::BAD_REQUEST, "BAD_REQUEST_ERROR", "Order amount less than minimum amount allowed");
    }
    let id = books.id("order");
    let order = json!({"id": id, "entity": "order", "amount": body["amount"], "currency": body["currency"],
                       "status": "created", "notes": body["notes"]});
    books.orders.insert(id, order.clone());
    (StatusCode::OK, Json(order))
}

async fn create_plan(State(f): State<FakeRazorpay>, headers: HeaderMap, Json(body): Json<Value>) -> Answer {
    let mut books = match f.open(&headers, "POST plans".into(), body.clone()) {
        Ok(b) => b,
        Err(a) => return a,
    };
    let id = books.id("plan");
    (StatusCode::OK, Json(json!({"id": id, "entity": "plan", "period": body["period"], "item": body["item"]})))
}

async fn create_subscription(State(f): State<FakeRazorpay>, headers: HeaderMap, Json(body): Json<Value>) -> Answer {
    let mut books = match f.open(&headers, "POST subscriptions".into(), body.clone()) {
        Ok(b) => b,
        Err(a) => return a,
    };
    let id = books.id("sub");
    let sub = json!({"id": id, "entity": "subscription", "plan_id": body["plan_id"], "status": "created",
                     "short_url": format!("https://rzp.io/i/{id}"), "notes": body["notes"]});
    books.subscriptions.insert(id, sub.clone());
    (StatusCode::OK, Json(sub))
}

fn fetch(f: &FakeRazorpay, headers: &HeaderMap, kind: &str, id: &str) -> Answer {
    let books = match f.open(headers, format!("GET {kind}/{id}"), Value::Null) {
        Ok(b) => b,
        Err(a) => return a,
    };
    let found = match kind {
        "orders" => books.orders.get(id),
        "subscriptions" => books.subscriptions.get(id),
        _ => books.payments.get(id),
    };
    match found {
        Some(v) => (StatusCode::OK, Json(v.clone())),
        None => refused(StatusCode::BAD_REQUEST, "BAD_REQUEST_ERROR", "The id provided does not exist"),
    }
}

async fn get_order(State(f): State<FakeRazorpay>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    fetch(&f, &headers, "orders", &id)
}

async fn get_subscription(State(f): State<FakeRazorpay>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    fetch(&f, &headers, "subscriptions", &id)
}

async fn get_payment(State(f): State<FakeRazorpay>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    fetch(&f, &headers, "payments", &id)
}

impl FakeRazorpay {
    /// Starts the fake.
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            books: Arc::default(),
            down: Arc::default(),
        };
        let app = Router::new()
            .route("/v1/orders", post(create_order))
            .route("/v1/orders/{id}", get(get_order))
            .route("/v1/plans", post(create_plan))
            .route("/v1/subscriptions", post(create_subscription))
            .route("/v1/subscriptions/{id}", get(get_subscription))
            .route("/v1/payments/{id}", get(get_payment))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    /// Makes every call fail as an outage does.
    pub fn go_down(&self) {
        self.down.store(true, Ordering::SeqCst);
    }

    /// An order made outside `order/`, with these notes.
    pub fn order(&self, amount: i64, notes: &Value) -> String {
        let mut books = self.books.lock().unwrap();
        let id = books.id("order");
        let order = json!({"id": id, "entity": "order", "amount": amount, "currency": "INR", "notes": notes});
        books.orders.insert(id.clone(), order);
        id
    }

    /// A captured payment of `amount` paise on the order or subscription
    /// `of`: its id.
    pub fn pay(&self, of: &str, amount: i64, method: &str) -> String {
        let mut books = self.books.lock().unwrap();
        let id = books.id("pay");
        let order_id = if of.starts_with("order_") { json!(of) } else { Value::Null };
        let payment = json!({"id": id, "entity": "payment", "amount": amount, "currency": "INR", "status": "captured",
                             "order_id": order_id, "method": method, "notes": []});
        books.payments.insert(id.clone(), payment);
        id
    }

    /// Sets the subscription's status.
    pub fn set_status(&self, subscription: &str, status: &str) {
        self.books.lock().unwrap().subscriptions.get_mut(subscription).unwrap()["status"] = json!(status);
    }

    /// The calls served, oldest first: `("POST orders", body)`.
    pub fn calls(&self) -> Vec<(String, Value)> {
        self.books.lock().unwrap().calls.clone()
    }
}
