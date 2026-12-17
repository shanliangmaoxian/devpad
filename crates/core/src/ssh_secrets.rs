//! SSH 服务器密码的本地加密存储。
//!
//! 密码用 AES-256-GCM 加密后写入应用配置目录的 `secrets.json`，每次保存使用随机 nonce；
//! 加密密钥是首次保存时生成的 32 字节随机密钥，保存在同目录的 `secrets.key`。
//! 两个文件的权限都会收紧到 `0600`（仅当前用户可读写），且 `secrets.json` 中不出现明文。
//!
//! 安全边界：密钥与密文放在同一台机器上，能防的是“直接打开文件看到密码”、误把 `secrets.json`
//! 发给别人或同步到云端；**无法防住以当前用户身份运行的恶意进程**（它可以同时读取 `secrets.key`）。
//! 需要更强的保护时，把这一层替换为系统钥匙串实现即可，调用方接口保持不变（见 TODO.md）。

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, Generate, KeyInit, Nonce, Payload};
use aes_gcm::{Aes256Gcm, Key};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// 加密时附加认证的数据，绑定文件格式版本，防止密文被跨版本/跨用途挪用。
const AAD: &[u8] = b"devpad-ssh-secrets:v1";
const FORMAT_VERSION: u32 = 1;

/// 连接 ID → 服务器登录密码。序列化为一个扁平的 JSON 对象后再整体加密。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretStore {
    entries: BTreeMap<String, String>,
}

/// `secrets.json` 的落盘格式：只包含 nonce 与密文。
#[derive(Debug, Serialize, Deserialize)]
struct Envelope {
    version: u32,
    nonce: String,
    ciphertext: String,
}

/// 与数据文件同目录的密钥文件：`secrets.json` → `secrets.key`。
fn key_path(data_path: &Path) -> PathBuf {
    data_path.with_extension("key")
}

impl SecretStore {
    /// 从磁盘加载并解密；文件不存在或为空时返回空表。
    ///
    /// 兼容早期版本的明文 `secrets.json`（纯 JSON 对象）：可以读出，下次保存时会自动加密。
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        harden_permissions(path);
        let text = fs::read_to_string(path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }

        // 优先按加密格式解析
        if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
            if env.version != FORMAT_VERSION {
                return Err(Error::Other(format!(
                    "不支持的密码文件版本: {}",
                    env.version
                )));
            }
            let plaintext = decrypt(path, &env)?;
            return serde_json::from_slice(&plaintext)
                .map_err(|e| Error::Other(format!("密码文件内容解析失败: {e}")));
        }

        // 兼容旧版明文文件
        serde_json::from_str(&text).map_err(|e| Error::Other(format!("密码文件解析失败: {e}")))
    }

    /// 加密后原子写入：先写同目录临时文件（`0600`）再 rename，避免崩溃留下半截文件。
    /// 密钥文件不存在时先生成随机密钥。
    pub fn save(&self, path: &Path) -> Result<()> {
        let key = load_or_create_key(&key_path(path))?;
        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|_| Error::Other("初始化密码加密器失败".into()))?;
        let nonce = Nonce::<Aes256Gcm>::generate();
        let plaintext = serde_json::to_vec(&self.entries)
            .map_err(|e| Error::Other(format!("密码序列化失败: {e}")))?;
        let ciphertext = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &plaintext,
                    aad: AAD,
                },
            )
            .map_err(|_| Error::Other("加密密码失败".into()))?;

        let env = Envelope {
            version: FORMAT_VERSION,
            nonce: B64.encode(nonce.as_slice()),
            ciphertext: B64.encode(ciphertext),
        };
        let json = serde_json::to_string_pretty(&env)
            .map_err(|e| Error::Other(format!("密码文件序列化失败: {e}")))?;
        write_atomic(path, json.as_bytes())
    }

    pub fn get(&self, conn_id: &str) -> Option<&str> {
        self.entries.get(conn_id.trim()).map(String::as_str)
    }

    pub fn contains(&self, conn_id: &str) -> bool {
        self.entries.contains_key(conn_id.trim())
    }

    pub fn set(&mut self, conn_id: &str, password: &str) {
        self.entries
            .insert(conn_id.trim().to_string(), password.to_string());
    }

    pub fn remove(&mut self, conn_id: &str) -> bool {
        self.entries.remove(conn_id.trim()).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn decrypt(data_path: &Path, env: &Envelope) -> Result<Vec<u8>> {
    let key = load_key(&key_path(data_path))?;
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|_| Error::Other("初始化密码解密器失败".into()))?;
    let nonce_bytes = B64
        .decode(&env.nonce)
        .map_err(|e| Error::Other(format!("密码文件 nonce 损坏: {e}")))?;
    let nonce = Nonce::<Aes256Gcm>::try_from(nonce_bytes.as_slice())
        .map_err(|_| Error::Other("密码文件 nonce 长度不正确".into()))?;
    let ciphertext = B64
        .decode(&env.ciphertext)
        .map_err(|e| Error::Other(format!("密码文件密文损坏: {e}")))?;
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: &ciphertext,
                aad: AAD,
            },
        )
        .map_err(|_| Error::Other("密码文件解密失败（密钥不匹配或文件已损坏）".into()))
}

