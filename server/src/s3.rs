//! S3-compatible object storage client (Backblaze B2 & Wasabi) with AWS SigV4 signing,
//! SSRF protection, multipart uploads, range reads, and retries.

use chrono::Utc;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, HOST, RANGE};
use reqwest::{Client, Method, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Files larger than this use S3 Multipart Upload (minimum part size in S3/B2/Wasabi is 5 MiB).
pub const MULTIPART_THRESHOLD: u64 = 8 * 1024 * 1024;
pub const MULTIPART_PART_SIZE: usize = 8 * 1024 * 1024;
const MAX_RETRIES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Provider {
    Backblaze,
    Wasabi,
}

impl Provider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Backblaze => "backblaze",
            Self::Wasabi => "wasabi",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "backblaze" | "b2" | "backblaze_b2" => Some(Self::Backblaze),
            "wasabi" => Some(Self::Wasabi),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct S3Config {
    pub provider: Provider,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub prefix: String,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("provider", &self.provider)
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("access_key_id", &mask_hint(&self.access_key_id))
            .field("secret_access_key", &"[REDACTED]")
            .field("prefix", &self.prefix)
            .finish()
    }
}

pub fn mask_hint(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        return "••••".into();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("••••{tail}")
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ObjectMeta {
    pub size: u64,
    pub etag: Option<String>,
    pub content_type: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PutResult {
    pub size: u64,
    pub sha256: String,
    pub etag: Option<String>,
    pub multipart: bool,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub latency_ms: u64,
    pub put_ok: bool,
    pub get_ok: bool,
    pub delete_ok: bool,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
}

/// Whether local/private HTTP endpoints are permitted (only for tests).
pub fn allow_local_endpoints() -> bool {
    cfg!(test)
        || std::env::var("ZEV_STORAGE_ALLOW_LOCAL_ENDPOINT")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Normalizes and derives endpoint + region for Backblaze B2 and Wasabi.
pub fn resolve_endpoint_and_region(
    provider: &Provider,
    raw_endpoint: &str,
    raw_region: &str,
) -> Result<(String, String), String> {
    let mut endpoint = raw_endpoint.trim().trim_end_matches('/').to_string();
    let mut region = raw_region.trim().to_ascii_lowercase();

    if endpoint.is_empty() {
        if region.is_empty() {
            return Err(match provider {
                Provider::Backblaze => "Enter a Backblaze B2 region (e.g. us-west-004) or S3 endpoint".into(),
                Provider::Wasabi => "Enter a Wasabi region (e.g. us-east-1) or S3 endpoint".into(),
            });
        }
        if !valid_region(&region) {
            return Err("Region may only contain letters, numbers, and hyphens".into());
        }
        endpoint = match provider {
            Provider::Backblaze => format!("https://s3.{region}.backblazeb2.com"),
            Provider::Wasabi => format!("https://s3.{region}.wasabisys.com"),
        };
    } else {
        if !endpoint.contains("://") {
            endpoint = format!("https://{endpoint}");
        }
        let parsed = Url::parse(&endpoint).map_err(|_| "Enter a valid S3 endpoint URL")?;
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        if region.is_empty() {
            // Try to infer region from standard Backblaze / Wasabi hostnames:
            // s3.<region>.backblazeb2.com or s3.<region>.wasabisys.com
            if let Some(inferred) = infer_region_from_host(&host) {
                region = inferred;
            } else if host == "s3.wasabisys.com" {
                region = "us-east-1".into();
            } else {
                region = "us-east-1".into();
            }
        }
    }

    if !valid_region(&region) {
        return Err("Region may only contain letters, numbers, and hyphens".into());
    }

    Ok((endpoint, region))
}

fn infer_region_from_host(host: &str) -> Option<String> {
    let rest = host.strip_prefix("s3.")?;
    if let Some(r) = rest.strip_suffix(".backblazeb2.com") {
        if valid_region(r) {
            return Some(r.to_string());
        }
    }
    if let Some(r) = rest.strip_suffix(".wasabisys.com") {
        if valid_region(r) {
            return Some(r.to_string());
        }
    }
    None
}

pub fn valid_region(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 64
        && r.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn valid_bucket(bucket: &str) -> bool {
    let b = bucket.trim();
    b.len() >= 3
        && b.len() <= 63
        && b.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.'))
        && b.as_bytes()[0].is_ascii_alphanumeric()
        && b.as_bytes()[b.len() - 1].is_ascii_alphanumeric()
        && !b.contains("..")
}

pub fn sanitize_prefix(prefix: &str) -> Result<String, String> {
    let trimmed = prefix.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 180 {
        return Err("Prefix must be 180 characters or fewer".into());
    }
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("Prefix cannot contain empty segments or '..'".into());
        }
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err("Prefix may only contain letters, numbers, '/', '-', '_' and '.'".into());
        }
    }
    Ok(trimmed.to_string())
}

/// Validates an S3 endpoint URL against SSRF to internal/loopback/metadata addresses.
pub async fn validate_endpoint_ssrf(endpoint: &str) -> Result<Url, String> {
    let allow_local = allow_local_endpoints();
    let url = Url::parse(endpoint).map_err(|_| "Enter a valid S3 endpoint URL")?;

    match url.scheme() {
        "https" => {}
        "http" if allow_local => {}
        _ => return Err("Storage endpoint must use HTTPS".into()),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Storage endpoint must not contain embedded credentials".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("Storage endpoint must not include a query string or fragment".into());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "Storage endpoint must include a hostname".to_string())?
        .to_ascii_lowercase();

    if !allow_local {
        if host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal")
            || host.ends_with(".localdomain")
        {
            return Err("Storage endpoint cannot target local or internal hostnames".into());
        }

        // Check if host is already an IP literal.
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = bare.parse::<IpAddr>() {
            if is_blocked_ip(ip) {
                return Err("Storage endpoint cannot target private or loopback IP addresses".into());
            }
            return Ok(url);
        }

        // Resolve DNS and ensure no resolved IP is private/internal/metadata.
        let port = url.port_or_known_default().unwrap_or(443);
        let addrs = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|_| format!("Could not resolve storage endpoint host '{host}'"))?;
        let mut saw_any = false;
        for addr in addrs {
            saw_any = true;
            if is_blocked_ip(addr.ip()) {
                return Err("Storage endpoint resolves to a private or internal IP address".into());
            }
        }
        if !saw_any {
            return Err(format!("Could not resolve storage endpoint host '{host}'"));
        }
    }

    Ok(url)
}

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_v4(mapped);
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ipv6_ula(v6)
                || is_ipv6_link_local(v6)
        }
    }
}

