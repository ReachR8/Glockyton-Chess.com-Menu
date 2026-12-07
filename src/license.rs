use crate::engine::{MAX_ELO, MIN_ELO};
use crate::openings::{RuntimeOpening, engine_best_opening};
use crate::vision::resolve_writable_path;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::sync::OnceLock;
#[cfg(all(windows, not(debug_assertions)))]
use std::sync::atomic::Ordering;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

pub const DEFAULT_SESSION_PATH: &str = "session.json";

const PK_MASK_A: [u8; 16] = [139, 202, 164, 190, 237, 143, 183, 71, 106, 246, 235, 198, 235, 201, 59, 220];
const PK_DATA_A: [u8; 16] = [94, 77, 241, 157, 23, 11, 133, 119, 222, 49, 148, 124, 37, 224, 212, 16];
const PK_MASK_B: [u8; 16] = [40, 105, 39, 254, 128, 204, 186, 189, 132, 135, 116, 14, 132, 228, 124, 54];
const PK_DATA_B: [u8; 16] = [33, 31, 224, 173, 175, 107, 189, 113, 102, 167, 180, 21, 172, 132, 161, 209];
const PK_COMMIT: [u8; 32] = [
    57, 247, 139, 35, 123, 114, 216, 187, 68, 22, 41, 236, 171, 6, 241, 207, 167, 255, 234, 100,
    236, 3, 38, 95, 122, 61, 145, 125, 168, 76, 79, 198,
];

const URL_LOGIN_ENC: [u8; 38] = [
    50, 11, 208, 185, 157, 41, 23, 114, 229, 203, 163, 146, 125, 66, 20, 234, 196, 225, 151, 122,
    17, 2, 248, 196, 253, 129, 45, 110, 7, 254, 196, 189, 213, 115, 43, 14, 231, 221,
];
const URL_REFRESH_ENC: [u8; 40] = [
    27, 236, 201, 146, 116, 22, 126, 89, 252, 172, 138, 105, 68, 45, 13, 241, 173, 198, 110, 81,
    120, 29, 209, 175, 196, 102, 4, 117, 30, 209, 189, 134, 60, 74, 56, 228, 213, 169, 130, 126,
];
const URL_BOOK_ENC: [u8; 41] = [
    205, 190, 155, 100, 74, 100, 172, 135, 170, 158, 120, 95, 10, 255, 223, 191, 155, 52, 92, 7,
    166, 207, 163, 145, 50, 52, 86, 163, 222, 166, 158, 78, 44, 4, 232, 199, 246, 156, 76, 39, 6,
];

#[inline(never)]
fn decode_url(enc: &[u8], key_byte: u8) -> String {
    let kb = std::hint::black_box(key_byte);
    let mut bytes: Vec<u8> = enc
        .iter()
        .enumerate()
        .map(|(i, b)| std::hint::black_box(*b) ^ kb.wrapping_add((i as u8).wrapping_mul(37)))
        .collect();
    let s = String::from_utf8(bytes.clone()).unwrap_or_default();
    bytes.zeroize();
    s
}

