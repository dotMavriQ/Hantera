//! Web Push (RFC 8030/8291/8292): VAPID keys, encryption, delivery and cleanup.
//!
//! Delivery rules, each one a fix for how push goes wrong in practice:
//! * Every message carries a TTL, an Urgency and a Topic, so a phone that was offline gets
//!   the latest "morning" message once, not a stack of stale ones.
//! * 404/410 from the push service means the subscription is dead: it's removed at once.
//! * 429/5xx are retried once, honouring Retry-After (capped); repeated failures retire
//!   the subscription after five in a row.
//! * Endpoints must belong to a known push service (see `repo::push::endpoint_allowed`).


pub mod scheduler;

use std::{sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Serialize;
use tokio::sync::Mutex;
use web_push_native::{
    jwt_simple::algorithms::ES256KeyPair,
    p256::{self, elliptic_curve::sec1::ToSec1Point},
    Auth, WebPushBuilder,
};

use crate::repo::push as store;

#[derive(Clone)]
pub struct Vapid {
    key: Arc<ES256KeyPair>,
    /// The public key as the browser wants it for `applicationServerKey`.
    pub public: String,
    subject: Arc<str>,
}

impl Vapid {
    /// Loads the server's key pair, making one the first time.
    ///
    /// # Errors
    /// When the stored key can't be read.
    pub async fn load_or_create(subject: &str) -> laravel::Result<Self> {
        let key = if let Some(stored) = store::setting("vapid_private").await? {
            ES256KeyPair::from_bytes(&URL_SAFE_NO_PAD.decode(stored)?)
                .map_err(|e| anyhow::anyhow!("{e}"))?
        } else {
            let key = ES256KeyPair::generate();
            store::set_setting("vapid_private", &URL_SAFE_NO_PAD.encode(key.to_bytes()))
                .await?;
            tracing::info!("made a new VAPID key pair");
            key
        };
        // Browsers want the uncompressed point (65 bytes) as applicationServerKey.
        let compressed = key.public_key().to_bytes();
        let point =
            p256::PublicKey::from_sec1_bytes(&compressed).map_err(|e| anyhow::anyhow!("{e}"))?;
        let public = URL_SAFE_NO_PAD.encode(point.to_sec1_point(false).as_bytes());
        Ok(Self {
            key: Arc::new(key),
            public,
            subject: subject.into(),
        })
    }
}

/// # Errors
/// When the browser's keys aren't valid base64url P-256 / 16-byte auth.
pub fn decode_keys(p256dh: &str, auth: &str) -> laravel::Result<(p256::PublicKey, Auth)> {
    let pk =
        p256::PublicKey::from_sec1_bytes(&URL_SAFE_NO_PAD.decode(p256dh.trim_end_matches('='))?)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    let auth = Auth::try_from(
        URL_SAFE_NO_PAD
            .decode(auth.trim_end_matches('='))?
            .as_slice(),
    )?;
    Ok((pk, auth))
}

/// What the service worker receives and shows.
#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub title: String,
    pub body: String,
    /// Where tapping it goes (same-site path).
    pub url: String,
    /// Notifications with the same tag replace each other on the device.
    pub tag: String,
    /// The notification log row, so a tap can be counted.
    pub id: Option<i64>,
    /// Buttons on the notification (`done`, `later`, `skip`), answered at `/nudges/{id}/…`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    #[serde(skip)]
    pub urgency: Urgency,
    /// How long the push service should keep trying (seconds).
    #[serde(skip)]
    pub ttl: u64,
}

/// One button on a notification.
#[derive(Debug, Clone, Serialize)]
pub struct Action {
    pub action: &'static str,
    pub title: &'static str,
}

#[derive(Debug, Clone, Copy, Default)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    High,
}

impl Urgency {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }
}

/// Where messages go: the internet, or (in tests) a list.
#[derive(Clone)]
pub enum Transport {
    Http(reqwest::Client),
    Capture(Arc<Mutex<Vec<(String, Message)>>>),
}

impl Transport {
    #[must_use]
    pub fn http() -> Self {
        Self::Http(
            reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
        )
    }

    /// Keeps every message instead of sending it.
    #[must_use]
    pub fn capture() -> Self {
        Self::Capture(Arc::default())
    }
}

#[derive(Clone)]
pub struct Pusher {
    pub vapid: Vapid,
    pub transport: Transport,
}

/// How a send went, per person.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub devices: usize,
    pub delivered: usize,
}

impl Outcome {
    #[must_use]
    pub const fn status(self) -> &'static str {
        if self.devices == 0 {
            "no_devices"
        } else if self.delivered == self.devices {
            "sent"
        } else if self.delivered == 0 {
            "failed"
        } else {
            "partial"
        }
    }
}

