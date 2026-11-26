//! Notifications for `awak serve`: Web Push to the browsers and home screen
//! apps that asked for it (iPad, iPhone, desktop browsers), and optionally
//! an ntfy topic.

use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use web_push_native::WebPushBuilder;
use web_push_native::jwt_simple::algorithms::{ECDSAP256KeyPairLike as _, ES256KeyPair};

use crate::app::{Out, Shared};

/// A browser's push subscription, as `PushSubscription.toJSON()` gives it.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Sub {
    pub endpoint: String,
    pub keys: Value,
}

pub struct Push {
    key: ES256KeyPair,
    /// The VAPID public key browsers subscribe with (base64url).
    pub public: String,
    subs: Mutex<Vec<Sub>>,
    path: PathBuf,
    ntfy: Option<String>,
    http: reqwest::Client,
}

impl Push {
    pub fn load(data: &std::path::Path, ntfy: Option<String>) -> anyhow::Result<Push> {
        let key_path = data.join("vapid.key");
        let key = match std::fs::read(&key_path).ok().and_then(|b| ES256KeyPair::from_bytes(&b).ok()) {
            Some(k) => k,
            None => {
                let k = ES256KeyPair::generate();
                crate::web::write_private(&key_path, &k.to_bytes())?;
                k
            }
        };
        let public = B64.encode(key.key_pair().public_key().to_bytes_uncompressed());
        let path = data.join("push.json");
        let subs = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Ok(Push { key, public, subs: Mutex::new(subs), path, ntfy, http: reqwest::Client::new() })
    }

    pub fn subscribe(&self, s: Sub) {
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|x| x.endpoint != s.endpoint);
        subs.push(s);
        self.save(&subs);
    }

    pub fn unsubscribe(&self, endpoint: &str) {
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|x| x.endpoint != endpoint);
        self.save(&subs);
    }

    pub fn count(&self) -> usize {
        self.subs.lock().unwrap().len()
    }

    fn save(&self, subs: &[Sub]) {
        let _ = crate::web::write_private(&self.path, &serde_json::to_vec_pretty(subs).unwrap_or_default());
    }

    pub async fn send(&self, title: &str, body: &str, ws: Option<&str>) {
        let msg = json!({"title": title, "body": body, "ws": ws}).to_string();
        let subs = self.subs.lock().unwrap().clone();
        for s in subs {
            match self.send_one(&s, &msg).await {
                Ok(status) if status == 404 || status == 410 => {
                    // The browser dropped the subscription.
                    self.unsubscribe(&s.endpoint);
                }
                Ok(status) if status >= 400 => tracing::warn!("web push to {} failed: {status}", host(&s.endpoint)),
                Ok(_) => {}
                Err(e) => tracing::warn!("web push to {}: {e}", host(&s.endpoint)),
            }
        }
        if let Some(topic) = &self.ntfy {
            let r = self.http.post(topic).header("Title", title).body(body.to_string()).send().await;
            if let Err(e) = r {
                tracing::warn!("ntfy: {e}");
            }
        }
    }

    async fn send_one(&self, s: &Sub, msg: &str) -> anyhow::Result<u16> {
        let builder: WebPushBuilder = serde_json::from_value(json!({
            "endpoint": s.endpoint, "expirationTime": null, "keys": s.keys,
        }))?;
        let req = builder
            .with_vapid(&self.key, "mailto:awak@localhost")
            .build(msg.as_bytes().to_vec())
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let (parts, body) = req.into_parts();
        let mut r = self.http.post(parts.uri.to_string()).body(body);
        for (k, v) in parts.headers.iter() {
            r = r.header(k.as_str(), v.as_bytes());
        }
        // Apple's push service wants an urgency; "high" wakes the device.
        let resp = r.header("Urgency", "high").send().await?;
        Ok(resp.status().as_u16())
    }
}

fn host(endpoint: &str) -> &str {
    endpoint.split('/').nth(2).unwrap_or(endpoint)
}

/// Sends every notification the app raises as a push message.
pub async fn run(app: Shared, push: std::sync::Arc<Push>) {
    let mut rx = app.tx.subscribe();
    loop {
        match rx.recv().await {
            Ok(Out::Notify { id, title, body, .. }) => {
                let push = push.clone();
                tokio::spawn(async move { push.send(&title, &body, id.as_deref()).await });
            }
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => break,
        }
    }
}