#[inline(never)]
fn reconstruct_verifying_key() -> Result<VerifyingKey, LicenseError> {
    let mut pk = [0u8; 32];
    let da = std::hint::black_box(PK_DATA_A);
    let ma = std::hint::black_box(PK_MASK_A);
    let db = std::hint::black_box(PK_DATA_B);
    let mb = std::hint::black_box(PK_MASK_B);
    for i in 0..16 {
        pk[i] = std::hint::black_box(da[i]) ^ std::hint::black_box(ma[i]);
        pk[i + 16] = std::hint::black_box(db[i]) ^ std::hint::black_box(mb[i]);
    }

    let mut hasher = Sha256::new();
    hasher.update(b"glk-pk-v1:");
    hasher.update(pk);
    let digest = hasher.finalize();

    let valid_commit = digest
        .as_slice()
        .iter()
        .zip(PK_COMMIT.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0;
    if !valid_commit {
        pk.zeroize();
        return Err(LicenseError::Rejected("Integrity check failed.".into()));
    }

    let key = VerifyingKey::from_bytes(&pk)
        .map_err(|_| LicenseError::Rejected("Invalid verification key.".into()));
    pk.zeroize();
    key
}

#[cfg(all(windows, not(debug_assertions)))]
const RE_TOOLS_ENC: &[&[u8]] = &[
    &[21, 182, 167, 194, 219, 171, 241, 151, 125, 125],
    &[21, 179, 161, 194, 219, 171, 241, 151, 125, 125],
    &[2, 236, 255, 223, 221, 174, 184, 220, 96, 96, 78],
    &[26, 233, 253, 194, 219, 171, 241, 151, 125, 125],
    &[4, 228, 242, 136, 220, 180, 186],
    &[4, 228, 242, 144, 141, 226, 186, 138, 96],
    &[4, 228, 242, 193, 151, 169, 167, 151],
    &[4, 228, 242, 193, 143, 248, 241, 151, 125, 125],
    &[14, 232, 246, 199, 205, 169, 177, 149, 108, 118, 78],
    &[29, 242, 252, 197, 220, 191, 172, 154, 100, 123, 64, 91, 35, 74, 18, 242, 248],
    &[30, 249, 224, 210, 220, 161, 182, 156, 99, 119, 89, 83, 52, 22, 89, 239, 229, 213],
    &[5, 244, 231, 214, 221, 169, 189, 135, 98, 127, 78, 76],
    &[11, 233, 247, 194, 213, 169, 173, 220, 96, 96, 78],
    &[14, 232, 242, 212, 213, 169, 172, 220, 96, 96, 78],
    &[0, 233, 231, 203, 201, 190, 176, 138, 124, 54, 78, 70, 52],
    &[9, 238, 224, 214, 192, 226, 186, 138, 96],
];

static CODE_BASELINE: OnceLock<[u8; 32]> = OnceLock::new();
static LAST_TOOL_SCAN_SECS: AtomicU64 = AtomicU64::new(0);

#[cfg(all(windows, not(debug_assertions)))]
#[inline(never)]
fn decode_tool_name(enc: &[u8]) -> String {
    let kb = std::hint::black_box(0x6Du8);
    let mut bytes: Vec<u8> = enc
        .iter()
        .enumerate()
        .map(|(i, b)| std::hint::black_box(*b) ^ kb.wrapping_add((i as u8).wrapping_mul(19)))
        .collect();
    let s = String::from_utf8(bytes.clone()).unwrap_or_default();
    bytes.zeroize();
    s
}

#[cfg(all(windows, not(debug_assertions)))]
fn hash_critical_code() -> ([u8; 32], bool) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    let Ok(hmod) = (unsafe { GetModuleHandleW(None) }) else {
        return ([0u8; 32], true);
    };
    let base = hmod.0 as *const u8;
    if base.is_null() {
        return ([0u8; 32], true);
    }

    unsafe {
        let read_u16 = |off: usize| -> u16 {
            u16::from_le_bytes(*(base.add(off) as *const [u8; 2]))
        };
        let read_u32 = |off: usize| -> u32 {
            u32::from_le_bytes(*(base.add(off) as *const [u8; 4]))
        };

        if read_u16(0) != 0x5A4D {
            return ([0u8; 32], true);
        }
        let e_lfanew = read_u32(0x3C) as usize;
        if !(0x40..=0x1000).contains(&e_lfanew) || read_u32(e_lfanew) != 0x0000_4550 {
            return ([0u8; 32], true);
        }
        let num_sections = read_u16(e_lfanew + 6) as usize;
        let opt_hdr_size = read_u16(e_lfanew + 20) as usize;
        if opt_hdr_size < 64 {
            return ([0u8; 32], true);
        }
        let size_of_image = read_u32(e_lfanew + 24 + 56) as usize;
        let sec_table = e_lfanew + 24 + opt_hdr_size;
        if sec_table + num_sections * 40 > size_of_image {
            return ([0u8; 32], true);
        }

        for i in 0..num_sections {
            let sec = sec_table + i * 40;
            let name = std::slice::from_raw_parts(base.add(sec), 8);
            if name.starts_with(b".text") {
                let vsize = read_u32(sec + 8) as usize;
                let vaddr = read_u32(sec + 12) as usize;
                if vaddr > 0 && vsize > 0 && vaddr + vsize <= size_of_image {
                    let text_slice = std::slice::from_raw_parts(base.add(vaddr), vsize);
                    let mut hasher = Sha256::new();
                    hasher.update(text_slice);
                    return (hasher.finalize().into(), false);
                }
            }
        }
    }
    ([0u8; 32], true)
}