enum Attempt {
    Delivered,
    Gone,
    Retry(Option<u64>, String),
    Failed(String),
}

impl Pusher {
    /// Sends `msg` to every device `user_id` has subscribed.
    ///
    /// # Errors
    /// On a database error. Delivery problems are recorded, not returned.
    pub async fn send_to_user(
        &self,
        user_id: i64,
        msg: &Message,
    ) -> laravel::Result<Outcome> {
        let subs = store::of_user(user_id).await?;
        let mut out = Outcome {
            devices: subs.len(),
            delivered: 0,
        };
        let now = chrono::Utc::now();
        for sub in subs {
            let mut result = self.attempt(&sub, msg).await;
            if let Attempt::Retry(after, _) = &result {
                tokio::time::sleep(Duration::from_secs(after.unwrap_or(2).clamp(1, 30))).await;
                result = self.attempt(&sub, msg).await;
            }
            match result {
                Attempt::Delivered => {
                    store::delivered(sub.id, crate::support::At(now)).await?;
                    out.delivered += 1;
                }
                Attempt::Gone => {
                    tracing::info!(sub = sub.id, "push subscription expired; removed");
                    store::gone(sub.id).await?;
                }
                Attempt::Retry(_, e) | Attempt::Failed(e) => {
                    tracing::warn!(sub = sub.id, error = %e, "push delivery failed");
                    store::failed(sub.id, &e).await?;
                }
            }
        }
        Ok(out)
    }

    async fn attempt(&self, sub: &store::Subscription, msg: &Message) -> Attempt {
        let client = match &self.transport {
            Transport::Capture(list) => {
                list.lock().await.push((sub.endpoint.clone(), msg.clone()));
                return Attempt::Delivered;
            }
            Transport::Http(c) => c,
        };
        let request = (|| -> laravel::Result<reqwest::Request> {
            let (pk, auth) = decode_keys(&sub.p256dh, &sub.auth)?;
            let body = serde_json::to_vec(msg)?;
            let req = WebPushBuilder::new(sub.endpoint.parse()?, pk, auth)
                .with_valid_duration(Duration::from_secs(msg.ttl.max(60)))
                .with_vapid(&self.vapid.key, &self.vapid.subject)
                .build(body)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let mut req = reqwest::Request::try_from(req)?;
            let h = req.headers_mut();
            h.insert("urgency", msg.urgency.as_str().parse()?);
            // A Topic is at most 32 URL-safe characters; same topic replaces an undelivered one.
            let topic: String = msg
                .tag
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(32)
                .collect();
            if !topic.is_empty() {
                h.insert("topic", topic.parse()?);
            }
            Ok(req)
        })();
        let request = match request {
            Ok(r) => r,
            Err(e) => return Attempt::Failed(e.to_string()),
        };
        match client.execute(request).await {
            Ok(res) => {
                let status = res.status().as_u16();
                match status {
                    200..=202 => Attempt::Delivered,
                    404 | 410 => Attempt::Gone,
                    429 | 500..=599 => {
                        let after = res
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse().ok());
                        Attempt::Retry(after, format!("HTTP {status}"))
                    }
                    _ => {
                        let text = res.text().await.unwrap_or_default();
                        Attempt::Failed(format!(
                            "HTTP {status}: {}",
                            text.chars().take(200).collect::<String>()
                        ))
                    }
                }
            }
            Err(e) => Attempt::Retry(None, e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_real_browser_keys() {
        // From the web-push-native docs: a P-256 point and a 16-byte secret, base64url.
        let p = "BLn9b-VR0ca83knDNZ32dCHGyjJp-1riX9ZTN40MqV8K_LpQmLqxC_DoHvqvFXO_nGdAB4W9dogZb_sM-uV4JbY";
        assert!(decode_keys(p, "_ordMnz7uTCmrpBTeUV4Bw").is_ok());
        assert!(decode_keys(p, "short").is_err());
        assert!(decode_keys("nope", "_ordMnz7uTCmrpBTeUV4Bw").is_err());
    }

    #[test]
    fn outcome_status() {
        assert_eq!(
            Outcome {
                devices: 0,
                delivered: 0
            }
            .status(),
            "no_devices"
        );
        assert_eq!(
            Outcome {
                devices: 2,
                delivered: 2
            }
            .status(),
            "sent"
        );
        assert_eq!(
            Outcome {
                devices: 2,
                delivered: 1
            }
            .status(),
            "partial"
        );
        assert_eq!(
            Outcome {
                devices: 1,
                delivered: 0
            }
            .status(),
            "failed"
        );
    }
}
