//! The few S3 calls publishing needs, against one bucket: Cloudflare R2, or any other
//! S3-compatible storage by its endpoint.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Where galleries go. The secret stays in the config file (readable by the user only) and
/// is never sent to a client.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Storage {
    /// `https://<account>.r2.cloudflarestorage.com`
    pub endpoint: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub bucket: String,
    /// The gallery site's address, without a slash at the end.
    pub base_url: String,
}

impl Storage {
    pub fn complete(&self) -> bool {
        [&self.endpoint, &self.access_key_id, &self.secret_access_key, &self.bucket].iter().all(|s| !s.is_empty())
    }
    pub fn url(&self, slug: &str) -> Option<String> {
        (!self.base_url.is_empty()).then(|| format!("{}/g/{slug}/", self.base_url.trim_end_matches('/')))
    }
}

pub struct Bucket {
    s: Storage,
    agent: ureq::Agent,
}

type R<T> = Result<T, String>;

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
fn sign(key: &[u8], msg: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    m.update(msg.as_bytes());
    m.finalize().into_bytes().to_vec()
}
/// Percent-encoded as the signature wants it.
fn quote(s: &str, slash: bool) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (slash && b == b'/') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The Authorization header (AWS signature 4). `headers` in any order, lower-case names.
fn authorization(s: &Storage, method: &str, uri: &str, query: &str, headers: &[(String, String)], payload: &str, stamp: &str) -> String {
    let mut h = headers.to_vec();
    h.sort();
    let names = h.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(";");
    let lines: String = h.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
    let day = &stamp[..8];
    let scope = format!("{day}/auto/s3/aws4_request");
    let request = format!("{method}\n{uri}\n{query}\n{lines}\n{names}\n{payload}");
    let text = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", hex(&Sha256::digest(request.as_bytes())));
    let key = ["auto", "s3", "aws4_request"].iter().fold(sign(format!("AWS4{}", s.secret_access_key).as_bytes(), day), |k, m| sign(&k, m));
    format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={}", s.access_key_id, hex(&sign(&key, &text)))
}

fn unxml(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}
fn tags<'a>(xml: &'a str, tag: &str) -> impl Iterator<Item = String> + 'a {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut rest = xml;
    std::iter::from_fn(move || {
        let a = rest.find(&open)? + open.len();
        let b = a + rest[a..].find(&close)?;
        let v = unxml(&rest[a..b]);
        rest = &rest[b..];
        Some(v)
    })
}

impl Bucket {
    pub fn new(s: &Storage) -> Bucket {
        // Slow uplinks: a 20 MB photo at 1 Mbit/s takes three minutes.
        let agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(15))).timeout_global(Some(Duration::from_secs(900))).build().into();
        Bucket { s: s.clone(), agent }
    }

    fn call(&self, method: &str, key: &str, query: &[(&str, &str)], extra: &[(&str, &str)], body: &[u8]) -> R<(u16, String)> {
        let end = self.s.endpoint.trim_end_matches('/');
        let host = end.split("://").nth(1).ok_or("the storage address must start with https://")?;
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let payload = hex(&Sha256::digest(body));
        let uri = format!("/{}{}{}", quote(&self.s.bucket, false), if key.is_empty() { "" } else { "/" }, quote(key, true));
        let mut q: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", quote(k, false), quote(v, false))).collect();
        q.sort();
        let q = q.join("&");
        let mut h: Vec<(String, String)> = vec![("host".into(), host.into()), ("x-amz-content-sha256".into(), payload.clone()), ("x-amz-date".into(), stamp.clone())];
        h.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let auth = authorization(&self.s, method, &uri, &q, &h, &payload, &stamp);
        let url = format!("{end}{uri}{}{q}", if q.is_empty() { "" } else { "?" });
        let mut r = ureq::http::Request::builder().method(method).uri(url).header("authorization", auth);
        for (k, v) in h.iter().filter(|h| h.0 != "host") {
            r = r.header(k, v);
        }
        let answer = if method == "PUT" {
            self.agent.run(r.body(body).map_err(|e| e.to_string())?)
        } else {
            self.agent.run(r.body(()).map_err(|e| e.to_string())?)
        };
        let mut a = answer.map_err(|e| format!("storage: {e}"))?;
        let text = a.body_mut().read_to_string().map_err(|e| format!("storage: {e}"))?;
        Ok((a.status().as_u16(), text))
    }

    fn good(what: &str, r: (u16, String), fine: &[u16]) -> R<String> {
        if fine.contains(&r.0) {
            return Ok(r.1);
        }
        let why = tags(&r.1, "Message").next().or_else(|| tags(&r.1, "Code").next()).unwrap_or_default();
        Err(format!("storage: {what}: {} {why}", r.0).trim_end().to_string())
    }

    pub fn put(&self, key: &str, body: &[u8], mime: &str, cache: &str) -> R<()> {
        let mut tries = 0;
        loop {
            match self.call("PUT", key, &[], &[("content-type", mime), ("cache-control", cache)], body) {
                // Busy or a dropped connection: worth another go.
                Err(_) | Ok((429 | 500..=599, _)) if tries < 2 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_secs(2 * tries));
                }
                r => return Self::good("upload", r?, &[200, 201]).map(|_| ()),
            }
        }
    }

    /// Inside the storage: the bytes don't come through here.
    pub fn copy(&self, from: &str, to: &str) -> R<()> {
        let src = format!("/{}/{}", quote(&self.s.bucket, false), quote(from, true));
        let text = Self::good("copy", self.call("PUT", to, &[], &[("x-amz-copy-source", &src)], b"")?, &[200, 201])?;
        // S3 may report a failed copy with status 200.
        if text.contains("<Error>") { Err(format!("storage: copy: {}", tags(&text, "Message").next().unwrap_or_default())) } else { Ok(()) }
    }

    pub fn delete(&self, key: &str) -> R<()> {
        Self::good("delete", self.call("DELETE", key, &[], &[], b"")?, &[200, 204, 404]).map(|_| ())
    }

    pub fn list(&self, prefix: &str) -> R<Vec<String>> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut q = vec![("list-type", "2"), ("prefix", prefix), ("max-keys", "1000")];
            if let Some(t) = &token {
                q.push(("continuation-token", t));
            }
            let x = Self::good("list", self.call("GET", "", &q, &[], b"")?, &[200])?;
            out.extend(tags(&x, "Key"));
            token = tags(&x, "NextContinuationToken").next().filter(|_| tags(&x, "IsTruncated").next().as_deref() == Some("true"));
            if token.is_none() {
                return Ok(out);
            }
        }
    }

    pub fn check(&self) -> R<()> {
        Self::good("sign-in", self.call("GET", "", &[("list-type", "2"), ("max-keys", "1")], &[], b"")?, &[200]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xml_and_quoting() {
        let x = "<R><IsTruncated>true</IsTruncated><Key>g/a&amp;b/t/1.webp</Key><Key>c</Key></R>";
        assert_eq!(tags(x, "Key").collect::<Vec<_>>(), ["g/a&b/t/1.webp", "c"]);
        assert_eq!(quote("g/a b+c", true), "g/a%20b%2Bc");
    }
}
