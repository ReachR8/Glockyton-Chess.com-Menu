use crate::engine::{MAX_ELO, MIN_ELO};
use crate::vision::resolve_writable_path;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const LICENSE_API_URL: &str = "https://glockyton.cc/api/v1/license/verify";
pub const LICENSE_PUBLIC_KEY_HEX: &str =
    "d5875523fa843230b4c77fbace29efcc0976c7532fa707cce220c01b2860dde7";
pub const DEFAULT_LICENSE_PATH: &str = "license.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseSession {
    pub tier: String,
    pub tier_label: String,
    pub max_elo: u16,
    pub max_movetime_ms: u16,
    pub allow_auto_detect: bool,
    pub expires_at: Option<i64>,
    pub server_time: i64,
    pub verified_at_unix: i64,
}

impl LicenseSession {
    pub fn is_locally_expired(&self) -> bool {
        let Some(exp) = self.expires_at else {
            return false;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(self.server_time);
        now >= exp
    }

    pub fn remaining_label(&self) -> String {
        let Some(exp) = self.expires_at else {
            return "Lifetime".to_string();
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(self.server_time);
        let diff = exp - now;
        if diff <= 0 {
            return "Expired".to_string();
        }
        let days = diff / 86_400;
        let hours = (diff % 86_400) / 3600;
        let mins = (diff % 3600) / 60;
        if days > 0 {
            format!("{}d {}h left", days, hours)
        } else if hours > 0 {
            format!("{}h {}m left", hours, mins)
        } else {
            format!("{}m left", mins.max(1))
        }
    }
}

#[derive(Debug, Clone)]
pub enum LicenseError {
    Rejected(String),
    Network(String),
}

impl LicenseError {
    pub fn message(&self) -> &str {
        match self {
            LicenseError::Rejected(m) | LicenseError::Network(m) => m,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SavedLicense {
    key: String,
}

#[derive(Deserialize)]
struct ServerVerifyResponse {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    payload: Option<String>,
    #[serde(default)]
    signature: Option<String>,
}

#[derive(Deserialize)]
struct SignedPayload {
    tier: String,
    tier_label: String,
    max_elo: u16,
    max_movetime_ms: u16,
    allow_auto_detect: bool,
    expires_at: Option<i64>,
    server_time: i64,
    hwid: String,
    nonce: String,
}

pub fn normalize_key(raw: &str) -> Option<String> {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .collect();
    if clean.len() != 16 || !clean.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(clean)
}

pub fn format_key_dashed(digits16: &str) -> String {
    if digits16.len() != 16 {
        return digits16.to_string();
    }
    format!(
        "{}-{}-{}-{}",
        &digits16[0..4],
        &digits16[4..8],
        &digits16[8..12],
        &digits16[12..16]
    )
}

pub fn load_saved_key() -> Option<String> {
    let path = resolve_writable_path(DEFAULT_LICENSE_PATH);
    let content = fs::read_to_string(path).ok()?;
    let saved: SavedLicense = serde_json::from_str(&content).ok()?;
    normalize_key(&saved.key).map(|d| format_key_dashed(&d))
}

pub fn save_key(raw_key: &str) -> Result<(), String> {
    let digits = normalize_key(raw_key).ok_or_else(|| "Key must be 16 digits.".to_string())?;
    let path = resolve_writable_path(DEFAULT_LICENSE_PATH);
    let json = serde_json::to_string_pretty(&SavedLicense {
        key: format_key_dashed(&digits),
    })
    .map_err(|e| format!("Serialize key failed: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Failed to save license.json: {e}"))
}

pub fn clear_saved_key() {
    let path = resolve_writable_path(DEFAULT_LICENSE_PATH);
    let _ = fs::remove_file(path);
}

#[cfg(windows)]
fn read_machine_guid() -> Option<String> {
    use std::ffi::c_void;
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;

    let mut buf = [0u16; 128];
    let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut bytes),
        )
    };
    if status.is_err() || bytes < 2 {
        return None;
    }
    let u16_len = (bytes as usize / 2).saturating_sub(1);
    let guid = String::from_utf16_lossy(&buf[..u16_len]).trim().to_string();
    if guid.is_empty() { None } else { Some(guid) }
}

#[cfg(not(windows))]
fn read_machine_guid() -> Option<String> {
    None
}

pub fn compute_hwid() -> String {
    let mut parts = Vec::new();
    if let Some(guid) = read_machine_guid() {
        parts.push(guid);
    }
    if let Ok(name) = std::env::var("COMPUTERNAME") {
        if !name.trim().is_empty() {
            parts.push(name.trim().to_string());
        }
    }
    if let Ok(proc_id) = std::env::var("PROCESSOR_IDENTIFIER") {
        if !proc_id.trim().is_empty() {
            parts.push(proc_id.trim().to_string());
        }
    }
    if parts.is_empty() {
        parts.push("unknown-host".to_string());
    }

    let mut hasher = Sha256::new();
    hasher.update(b"glockyton-hwid-v1:");
    hasher.update(parts.join("|").as_bytes());
    hex::encode(hasher.finalize())
}

fn generate_nonce() -> Result<String, LicenseError> {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf)
        .map_err(|e| LicenseError::Network(format!("RNG error: {e}")))?;
    Ok(hex::encode(buf))
}

pub fn verify_signed_response(
    payload_str: &str,
    signature_hex: &str,
    expected_hwid: &str,
    expected_nonce: &str,
    public_key_hex: &str,
) -> Result<LicenseSession, LicenseError> {
    let pk_bytes = hex::decode(public_key_hex.trim())
        .map_err(|_| LicenseError::Rejected("Invalid embedded public key.".into()))?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| LicenseError::Rejected("Invalid public key length.".into()))?;
    let verifying_key = VerifyingKey::from_bytes(&pk_arr)
        .map_err(|_| LicenseError::Rejected("Invalid Ed25519 public key.".into()))?;