fn is_blocked_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_unspecified()
        || v4.is_documentation()
        // Carrier-grade NAT 100.64.0.0/10
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        // Benchmarking 198.18.0.0/15
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        // Reserved 240.0.0.0/4
        || o[0] >= 240
}

fn is_ipv6_ula(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

fn is_ipv6_link_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

/// Pure-Rust RFC 2104 HMAC-SHA256 using sha2::Sha256.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = Sha256::digest(key);
        k[..32].copy_from_slice(&hashed);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_lower(&digest)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// AWS SigV4 URI encoding (RFC 3986 unreserved characters only).
fn uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved || (!encode_slash && b == b'/') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

pub struct S3Client {
    cfg: S3Config,
    base_url: Url,
    http: Client,
}

impl S3Client {
    pub async fn new(cfg: S3Config) -> Result<Self, String> {
        if !valid_bucket(&cfg.bucket) {
            return Err("Invalid bucket name (3–63 lowercase letters, numbers, hyphens, or dots)".into());
        }
        if cfg.access_key_id.trim().is_empty() || cfg.secret_access_key.trim().is_empty() {
            return Err("Access key ID and secret access key are required".into());
        }
        let base_url = validate_endpoint_ssrf(&cfg.endpoint).await?;
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "Cannot initialize HTTP client for object storage")?;
        Ok(Self { cfg, base_url, http })
    }

    pub fn config(&self) -> &S3Config {
        &self.cfg
    }

    /// Combines optional prefix with a canonical local key into the S3 object key.
    pub fn full_key(&self, key: &str) -> String {
        let clean = key.trim_start_matches('/');
        if self.cfg.prefix.is_empty() {
            clean.to_string()
        } else {
            format!("{}/{}", self.cfg.prefix, clean)
        }
    }

    fn host_header(&self) -> String {
        let host = self.base_url.host_str().unwrap_or("");
        match self.base_url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        }
    }

    /// Path-style canonical URI: /<bucket>/<encoded-key>
    fn canonical_uri(&self, key: &str) -> String {
        let base_path = self.base_url.path().trim_end_matches('/');
        let encoded_bucket = uri_encode(&self.cfg.bucket, true);
        let encoded_key = uri_encode(key.trim_start_matches('/'), false);
        if encoded_key.is_empty() {
            format!("{base_path}/{encoded_bucket}")
        } else {
            format!("{base_path}/{encoded_bucket}/{encoded_key}")
        }
    }

    fn build_signed_headers(
        &self,
        method: &Method,
        canonical_uri: &str,
        query: &[(&str, &str)],
        payload_hash: &str,
        extra_headers: &[(&str, &str)],
        now: chrono::DateTime<Utc>,
    ) -> HeaderMap {
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let host = self.host_header();

        // Canonical query string (sorted by encoded key, then encoded value).
        let mut q: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
            .collect();
        q.sort();
        let canonical_query = q
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");

        // Collect all headers to sign (lowercase keys).
        let mut headers: Vec<(String, String)> = vec![
            ("host".into(), host.clone()),
            ("x-amz-content-sha256".into(), payload_hash.to_string()),
            ("x-amz-date".into(), amz_date.clone()),
        ];
        for (k, v) in extra_headers {
            let lk = k.to_ascii_lowercase();
            if matches!(lk.as_str(), "content-type" | "range" | "content-md5") {
                headers.push((lk, v.trim().to_string()));
            }
        }
        headers.sort_by(|a, b| a.0.cmp(&b.0));

        let canonical_headers: String = headers
            .iter()
            .map(|(k, v)| format!("{k}:{v}
"))
            .collect();
        let signed_headers: String = headers
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>()
            .join(";");

        let canonical_request = format!(
            "{}
{}
{}
{}
{}
{}",
            method.as_str(),
            canonical_uri,
            canonical_query,
            canonical_headers,
            signed_headers,
            payload_hash
        );

        let scope = format!("{}/{}/s3/aws4_request", date_stamp, self.cfg.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256
{}
{}
{}",
            amz_date,
            scope,
            sha256_hex(canonical_request.as_bytes())
        );

        let k_date = hmac_sha256(
            format!("AWS4{}", self.cfg.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.cfg.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"s3");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.cfg.access_key_id, scope, signed_headers, signature
        );

        let mut map = HeaderMap::new();
        map.insert(HOST, HeaderValue::from_str(&host).unwrap());
        map.insert(
            HeaderName::from_static("x-amz-date"),
            HeaderValue::from_str(&amz_date).unwrap(),
        );
        map.insert(
            HeaderName::from_static("x-amz-content-sha256"),
            HeaderValue::from_str(payload_hash).unwrap(),
        );
        map.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_str(&authorization).unwrap(),
        );
        for (k, v) in extra_headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                map.insert(name, val);
            }
        }
        map
    }

    fn request_url(&self, canonical_uri: &str, query: &[(&str, &str)]) -> String {
        let origin = format!(
            "{}://{}",
            self.base_url.scheme(),
            self.host_header()
        );
        if query.is_empty() {
            format!("{origin}{canonical_uri}")
        } else {
            let mut q: Vec<(String, String)> = query
                .iter()
                .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
                .collect();
            q.sort();
            let qs = q
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            format!("{origin}{canonical_uri}?{qs}")
        }
    }

    async fn send_with_retry(
        &self,
        method: Method,
        key: &str,
        query: &[(&str, &str)],
        body: Option<Vec<u8>>,
        extra_headers: &[(&str, &str)],
    ) -> Result<Response, String> {
        let canonical_uri = self.canonical_uri(key);
        let url = self.request_url(&canonical_uri, query);
        let payload_hash = match &body {
            Some(b) => sha256_hex(b),
            None => sha256_hex(b""),
        };

        let mut last_err = String::new();
        for attempt in 0..MAX_RETRIES {
            let headers = self.build_signed_headers(
                &method,
                &canonical_uri,
                query,
                &payload_hash,
                extra_headers,
                Utc::now(),
            );
            let mut req = self.http.request(method.clone(), &url).headers(headers);
            if let Some(ref b) = body {
                req = req.header(CONTENT_LENGTH, b.len()).body(b.clone());
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
                        && attempt + 1 < MAX_RETRIES
                    {
                        last_err = format!("S3 returned HTTP {}", status.as_u16());
                        tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
                        continue;
                    }
                    return Ok(resp);
                }
                Err(e) => {
                    last_err = format!("Storage request failed: {e}");
                    if attempt + 1 < MAX_RETRIES {
                        tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
                        continue;
                    }
                }
            }
        }
        Err(last_err)
    }

    pub async fn put_bytes(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<PutResult, String> {
        let size = bytes.len() as u64;
        let sha256 = sha256_hex(&bytes);
        let resp = self
            .send_with_retry(
                Method::PUT,
                key,
                &[],
                Some(bytes),
                &[("content-type", content_type)],
            )
            .await?;
        let status = resp.status();
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim_matches('"').to_string());
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(s3_error("Upload", status, &text));
        }
        Ok(PutResult {
            size,
            sha256,
            etag,
            multipart: false,
        })
    }

    /// Uploads a local file to S3, using single PUT for <= 8 MiB and S3 Multipart Upload for larger files.
    pub async fn put_file(
        &self,
        key: &str,
        path: &Path,
        content_type: &str,
    ) -> Result<PutResult, String> {
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|_| "Cannot read local file for upload")?;
        let total_size = meta.len();
        if total_size <= MULTIPART_THRESHOLD {
            let bytes = tokio::fs::read(path)
                .await
                .map_err(|_| "Cannot read local file for upload")?;
            return self.put_bytes(key, bytes, content_type).await;
        }
        self.put_file_multipart(key, path, total_size, content_type)
            .await
    }

    async fn put_file_multipart(
        &self,
        key: &str,
        path: &Path,
        total_size: u64,
        content_type: &str,
    ) -> Result<PutResult, String> {
        // 1. Initiate multipart upload
        let init_resp = self
            .send_with_retry(
                Method::POST,
                key,
                &[("uploads", "")],
                None,
                &[("content-type", content_type)],
            )
            .await?;
        let init_status = init_resp.status();
        let init_body = init_resp.text().await.unwrap_or_default();
        if !init_status.is_success() {
            return Err(s3_error("Start multipart upload", init_status, &init_body));
        }
        let upload_id = extract_xml_tag(&init_body, "UploadId")
            .ok_or_else(|| "Storage server did not return a multipart UploadId".to_string())?;

        // 2. Upload parts sequentially in 8 MiB chunks while computing full file SHA-256
        let upload_result: Result<(String, Vec<(u32, String)>), String> = async {
            let mut file = tokio::fs::File::open(path)
                .await
                .map_err(|_| "Cannot open local file for multipart upload".to_string())?;
            let mut hasher = Sha256::new();
            let mut parts: Vec<(u32, String)> = Vec::new();
            let mut part_num: u32 = 1;
            let mut buf = vec![0u8; MULTIPART_PART_SIZE];

            loop {
                let mut filled = 0usize;
                while filled < MULTIPART_PART_SIZE {
                    let n = file
                        .read(&mut buf[filled..])
                        .await
                        .map_err(|_| "Failed reading local file during upload".to_string())?;
                    if n == 0 {
                        break;
                    }
                    filled += n;
                }
                if filled == 0 {
                    break;
                }
                let chunk = buf[..filled].to_vec();
                hasher.update(&chunk);
                let pn = part_num.to_string();
                let resp = self
                    .send_with_retry(
                        Method::PUT,
                        key,
                        &[("partNumber", pn.as_str()), ("uploadId", upload_id.as_str())],
                        Some(chunk),
                        &[],
                    )
                    .await?;
                let st = resp.status();
                let etag = resp
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim_matches('"').to_string());
                if !st.is_success() {
                    let text = resp.text().await.unwrap_or_default();
                    return Err(s3_error("Upload part", st, &text));
                }
                let etag = etag.ok_or_else(|| "Storage server did not return part ETag".to_string())?;
                parts.push((part_num, etag));
                part_num += 1;
            }
            let sha256 = hex_lower(&hasher.finalize());
            Ok((sha256, parts))
        }
        .await;

        let (sha256, parts) = match upload_result {
            Ok(v) => v,
            Err(e) => {
                let _ = self
                    .send_with_retry(
                        Method::DELETE,
                        key,
                        &[("uploadId", upload_id.as_str())],
                        None,
                        &[],
                    )
                    .await;
                return Err(e);
            }
        };

        // 3. Complete multipart upload
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (pn, etag) in &parts {
            xml.push_str(&format!(
                "<Part><PartNumber>{pn}</PartNumber><ETag>\"{etag}\"</ETag></Part>"
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");

        let comp_resp = self
            .send_with_retry(
                Method::POST,
                key,
                &[("uploadId", upload_id.as_str())],
                Some(xml.into_bytes()),
                &[("content-type", "application/xml")],
            )
            .await?;
        let comp_status = comp_resp.status();
        let comp_body = comp_resp.text().await.unwrap_or_default();
        if !comp_status.is_success() {
            let _ = self
                .send_with_retry(
                    Method::DELETE,
                    key,
                    &[("uploadId", upload_id.as_str())],
                    None,
                    &[],
                )
                .await;
            return Err(s3_error("Complete multipart upload", comp_status, &comp_body));
        }
        let etag = extract_xml_tag(&comp_body, "ETag").map(|s| s.trim_matches('"').to_string());
        Ok(PutResult {
            size: total_size,
            sha256,
            etag,
            multipart: true,
        })
    }

    pub async fn head_object(&self, key: &str) -> Result<Option<ObjectMeta>, String> {
        let resp = self
            .send_with_retry(Method::HEAD, key, &[], None, &[])
            .await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(s3_error("Check object", status, &text));
        }
        let size = resp
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim_matches('"').to_string());
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        Ok(Some(ObjectMeta {
            size,
            etag,
            content_type,
        }))
    }

    pub async fn get_object(
        &self,
        key: &str,
        range: Option<(u64, u64)>,
    ) -> Result<Response, String> {
        let range_val = range.map(|(s, e)| format!("bytes={s}-{e}"));
        let extra: Vec<(&str, &str)> = match &range_val {
            Some(r) => vec![(RANGE.as_str(), r.as_str())],
            None => Vec::new(),
        };
        let resp = self
            .send_with_retry(Method::GET, key, &[], None, &extra)
            .await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err("Object not found in remote storage".into());
        }
        if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
            let text = resp.text().await.unwrap_or_default();
            return Err(s3_error("Download", status, &text));
        }
        Ok(resp)
    }

    /// Streams an object from S3 to a local file atomically, verifying size and SHA-256 before rename.
    pub async fn download_to_file(
        &self,
        key: &str,
        dest: &Path,
        expected_size: Option<u64>,
        expected_sha256: Option<&str>,
    ) -> Result<(u64, String), String> {
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|_| "Cannot create local folder for restore")?;
        }
        let temp = dest.with_extension(format!("zevrestore-{}.tmp", crate::short_id()));
        let mut resp = self.get_object(key, None).await?;
        let res: Result<(u64, String), String> = async {
            let mut file = tokio::fs::File::create(&temp)
                .await
                .map_err(|_| "Cannot create temp file for restore".to_string())?;
            let mut hasher = Sha256::new();
            let mut written = 0u64;
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| format!("Download interrupted: {e}"))?
            {
                file.write_all(&chunk)
                    .await
                    .map_err(|_| "Failed writing restored file (is disk full?)".to_string())?;
                hasher.update(&chunk);
                written += chunk.len() as u64;
            }
            file.sync_all()
                .await
                .map_err(|_| "Failed flushing restored file".to_string())?;
            let digest = hex_lower(&hasher.finalize());
            if let Some(exp) = expected_size
                && written != exp
            {
                return Err(format!(
                    "Restored file size mismatch (expected {exp}, got {written})"
                ));
            }
            if let Some(exp_sha) = expected_sha256
                && !exp_sha.is_empty()
                && !digest.eq_ignore_ascii_case(exp_sha)
            {
                return Err("Restored file checksum mismatch".into());
            }
            tokio::fs::rename(&temp, dest)
                .await
                .map_err(|_| "Cannot move restored file into place".to_string())?;
            Ok((written, digest))
        }
        .await;
        if res.is_err() {
            let _ = tokio::fs::remove_file(&temp).await;
        }
        res
    }

    pub async fn delete_object(&self, key: &str) -> Result<(), String> {
        let resp = self
            .send_with_retry(Method::DELETE, key, &[], None, &[])
            .await?;
        let status = resp.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        Err(s3_error("Delete", status, &text))
    }

    /// Write / read / delete connection probe.
    pub async fn probe(&self) -> Result<ProbeResult, String> {
        let start = std::time::Instant::now();
        let probe_key = self.full_key(&format!(".zev-probe-{}.txt", crate::short_id()));
        let payload = format!("zev-storage-probe-{}", crate::short_id()).into_bytes();

        // 1. PUT
        self.put_bytes(&probe_key, payload.clone(), "text/plain")
            .await
            .map_err(|e| format!("Write probe failed: {e}"))?;

        // 2. GET & verify bytes
        let got = async {
            let resp = self.get_object(&probe_key, None).await?;
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("Read probe failed: {e}"))?;
            if bytes.as_ref() != payload.as_slice() {
                return Err("Read probe content mismatch".into());
            }
            Ok::<(), String>(())
        }
        .await;

        // 3. DELETE (always attempt cleanup even if read failed)
        let del = self.delete_object(&probe_key).await;

        got.map_err(|e| format!("Read probe failed: {e}"))?;
        del.map_err(|e| format!("Delete probe failed: {e}"))?;

        Ok(ProbeResult {
            latency_ms: start.elapsed().as_millis() as u64,
            put_ok: true,
            get_ok: true,
            delete_ok: true,
            endpoint: self.cfg.endpoint.clone(),
            region: self.cfg.region.clone(),
            bucket: self.cfg.bucket.clone(),
        })
    }
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

