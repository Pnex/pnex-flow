//! AWS Signature Version 4
//! (<https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_sigv-create-signed-request.html>).

use aws_lc_rs::hmac;
use sha2::{Digest, Sha256};

use super::executor::encode;

/// The credentials and the scope of a signature.
pub(super) struct Scope<'a> {
    pub key_id: &'a str,
    pub secret: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

/// The `service` of Amazon S3 and of the storages with the same API.
pub(super) const S3: &str = "s3";

/// The SHA-256 in hexadecimal.
pub(super) fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The query in the order and the encoding of the signature. The request must have the same text.
pub(super) fn canonical_query(pairs: impl Iterator<Item = (String, String)>) -> String {
    let mut pairs: Vec<_> = pairs.map(|(name, value)| (encode(&name, ""), encode(&value, ""))).collect();
    pairs.sort();
    pairs.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("&")
}

/// The `Authorization` header. `path` is the one of the request, `query` comes from
/// [`canonical_query`], and `headers` are the ones to sign, with `Host` and `X-Amz-Date`.
pub(super) fn authorization(
    scope: &Scope<'_>,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> String {
    let mut headers: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect();
    headers.sort();
    let time = headers.iter().find(|(name, _)| name == "x-amz-date").map_or("", |(_, time)| time.as_str());
    let signed = headers.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(";");
    let lines: String = headers.iter().map(|(name, value)| format!("{name}:{value}\n")).collect();
    // All the services but Amazon S3 encode the path a second time.
    let path = if scope.service == S3 { path.to_owned() } else { encode(path, "/") };
    let request = format!("{method}\n{path}\n{query}\n{lines}\n{signed}\n{}", hash(body));

    let day = time.split('T').next().unwrap_or_default();
    let place = format!("{day}/{}/{}/aws4_request", scope.region, scope.service);
    let text = format!("AWS4-HMAC-SHA256\n{time}\n{place}\n{}", hash(request.as_bytes()));
    let sign =
        |key: &[u8], text: &str| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), text.as_bytes()).as_ref().to_vec();
    let key = place.split('/').fold(format!("AWS4{}", scope.secret).into_bytes(), |key, part| sign(&key, part));
    let signature = hex::encode(sign(&key, &text));
    format!("AWS4-HMAC-SHA256 Credential={}/{place}, SignedHeaders={signed}, Signature={signature}", scope.key_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectors of the AWS signing test suite (`aws-signing-test-suite/v4` of awslabs/aws-c-auth,
    /// Apache-2.0): the request, and the signature that AWS gives for it.
    #[test]
    fn the_signatures_are_those_of_the_aws_test_suite() {
        for (name, method, path, query, headers, body, wanted) in [
            (
                "get-header-value-trim",
                "GET",
                "/",
                "",
                &[("My-Header1", "value1"), ("My-Header2", "\"a   b   c\"")][..],
                "",
                "acc3ed3afb60bb290fc8d2dd0098b9911fcaa05412b367055dee359757a9c736",
            ),
            (
                "get-space-normalized",
                "GET",
                "/example space/",
                "",
                &[][..],
                "",
                "652487583200325589f1fba4c7e578f72c47cb61beeca81406b39ddec1366741",
            ),
            (
                "get-unreserved",
                "GET",
                "/-._~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
                "",
                &[][..],
                "",
                "07ef7494c76fa4850883e2b006601f940f8a34d404d0cfa977f52a65bbf5f24f",
            ),
            (
                "get-utf8",
                "GET",
                "/ሴ",
                "",
                &[][..],
                "",
                "8318018e0b0f223aa2bbf98705b62bb787dc9c0e678f255a891fd03141be5d85",
            ),
            (
                "get-vanilla",
                "GET",
                "/",
                "",
                &[][..],
                "",
                "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31",
            ),
            (
                "get-vanilla-empty-query-key",
                "GET",
                "/",
                "Param1=value1",
                &[][..],
                "",
                "a67d582fa61cc504c4bae71f336f98b97f1ea3c7a6bfe1b6e45aec72011b9aeb",
            ),
            (
                "get-vanilla-query",
                "GET",
                "/",
                "",
                &[][..],
                "",
                "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31",
            ),
            (
                "get-vanilla-query-order-encoded",
                "GET",
                "/",
                "Param-3=Value3&Param=Value2&%E1%88%B4=Value1",
                &[][..],
                "",
                "371d3713e185cc334048618a97f809c9ffe339c62934c032af5a0e595648fcac",
            ),
            (
                "get-vanilla-query-order-key-case",
                "GET",
                "/",
                "Param2=value2&Param1=value1",
                &[][..],
                "",
                "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500",
            ),
            (
                "get-vanilla-query-unreserved",
                "GET",
                "/",
                "-._~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz=-._~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
                &[][..],
                "",
                "9c3e54bfcdf0b19771a7f523ee5669cdf59bc7cc0884027167c21bb143a40197",
            ),
            (
                "get-vanilla-utf8-query",
                "GET",
                "/",
                "ሴ=bar",
                &[][..],
                "",
                "2cdec8eed098649ff3a119c94853b13c643bcf08f8b0a1d91e12c9027818dd04",
            ),
            (
                "get-vanilla-with-session-token",
                "GET",
                "/",
                "",
                &[("X-Amz-Security-Token", "6e86291e8372ff2a2260956d9b8aae1d763fbf315fa00fa31553b73ebf194267")][..],
                "",
                "07ec1639c89043aa0e3e2de82b96708f198cceab042d4a97044c66dd9f74e7f8",
            ),
            (
                "post-header-key-case",
                "POST",
                "/",
                "",
                &[][..],
                "",
                "5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b",
            ),
            (
                "post-header-key-sort",
                "POST",
                "/",
                "",
                &[("My-Header1", "value1")][..],
                "",
                "c5410059b04c1ee005303aed430f6e6645f61f4dc9e1461ec8f8916fdf18852c",
            ),
            (
                "post-header-value-case",
                "POST",
                "/",
                "",
                &[("My-Header1", "VALUE1")][..],
                "",
                "cdbc9802e29d2942e5e10b5bccfdd67c5f22c7c4e8ae67b53629efa58b974b7d",
            ),
            (
                "post-vanilla",
                "POST",
                "/",
                "",
                &[][..],
                "",
                "5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b",
            ),
            (
                "post-vanilla-empty-query-value",
                "POST",
                "/",
                "Param1=value1",
                &[][..],
                "",
                "28038455d6de14eafc1f9222cf5aa6f1a96197d7deb8263271d420d138af7f11",
            ),
            (
                "post-vanilla-query",
                "POST",
                "/",
                "Param1=value1",
                &[][..],
                "",
                "28038455d6de14eafc1f9222cf5aa6f1a96197d7deb8263271d420d138af7f11",
            ),
            (
                "post-x-www-form-urlencoded",
                "POST",
                "/",
                "",
                &[
                    ("Content-Type", "application/x-www-form-urlencoded"),
                    ("Content-Length", "13"),
                    ("X-Amz-Content-Sha256", "9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e"),
                ][..],
                "Param1=value1",
                "d3875051da38690788ef43de4db0d8f280229d82040bfac253562e56c3f20e0b",
            ),
            (
                "post-x-www-form-urlencoded-parameters",
                "POST",
                "/",
                "",
                &[
                    ("Content-Type", "application/x-www-form-urlencoded; charset=utf-8"),
                    ("Content-Length", "13"),
                    ("X-Amz-Content-Sha256", "9095672bbd1f56dfc5b65f3e153adc8731a4a654192329106275f4c7b24d0b6e"),
                ][..],
                "Param1=value1",
                "328d1b9eaadca9f5818ef05e8392801e091653bafec24fcab71e7344e7f51422",
            ),
        ] {
            let scope = Scope {
                key_id: "AKIDEXAMPLE",
                secret: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
                region: "us-east-1",
                service: "service",
            };
            let fixed = [("Host", "example.amazonaws.com"), ("X-Amz-Date", "20150830T123600Z")];
            let headers: Vec<_> =
                fixed.iter().chain(headers).map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect();
            let query = canonical_query(url::form_urlencoded::parse(query.as_bytes()).into_owned());
            let header = authorization(&scope, method, path, &query, &headers, body.as_bytes());
            assert_eq!(header.split("Signature=").nth(1), Some(wanted), "{name}");
        }
    }

    /// The four examples of the Amazon S3 documentation ("Signature Calculations for the Authorization Header:
    /// Transferring Payload in a Single Chunk").
    #[test]
    fn the_signatures_are_those_of_the_s3_documentation() {
        for (method, path, query, headers, body, wanted) in [
            (
                "GET",
                "/test.txt",
                "",
                &[("Range", "bytes=0-9")][..],
                "",
                "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
            ),
            (
                "PUT",
                "/test$file.text",
                "",
                &[("Date", "Fri, 24 May 2013 00:00:00 GMT"), ("x-amz-storage-class", "REDUCED_REDUNDANCY")][..],
                "Welcome to Amazon S3.",
                "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd",
            ),
            ("GET", "/", "lifecycle", &[][..], "", "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543"),
            (
                "GET",
                "/",
                "max-keys=2&prefix=J",
                &[][..],
                "",
                "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
            ),
        ] {
            let scope = Scope {
                key_id: "AKIAIOSFODNN7EXAMPLE",
                secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
                region: "us-east-1",
                service: S3,
            };
            let hash = hash(body.as_bytes());
            let fixed = [
                ("Host", "examplebucket.s3.amazonaws.com"),
                ("X-Amz-Date", "20130524T000000Z"),
                ("X-Amz-Content-Sha256", &hash),
            ];
            let headers: Vec<_> =
                fixed.iter().chain(headers).map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect();
            let query = canonical_query(url::form_urlencoded::parse(query.as_bytes()).into_owned());
            let header = authorization(&scope, method, &encode(path, "/"), &query, &headers, body.as_bytes());
            assert_eq!(header.split("Signature=").nth(1), Some(wanted), "{method} {path}?{query}");
        }
    }
}
