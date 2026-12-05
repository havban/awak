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
use p256::{PublicKey, SecretKey};

use crate::app::{Out, Shared};

/// A browser's push subscription, as `PushSubscription.toJSON()` gives it.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Sub {
    pub endpoint: String,
    pub keys: Value,
}

pub struct Push {
    key: SecretKey,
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
        // The raw 32-byte secret (the same file older versions wrote).
        let key = match std::fs::read(&key_path).ok().and_then(|b| SecretKey::from_slice(&b).ok()) {
            Some(k) => k,
            None => {
                let k = new_key()?;
                crate::web::write_private(&key_path, &k.to_bytes())?;
                k
            }
        };
        let public = B64.encode(point(&key.public_key()));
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
        let key = |k: &str| s.keys.get(k).and_then(Value::as_str).and_then(|v| B64.decode(v.trim_end_matches('=')).ok()).ok_or_else(|| anyhow::anyhow!("the subscription has no {k} key"));
        let body = encrypt(&key("p256dh")?, &key("auth")?, msg.as_bytes(), &new_key()?, &salt()?)?;
        let jwt = vapid(&self.key, &origin(&s.endpoint)?, chrono::Utc::now().timestamp() + 12 * 3600)?;
        let resp = self
            .http
            .post(&s.endpoint)
            .header("Authorization", format!("vapid t={jwt}, k={}", self.public))
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", "86400")
            // Apple's push service wants an urgency; "high" wakes the device.
            .header("Urgency", "high")
            .body(body)
            .send()
            .await?;
        Ok(resp.status().as_u16())
    }
}

/// A public key as an uncompressed point (65 bytes, as Web Push wants).
fn point(k: &PublicKey) -> Vec<u8> {
    use p256::elliptic_curve::sec1::ToSec1Point as _;
    k.to_sec1_point(false).as_bytes().to_vec()
}

fn new_key() -> anyhow::Result<SecretKey> {
    loop {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("random: {e}"))?;
        if let Ok(k) = SecretKey::from_slice(&b) {
            return Ok(k);
        }
    }
}

fn salt() -> anyhow::Result<[u8; 16]> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("random: {e}"))?;
    Ok(b)
}

fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) -> anyhow::Result<()> {
    hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), ikm).expand(info, out).map_err(|_| anyhow::anyhow!("hkdf"))
}

/// The message encrypted for one browser (RFC 8291, aes128gcm, one record),
/// with a fresh key and salt each time (passed in for the tests).
fn encrypt(ua_public: &[u8], auth: &[u8], msg: &[u8], as_secret: &SecretKey, salt: &[u8; 16]) -> anyhow::Result<Vec<u8>> {
    use aes_gcm::aead::{Aead as _, KeyInit as _};
    let ua = PublicKey::from_sec1_bytes(ua_public).map_err(|_| anyhow::anyhow!("a bad p256dh key"))?;
    let shared = p256::ecdh::diffie_hellman(as_secret.to_nonzero_scalar(), ua.as_affine());
    let as_public = point(&as_secret.public_key());
    let info = [b"WebPush: info\0".as_slice(), &point(&ua), &as_public].concat();
    let mut ikm = [0u8; 32];
    hkdf(auth, shared.raw_secret_bytes(), &info, &mut ikm)?;
    let (mut cek, mut nonce) = ([0u8; 16], [0u8; 12]);
    hkdf(salt, &ikm, b"Content-Encoding: aes128gcm\0", &mut cek)?;
    hkdf(salt, &ikm, b"Content-Encoding: nonce\0", &mut nonce)?;
    let plain = [msg, &[2u8]].concat();
    let cipher = aes_gcm::Aes128Gcm::new_from_slice(&cek).map_err(|_| anyhow::anyhow!("aes key"))?;
    let sealed = cipher.encrypt(&nonce.into(), plain.as_slice()).map_err(|_| anyhow::anyhow!("aes"))?;
    // The header: salt, record size, the sender's key.
    Ok([salt.as_slice(), &4096u32.to_be_bytes(), &[as_public.len() as u8], &as_public, &sealed].concat())
}

/// The VAPID token for a push service (RFC 8292): an ES256 JWT.
fn vapid(key: &SecretKey, aud: &str, exp: i64) -> anyhow::Result<String> {
    use p256::ecdsa::signature::Signer as _;
    let head = B64.encode(r#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = B64.encode(json!({"aud": aud, "exp": exp, "sub": "mailto:awak@localhost"}).to_string());
    let signed = format!("{head}.{claims}");
    let sig: p256::ecdsa::Signature = p256::ecdsa::SigningKey::from(key).sign(signed.as_bytes());
    Ok(format!("{signed}.{}", B64.encode(sig.to_bytes())))
}

/// "https://push.example.com" from an endpoint.
fn origin(endpoint: &str) -> anyhow::Result<String> {
    let u = reqwest::Url::parse(endpoint)?;
    anyhow::ensure!(u.scheme() == "https", "a push endpoint must be https");
    Ok(u.origin().ascii_serialization())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in RFC 8291, appendix A.
    #[test]
    fn encrypts_like_the_rfc_example() {
        let d = |s: &str| B64.decode(s).unwrap();
        let as_secret = SecretKey::from_slice(&d("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let salt: [u8; 16] = d("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let body = encrypt(
            &d("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &d("BTBZMqHH6r4Tts7J_aSIgg"),
            b"When I grow up, I want to be a watermelon",
            &as_secret,
            &salt,
        )
        .unwrap();
        assert_eq!(B64.encode(body), "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN");
    }

    #[test]
    fn the_vapid_token_verifies() {
        use p256::ecdsa::signature::Verifier as _;
        let key = new_key().unwrap();
        let jwt = vapid(&key, "https://push.example.com", 1).unwrap();
        let (signed, sig) = jwt.rsplit_once('.').unwrap();
        let sig = p256::ecdsa::Signature::from_slice(&B64.decode(sig).unwrap()).unwrap();
        p256::ecdsa::VerifyingKey::from(key.public_key()).verify(signed.as_bytes(), &sig).unwrap();
        assert!(B64.decode(signed.split('.').nth(1).unwrap()).map(|c| String::from_utf8(c).unwrap().contains(r#""aud":"https://push.example.com""#)).unwrap());
        assert_eq!(origin("https://web.push.apple.com/abc?x=1").unwrap(), "https://web.push.apple.com");
        assert!(origin("http://push.example.com/x").is_err());
    }
}
