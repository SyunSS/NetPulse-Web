use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ring::digest::{digest, SHA256};

pub const PROFILE_ROOT_DIR: &str = "login-browser-profiles";

pub fn normalize_platform_key(raw: &str) -> Option<String> {
    let key = raw.trim().to_ascii_lowercase();
    if key.is_empty() || key.len() > 32 {
        return None;
    }
    let safe = key.chars().all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '_'
            || character == '-'
    });
    safe.then_some(key)
}

fn hex_prefix(seed: &str, hex_len: usize) -> String {
    let digest = digest(&SHA256, seed.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest.as_ref() {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex.truncate(hex_len);
    hex
}

pub fn user_component(user_id: &str) -> String {
    format!("u-{}", hex_prefix(user_id, 32))
}

pub fn platform_component(platform_key: &str) -> String {
    match normalize_platform_key(platform_key) {
        Some(key) => key,
        None => format!("p-{}", hex_prefix(platform_key, 16)),
    }
}

pub fn profile_dir(secure_dir: &Path, user_id: &str, platform_key: &str) -> PathBuf {
    secure_dir
        .join(PROFILE_ROOT_DIR)
        .join(user_component(user_id))
        .join(platform_component(platform_key))
}

pub fn prepare_profile_dir(dir: &Path) -> io::Result<()> {
    create_private_dir(dir)
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        create_private_dir(parent)?;
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}