pub fn init_security_baseline() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        let (digest, _) = hash_critical_code();
        let _ = CODE_BASELINE.set(digest);
    }
}

#[cfg(all(windows, not(debug_assertions)))]
fn verify_code_integrity() -> bool {
    let (digest, patched) = hash_critical_code();
    if patched {
        return false;
    }
    if let Some(expected) = CODE_BASELINE.get() {
        digest
            .iter()
            .zip(expected.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    } else {
        let _ = CODE_BASELINE.set(digest);
        true
    }
}

#[cfg(all(windows, not(debug_assertions)))]
fn is_re_tool_running(force: bool) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if !force {
        let prev = LAST_TOOL_SCAN_SECS.load(Ordering::Relaxed);
        if now_s.saturating_sub(prev) < 5 {
            return false;
        }
    }
    LAST_TOOL_SCAN_SECS.store(now_s, Ordering::Relaxed);

    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };

    let mut entry = PROCESSENTRY32W::default();
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = false;

    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        let targets: Vec<String> = RE_TOOLS_ENC.iter().map(|e| decode_tool_name(e)).collect();
        loop {
            let nul = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let proc_name = String::from_utf16_lossy(&entry.szExeFile[..nul]).to_ascii_lowercase();
            if targets.iter().any(|t| proc_name == *t || proc_name.contains(t.as_str())) {
                found = true;
                break;
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }

    unsafe {
        let _ = CloseHandle(snap);
    }
    found
}

