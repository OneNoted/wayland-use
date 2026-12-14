use crate::script::limit;
use anyhow::{Context, Result, bail, ensure};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInOut};
use clap::Args;
use rustix::process::{Resource, getuid};
use serde::{Deserialize, Serialize};
use std::{
    ffi::CStr,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use wayland_use::private_file;
use zeroize::Zeroizing;

const BLOCK: usize = 4096;
const KEY: usize = 32;
const NONCE: usize = 24;
const TAG: usize = 16;

#[derive(Args)]
pub struct Seal {
    #[arg(value_name = "FILE", help = "New sealed file. The filename stem is the grant name")]
    path: PathBuf,
    #[arg(long, value_name = "DIR", help = "Separate private directory for key material")]
    keys: PathBuf,
    #[arg(long, value_name = "CLASS", help = "Exact app from wayland-use windows")]
    app: String,
    #[arg(long, value_name = "NAME", help = "Exact accessible password field name")]
    field: String,
}

#[derive(Args, Clone, Default)]
pub struct Grants {
    #[arg(
        long = "secret",
        value_name = "FILE",
        requires = "keys",
        help = "Grant a sealed file to one window. Repeatable"
    )]
    paths: Vec<PathBuf>,
    #[arg(
        long,
        value_name = "DIR",
        requires = "paths",
        help = "Private directory containing the matching keys"
    )]
    keys: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u8,
    name: String,
    app: String,
    field: String,
}

fn name(path: &Path) -> Result<&str> {
    let s = path.file_stem().and_then(|s| s.to_str()).context("Expected a secret filename")?;
    ensure!(
        (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "Use letters, digits, hyphens or underscores for the secret name"
    );
    Ok(s)
}

fn key_file(keys: &Path, name: &str) -> Result<PathBuf> {
    let st = fs::symlink_metadata(keys)?;
    ensure!(
        st.is_dir() && st.uid() == getuid().as_raw() && st.mode() & 0o077 == 0,
        "Use a private key directory (0700)"
    );
    Ok(keys.join(format!("{name}.key")))
}

fn load(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let st = file.metadata()?;
    ensure!(
        st.is_file() && st.nlink() == 1 && st.uid() == getuid().as_raw() && st.mode() & 0o077 == 0,
        "Expected an owned, private secret file (0600)"
    );
    ensure!(st.len() <= 8192, "Invalid secret size");
    let mut data = Zeroizing::new(vec![0; st.len() as usize]);
    (&file).read_exact(&mut data)?;
    Ok(data)
}

fn random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|_| anyhow::anyhow!("System randomness unavailable"))
}

impl Seal {
    pub fn create(self) -> Result<()> {
        limit(Resource::Core, 0)?;
        let value = if io::stdin().is_terminal() {
            Zeroizing::new(rpassword::prompt_password("Value: ")?)
        } else {
            let mut s = Zeroizing::new(String::with_capacity(BLOCK + 2));
            io::stdin().take((BLOCK + 2) as u64).read_to_string(&mut s)?;
            if s.ends_with('\n') {
                s.pop();
                if s.ends_with('\r') {
                    s.pop();
                }
            }
            s
        };
        self.seal(&value)
    }

