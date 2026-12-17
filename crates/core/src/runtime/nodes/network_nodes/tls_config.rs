// Licensed under the Apache License, Version 2.0
// Copyright EdgeLink contributors
// Port of Node-RED's `@node-red/nodes/core/network/05-tls.js`.

//! The `tls-config` configuration node: the certificates, key and options of a TLS client.
//!
//! As upstream, the node reads its files once, when it is built. A read error or a certificate
//! without its key makes the node invalid: `add_tls_options` then gives no key material, like
//! `TLSConfig.prototype.addTLSOptions`.

use serde::Deserialize;

use crate::runtime::nodes::*;
use pnex_flow_macro::*;

#[derive(Debug, Clone, Deserialize, Default)]
struct TlsConfigNodeConfig {
    #[serde(default)]
    cert: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    ca: Option<String>,
    #[serde(default)]
    p12: Option<String>,
    #[serde(rename = "certEnv", default)]
    cert_env: Option<String>,
    #[serde(rename = "keyEnv", default)]
    key_env: Option<String>,
    #[serde(rename = "caEnv", default)]
    ca_env: Option<String>,
    #[serde(rename = "certType", default)]
    cert_type: Option<String>,
    #[serde(default)]
    servername: Option<String>,
    #[serde(default)]
    alpnprotocol: Option<String>,
    /// Upstream keeps the raw value: a missing value gives `rejectUnauthorized: undefined`.
    #[serde(default)]
    verifyservercert: Option<bool>,
}

/// TLS credentials: the node's `credentials` (upstream `05-tls.js`).
#[derive(Clone, Default, Deserialize)]
struct TlsCredentials {
    #[serde(default)]
    certdata: Option<String>,
    #[serde(default)]
    keydata: Option<String>,
    #[serde(default)]
    cadata: Option<String>,
    #[serde(default)]
    p12data: Option<String>,
    #[serde(default)]
    passphrase: Option<String>,
}

impl std::fmt::Debug for TlsCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The key and the passphrase are secrets: never in a log.
        f.debug_struct("TlsCredentials").finish_non_exhaustive()
    }
}

/// The options `addTLSOptions` gives a TLS client (Node.js `tls.connect` names).
#[derive(Clone, Default)]
pub struct TlsOptions {
    pub key: Option<Vec<u8>>,
    pub cert: Option<Vec<u8>>,
    pub ca: Option<Vec<u8>>,
    pub pfx: Option<Vec<u8>>,
    pub passphrase: Option<String>,
    pub servername: Option<String>,
    pub alpn_protocol: Option<String>,
    /// `None` is `undefined`: Node.js then verifies the server certificate.
    pub reject_unauthorized: Option<bool>,
}

impl std::fmt::Debug for TlsOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsOptions")
            .field("cert", &self.cert.is_some())
            .field("ca", &self.ca.is_some())
            .field("pfx", &self.pfx.is_some())
            .field("servername", &self.servername)
            .field("alpn_protocol", &self.alpn_protocol)
            .field("reject_unauthorized", &self.reject_unauthorized)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct KeyMaterial {
    cert: Option<Vec<u8>>,
    key: Option<Vec<u8>>,
    ca: Option<Vec<u8>>,
    pfx: Option<Vec<u8>>,
}