fn load_key(path: &Path) -> Result<[u8; 32]> {
    if !path.exists() {
        return Err(Error::Other(
            "缺少密码密钥文件 secrets.key，无法解密已保存的密码".into(),
        ));
    }
    harden_permissions(path);
    let text = fs::read_to_string(path)?;
    let bytes = B64
        .decode(text.trim())
        .map_err(|e| Error::Other(format!("密钥文件损坏: {e}")))?;
    bytes
        .try_into()
        .map_err(|_| Error::Other("密钥文件长度不正确".into()))
}

fn load_or_create_key(path: &Path) -> Result<[u8; 32]> {
    if path.exists() {
        return load_key(path);
    }
    let key = Key::<Aes256Gcm>::generate();
    let bytes: [u8; 32] = key
        .as_slice()
        .try_into()
        .map_err(|_| Error::Other("生成密钥失败".into()))?;
    write_atomic(path, B64.encode(bytes).as_bytes())?;
    Ok(bytes)
}

/// 原子写入并收紧权限到 `0600`。
fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("dat")
        .to_string();
    let tmp = path.with_extension(format!("{ext}.tmp"));
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    harden_permissions(&tmp);
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    if fs::rename(&tmp, path).is_err() {
        // 某些平台不允许 rename 覆盖已存在文件，退回直接写入
        let _ = fs::remove_file(&tmp);
        fs::write(path, data)?;
    }
    harden_permissions(path);
    Ok(())
}

/// Unix 上把文件权限收紧到 `0600`（只允许当前用户读写）。
fn harden_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devpad-secrets-test-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("secrets.json")
    }

    #[test]
    fn load_missing_file_returns_empty() {
        let path = temp_file("missing");
        let store = SecretStore::load(&path).unwrap();
        assert!(store.is_empty());
        assert_eq!(store.get("c1"), None);
    }

    #[test]
    fn save_and_load_roundtrip_is_encrypted() {
        let path = temp_file("roundtrip");
        let secret = "p@ss w'ord \"$x\" -leading";
        let mut store = SecretStore::default();
        store.set("c1", secret);
        store.set(" c2 ", "root-pass");
        store.save(&path).unwrap();

        // 落盘文件不应包含明文密码
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains(secret), "secrets.json 不应包含明文密码");
        assert!(!raw.contains("root-pass"));
        assert!(raw.contains("ciphertext"));
        assert!(key_path(&path).exists(), "应生成 secrets.key");

        let loaded = SecretStore::load(&path).unwrap();
        assert_eq!(loaded.get("c1"), Some(secret));
        assert_eq!(loaded.get("c2"), Some("root-pass"));
        assert!(loaded.contains("c1"));
        assert_eq!(loaded.get("missing"), None);
    }

    #[test]
    fn remove_and_overwrite() {
        let path = temp_file("remove");
        let mut store = SecretStore::default();
        store.set("c1", "old");
        store.set("c2", "keep");
        store.save(&path).unwrap();

        let mut loaded = SecretStore::load(&path).unwrap();
        loaded.set("c1", "new");
        assert!(loaded.remove("c2"));
        assert!(!loaded.remove("c2"));
        loaded.save(&path).unwrap();

        let again = SecretStore::load(&path).unwrap();
        assert_eq!(again.get("c1"), Some("new"));
        assert_eq!(again.get("c2"), None);
    }

    #[test]
    fn wrong_or_missing_key_fails_to_decrypt() {
        let path = temp_file("wrongkey");
        let mut store = SecretStore::default();
        store.set("c1", "secret");
        store.save(&path).unwrap();

        // 密钥被替换成另一把合法密钥
        let other = temp_file("otherkey");
        let mut other_store = SecretStore::default();
        other_store.set("x", "y");
        other_store.save(&other).unwrap();
        fs::copy(key_path(&other), key_path(&path)).unwrap();
        assert!(SecretStore::load(&path).is_err());

        // 密钥丢失
        fs::remove_file(key_path(&path)).unwrap();
        assert!(SecretStore::load(&path).is_err());
    }

    #[test]
    fn tampered_ciphertext_fails_authentication() {
        let path = temp_file("tamper");
        let mut store = SecretStore::default();
        store.set("c1", "secret");
        store.save(&path).unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let mut env: Envelope = serde_json::from_str(&raw).unwrap();
        let mut bytes = B64.decode(&env.ciphertext).unwrap();
        bytes[0] ^= 0x01;
        env.ciphertext = B64.encode(bytes);
        fs::write(&path, serde_json::to_string(&env).unwrap()).unwrap();
        assert!(SecretStore::load(&path).is_err());
    }

    #[test]
    fn reads_legacy_plaintext_file() {
        let path = temp_file("legacy");
        fs::write(&path, r#"{"c1":"legacy-pass"}"#).unwrap();
        let store = SecretStore::load(&path).unwrap();
        assert_eq!(store.get("c1"), Some("legacy-pass"));

        // 再次保存后自动变成密文
        store.save(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("legacy-pass"));
        assert_eq!(
            SecretStore::load(&path).unwrap().get("c1"),
            Some("legacy-pass")
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_permissions_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let path = temp_file("perms");
        let mut store = SecretStore::default();
        store.set("c1", "secret");
        store.save(&path).unwrap();

        for p in [&path, &key_path(&path)] {
            let mode = fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{} 的权限应为 0600", p.display());
        }

        // 被手动放宽权限后，再次加载会收紧
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(key_path(&path), fs::Permissions::from_mode(0o644)).unwrap();
        let _ = SecretStore::load(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(key_path(&path)).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn load_corrupt_file_reports_error() {
        let path = temp_file("corrupt");
        fs::write(&path, "{ not json").unwrap();
        assert!(SecretStore::load(&path).is_err());
    }
}
