use axum::http::{HeaderValue, StatusCode};
use axum::response::IntoResponse;
use laravel::foundation::ApplicationBuilder;
use laravel::{Application, model};

use crate::http::middleware;
use crate::models::User;
use crate::routes;
use crate::support::AppError;

laravel::db::migrations!(fn migrations = "database/migrations");

/// Answers in a sentence, as plain text: htmx shows it in a toast, a plain request just reads it.
/// Under `/api` the same sentence comes as `{"error": ...}`.
fn plain(status: StatusCode, message: &str) -> laravel::http::Response {
    let mut response = (status, message.to_string()).into_response();
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static("text/plain; charset=utf-8"));
    laravel::http::Response::new(response)
}

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_services(|app| {
            app.singleton(async |_app| crate::http::handlers::Hantera::build().await);
            app.instance(middleware::Limiter::default());
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_middleware(|middleware, _| {
            // Traefik on the same host is the only thing that talks to Hantera in production.
            middleware.trust_proxies(["127.0.0.1/8", "172.16.0.0/12", "::1"]);
            middleware.append(middleware::security_headers);
            middleware.append(middleware::client_ip_and_rate_limit);
            middleware.web(|web| {
                web.prepend(middleware::refuse_cross_site);
            });
        })
        .with_errors(|errors, _| {
            errors.render(|error: &AppError, request, status| {
                let mut response = if request.path().starts_with("/api/") {
                    laravel::http::Response::new(
                        (status, axum::Json(serde_json::json!({ "error": error.to_string() }))).into_response(),
                    )
                } else {
                    plain(status, &error.to_string())
                };
                if let AppError::TooMany(wait) = error
                    && let Ok(value) = HeaderValue::from_str(&wait.to_string())
                {
                    response.headers_mut().insert("retry-after", value);
                }
                Some(response)
            });
            errors.render(|_: &laravel::http::middleware::TokenMismatch, _request, _status| {
                Some(plain(StatusCode::FORBIDDEN, "This page is out of date. Reload it and try again."))
            });
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .api_prefix("/api/v1")
                .health("/up");
        })
}

pub fn create() -> Application {
    configure().create()
}
