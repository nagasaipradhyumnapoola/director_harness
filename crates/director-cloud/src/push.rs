//! Notifications on a paired phone (parity row O-I11, ADR-053): Web Push,
//! as in RFC 8030, 8291 and 8292.
//!
//! The phone's browser gives it an address at its maker's push service. The
//! phone leaves that address, sealed, in the project's cloud. Whoever has
//! news (this computer, or the runtime that finished a task) encrypts it to
//! the phone and hands it to that service, which sees only when something
//! was sent. The relay sees neither the news nor the address.

use std::time::Duration;

use chrono::Utc;
use ring::{aead, agreement, hmac, rand, signature};
use serde::Deserialize;

use crate::relay::{b64url, b64url_decode};
use crate::{Cloud, CloudError};

/// The services browsers use. An address elsewhere is not called: whoever
/// holds the project's key could otherwise point it into a private network.
const SERVICES: [&str; 4] = [
    "fcm.googleapis.com",
    "push.services.mozilla.com",
    "push.apple.com",
    "notify.windows.com",
];
/// Another service by its origin, such as one on this computer in a test.
const OWN_SERVICE: &str = "DIRECTOR_PUSH_SERVICE";
const RECORD: u32 = 4096;

/// What a phone shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// A later one with the same tag takes its place.
    pub tag: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Told {
    pub sent: usize,
    /// Phones that are gone, whose address was removed.
    pub gone: usize,
    pub failed: Vec<String>,
}

/// The pair that signs what is sent, made by the first phone.
#[derive(Deserialize)]
struct Pair {
    d: String,
    p: String,
}

#[derive(Deserialize)]
struct Phone {
    endpoint: String,
    p256dh: String,
    auth: String,
    /// The relay's page that asked for it.
    #[serde(default)]
    origin: String,
}

fn invalid(what: &str) -> CloudError {
    CloudError::Invalid(what.to_owned())
}

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut c = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    for p in parts {
        c.update(p);
    }
    let mut out = [0; 32];
    out.copy_from_slice(c.sign().as_ref());
    out
}

/// The content key and nonce of RFC 8291, section 3.4.
fn derive(
    shared: &[u8],
    auth: &[u8],
    phone: &[u8],
    ours: &[u8],
    salt: &[u8],
) -> ([u8; 16], [u8; 12]) {
    let ikm = mac(
        &mac(auth, &[shared]),
        &[b"WebPush: info\0", phone, ours, &[1]],
    );
    let prk = mac(salt, &[&ikm]);
    let (mut key, mut nonce) = ([0; 16], [0; 12]);
    key.copy_from_slice(&mac(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]])[..16]);
    nonce.copy_from_slice(&mac(&prk, &[b"Content-Encoding: nonce\0", &[1]])[..12]);
    (key, nonce)
}

/// One `aes128gcm` record (RFC 8188) with its header.
fn record(
    text: &[u8],
    (key, nonce): ([u8; 16], [u8; 12]),
    ours: &[u8],
    salt: &[u8],
) -> Result<Vec<u8>, CloudError> {
    let failed = |_| invalid("encrypting a notification failed");
    let key = aead::UnboundKey::new(&aead::AES_128_GCM, &key).map_err(failed)?;
    let mut sealed = text.to_vec();
    sealed.push(2);
    aead::LessSafeKey::new(key)
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut sealed,
        )
        .map_err(failed)?;
    let mut out = salt.to_vec();
    out.extend(RECORD.to_be_bytes());
    out.push(u8::try_from(ours.len()).map_err(|_| invalid("a key is too long"))?);
    out.extend(ours);
    out.extend(sealed);
    Ok(out)
}

fn encrypt(text: &[u8], phone: &Phone) -> Result<Vec<u8>, CloudError> {
    let bad = || invalid("a phone's keys are not right");
    let theirs = b64url_decode(&phone.p256dh).ok_or_else(bad)?;
    let auth = b64url_decode(&phone.auth)
        .filter(|a| a.len() == 16)
        .ok_or_else(bad)?;
    let rng = rand::SystemRandom::new();
    let mine =
        agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| bad())?;
    let ours = mine.compute_public_key().map_err(|_| bad())?;
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).map_err(|e| invalid(&e.to_string()))?;
    let keys = agreement::agree_ephemeral(
        mine,
        &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &theirs),
        |shared| derive(shared, &auth, &theirs, ours.as_ref(), &salt),
    )
    .map_err(|_| bad())?;
    record(text, keys, ours.as_ref(), &salt)
}

/// The address, when it is one of a push service.
fn service(endpoint: &str, own: Option<&str>) -> Option<url::Url> {
    let u = url::Url::parse(endpoint).ok()?;
    if own.is_some_and(|o| u.origin().ascii_serialization() == o.trim_end_matches('/')) {
        return Some(u);
    }
    let host = u.host_str()?;
    let known = SERVICES
        .iter()
        .any(|s| host == *s || host.strip_suffix(s).is_some_and(|h| h.ends_with('.')));
    let plain = u.port().is_none() && u.username().is_empty() && u.password().is_none();
    (u.scheme() == "https" && known && plain).then_some(u)
}

