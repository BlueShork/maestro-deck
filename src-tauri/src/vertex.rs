// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

//! Vertex AI OAuth2 access-token exchange.
//!
//! Vertex requires a signed JWT (RS256) generated from a service account's
//! private key, exchanged at `https://oauth2.googleapis.com/token` for a
//! short-lived (~1h) access token. We do this in Rust so the private key
//! goes through well-vetted RS256 signing (`jsonwebtoken`) instead of
//! WebCrypto in the renderer.

use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
struct ServiceAccount {
    client_email: String,
    private_key: String,
    token_uri: String,
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    exp: u64,
    iat: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}

/// Signed RS256 JWT-bearer assertion for Google's OAuth2 token endpoint,
/// valid for one hour from `now` (Google's maximum).
fn build_assertion(sa: &ServiceAccount, now: u64) -> Result<String, String> {
    let claims = Claims {
        iss: &sa.client_email,
        scope: "https://www.googleapis.com/auth/cloud-platform",
        aud: &sa.token_uri,
        exp: now + 3600,
        iat: now,
    };

    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("JWT".into());

    let key = EncodingKey::from_rsa_pem(sa.private_key.as_bytes())
        .map_err(|e| format!("invalid private key: {e}"))?;

    encode(&header, &claims, &key).map_err(|e| format!("jwt encode: {e}"))
}

