use sha2::{Digest, Sha256};
use zeroize::Zeroize;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/vault_assets.rs"));
}

#[inline(never)]
fn reconstruct_master_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    let ka = std::hint::black_box(generated::VAULT_KEY_A);
    let ma = std::hint::black_box(generated::VAULT_MASK_A);
    let kb = std::hint::black_box(generated::VAULT_KEY_B);
    let mb = std::hint::black_box(generated::VAULT_MASK_B);
    for i in 0..16 {
        key[i] = std::hint::black_box(ka[i]) ^ std::hint::black_box(ma[i]);
        key[i + 16] = std::hint::black_box(kb[i]) ^ std::hint::black_box(mb[i]);
    }
    key
}

fn decrypt_asset(asset: &generated::EncryptedAsset) -> Option<Vec<u8>> {
    let mut master_key = reconstruct_master_key();
    let mut out = Vec::with_capacity(asset.data.len());
    let mut counter: u32 = 0;
    let mut offset = 0usize;

    while offset < asset.data.len() {
        let mut h = Sha256::new();
        h.update(b"glk-ctr-v1:");
        h.update(master_key);
        h.update(asset.nonce);
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        let take = (asset.data.len() - offset).min(32);
        for i in 0..take {
            out.push(asset.data[offset + i] ^ block[i]);
        }
        offset += take;
        counter = counter.wrapping_add(1);
    }

    let mut mac_h = Sha256::new();
    mac_h.update(b"glk-mac-v1:");
    mac_h.update(master_key);
    mac_h.update(asset.nonce);
    mac_h.update(asset.id.as_bytes());
    mac_h.update(&out);
    let mac = mac_h.finalize();
    master_key.zeroize();

    let mac_ok = mac
        .as_slice()
        .iter()
        .zip(asset.mac.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0;
    if !mac_ok {
        out.zeroize();
        return None;
    }
    Some(out)
}

pub fn decrypt_template_png(name: &str) -> Option<Vec<u8>> {
    let asset = generated::ENCRYPTED_TEMPLATES.iter().find(|a| a.id == name)?;
    decrypt_asset(asset)
}

pub fn decrypt_menu_bg() -> Option<Vec<u8>> {
    let asset = generated::ENCRYPTED_MENU_BG.as_ref()?;
    decrypt_asset(asset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_embedded_templates_decrypt_valid_png() {
        let names = [
            "wP", "wN", "wB", "wR", "wQ", "wK",
            "bP", "bN", "bB", "bR", "bQ", "bK",
            "empty_light", "empty_dark",
        ];
        for name in names {
            let mut png = decrypt_template_png(name).expect("template should decrypt");
            assert!(png.len() > 8);
            assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n", "valid PNG header for {name}");
            png.zeroize();
        }
    }
}