#[cfg(all(windows, not(debug_assertions)))]
pub fn is_debugger_attached() -> bool {
    use windows::Win32::System::Diagnostics::Debug::{
        CheckRemoteDebuggerPresent, IsDebuggerPresent,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::core::BOOL;

    unsafe {
        if IsDebuggerPresent().as_bool() {
            return true;
        }
        let mut remote = BOOL(0);
        if CheckRemoteDebuggerPresent(GetCurrentProcess(), &mut remote).is_ok()
            && remote.as_bool()
        {
            return true;
        }
    }
    false
}

#[cfg(not(all(windows, not(debug_assertions))))]
#[allow(dead_code)]
pub fn is_debugger_attached() -> bool {
    false
}

#[cfg(all(windows, not(debug_assertions)))]
pub fn is_environment_tampered() -> bool {
    is_debugger_attached() || !verify_code_integrity() || is_re_tool_running(false)
}

#[cfg(not(all(windows, not(debug_assertions))))]
pub fn is_environment_tampered() -> bool {
    let _ = (&CODE_BASELINE, &LAST_TOOL_SCAN_SECS, SystemTime::now(), UNIX_EPOCH);
    false
}

#[cfg(all(windows, not(debug_assertions)))]
fn is_environment_tampered_strict() -> bool {
    is_debugger_attached() || !verify_code_integrity() || is_re_tool_running(true)
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn is_environment_tampered_strict() -> bool {
    false
}

#[derive(Debug, Clone)]
pub struct LicenseSession {
    pub username: String,
    pub tier: String,
    pub tier_label: String,
    pub max_elo: u16,
    pub max_movetime_ms: u16,
    pub allow_auto_detect: bool,
    pub expires_at: Option<i64>,
    pub lease_expires_at: i64,
    pub server_time: i64,
    pub session_id: String,
    pub verified_at: Instant,
    raw_payload: String,
    raw_signature: String,
    verified_nonce: String,
}

impl LicenseSession {
    pub fn effective_now(&self) -> i64 {
        self.server_time + self.verified_at.elapsed().as_secs() as i64
    }

    pub fn is_locally_expired(&self) -> bool {
        let now = self.effective_now();
        if now >= self.lease_expires_at {
            return true;
        }
        self.expires_at.is_some_and(|exp| now >= exp)
    }

    pub fn verify_live_lease(&self) -> Result<(), String> {
        if is_environment_tampered() {
            return Err("Security violation detected.".to_string());
        }
        let now = self.effective_now();
        if self.expires_at.is_some_and(|exp| now >= exp) {
            return Err("Your subscription has expired.".to_string());
        }
        if now >= self.lease_expires_at {
            return Err("Session lease expired. Reconnecting required.".to_string());
        }
        let vk = reconstruct_verifying_key().map_err(|e| e.message().to_string())?;
        let hwid = compute_hwid();
        let verified = verify_payload_with_key(
            &self.raw_payload,
            &self.raw_signature,
            &hwid,
            &self.verified_nonce,
            &vk,
        )
        .map_err(|e| e.message().to_string())?;
        if !self.matches_verified(&verified) {
            return Err("Session state tamper detected.".to_string());
        }
        Ok(())
    }

    fn matches_verified(&self, verified: &LicenseSession) -> bool {
        verified.username == self.username
            && verified.tier == self.tier
            && verified.tier_label == self.tier_label
            && verified.max_elo == self.max_elo
            && verified.max_movetime_ms == self.max_movetime_ms
            && verified.allow_auto_detect == self.allow_auto_detect
            && verified.expires_at == self.expires_at
            && verified.lease_expires_at == self.lease_expires_at
            && verified.server_time == self.server_time
            && verified.session_id == self.session_id
    }

    pub fn remaining_label(&self) -> String {
        let Some(exp) = self.expires_at else {
            return "Lifetime".to_string();
        };
        let diff = exp - self.effective_now();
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub username: String,
    pub session_token: String,
    pub session_id: String,
}

#[derive(Deserialize)]
struct ServerAuthResponse {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    payload: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    session_token: Option<String>,
}

#[derive(Deserialize)]
struct SignedPayload {
    username: String,
    tier: String,
    tier_label: String,
    max_elo: u16,
    max_movetime_ms: u16,
    allow_auto_detect: bool,
    expires_at: Option<i64>,
    lease_expires_at: i64,
    server_time: i64,
    hwid: String,
    session_id: String,
    nonce: String,
}

#[derive(Deserialize)]
struct SignedBookPayload {
    server_time: i64,
    hwid: String,
    nonce: String,
    openings: Vec<RuntimeOpening>,
}

#[derive(Serialize, Deserialize)]
struct ProtectedSessionFile {
    v: u8,
    blob: String,
}

#[cfg(windows)]
fn dpapi_entropy() -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"glk-dpapi-v1:");
    h.update(compute_hwid().as_bytes());
    h.finalize().into()
}

#[cfg(windows)]
fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let mut entropy = dpapi_entropy();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let res = unsafe {
        CryptProtectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    entropy.zeroize();

    if res.is_err() || out_blob.pbData.is_null() {
        return Err("Failed to encrypt session token.".to_string());
    }
    let out = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
    }
    Ok(out)
}

#[cfg(windows)]
fn dpapi_unprotect(ciphertext: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    let mut entropy = dpapi_entropy();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let res = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    entropy.zeroize();

    if res.is_err() || out_blob.pbData.is_null() {
        return None;
    }
    let out = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        std::ptr::write_bytes(out_blob.pbData, 0, out_blob.cbData as usize);
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
    }
    Some(out)
}

pub fn load_saved_session() -> Option<SavedSession> {
    let path = resolve_writable_path(DEFAULT_SESSION_PATH);
    let content = fs::read_to_string(&path).ok()?;

    let saved: SavedSession = if let Ok(env) = serde_json::from_str::<ProtectedSessionFile>(&content) {
        if env.v != 2 {
            return None;
        }
        let ct = hex::decode(env.blob.trim()).ok()?;
        #[cfg(windows)]
        let mut pt = dpapi_unprotect(&ct)?;
        #[cfg(not(windows))]
        let mut pt = ct;
        let parsed = serde_json::from_slice::<SavedSession>(&pt).ok();
        pt.zeroize();
        parsed?
    } else {
        // Legacy plaintext session: migrate immediately to DPAPI encrypted storage on next save
        let legacy: SavedSession = serde_json::from_str(&content).ok()?;
        let _ = save_session(&legacy);
        legacy
    };

    if saved.username.trim().is_empty()
        || saved.session_token.trim().is_empty()
        || saved.session_id.trim().is_empty()
    {
        return None;
    }
    Some(saved)
}