    let sig_bytes = hex::decode(signature_hex.trim())
        .map_err(|_| LicenseError::Rejected("Invalid server signature format.".into()))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| LicenseError::Rejected("Invalid signature length.".into()))?;
    let signature = Signature::from_bytes(&sig_arr);

    verifying_key
        .verify_strict(payload_str.as_bytes(), &signature)
        .map_err(|_| LicenseError::Rejected("Server signature verification failed.".into()))?;

    let payload: SignedPayload = serde_json::from_str(payload_str)
        .map_err(|_| LicenseError::Rejected("Invalid signed license payload.".into()))?;

    if payload.hwid != expected_hwid {
        return Err(LicenseError::Rejected("Device mismatch in license response.".into()));
    }
    if payload.nonce != expected_nonce {
        return Err(LicenseError::Rejected("Nonce mismatch in license response.".into()));
    }
    if let Some(exp) = payload.expires_at {
        if exp <= payload.server_time {
            return Err(LicenseError::Rejected("This license key has expired.".into()));
        }
    }

    let verified_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(payload.server_time);

    Ok(LicenseSession {
        tier: payload.tier,
        tier_label: payload.tier_label,
        max_elo: payload.max_elo.clamp(MIN_ELO, MAX_ELO),
        max_movetime_ms: payload.max_movetime_ms.clamp(15, 3000),
        allow_auto_detect: payload.allow_auto_detect,
        expires_at: payload.expires_at,
        server_time: payload.server_time,
        verified_at_unix,
    })
}

