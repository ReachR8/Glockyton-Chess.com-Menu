use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const TEMPLATE_NAMES: [&str; 14] = [
    "wP",
    "wN",
    "wB",
    "wR",
    "wQ",
    "wK",
    "bP",
    "bN",
    "bB",
    "bR",
    "bQ",
    "bK",
    "empty_light",
    "empty_dark",
];

fn derive_bytes(label: &[u8], seed: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(label);
    h.update(seed);
    h.finalize().into()
}

fn encrypt_asset(master_key: &[u8; 32], asset_id: &str, plaintext: &[u8]) -> ([u8; 16], [u8; 32], Vec<u8>) {
    let nonce_full = derive_bytes(b"glk-asset-nonce:", &[master_key.as_slice(), asset_id.as_bytes()].concat());
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&nonce_full[..16]);

    let mut out = Vec::with_capacity(plaintext.len());
    let mut counter: u32 = 0;
    let mut offset = 0usize;
    while offset < plaintext.len() {
        let mut h = Sha256::new();
        h.update(b"glk-ctr-v1:");
        h.update(master_key);
        h.update(nonce);
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        let take = (plaintext.len() - offset).min(32);
        for i in 0..take {
            out.push(plaintext[offset + i] ^ block[i]);
        }
        offset += take;
        counter = counter.wrapping_add(1);
    }

    let mut mac_h = Sha256::new();
    mac_h.update(b"glk-mac-v1:");
    mac_h.update(master_key);
    mac_h.update(nonce);
    mac_h.update(asset_id.as_bytes());
    mac_h.update(plaintext);
    let mac: [u8; 32] = mac_h.finalize().into();

    (nonce, mac, out)
}

fn format_byte_slice(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 4 + 4);
    s.push('&');
    s.push('[');
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&b.to_string());
    }
    s.push(']');
    s
}

fn main() {
    println!("cargo:rerun-if-changed=assets/templates");
    println!("cargo:rerun-if-changed=assets/menu_bg.jpg");
    println!("cargo:rerun-if-changed=assets/app_icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/app_icon.ico");
        res.compile().expect("compile Windows icon resource");
    }

    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    let root = Path::new(&manifest_dir);

    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let mut seed_hasher = Sha256::new();
    seed_hasher.update(b"glk-vault-build-v1:");
    seed_hasher.update(now_nanos.to_le_bytes());
    seed_hasher.update(std::process::id().to_le_bytes());

    let mut template_blobs: Vec<(&str, Vec<u8>)> = Vec::with_capacity(TEMPLATE_NAMES.len());
    for name in TEMPLATE_NAMES {
        let p = root.join("assets").join("templates").join(format!("{name}.png"));
        println!("cargo:rerun-if-changed={}", p.display());
        let data = fs::read(&p).unwrap_or_else(|e| panic!("Missing template {}: {e}", p.display()));
        seed_hasher.update(name.as_bytes());
        seed_hasher.update(&(data.len() as u64).to_le_bytes());
        template_blobs.push((name, data));
    }

    let bg_path = root.join("assets").join("menu_bg.jpg");
    let bg_bytes = if bg_path.is_file() {
        let data = fs::read(&bg_path).expect("read assets/menu_bg.jpg");
        seed_hasher.update(b"menu_bg");
        seed_hasher.update(&(data.len() as u64).to_le_bytes());
        Some(data)
    } else {
        None
    };

    let seed: [u8; 32] = seed_hasher.finalize().into();
    let master_key = derive_bytes(b"glk-master:", &seed);
    let mask_full = derive_bytes(b"glk-mask:", &seed);

    let mut key_a = [0u8; 16];
    let mut mask_a = [0u8; 16];
    let mut key_b = [0u8; 16];
    let mut mask_b = [0u8; 16];
    for i in 0..16 {
        mask_a[i] = mask_full[i];
        key_a[i] = master_key[i] ^ mask_a[i];
        mask_b[i] = mask_full[i + 16];
        key_b[i] = master_key[i + 16] ^ mask_b[i];
    }

    let mut out = fs::File::create(Path::new(&out_dir).join("vault_assets.rs"))
        .expect("create vault_assets.rs");

    writeln!(out, "pub struct EncryptedAsset {{").unwrap();
    writeln!(out, "    pub id: &'static str,").unwrap();
    writeln!(out, "    pub nonce: [u8; 16],").unwrap();
    writeln!(out, "    pub mac: [u8; 32],").unwrap();
    writeln!(out, "    pub data: &'static [u8],").unwrap();
    writeln!(out, "}}").unwrap();

    writeln!(out, "pub const VAULT_KEY_A: [u8; 16] = {:?};", key_a).unwrap();
    writeln!(out, "pub const VAULT_MASK_A: [u8; 16] = {:?};", mask_a).unwrap();
    writeln!(out, "pub const VAULT_KEY_B: [u8; 16] = {:?};", key_b).unwrap();
    writeln!(out, "pub const VAULT_MASK_B: [u8; 16] = {:?};", mask_b).unwrap();

    writeln!(out, "pub const ENCRYPTED_TEMPLATES: &[EncryptedAsset] = &[").unwrap();
    for (name, data) in &template_blobs {
        let (nonce, mac, enc) = encrypt_asset(&master_key, name, data);
        writeln!(
            out,
            "    EncryptedAsset {{ id: {:?}, nonce: {:?}, mac: {:?}, data: {} }},",
            name,
            nonce,
            mac,
            format_byte_slice(&enc)
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();

    if let Some(bg) = bg_bytes {
        let (nonce, mac, enc) = encrypt_asset(&master_key, "menu_bg", &bg);
        writeln!(
            out,
            "pub const ENCRYPTED_MENU_BG: Option<EncryptedAsset> = Some(EncryptedAsset {{ id: \"menu_bg\", nonce: {:?}, mac: {:?}, data: {} }});",
            nonce,
            mac,
            format_byte_slice(&enc)
        )
        .unwrap();
    } else {
        writeln!(out, "pub const ENCRYPTED_MENU_BG: Option<EncryptedAsset> = None;").unwrap();
    }
}