/// `Authorization` as in RFC 8292: who sends it, for this service only.
fn authorization(pair: &Pair, to: &url::Url, origin: &str) -> Result<String, CloudError> {
    let bad = || invalid("the notification key is not right");
    let rng = rand::SystemRandom::new();
    let key = signature::EcdsaKeyPair::from_private_key_and_public_key(
        &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        &b64url_decode(&pair.d).ok_or_else(bad)?,
        &b64url_decode(&pair.p).ok_or_else(bad)?,
        &rng,
    )
    .map_err(|_| bad())?;
    let mut claims = serde_json::json!({
        "aud": to.origin().ascii_serialization(),
        "exp": (Utc::now() + chrono::Duration::hours(12)).timestamp(),
    });
    // Whom the service can turn to; one insists on it. It is the page it
    // knows already, never the user.
    if origin.starts_with("https://") {
        claims["sub"] = origin.into();
    }
    let said = format!(
        "{}.{}",
        b64url(br#"{"typ":"JWT","alg":"ES256"}"#),
        b64url(claims.to_string().as_bytes())
    );
    let signed = key.sign(&rng, said.as_bytes()).map_err(|_| bad())?;
    Ok(format!(
        "vapid t={said}.{}, k={}",
        b64url(signed.as_ref()),
        pair.p
    ))
}

fn clip(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

pub(crate) fn first_line(s: &str, n: usize) -> String {
    clip(s.trim().lines().next().unwrap_or_default(), n)
}

impl Cloud {
    /// Shows `n` on every phone that asked for notifications of this
    /// project. One that cannot be reached does not keep the others from it.
    pub async fn notify_phones(&self, n: &Notice) -> Result<Told, CloudError> {
        let mut told = Told::default();
        let phones = self.list("push/").await?;
        if phones.is_empty() {
            return Ok(told);
        }
        let Some((pair, _)) = self.read::<Pair>("vapid").await? else {
            return Ok(told);
        };
        let own = std::env::var(OWN_SERVICE).ok();
        let text = serde_json::json!({
            "title": clip(&n.title, 120), "body": clip(&n.body, 300), "tag": clip(&n.tag, 120),
        })
        .to_string();
        // A redirect would lead anywhere.
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| invalid(&e.to_string()))?;
        for name in phones {
            match self.tell(&http, &pair, &name, &text, own.as_deref()).await {
                Ok(true) => told.sent += 1,
                Ok(false) => told.gone += 1,
                Err(e) => told.failed.push(format!("{name}: {e}")),
            }
        }
        Ok(told)
    }

    async fn tell(
        &self,
        http: &reqwest::Client,
        pair: &Pair,
        name: &str,
        text: &str,
        own: Option<&str>,
    ) -> Result<bool, CloudError> {
        let at = format!("push/{name}");
        let Some((phone, _)) = self.read::<Phone>(&at).await? else {
            return Ok(false);
        };
        let to = service(&phone.endpoint, own)
            .ok_or_else(|| invalid("its address is not one of a push service"))?;
        let r = http
            .post(to.clone())
            .header("TTL", "86400")
            .header("Urgency", "high")
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("Authorization", authorization(pair, &to, &phone.origin)?)
            .body(encrypt(text.as_bytes(), &phone)?)
            .send()
            .await
            // Not the address, which lets anyone send to the phone.
            .map_err(|e| invalid(&e.without_url().to_string()))?;
        match r.status().as_u16() {
            200..=299 => Ok(true),
            404 | 410 => {
                self.store().delete(&self.key(&at)).await?;
                Ok(false)
            }
            c => Err(invalid(&format!("the push service answered {c}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_encrypts_as_the_example_of_rfc_8291() {
        let b = |s: &str| b64url_decode(s).expect("base64");
        let phone = b(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let ours = b(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        );
        let salt = b("DGv6ra1nlYgDCS1FRnbzlw");
        let keys = derive(
            &b("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"),
            &b("BTBZMqHH6r4Tts7J_aSIgg"),
            &phone,
            &ours,
            &salt,
        );
        assert_eq!(b64url(&keys.0), "oIhVW04MRdy2XN9CiKLxTg");
        assert_eq!(b64url(&keys.1), "4h_95klXJ5E_qnoN");
        let text = b"When I grow up, I want to be a watermelon";
        assert_eq!(
            b64url(&record(text, keys, &ours, &salt).expect("record")),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLoc\
             InmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLV\
             WGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn only_push_services_are_called() {
        for ok in [
            "https://fcm.googleapis.com/fcm/send/x",
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            "https://web.push.apple.com/x",
            "https://wns2-par02p.notify.windows.com/w/?token=x",
        ] {
            assert!(service(ok, None).is_some(), "{ok}");
        }
        for bad in [
            "http://fcm.googleapis.com/x",
            "https://fcm.googleapis.com:8443/x",
            "https://fcm.googleapis.com.evil.example/x",
            "https://evilfcm.googleapis.com/x",
            "https://notpush.apple.com/x",
            "https://user@web.push.apple.com/x",
            "https://192.168.0.1/x",
            "http://127.0.0.1:9/x",
        ] {
            assert!(service(bad, None).is_none(), "{bad}");
        }
        let own = Some("http://127.0.0.1:9");
        assert!(service("http://127.0.0.1:9/x", own).is_some());
        assert!(service("http://127.0.0.1:99/x", own).is_none());
        assert!(service("http://127.0.0.1:9@evil.example/x", own).is_none());
    }
}