fn s3_error(op: &str, status: StatusCode, body: &str) -> String {
    let code = extract_xml_tag(body, "Code");
    let msg = extract_xml_tag(body, "Message");
    match (code, msg) {
        (Some(c), Some(m)) => format!("{op} failed (HTTP {} {c}): {m}", status.as_u16()),
        (Some(c), None) => format!("{op} failed (HTTP {} {c})", status.as_u16()),
        _ => format!("{op} failed (HTTP {})", status.as_u16()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_hmac_sha256_vectors() {
        // Test Case 2 from RFC 4231: key = "Jefe", data = "what do ya want for nothing?"
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex_lower(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn endpoint_and_region_derivation_for_backblaze_and_wasabi() {
        let (ep, r) = resolve_endpoint_and_region(&Provider::Backblaze, "", "us-west-004").unwrap();
        assert_eq!(ep, "https://s3.us-west-004.backblazeb2.com");
        assert_eq!(r, "us-west-004");

        let (ep, r) = resolve_endpoint_and_region(
            &Provider::Backblaze,
            "s3.eu-central-003.backblazeb2.com",
            "",
        )
        .unwrap();
        assert_eq!(ep, "https://s3.eu-central-003.backblazeb2.com");
        assert_eq!(r, "eu-central-003");

        let (ep, r) = resolve_endpoint_and_region(&Provider::Wasabi, "", "us-east-1").unwrap();
        assert_eq!(ep, "https://s3.us-east-1.wasabisys.com");
        assert_eq!(r, "us-east-1");

        let (ep, r) =
            resolve_endpoint_and_region(&Provider::Wasabi, "https://s3.ap-northeast-1.wasabisys.com/", "")
                .unwrap();
        assert_eq!(ep, "https://s3.ap-northeast-1.wasabisys.com");
        assert_eq!(r, "ap-northeast-1");
    }

    #[test]
    fn ssrf_ip_blocks_private_loopback_and_metadata() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.10",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:169.254.169.254",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(is_blocked_ip(ip), "{blocked} should be blocked");
        }
        for allowed in ["1.1.1.1", "8.8.8.8", "104.18.0.1", "2606:4700:4700::1111"] {
            let ip: IpAddr = allowed.parse().unwrap();
            assert!(!is_blocked_ip(ip), "{allowed} should be allowed");
        }
    }

    #[test]
    fn bucket_and_prefix_validation() {
        assert!(valid_bucket("my-zev-bucket-1"));
        assert!(!valid_bucket("ab"));
        assert!(!valid_bucket("UPPER"));
        assert!(!valid_bucket("bad..bucket"));
        assert_eq!(sanitize_prefix(" /zevbot/prod/ ").unwrap(), "zevbot/prod");
        assert_eq!(sanitize_prefix("").unwrap(), "");
        assert!(sanitize_prefix("a/../b").is_err());
        assert!(sanitize_prefix("bad space").is_err());
    }

    #[test]
    fn xml_tag_extraction_parses_multipart_and_errors() {
        let xml = r#"<InitiateMultipartUploadResult><UploadId>abc-123</UploadId></InitiateMultipartUploadResult>"#;
        assert_eq!(extract_xml_tag(xml, "UploadId").as_deref(), Some("abc-123"));
        let err = r#"<Error><Code>AccessDenied</Code><Message>Invalid key</Message></Error>"#;
        assert_eq!(
            s3_error("Upload", StatusCode::FORBIDDEN, err),
            "Upload failed (HTTP 403 AccessDenied): Invalid key"
        );
    }
}
