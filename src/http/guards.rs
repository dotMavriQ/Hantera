//! Who an API request comes from: the bearer token's person. No cookies, no session.

use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::http::Request;

use crate::models::User;
use crate::repo::{api_tokens, users};

#[singleton]
pub struct ApiTokens;

impl RequestGuard for ApiTokens {
    type User = User;

    async fn user(&self, request: &Request) -> laravel::Result<Option<User>> {
        let Some(token) = request.bearer_token() else {
            return Ok(None);
        };
        let now = crate::http::handlers::state().await?.now();
        let Some(user_id) = api_tokens::owner(token, now).await? else {
            return Ok(None);
        };
        Ok(users::by_id(user_id).await?.filter(|u| !u.is_pending()))
    }
}
