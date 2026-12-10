//! S3-compatible object storage (spec §67): AWS S3, Cloudflare R2,
//! Backblaze B2, Wasabi, MinIO, Ceph and others that speak the S3 API.
//!
//! Requests are signed with AWS Signature Version 4. Conditional writes use
//! `If-None-Match: *` and `If-Match: <etag>`, which S3 and the common
//! compatible stores honour; a store that ignores them would make
//! concurrent pushes unsafe, so [`S3Store::check`] verifies them when the
//! store is connected (spec §149 "verify connectivity").
//!
//! The access key and secret come from the caller, which reads them from
//! the OS keychain or the environment; this module never stores them.

use std::fmt::Write as _;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::{Method, StatusCode};
use sha2::{Digest, Sha256};

use crate::store::{Etag, ObjectStore, Put, StoreError, check_key, check_prefix};

/// Where the bucket is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct S3Config {
    /// `https://s3.us-east-1.amazonaws.com`, `https://<account>.r2.cloudflarestorage.com`, ...
    pub endpoint: String,
    /// `auto` for R2.
    pub region: String,
    pub bucket: String,
    /// `https://endpoint/bucket/key` rather than `https://bucket.endpoint/key`.
    /// MinIO and most self-hosted stores need this.
    #[serde(default)]
    pub path_style: bool,
}

#[derive(Clone)]
pub struct Credentials {
    pub access_key: String,
    pub secret_key: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("access_key", &self.access_key)
            .finish_non_exhaustive()
    }
}

pub struct S3Store {
    cfg: S3Config,
    creds: Credentials,
    http: reqwest::Client,
    /// Scheme and authority requests go to, and the path before the key.
    base: String,
    host: String,
    path_prefix: String,
}

impl S3Store {
    pub fn new(cfg: S3Config, creds: Credentials) -> Result<Self, StoreError> {
        let url = reqwest::Url::parse(&cfg.endpoint)
            .map_err(|e| StoreError::Protocol(format!("endpoint {}: {e}", cfg.endpoint)))?;
        if url.scheme() != "https" && !is_loopback(&url) {
            return Err(StoreError::Protocol(
                "storage endpoints must use https (plain http only on this machine)".into(),
            ));
        }
        if cfg.bucket.is_empty()
            || !cfg
                .bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b))
        {
            return Err(StoreError::Protocol(format!(
                "{:?} is not a bucket name",
                cfg.bucket
            )));
        }
        let host_port = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let (host, path_prefix) = if cfg.path_style {
            (host_port, format!("/{}", cfg.bucket))
        } else {
            (format!("{}.{host_port}", cfg.bucket), String::new())
        };
        let base = format!("{}://{host}", url.scheme());
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            // Signed requests go to the endpoint the user named, never to
            // one a response points at.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| StoreError::Io(e.to_string()))?;
        Ok(Self {
            cfg,
            creds,
            http,
            base,
            host,
            path_prefix,
        })
    }

    /// Checks the credentials and that the store refuses a write whose
    /// condition fails, which Push to Cloud relies on.
    pub async fn check(&self) -> Result<(), StoreError> {
        let key = format!("check/{}", hex(&random::<8>()?));
        self.put(&key, b"1".to_vec(), Put::IfAbsent).await?;
        let refused = matches!(
            self.put(&key, b"2".to_vec(), Put::IfAbsent).await,
            Err(StoreError::Conflict)
        );
        let _ = self.delete(&key).await;
        if refused {
            Ok(())
        } else {
            Err(StoreError::Protocol(format!(
                "{} ignores conditional writes; two devices could overwrite each other's work",
                self.describe()
            )))
        }
    }

    async fn send(
        &self,
        method: Method,
        key: &str,
        query: &[(&str, String)],
        body: Vec<u8>,
        extra: &[(&str, String)],
    ) -> Result<reqwest::Response, StoreError> {
        let path = if key.is_empty() {
            format!("{}/", self.path_prefix)
        } else {
            format!("{}/{key}", self.path_prefix)
        };
        let req = SignRequest {
            method: method.as_str(),
            host: &self.host,
            path: &path,
            query,
            headers: extra,
            body_sha256: &hex(&Sha256::digest(&body)),
            region: &self.cfg.region,
            at: Utc::now(),
        };
        let (auth, date, payload) = sign(&req, &self.creds);
        let mut url = format!("{}{path}", self.base);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&canonical_query(query));
        }
        let mut rb = self
            .http
            .request(method, url)
            .header("authorization", auth)
            .header("x-amz-date", date)
            .header("x-amz-content-sha256", payload);
        for (k, v) in extra {
            rb = rb.header(*k, v);
        }
        rb.body(body)
            .send()
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", self.describe())))
    }
}

fn is_loopback(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

fn random<const N: usize>() -> Result<[u8; N], StoreError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| StoreError::Io(e.to_string()))?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

async fn failure(what: &str, resp: reqwest::Response) -> StoreError {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let code = xml_values(&body, "Code")
        .into_iter()
        .next()
        .unwrap_or_default();
    match status {
        StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => StoreError::Conflict,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            StoreError::Unauthorized(format!("{what}: {status} {code}"))
        }
        _ => StoreError::Protocol(format!("{what}: {status} {code}")),
    }
}

fn etag_from(resp: &reqwest::Response) -> Result<Etag, StoreError> {
    resp.headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|v| Etag(v.to_owned()))
        .ok_or_else(|| StoreError::Protocol("the store returned no ETag".into()))
}