    fn seal(&self, value: &str) -> Result<()> {
        ensure!(
            !value.is_empty() && value.len() < BLOCK && !value.contains('\0'),
            "Expected 1 to 4095 bytes without NUL"
        );
        let name = name(&self.path)?;
        for s in [&self.app, &self.field] {
            ensure!((1..=256).contains(&s.len()) && !s.chars().any(char::is_control), "Invalid app or field");
        }
        let header = serde_json::to_vec(&Header {
            version: 1,
            name: name.into(),
            app: self.app.clone(),
            field: self.field.clone(),
        })?;
        let mut keys = Zeroizing::new(vec![0; KEY + BLOCK + TAG]);
        let mut nonce = [0; NONCE];
        random(&mut keys)?;
        random(&mut nonce)?;
        let (key, pad) = keys.split_at(KEY);
        let mut body = Zeroizing::new(vec![0; BLOCK + TAG]);
        body.truncate(BLOCK);
        body[..value.len()].copy_from_slice(value.as_bytes());
        XChaCha20Poly1305::new(key.try_into()?)
            .encrypt_in_place((&nonce).into(), &header, &mut *body)
            .map_err(|_| anyhow::anyhow!("Cannot seal secret"))?;
        for (byte, mask) in body.iter_mut().zip(pad) {
            *byte ^= mask;
        }
        if !self.keys.try_exists()? {
            DirBuilder::new().mode(0o700).create(&self.keys)?;
        }
        let key_path = key_file(&self.keys, name)?;
        let mut key = private_file(&key_path).context("Use a new key name")?;
        let result = (|| -> Result<()> {
            key.write_all(&keys)?;
            key.sync_all()?;
            let mut out = private_file(&self.path).context("Use a new sealed file")?;
            let bytes = [&header[..], b"\n", &nonce, &body].concat();
            if let Err(e) = out.write_all(&bytes).and_then(|_| out.sync_all()) {
                let _ = fs::remove_file(&self.path);
                return Err(e.into());
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(key_path);
        }
        result
    }
}

pub struct Secret {
    pub field: String,
    bytes: Zeroizing<Vec<u8>>,
}

impl Secret {
    pub fn value(&self) -> &CStr {
        CStr::from_bytes_until_nul(&self.bytes).expect("Validated secret")
    }
}

impl Grants {
    pub fn enabled(&self) -> bool {
        !self.paths.is_empty()
    }

    pub fn validate(&self, ids: &[String]) -> Result<()> {
        if !self.enabled() {
            return Ok(());
        }
        ensure!(ids.len() == 1, "Secret grants require exactly one --allow-window");
        let mut names = std::collections::HashSet::new();
        for path in &self.paths {
            ensure!(names.insert(name(path)?), "Duplicate secret name");
        }
        limit(Resource::Core, 0)?;
        Ok(())
    }

    pub fn get(&self, alias: &str, app: &str) -> Result<Secret> {
        let Some(path) = self.paths.iter().find(|p| name(p).ok() == Some(alias)) else {
            bail!("Secret outside the grant")
        };
        let keys = key_file(self.keys.as_deref().context("Missing keys")?, alias)?;
        let record = load(path)?;
        let material = load(&keys)?;
        let invalid = "Invalid sealed secret or key";
        ensure!(material.len() == KEY + BLOCK + TAG, invalid);
        let split = record.iter().position(|&b| b == b'\n').context(invalid)?;
        let (header, data) = record.split_at(split);
        ensure!(data.len() == 1 + NONCE + BLOCK + TAG, invalid);
        let (nonce, ciphertext) = data[1..].split_at(NONCE);
        let (key, pad) = material.split_at(KEY);
        let mut bytes = Zeroizing::new(ciphertext.to_vec());
        for (byte, mask) in bytes.iter_mut().zip(pad) {
            *byte ^= mask;
        }
        XChaCha20Poly1305::new(key.try_into()?)
            .decrypt_in_place(nonce.try_into()?, header, &mut *bytes)
            .map_err(|_| anyhow::anyhow!(invalid))?;
        let scope: Header = serde_json::from_slice(header).context(invalid)?;
        ensure!(
            scope.version == 1 && scope.name == alias && scope.app == app,
            "Secret is bound to another app or name"
        );
        let plain = CStr::from_bytes_until_nul(&bytes).context(invalid)?;
        ensure!(
            !plain.is_empty()
                && plain.to_str().is_ok()
                && bytes[plain.to_bytes().len()..].iter().all(|&b| b == 0),
            invalid
        );
        Ok(Secret { field: scope.field, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::tempdir;

    fn fixture(root: &Path) -> (Seal, Grants) {
        let s = Seal {
            path: root.join("job.wu"),
            keys: root.join("other"),
            app: "fixture".into(),
            field: "Prívate \"field\"".into(),
        };
        let grants = Grants { paths: vec![s.path.clone()], keys: Some(s.keys.clone()) };
        (s, grants)
    }

    #[test]
    fn independent_shares_and_fixed_size() -> Result<()> {
        let a = tempdir()?;
        let b = tempdir()?;
        let (one, grants) = fixture(a.path());
        let (two, other) = fixture(b.path());
        let value = "A private synthetic value 🐢";
        one.seal(value)?;
        two.seal(&"x".repeat(BLOCK - 1))?;
        let replay = grants.get("job", "fixture")?;
        assert_eq!(replay.value().to_bytes(), value.as_bytes());
        assert_eq!(replay.field, one.field);
        assert!(grants.get("job", "different").is_err());
        assert!(grants.get("unknown", "fixture").is_err());
        assert_eq!(other.get("job", "fixture")?.value().to_bytes().len(), BLOCK - 1);
        for path in ["job.wu", "other/job.key"] {
            let x = load(&a.path().join(path))?;
            let y = load(&b.path().join(path))?;
            assert_eq!(x.len(), y.len());
            assert_ne!(x[..], y[..]);
            assert!(!x.windows(value.len()).any(|s| s == value.as_bytes()));
        }
        let mixed = Grants { paths: grants.paths, keys: other.keys };
        assert!(mixed.get("job", "fixture").is_err());
        Ok(())
    }

    #[test]
    fn data_and_key_tampering_is_rejected() -> Result<()> {
        let tmp = tempdir()?;
        let (s, g) = fixture(tmp.path());
        s.seal("test value")?;
        for path in [s.path.clone(), s.keys.join("job.key")] {
            let mut bytes = fs::read(&path)?;
            for i in [0, 20, 45, 128, bytes.len() - 1] {
                bytes[i] ^= 1;
                fs::write(&path, &bytes)?;
                assert!(g.get("job", "fixture").is_err());
                bytes[i] ^= 1;
            }
            fs::write(&path, &bytes)?;
            g.get("job", "fixture")?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(g.get("job", "fixture").is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    #[test]
    fn no_replacement_no_orphan_keys() -> Result<()> {
        let tmp = tempdir()?;
        let (s, g) = fixture(tmp.path());
        for v in ["", "a\0b", &"x".repeat(BLOCK)] {
            assert!(s.seal(v).is_err());
        }
        symlink("dest", &s.path)?;
        assert!(s.seal("test").is_err());
        assert!(!s.keys.join("job.key").exists());
        assert!(!tmp.path().join("dest").exists());
        fs::remove_file(&s.path)?;
        s.seal("first")?;
        assert!(s.seal("second").is_err());
        assert_eq!(g.get("job", "fixture")?.value().to_bytes(), b"first");
        Ok(())
    }
}