pub fn verify_license_online(raw_key: &str) -> Result<LicenseSession, LicenseError> {
    let digits = normalize_key(raw_key)
        .ok_or_else(|| LicenseError::Rejected("Enter a valid 16-digit key.".into()))?;
    let hwid = compute_hwid();
    let nonce = generate_nonce()?;

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let req_body = serde_json::json!({
        "key": digits,
        "hwid": hwid,
        "nonce": nonce,
        "app_version": env!("CARGO_PKG_VERSION"),
    })
    .to_string();

    let mut resp = agent
        .post(LICENSE_API_URL)
        .header("User-Agent", "GlockytonExternal/1.0")
        .header("Content-Type", "application/json")
        .send(req_body)
        .map_err(|e| LicenseError::Network(format!("Connection failed: {e}")))?;

    let status = resp.status().as_u16();
    let body_text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| LicenseError::Network(format!("Failed reading server response: {e}")))?;
    let parsed: ServerVerifyResponse = serde_json::from_str(&body_text)
        .map_err(|e| LicenseError::Network(format!("Invalid server response: {e}")))?;

    if !parsed.ok || status >= 400 {
        let msg = parsed
            .error
            .unwrap_or_else(|| format!("License check failed (HTTP {status})."));
        if status == 400 || status == 403 || status == 404 {
            return Err(LicenseError::Rejected(msg));
        }
        return Err(LicenseError::Network(msg));
    }

    let payload_str = parsed
        .payload
        .ok_or_else(|| LicenseError::Rejected("Missing signed payload.".into()))?;
    let sig_hex = parsed
        .signature
        .ok_or_else(|| LicenseError::Rejected("Missing server signature.".into()))?;

    verify_signed_response(&payload_str, &sig_hex, &hwid, &nonce, LICENSE_PUBLIC_KEY_HEX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn test_normalize_and_format_key() {
        assert_eq!(
            normalize_key("1234-5678-9012-3456"),
            Some("1234567890123456".to_string())
        );
        assert_eq!(
            normalize_key(" 1234 5678 9012 3456 "),
            Some("1234567890123456".to_string())
        );
        assert_eq!(normalize_key("1234-5678-9012-345A"), None);
        assert_eq!(normalize_key("1234"), None);
        assert_eq!(
            format_key_dashed("1234567890123456"),
            "1234-5678-9012-3456"
        );
    }

    #[test]
    fn test_signed_payload_verification_and_tamper_rejection() {
        let seed = [7u8; 32];
        let sk = SigningKey::from_bytes(&seed);
        let pk_hex = hex::encode(sk.verifying_key().to_bytes());
        let hwid = "a".repeat(64);
        let nonce = "0123456789abcdef0123456789abcdef";
        let payload = serde_json::json!({
            "tier": "lite_1d",
            "tier_label": "1-Day Lite",
            "max_elo": 1600,
            "max_movetime_ms": 1000,
            "allow_auto_detect": false,
            "expires_at": 2_000_000_000i64,
            "server_time": 1_700_000_000i64,
            "hwid": hwid,
            "nonce": nonce,
        })
        .to_string();

        let sig_hex = hex::encode(sk.sign(payload.as_bytes()).to_bytes());
        let session =
            verify_signed_response(&payload, &sig_hex, &hwid, nonce, &pk_hex).expect("valid");
        assert_eq!(session.tier, "lite_1d");
        assert_eq!(session.max_elo, 1600);
        assert_eq!(session.max_movetime_ms, 1000);
        assert!(!session.allow_auto_detect);

        // Tampering with payload must fail signature verification
        let tampered = payload.replace("1600", "3190");
        assert!(matches!(
            verify_signed_response(&tampered, &sig_hex, &hwid, nonce, &pk_hex),
            Err(LicenseError::Rejected(_))
        ));

        // Wrong nonce must fail
        assert!(matches!(
            verify_signed_response(&payload, &sig_hex, &hwid, "deadbeefdeadbeef", &pk_hex),
            Err(LicenseError::Rejected(_))
        ));
    }

    #[test]
    fn test_hwid_is_deterministic_sha256_hex() {
        let h1 = compute_hwid();
        let h2 = compute_hwid();
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 64);
        assert!(h1.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