#[async_trait]
impl ObjectStore for S3Store {
    async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Etag)>, StoreError> {
        check_key(key)?;
        let resp = self.send(Method::GET, key, &[], Vec::new(), &[]).await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(failure(key, resp).await);
        }
        let tag = etag_from(&resp)?;
        let body = resp
            .bytes()
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        Ok(Some((body.to_vec(), tag)))
    }

    async fn put(&self, key: &str, body: Vec<u8>, cond: Put) -> Result<Etag, StoreError> {
        check_key(key)?;
        let extra: Vec<(&str, String)> = match &cond {
            Put::Any => vec![],
            Put::IfAbsent => vec![("if-none-match", "*".to_owned())],
            Put::IfMatch(t) => vec![("if-match", t.0.clone())],
        };
        let resp = self.send(Method::PUT, key, &[], body, &extra).await?;
        if !resp.status().is_success() {
            return Err(failure(key, resp).await);
        }
        etag_from(&resp)
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        check_prefix(prefix)?;
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut q = vec![("list-type", "2".to_owned()), ("prefix", prefix.to_owned())];
            if let Some(t) = &token {
                q.push(("continuation-token", t.clone()));
            }
            let resp = self.send(Method::GET, "", &q, Vec::new(), &[]).await?;
            if !resp.status().is_success() {
                return Err(failure("list", resp).await);
            }
            let xml = resp
                .text()
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?;
            out.extend(
                xml_values(&xml, "Key")
                    .into_iter()
                    .filter(|k| check_key(k).is_ok() && k.starts_with(prefix)),
            );
            let truncated =
                xml_values(&xml, "IsTruncated").first().map(String::as_str) == Some("true");
            token = xml_values(&xml, "NextContinuationToken").into_iter().next();
            if !truncated || token.is_none() {
                break;
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        check_key(key)?;
        let resp = self.send(Method::DELETE, key, &[], Vec::new(), &[]).await?;
        if resp.status().is_success() || resp.status() == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(failure(key, resp).await)
        }
    }

    fn describe(&self) -> String {
        format!("s3 {}/{}", self.cfg.endpoint, self.cfg.bucket)
    }
}

/// The text of every `<tag>...</tag>`, entity-decoded. Enough for S3's
/// list and error replies, which this crate reads nothing else from.
pub(crate) fn xml_values(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(&close) else { break };
        out.push(
            after[..j]
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        );
        rest = &after[j + close.len()..];
    }
    out
}

/// One request to sign.
pub(crate) struct SignRequest<'a> {
    pub method: &'a str,
    pub host: &'a str,
    /// Already a valid path: keys hold only characters S3 leaves as is.
    pub path: &'a str,
    pub query: &'a [(&'a str, String)],
    /// Headers to sign besides host and the `x-amz-` ones.
    pub headers: &'a [(&'a str, String)],
    pub body_sha256: &'a str,
    pub region: &'a str,
    pub at: DateTime<Utc>,
}

/// `uri-encode` from the SigV4 rules: unreserved characters stay.
fn uri_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn canonical_query(q: &[(&str, String)]) -> String {
    let mut pairs: Vec<(String, String)> = q
        .iter()
        .map(|(k, v)| (uri_encode(k), uri_encode(v)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let Ok(mut m) = Hmac::<Sha256>::new_from_slice(key) else {
        return Vec::new();
    };
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// The `authorization` header, the `x-amz-date` and the payload hash.
pub(crate) fn sign(r: &SignRequest<'_>, c: &Credentials) -> (String, String, String) {
    let date = r.at.format("%Y%m%dT%H%M%SZ").to_string();
    let day = &date[..8];
    let mut headers: Vec<(String, String)> = vec![
        ("host".into(), r.host.to_owned()),
        ("x-amz-content-sha256".into(), r.body_sha256.to_owned()),
        ("x-amz-date".into(), date.clone()),
    ];
    headers.extend(
        r.headers
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned())),
    );
    headers.sort();
    let signed: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
    let signed = signed.join(";");
    let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let canonical = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed}\n{}",
        r.method,
        r.path,
        canonical_query(r.query),
        r.body_sha256
    );
    let scope = format!("{day}/{}/s3/aws4_request", r.region);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let k = hmac(format!("AWS4{}", c.secret_key).as_bytes(), day);
    let k = hmac(&k, r.region);
    let k = hmac(&k, "s3");
    let k = hmac(&k, "aws4_request");
    let sig = hex(&hmac(&k, &to_sign));
    (
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={sig}",
            c.access_key
        ),
        date,
        r.body_sha256.to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// The GET example from the AWS S3 SigV4 documentation.
    #[test]
    fn signature_matches_the_aws_example() {
        let creds = Credentials {
            access_key: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
        };
        let at = Utc
            .with_ymd_and_hms(2013, 5, 24, 0, 0, 0)
            .single()
            .expect("date");
        let req = SignRequest {
            method: "GET",
            host: "examplebucket.s3.amazonaws.com",
            path: "/test.txt",
            query: &[],
            headers: &[("Range", "bytes=0-9".to_owned())],
            body_sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            region: "us-east-1",
            at,
        };
        let (auth, date, _) = sign(&req, &creds);
        assert_eq!(date, "20130524T000000Z");
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn query_and_xml_are_read_the_s3_way() {
        assert_eq!(
            canonical_query(&[("prefix", "p/a b/".into()), ("list-type", "2".into())]),
            "list-type=2&prefix=p%2Fa%20b%2F"
        );
        let xml = "<R><Key>p/a</Key><Key>p/b&amp;c</Key><IsTruncated>false</IsTruncated></R>";
        assert_eq!(xml_values(xml, "Key"), ["p/a", "p/b&c"]);
        assert!(
            S3Store::new(
                S3Config {
                    endpoint: "http://example.com".into(),
                    region: "auto".into(),
                    bucket: "b".into(),
                    path_style: true
                },
                Credentials {
                    access_key: "a".into(),
                    secret_key: "s".into()
                }
            )
            .is_err()
        );
    }
}