pub fn save_session(saved: &SavedSession) -> Result<(), String> {
    let path = resolve_writable_path(DEFAULT_SESSION_PATH);
    let mut plain = serde_json::to_vec(saved)
        .map_err(|e| format!("Serialize session failed: {e}"))?;
    #[cfg(windows)]
    let protected = dpapi_protect(&plain);
    #[cfg(not(windows))]
    let protected: Result<Vec<u8>, String> = Ok(plain.clone());
    plain.zeroize();

    let blob = hex::encode(protected?);
    let wrapper = ProtectedSessionFile { v: 2, blob };
    let json = serde_json::to_string_pretty(&wrapper)
        .map_err(|e| format!("Serialize protected session failed: {e}"))?;
    crate::storage::replace(path, json.as_bytes()).map_err(|e| format!("Failed to save session.json: {e}"))
}

pub fn clear_saved_session() {
    let path = resolve_writable_path(DEFAULT_SESSION_PATH);
    let _ = fs::remove_file(path);
}

#[cfg(windows)]
fn read_hklm_reg_sz(subkey: &str, value_name: &str) -> Option<String> {
    use std::ffi::c_void;
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;

    let subkey_w = HSTRING::from(subkey);
    let val_w = HSTRING::from(value_name);
    let mut buf = [0u16; 256];
    let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &subkey_w,
            &val_w,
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
    let s = String::from_utf16_lossy(&buf[..u16_len]).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(windows)]
fn read_c_drive_serial() -> Option<u32> {
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
    use windows::core::w;

    let mut serial = 0u32;
    let ok = unsafe {
        GetVolumeInformationW(w!("C:\\"), None, Some(&mut serial), None, None, None).is_ok()
    };
    if ok && serial != 0 { Some(serial) } else { None }
}

#[cfg(target_arch = "x86_64")]
fn read_cpuid_signature() -> String {
    let r0 = core::arch::x86_64::__cpuid(0);
    let r1 = core::arch::x86_64::__cpuid(1);
    format!(
        "{:08x}{:08x}{:08x}:{:08x}",
        r0.ebx, r0.edx, r0.ecx, r1.eax
    )
}

#[cfg(not(target_arch = "x86_64"))]
fn read_cpuid_signature() -> String {
    String::new()
}

pub fn compute_hwid() -> String {
    let mut parts = Vec::new();
    #[cfg(windows)]
    {
        if let Some(g) = read_hklm_reg_sz(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid") {
            parts.push(g);
        }
        if let Some(hw) = read_hklm_reg_sz(
            r"SYSTEM\CurrentControlSet\Control\IDConfigDB\Hardware Profiles\0001",
            "HwProfileGuid",
        ) {
            parts.push(hw);
        }
        if let Some(board) =
            read_hklm_reg_sz(r"HARDWARE\DESCRIPTION\System\BIOS", "BaseBoardProduct")
        {
            parts.push(board);
        }
        if let Some(vendor) = read_hklm_reg_sz(r"HARDWARE\DESCRIPTION\System\BIOS", "BIOSVendor")
        {
            parts.push(vendor);
        }
        if let Some(sys) =
            read_hklm_reg_sz(r"HARDWARE\DESCRIPTION\System\BIOS", "SystemProductName")
        {
            parts.push(sys);
        }
        if let Some(serial) = read_c_drive_serial() {
            parts.push(format!("{:08x}", serial));
        }
    }
    let cpuid = read_cpuid_signature();
    if !cpuid.is_empty() {
        parts.push(cpuid);
    }
    if parts.is_empty() {
        if let Ok(name) = std::env::var("COMPUTERNAME") {
            if !name.trim().is_empty() {
                parts.push(name.trim().to_string());
            }
        }
    }
    if parts.is_empty() {
        parts.push("unknown-host".to_string());
    }

    let mut hasher = Sha256::new();
    hasher.update(b"glockyton-hwid-v2:");
    hasher.update(parts.join("|").as_bytes());
    hex::encode(hasher.finalize())
}