#[tauri::command]
pub async fn vertex_get_access_token(
    service_account_json: String,
) -> Result<(String, u64), String> {
    let sa: ServiceAccount = serde_json::from_str(&service_account_json)
        .map_err(|e| format!("invalid service account JSON: {e}"))?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let assertion = build_assertion(&sa, now)?;

    let resp = reqwest::Client::new()
        .post(&sa.token_uri)
        .form(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
            ("assertion", &assertion),
        ])
        .send()
        .await
        .map_err(|e| format!("token request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("token endpoint {status}: {body}"));
    }

    let token: TokenResponse = resp
        .json()
        .await
        .map_err(|e| format!("token response decode: {e}"))?;

    Ok((token.access_token, token.expires_in))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{decode, DecodingKey, Validation};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Throwaway 2048-bit RSA key pair generated for these tests only — NOT a secret.
    const TEST_ONLY_RSA_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC74VqFMULY95Rq\n1gq57tNHC/G+2osxN8qZKp75no1lOG7Yz8aRDgk4D9K6QbfzZjBUxXqRHGQ7cqwf\nSdLKLpc9LTTiZzAoDnAFXzh8gWeicKMNR/IVACWP12G1sVnNU0mMFEJ8faNaS16P\nr96WHBbHRFweyNzZRzSiVlZP9e0O8z5zeB6PNUe9wxPIVto+akhLSN1zbWsHU2w1\nj0bbfjw/j6toX3KeJT7KC43hXPdiFo63c9c9U8acD8ziOUjFDFuZDKUeQXSrzfTq\n4u/WmaS8Z9UzQ9gZQ0NmaVj61hZZCpgX/tguGQNR+vLgRtHf1sOhF0qx7MPKtIiv\ncnaFw5sxAgMBAAECggEAIGf2XRLqHNJXXzYcE4YGGzMMN4cqiwq8fz7CvPuEF/lr\n5SmxbkOlg233Qvki6XCu1XBae70R7M8SsTLikM0IeRzbClISFFapK8QI0jDf1zzm\nYtwN/WFRGUZlLBmzC59aCDdWYHKrQl/Np6sGEY42v5gi64xpy3Bku7t4l8IraXBv\nmCsT8Gv0659tlHW+JgBuWFsBb4lYvPa1Mc2f7o0xeqEh2a6Y783acDU0YtXljk2b\nAL3nyVAnDrUoDvOPXjmuSeJu/+Rf6LFBXpXeI8eycEr8wx6QncQW0cnCn3C/M43+\ntG7riYPG8zN/r9RM2Z40+yzTFfGoxKwcsukKrwgyIQKBgQDjhg76lbW8++1XT4s6\nlMYMi6KDun2y2FzOw1qQvBP4/oQStCyGF0NMrT3iBXkj2VTLEcH5v7ov8q5kJcHM\nERRgMXsG7DUN4DuG3mtCRnRlO5JG6UTRzn2xcSAur3Tbb/S/hH6qFGMwcxb/Jb0j\nCl/aOQN28lalH+3khhWQhg654wKBgQDTZRtS0dLC7k4wsrIzPD5+8lkhI2d4RFrB\nfQM2HmSlRg8eWOBuGmLkNLoAGrS2RRtqi/KIWy2ZlhSec7vT/SO5YE4zbk2hBMv/\nLF8cxF9yDR8t8mnVRtxLWRmY9w6lKaWlytAULr33T1gzbUReQhmjcRhlWaig+DVO\n2bJ3qWby2wKBgQC9GHnygeKdwrOrUQziDyva2WKkIKa/sVrQ7UOj7uyakM2rzdsD\nRupEG+fGpc3coY/7hjK1I0fW+dc+nLLIq5lHqVgalM4zTh2rJcf3OR8b07rq/IyZ\n4whMJT0eD+0LQ60iTzgGmxMk/UIrpG3hZYnskF30ycyBSFwrBdV+XCx5CQKBgGax\nXkWscqOJmuhjVtg28vE+j/feOByfsCsArPe0ahYz45JNgLFcFiBgUN9OGe3VwozO\n8YI2MP/Efb2/4UYJWjpqw3KOqh2HtAYBKy9RYkCIiVYLxkf6hXgBD8NUeYPYqITS\n8qRrVJN4sxNAiI71s3jHrx9FH/sauOLWNLGW1NEzAoGAG4BSAQuMJeyP4Cr86v/R\nKEWnp5aEQmyl1oPivYxQiRwTzD1fegnEzatW78PNL57IkDjgvsIrLVa7inf2IWZ8\nH92x2sU/S7bhF0p4uTIHz8hvbWnBQoaDOSfdQBUqSnb1M5xMztU38nYHLw4Z1wik\nM0dNGF8F2uTEpvemUaGts+0=\n-----END PRIVATE KEY-----\n"; // gitleaks:allow
    const TEST_ONLY_RSA_PUB: &str = "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu+FahTFC2PeUatYKue7T\nRwvxvtqLMTfKmSqe+Z6NZThu2M/GkQ4JOA/SukG382YwVMV6kRxkO3KsH0nSyi6X\nPS004mcwKA5wBV84fIFnonCjDUfyFQAlj9dhtbFZzVNJjBRCfH2jWktej6/elhwW\nx0RcHsjc2Uc0olZWT/XtDvM+c3gejzVHvcMTyFbaPmpIS0jdc21rB1NsNY9G2348\nP4+raF9yniU+yguN4Vz3YhaOt3PXPVPGnA/M4jlIxQxbmQylHkF0q8306uLv1pmk\nvGfVM0PYGUNDZmlY+tYWWQqYF/7YLhkDUfry4EbR39bDoRdKsezDyrSIr3J2hcOb\nMQIDAQAB\n-----END PUBLIC KEY-----\n";
    const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

    #[derive(Deserialize)]
    struct DecodedClaims {
        iss: String,
        scope: String,
        aud: String,
        exp: u64,
        iat: u64,
    }

    fn service_account(token_uri: &str) -> String {
        serde_json::json!({
            "client_email": "test@example.iam.gserviceaccount.com",
            "private_key": TEST_ONLY_RSA_KEY,
            "token_uri": token_uri,
        })
        .to_string()
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn percent_decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'%' => {
                    out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                    i += 3;
                }
                b'+' => {
                    out.push(b' ');
                    i += 1;
                }
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        String::from_utf8(out).unwrap()
    }

    /// One-shot HTTP/1.1 token endpoint: answers `status` + `body` and
    /// hands back the raw request (headers + form body).
    async fn mock_token_endpoint(
        status: &'static str,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}/token", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len || n == 0 {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let resp = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&buf).to_string()
        });
        (uri, handle)
    }

    fn form_field(request: &str, name: &str) -> Option<String> {
        let body = request.split("\r\n\r\n").nth(1)?;
        body.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| percent_decode(v))
        })
    }

    #[test]
    fn assertion_is_a_verifiable_rs256_jwt_with_google_claims() {
        let sa: ServiceAccount =
            serde_json::from_str(&service_account("https://oauth2.googleapis.com/token")).unwrap();
        let t = now();
        let jwt = build_assertion(&sa, t).unwrap();

        let header = jsonwebtoken::decode_header(&jwt).unwrap();
        assert_eq!(header.alg, Algorithm::RS256);
        assert_eq!(header.typ.as_deref(), Some("JWT"));

        let mut v = Validation::new(Algorithm::RS256);
        v.set_audience(&["https://oauth2.googleapis.com/token"]);
        v.set_issuer(&["test@example.iam.gserviceaccount.com"]);
        v.set_required_spec_claims(&["exp", "iss", "aud"]);
        let key = DecodingKey::from_rsa_pem(TEST_ONLY_RSA_PUB.as_bytes()).unwrap();
        let claims = decode::<DecodedClaims>(&jwt, &key, &v).unwrap().claims;
        assert_eq!(claims.iss, "test@example.iam.gserviceaccount.com");
        assert_eq!(claims.aud, "https://oauth2.googleapis.com/token");
        assert_eq!(claims.scope, SCOPE);
        assert_eq!(claims.iat, t);
        // Google rejects assertions valid for more than one hour.
        assert_eq!(claims.exp - claims.iat, 3600);
    }

    #[test]
    fn tampered_assertion_fails_verification() {
        let sa: ServiceAccount =
            serde_json::from_str(&service_account("https://oauth2.googleapis.com/token")).unwrap();
        let jwt = build_assertion(&sa, now()).unwrap();
        let mut parts: Vec<&str> = jwt.split('.').collect();
        let forged = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &serde_json::json!({"iss": "evil"}),
            &EncodingKey::from_secret(b"x"),
        )
        .unwrap();
        parts[1] = forged.split('.').nth(1).unwrap();
        let tampered = parts.join(".");
        let mut v = Validation::new(Algorithm::RS256);
        v.validate_aud = false;
        let key = DecodingKey::from_rsa_pem(TEST_ONLY_RSA_PUB.as_bytes()).unwrap();
        assert!(decode::<serde_json::Value>(&tampered, &key, &v).is_err());
    }

    #[tokio::test]
    async fn exchanges_the_signed_assertion_for_an_access_token() {
        let (uri, server) = mock_token_endpoint(
            "200 OK",
            r#"{"access_token":"ya29.test-token","expires_in":3599,"token_type":"Bearer"}"#,
        )
        .await;
        let (token, expires_in) = vertex_get_access_token(service_account(&uri))
            .await
            .unwrap();
        assert_eq!(token, "ya29.test-token");
        assert_eq!(expires_in, 3599);

        let request = server.await.unwrap();
        assert!(request.starts_with("POST /token "), "{request}");
        assert!(request
            .to_ascii_lowercase()
            .contains("content-type: application/x-www-form-urlencoded"));
        assert_eq!(
            form_field(&request, "grant_type").as_deref(),
            Some("urn:ietf:params:oauth:grant-type:jwt-bearer")
        );
        let assertion = form_field(&request, "assertion").expect("assertion field");
        let mut v = Validation::new(Algorithm::RS256);
        v.set_audience(&[uri.as_str()]);
        let key = DecodingKey::from_rsa_pem(TEST_ONLY_RSA_PUB.as_bytes()).unwrap();
        let claims = decode::<DecodedClaims>(&assertion, &key, &v)
            .unwrap()
            .claims;
        assert_eq!(claims.scope, SCOPE);
    }

    #[tokio::test]
    async fn token_endpoint_error_is_reported_with_status_and_body() {
        let (uri, server) = mock_token_endpoint(
            "400 Bad Request",
            r#"{"error":"invalid_grant","error_description":"Invalid JWT Signature."}"#,
        )
        .await;
        let err = vertex_get_access_token(service_account(&uri))
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(err.contains("400"), "{err}");
        assert!(err.contains("invalid_grant"), "{err}");
    }

    #[tokio::test]
    async fn malformed_token_response_is_an_error_not_a_panic() {
        let (uri, server) = mock_token_endpoint("200 OK", r#"{"token":"x"}"#).await;
        let err = vertex_get_access_token(service_account(&uri))
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(err.contains("token response decode"), "{err}");
    }

    #[tokio::test]
    async fn rejects_invalid_json() {
        let err = vertex_get_access_token("not-json".into())
            .await
            .unwrap_err();
        assert!(err.contains("invalid service account JSON"), "got: {err}");
    }

    /// Regression test for the jsonwebtoken 9→10 bump: v10 ships NO crypto
    /// backend by default, so RS256 signing compiles but PANICS at runtime
    /// (which, with `panic = "abort"` in release, aborted the whole app the
    /// moment Billy asked for a Vertex token). This signs with a real
    /// (throwaway, test-only) RSA key so the actual signer path runs; it must
    /// get past signing and fail later at the network/token-endpoint stage —
    /// never panic.
    #[tokio::test]
    async fn signs_jwt_with_valid_rsa_key_without_panicking() {
        let sa = serde_json::json!({
            "client_email": "test@example.iam.gserviceaccount.com",
            "private_key": TEST_ONLY_RSA_KEY,
            // Closed local port — connection refused instantly, no timeout wait.
            "token_uri": "https://127.0.0.1:1/token"
        })
        .to_string();

        let err = vertex_get_access_token(sa).await.unwrap_err();
        // Signing must succeed; the failure must come from the token request,
        // proving the RS256 signer is actually installed (no runtime panic).
        assert!(
            err.contains("token request failed"),
            "expected a network-stage error (signing OK), got: {err}"
        );
    }

    #[tokio::test]
    async fn rejects_invalid_private_key() {
        let bad = serde_json::json!({
            "client_email": "test@example.iam.gserviceaccount.com",
            "private_key": "-----BEGIN PRIVATE KEY-----\nnot-real\n-----END PRIVATE KEY-----\n",
            "token_uri": "https://oauth2.googleapis.com/token"
        })
        .to_string();
        let err = vertex_get_access_token(bad).await.unwrap_err();
        assert!(err.contains("invalid private key"), "got: {err}");
    }
}
