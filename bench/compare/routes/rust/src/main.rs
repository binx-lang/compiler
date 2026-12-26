// The same small API as routes.bx, with axum, tokio's own web framework.
use axum::extract::{Path, Query};
use axum::routing::{get, post};
use axum::serve::ListenerExt;
use axum::{Form, Json, Router};
use axum_extra::extract::cookie::CookieJar;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Show {
    page: Option<i64>,
    city: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct NewOrder {
    city: String,
    pallets: i64,
    #[serde(deserialize_with = "on")]
    fragile: bool,
    email: String,
    note: Option<String>,
}

fn on<'d, D: serde::Deserializer<'d>>(d: D) -> Result<bool, D::Error> {
    let s = std::borrow::Cow::<str>::deserialize(d)?;
    Ok(s == "on" || s == "1")
}

async fn show(Path(id): Path<i64>, Query(q): Query<Show>, jar: CookieJar) -> String {
    let theme = jar.get("theme").map_or("light", |c| c.value());
    let city = q.city.as_deref().unwrap_or("Montreal");
    format!("{id} {} {city} {theme}", q.page.unwrap_or(1))
}

async fn store(Form(order): Form<NewOrder>) -> Json<NewOrder> {
    Json(order)
}

async fn other(Path(id): Path<String>) -> String {
    id
}

#[tokio::main]
async fn main() {
    let mut app = Router::new()
        .route("/orders/{id}", get(show))
        .route("/orders", post(store));
    for i in 0..20 {
        app = app.route(&format!("/area{i}/{{id}}/items"), get(other));
    }
    let listener = tokio::net::TcpListener::bind("0.0.0.0:21993").await.unwrap();
    let listener = listener.tap_io(|s| s.set_nodelay(true).unwrap());
    axum::serve(listener, app).await.unwrap();
}