fn generate_nonce() -> Result<String, LicenseError> {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf)
        .map_err(|e| LicenseError::Network(format!("RNG error: {e}")))?;
    Ok(hex::encode(buf))
}

fn verify_ed25519_sig(
    payload_str: &str,
    signature_hex: &str,
    verifying_key: &VerifyingKey,
) -> Result<(), LicenseError> {
    let sig_bytes = hex::decode(signature_hex.trim())
        .map_err(|_| LicenseError::Rejected("Invalid server signature format.".into()))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| LicenseError::Rejected("Invalid signature length.".into()))?;
    let signature = Signature::from_bytes(&sig_arr);

    verifying_key
        .verify_strict(payload_str.as_bytes(), &signature)
        .map_err(|_| LicenseError::Rejected("Server signature verification failed.".into()))
}

fn verify_payload_with_key(
    payload_str: &str,
    signature_hex: &str,
    expected_hwid: &str,
    expected_nonce: &str,
    verifying_key: &VerifyingKey,
) -> Result<LicenseSession, LicenseError> {
    verify_ed25519_sig(payload_str, signature_hex, verifying_key)?;

    let payload: SignedPayload = serde_json::from_str(payload_str)
        .map_err(|_| LicenseError::Rejected("Invalid signed auth payload.".into()))?;

    if payload.hwid != expected_hwid {
        return Err(LicenseError::Rejected("Device mismatch in auth response.".into()));
    }
    if payload.nonce != expected_nonce {
        return Err(LicenseError::Rejected("Nonce mismatch in auth response.".into()));
    }
    if payload.lease_expires_at <= payload.server_time {
        return Err(LicenseError::Rejected("Server lease invalid.".into()));
    }
    if let Some(exp) = payload.expires_at {
        if exp <= payload.server_time {
            return Err(LicenseError::Rejected("Your subscription has expired.".into()));
        }
    }

    Ok(LicenseSession {
        username: payload.username,
        tier: payload.tier,
        tier_label: payload.tier_label,
        max_elo: payload.max_elo.clamp(MIN_ELO, MAX_ELO),
        max_movetime_ms: payload.max_movetime_ms.clamp(15, 3000),
        allow_auto_detect: payload.allow_auto_detect,
        expires_at: payload.expires_at,
        lease_expires_at: payload.lease_expires_at,
        server_time: payload.server_time,
        session_id: payload.session_id,
        verified_at: Instant::now(),
        raw_payload: payload_str.to_string(),
        raw_signature: signature_hex.to_string(),
        verified_nonce: expected_nonce.to_string(),
    })
}

fn build_direct_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .new_agent()
}

