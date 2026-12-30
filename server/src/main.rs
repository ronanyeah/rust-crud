use axum::{
    extract::{FromRequest, FromRequestParts, Request, State},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::Mutex;
use utoipa::{IntoParams, IntoResponses, OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;

#[derive(OpenApi)]
#[openapi(
    info(title = "Backend", version = "1.0.0"),
    components(schemas(ErrorBody, ErrorCode)),
    tags(
        (name = "system"),
        (name = "items"),
    )
)]
struct ApiDoc;

#[derive(Clone, Default)]
struct App {
    items: Arc<Mutex<BTreeMap<String, Item>>>,
}

#[derive(Deserialize)]
struct Env {
    port: u16,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|a| a == "--openapi") {
        let (_, api) = build_router(App::default());
        println!("{}", serde_json::to_string_pretty(&api)?);
        return Ok(());
    }

    let env: Env = envy::from_env()?;
    let (router, _) = build_router(App::default());
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", env.port)).await?;
    axum::serve(listener, router).await?;
    Ok(())
}

fn build_router(state: App) -> (axum::Router<()>, utoipa::openapi::OpenApi) {
    let cors = tower_http::cors::CorsLayer::new()
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any)
        .allow_origin(tower_http::cors::Any);

    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(utoipa_axum::routes!(health_check))
        .routes(utoipa_axum::routes!(list_items, create_item))
        .routes(utoipa_axum::routes!(get_item, delete_item))
        .layer(cors)
        .with_state(state)
        .split_for_parts()
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
struct ItemMeta {
    tag: String,
    priority: u8,
}

#[derive(Clone, Serialize, ToSchema)]
struct Item {
    id: String,
    name: String,
    #[schema(required)]
    meta: Option<ItemMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    note: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct ItemPath {
    id: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ListItemsQuery {
    #[param(nullable = false)]
    prefix: Option<String>,
    #[param(nullable = false)]
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
struct ListItemsResponse {
    items: Vec<Item>,
    total: u32,
}

#[derive(Deserialize, ToSchema)]
struct CreateItemRequest {
    id: String,
    name: String,
    #[schema(required)]
    meta: Option<ItemMeta>,
    #[serde(default)]
    #[schema(nullable = false)]
    note: Option<String>,
}

#[utoipa::path(
    get,
    path = "/healthz",
    operation_id = "healthCheck",
    tag = "system",
    responses(
        (status = 200, description = "OK"),
    )
)]
async fn health_check() -> StatusCode {
    StatusCode::OK
}

#[utoipa::path(
    get,
    path = "/items",
    operation_id = "listItems",
    tag = "items",
    params(ListItemsQuery),
    responses(
        (status = 200, description = "List of items", body = ListItemsResponse),
        ApiError,
    )
)]
async fn list_items(
    State(app): State<App>,
    Query(query): Query<ListItemsQuery>,
) -> ApiResult<Json<ListItemsResponse>> {
    let items = app.items.lock().await;
    let mut out: Vec<Item> = items
        .values()
        .filter(|i| {
            query
                .prefix
                .as_deref()
                .is_none_or(|p| i.name.starts_with(p))
        })
        .cloned()
        .collect();
    let total = out.len() as u32;
    if let Some(limit) = query.limit {
        out.truncate(limit as usize);
    }
    Ok(Json(ListItemsResponse { items: out, total }))
}

#[utoipa::path(
    get,
    path = "/items/{id}",
    operation_id = "getItem",
    tag = "items",
    params(ItemPath),
    responses(
        (status = 200, description = "Item found", body = Item),
        ApiError,
    )
)]
async fn get_item(State(app): State<App>, Path(path): Path<ItemPath>) -> ApiResult<Json<Item>> {
    let items = app.items.lock().await;
    let item = items
        .get(&path.id)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("item '{}' not found", path.id)))?;
    Ok(Json(item))
}

#[utoipa::path(
    post,
    path = "/items",
    operation_id = "createItem",
    tag = "items",
    request_body = CreateItemRequest,
    responses(
        (status = 201, description = "Item created", body = Item),
        ApiError,
    )
)]
async fn create_item(
    State(app): State<App>,
    Json(req): Json<CreateItemRequest>,
) -> ApiResult<(StatusCode, Json<Item>)> {
    let mut items = app.items.lock().await;
    if items.contains_key(&req.id) {
        return Err(ApiError::conflict(format!(
            "item '{}' already exists",
            req.id
        )));
    }
    let item = Item {
        id: req.id.clone(),
        name: req.name,
        meta: req.meta,
        note: req.note,
    };
    items.insert(req.id, item.clone());
    Ok((StatusCode::CREATED, Json(item)))
}

#[utoipa::path(
    delete,
    path = "/items/{id}",
    operation_id = "deleteItem",
    tag = "items",
    params(ItemPath),
    responses(
        (status = 204, description = "Deleted"),
        ApiError,
    )
)]
async fn delete_item(State(app): State<App>, Path(path): Path<ItemPath>) -> ApiResult<StatusCode> {
    let mut items = app.items.lock().await;
    items
        .remove(&path.id)
        .ok_or_else(|| ApiError::not_found(format!("item '{}' not found", path.id)))?;
    Ok(StatusCode::NO_CONTENT)
}

type ApiResult<T> = Result<T, ApiError>;

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum ErrorCode {
    BadRequest,
    NotFound,
    Conflict,
}

#[derive(Serialize, ToSchema)]
struct ErrorBody {
    code: ErrorCode,
    message: String,
}

#[derive(IntoResponses)]
enum ApiError {
    #[response(status = 400, description = "Bad request")]
    BadRequest(ErrorBody),
    #[response(status = 404, description = "Not found")]
    NotFound(ErrorBody),
    #[response(status = 409, description = "Conflict")]
    Conflict(ErrorBody),
}

impl ApiError {
    fn body(code: ErrorCode, message: impl Into<String>) -> ErrorBody {
        ErrorBody {
            code,
            message: message.into(),
        }
    }

    fn bad_request(msg: impl Into<String>) -> Self {
        Self::BadRequest(Self::body(ErrorCode::BadRequest, msg))
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(Self::body(ErrorCode::NotFound, msg))
    }

    fn conflict(msg: impl Into<String>) -> Self {
        Self::Conflict(Self::body(ErrorCode::Conflict, msg))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            Self::BadRequest(b) => (StatusCode::BAD_REQUEST, b),
            Self::NotFound(b) => (StatusCode::NOT_FOUND, b),
            Self::Conflict(b) => (StatusCode::CONFLICT, b),
        };
        (status, axum::Json(body)).into_response()
    }
}

// Shadow axum::extract::{Json, Query, Path} so rejections return JSON ApiError.
struct Json<T>(T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Json<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        axum::Json::<T>::from_request(req, state)
            .await
            .map(|axum::Json(v)| Self(v))
            .map_err(|e| ApiError::bad_request(e.body_text()))
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        axum::Json(self.0).into_response()
    }
}

struct Query<T>(T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for Query<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Query(v)| Self(v))
            .map_err(|e| ApiError::bad_request(e.body_text()))
    }
}

struct Path<T>(T);

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for Path<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Path(v)| Self(v))
            .map_err(|e| ApiError::bad_request(e.body_text()))
    }
}