#[derive(Debug)]
#[global_node("tls-config", red_name = "tls", module = "node-red")]
pub(crate) struct TlsConfigNode {
    base: BaseGlobalNodeState,
    cert_type: String,
    servername: String,
    alpn_protocol: String,
    verify_server_cert: Option<bool>,
    passphrase: Option<String>,
    material: KeyMaterial,
    valid: bool,
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

impl TlsConfigNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn GlobalNodeBehavior>> {
        let context = engine.get_context_manager().new_context(None, config.id.to_string());
        let n = TlsConfigNodeConfig::deserialize(&config.rest)?;
        let credentials = match config.rest.get("credentials") {
            Some(creds) => TlsCredentials::deserialize(creds)?,
            None => TlsCredentials::default(),
        };
        let cert_type = n.cert_type.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "files".to_owned());
        let (material, valid) = match load_material(&n, &cert_type, &credentials) {
            Ok(material) => (material, true),
            Err(err) => {
                // Upstream: `this.valid = false; this.error(...)`. The flows still start.
                log::error!("[tls-config:{}] {err}", config.name);
                (KeyMaterial::default(), false)
            }
        };
        let node = TlsConfigNode {
            base: BaseGlobalNodeState {
                id: config.id,
                name: config.name.clone(),
                type_str: "tls-config",
                ordering: config.ordering,
                context,
                disabled: config.disabled,
            },
            cert_type,
            servername: n.servername.as_deref().unwrap_or_default().trim().to_owned(),
            alpn_protocol: n.alpnprotocol.as_deref().unwrap_or_default().trim().to_owned(),
            verify_server_cert: n.verifyservercert,
            passphrase: credentials.passphrase.clone().filter(|p| !p.is_empty()),
            material,
            valid,
        };
        Ok(Box::new(node))
    }

    /// `TLSConfig.prototype.addTLSOptions`.
    pub(crate) fn tls_options(&self) -> TlsOptions {
        let mut opts = TlsOptions::default();
        if self.valid {
            match self.cert_type.as_str() {
                "files" | "env" => {
                    opts.key = self.material.key.clone();
                    opts.cert = self.material.cert.clone();
                    opts.ca = self.material.ca.clone();
                }
                _ => opts.pfx = self.material.pfx.clone(),
            }
            opts.passphrase = self.passphrase.clone();
        }
        if !self.servername.is_empty() {
            opts.servername = Some(self.servername.clone());
        }
        if !self.alpn_protocol.is_empty() {
            opts.alpn_protocol = Some(self.alpn_protocol.clone());
        }
        opts.reject_unauthorized = self.verify_server_cert;
        opts
    }
}

/// The constructor of `TLSConfig`: which files, variables or credentials hold the key material.
fn load_material(n: &TlsConfigNodeConfig, cert_type: &str, creds: &TlsCredentials) -> Result<KeyMaterial, String> {
    let read = |path: &str| std::fs::read(path).map_err(|e| format!("Error: {e}: '{path}'"));
    let (cert_path, key_path, ca_path) = (non_empty(&n.cert), non_empty(&n.key), non_empty(&n.ca));
    let mut material = KeyMaterial::default();
    if cert_type == "pfx" && non_empty(&n.p12).is_some() {
        material.pfx = Some(read(non_empty(&n.p12).unwrap_or_default())?);
    } else if cert_type == "env" {
        // `evaluateNodeProperty(name, 'env', node)`: the value of the variable, or "".
        let env = |name: &Option<String>| {
            name.as_deref().filter(|v| !v.is_empty()).map(|v| std::env::var(v).unwrap_or_default().into_bytes())
        };
        material.cert = env(&n.cert_env);
        material.key = env(&n.key_env);
        material.ca = env(&n.ca_env);
    } else if cert_path.is_some() || key_path.is_some() || ca_path.is_some() {
        if cert_path.is_some() != key_path.is_some() {
            return Err("tls.error.missing-file".to_owned());
        }
        material.cert = cert_path.map(read).transpose()?;
        material.key = key_path.map(read).transpose()?;
        material.ca = ca_path.map(read).transpose()?;
    } else {
        let data = |v: &Option<String>| v.clone().filter(|v| !v.is_empty());
        let (cert, key, ca, p12) =
            (data(&creds.certdata), data(&creds.keydata), data(&creds.cadata), data(&creds.p12data));
        if cert.is_some() != key.is_some() && p12.is_none() {
            return Err("tls.error.missing-file".to_owned());
        }
        material.cert = cert.map(String::into_bytes);
        material.key = key.map(String::into_bytes);
        material.ca = ca.map(String::into_bytes);
        if let Some(p12) = p12 {
            let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, p12.trim())
                .map_err(|e| format!("Error: invalid p12data: {e}"))?;
            material.pfx = Some(decoded);
        }
    }
    Ok(material)
}

/// The TLS options of a `tls-config` node, for the node plug-ins. `None`: the node has another type.
pub fn tls_options(node: &dyn GlobalNodeBehavior) -> Option<TlsOptions> {
    node.as_any().downcast_ref::<TlsConfigNode>().map(TlsConfigNode::tls_options)
}

#[async_trait]
impl GlobalNodeBehavior for TlsConfigNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

// Credential fields, as `registerType` declares them in `05-tls.js`.
inventory::submit! {
    crate::runtime::credentials::CredentialsDefinition { type_name: "tls-config", fields: &[("certdata", "text"), ("keydata", "text"), ("cadata", "text"), ("p12data", "text"), ("passphrase", "password")] }
}

// Node settings, as `registerType` declares them in `05-tls.js`.
inventory::submit! {
    crate::runtime::settings::NodeSettingsDefinition {
        type_name: "tls-config",
        settings: &[("tlsConfigDisableLocalFiles", Some("false"), true)],
    }
}