pub fn login_account_online(
    username: &str,
    password: &str,
) -> Result<(LicenseSession, String), LicenseError> {
    if is_environment_tampered_strict() {
        return Err(LicenseError::Rejected("Security environment violation detected.".into()));
    }
    let uname = username.trim();
    if uname.is_empty() || password.is_empty() {
        return Err(LicenseError::Rejected("Enter your username and password.".into()));
    }
    let hwid = compute_hwid();
    let nonce = generate_nonce()?;
    let verifying_key = reconstruct_verifying_key()?;
    let mut url = decode_url(&URL_LOGIN_ENC, 0x5A);

    let req_body = Zeroizing::new(
        serde_json::json!({
            "username": uname,
            "password": password,
            "hwid": hwid,
            "nonce": nonce,
            "app_version": env!("CARGO_PKG_VERSION"),
        })
        .to_string(),
    );

    let agent = build_direct_agent();
    let resp_res = agent
        .post(&url)
        .header("User-Agent", "GlockytonExternal/1.0")
        .header("Content-Type", "application/json")
        .send(req_body.as_str());
    drop(req_body);
    url.zeroize();

    let mut resp = resp_res.map_err(|e| LicenseError::Network(format!("Connection failed: {e}")))?;
    let status = resp.status().as_u16();
    let body_text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| LicenseError::Network(format!("Failed reading server response: {e}")))?;
    let parsed: ServerAuthResponse = serde_json::from_str(&body_text)
        .map_err(|e| LicenseError::Network(format!("Invalid server response: {e}")))?;

    if !parsed.ok || status >= 400 {
        let msg = parsed
            .error
            .unwrap_or_else(|| format!("Sign in failed (HTTP {status})."));
        if status == 400 || status == 401 || status == 403 || status == 404 {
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
    let session_token = parsed
        .session_token
        .ok_or_else(|| LicenseError::Rejected("Missing session token.".into()))?;

    let session = verify_payload_with_key(&payload_str, &sig_hex, &hwid, &nonce, &verifying_key)?;
    Ok((session, session_token))
}

pub fn refresh_session_online(
    username: &str,
    session_token: &str,
    session_id: &str,
) -> Result<LicenseSession, LicenseError> {
    if is_environment_tampered_strict() {
        return Err(LicenseError::Rejected("Security environment violation detected.".into()));
    }
    let hwid = compute_hwid();
    let nonce = generate_nonce()?;
    let verifying_key = reconstruct_verifying_key()?;
    let mut url = decode_url(&URL_REFRESH_ENC, 0x73);

    let req_body = Zeroizing::new(
        serde_json::json!({
            "username": username.trim(),
            "session_token": session_token.trim(),
            "session_id": session_id.trim(),
            "hwid": hwid,
            "nonce": nonce,
        })
        .to_string(),
    );

    let agent = build_direct_agent();
    let resp_res = agent
        .post(&url)
        .header("User-Agent", "GlockytonExternal/1.0")
        .header("Content-Type", "application/json")
        .send(req_body.as_str());
    drop(req_body);
    url.zeroize();

    let mut resp = resp_res.map_err(|e| LicenseError::Network(format!("Connection failed: {e}")))?;
    let status = resp.status().as_u16();
    let body_text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| LicenseError::Network(format!("Failed reading server response: {e}")))?;
    let parsed: ServerAuthResponse = serde_json::from_str(&body_text)
        .map_err(|e| LicenseError::Network(format!("Invalid server response: {e}")))?;

    if !parsed.ok || status >= 400 {
        let msg = parsed
            .error
            .unwrap_or_else(|| format!("Session refresh failed (HTTP {status})."));
        if status == 400 || status == 401 || status == 403 || status == 404 {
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

    verify_payload_with_key(&payload_str, &sig_hex, &hwid, &nonce, &verifying_key)
}

pub fn fetch_paid_openings_online(
    username: &str,
    session_token: &str,
    session_id: &str,
) -> Result<Vec<RuntimeOpening>, LicenseError> {
    if is_environment_tampered_strict() {
        return Err(LicenseError::Rejected("Security environment violation detected.".into()));
    }
    let hwid = compute_hwid();
    let nonce = generate_nonce()?;
    let verifying_key = reconstruct_verifying_key()?;
    let mut url = decode_url(&URL_BOOK_ENC, 0xA5);

    let req_body = Zeroizing::new(
        serde_json::json!({
            "username": username.trim(),
            "session_token": session_token.trim(),
            "session_id": session_id.trim(),
            "hwid": hwid,
            "nonce": nonce,
        })
        .to_string(),
    );

    let agent = build_direct_agent();
    let resp_res = agent
        .post(&url)
        .header("User-Agent", "GlockytonExternal/1.0")
        .header("Content-Type", "application/json")
        .send(req_body.as_str());
    drop(req_body);
    url.zeroize();

    let mut resp = resp_res.map_err(|e| LicenseError::Network(format!("Connection failed: {e}")))?;
    let status = resp.status().as_u16();
    let body_text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| LicenseError::Network(format!("Failed reading book response: {e}")))?;
    let parsed: ServerAuthResponse = serde_json::from_str(&body_text)
        .map_err(|e| LicenseError::Network(format!("Invalid book response: {e}")))?;

    if !parsed.ok || status >= 400 {
        let msg = parsed
            .error
            .unwrap_or_else(|| format!("Opening book fetch failed (HTTP {status})."));
        if status == 400 || status == 401 || status == 403 || status == 404 {
            return Err(LicenseError::Rejected(msg));
        }
        return Err(LicenseError::Network(msg));
    }

    let payload_str = parsed
        .payload
        .ok_or_else(|| LicenseError::Rejected("Missing signed book payload.".into()))?;
    let sig_hex = parsed
        .signature
        .ok_or_else(|| LicenseError::Rejected("Missing book signature.".into()))?;

    verify_ed25519_sig(&payload_str, &sig_hex, &verifying_key)?;
    let book_payload: SignedBookPayload = serde_json::from_str(&payload_str)
        .map_err(|_| LicenseError::Rejected("Invalid signed book payload.".into()))?;

    if book_payload.hwid != hwid || book_payload.nonce != nonce || book_payload.server_time <= 0 {
        return Err(LicenseError::Rejected("Opening book verification mismatch.".into()));
    }

    let mut list = vec![engine_best_opening()];
    list.extend(book_payload.openings);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn test_obfuscated_key_and_urls_decode() {
        assert!(reconstruct_verifying_key().is_ok());
        assert_eq!(
            decode_url(&URL_LOGIN_ENC, 0x5A),
            "https://glockyton.cc/api/v1/auth/login"
        );
        assert_eq!(
            decode_url(&URL_REFRESH_ENC, 0x73),
            "https://glockyton.cc/api/v1/auth/refresh"
        );
        assert_eq!(
            decode_url(&URL_BOOK_ENC, 0xA5),
            "https://glockyton.cc/api/v1/openings/book"
        );
    }

    #[test]
    fn test_signed_payload_verification_and_tamper_rejection() {
        let seed = [7u8; 32];
        let sk = SigningKey::from_bytes(&seed);
        let vk = sk.verifying_key();
        let hwid = "a".repeat(64);
        let nonce = "0123456789abcdef0123456789abcdef";
        let payload = serde_json::json!({
            "username": "testuser",
            "tier": "lite_1d",
            "tier_label": "1-Day Lite",
            "max_elo": 1600,
            "max_movetime_ms": 1000,
            "allow_auto_detect": false,
            "expires_at": 2_000_000_000i64,
            "lease_expires_at": 1_700_000_360i64,
            "server_time": 1_700_000_000i64,
            "hwid": hwid,
            "session_id": "deadbeefdeadbeefdeadbeefdeadbeef",
            "nonce": nonce,
        })
        .to_string();

        let sig_hex = hex::encode(sk.sign(payload.as_bytes()).to_bytes());
        let session =
            verify_payload_with_key(&payload, &sig_hex, &hwid, nonce, &vk).expect("valid");
        assert_eq!(session.username, "testuser");
        assert_eq!(session.tier, "lite_1d");
        assert_eq!(session.max_elo, 1600);
        assert_eq!(session.max_movetime_ms, 1000);
        assert!(!session.allow_auto_detect);
        assert!(session.matches_verified(&session));

        let mut mutated = session.clone();
        mutated.max_elo = 3190;
        assert!(!mutated.matches_verified(&session));

        let tampered = payload.replace("1600", "3190");
        assert!(matches!(
            verify_payload_with_key(&tampered, &sig_hex, &hwid, nonce, &vk),
            Err(LicenseError::Rejected(_))
        ));

        assert!(matches!(
            verify_payload_with_key(&payload, &sig_hex, &hwid, "deadbeefdeadbeef", &vk),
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

    #[cfg(windows)]
    #[test]
    fn test_dpapi_session_roundtrip() {
        let secret = br#"{"username":"alice","session_token":"tok123","session_id":"sid456"}"#;
        let ct = dpapi_protect(secret).expect("dpapi protect");
        assert_ne!(ct.as_slice(), secret);
        assert!(!String::from_utf8_lossy(&ct).contains("tok123"));
        let pt = dpapi_unprotect(&ct).expect("dpapi unprotect");
        assert_eq!(pt.as_slice(), secret);
    }
}
