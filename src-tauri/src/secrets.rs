//! Abstração de armazenamento seguro de segredos (refresh token, device_id).
//!
//! No desktop usa o cofre nativo do SO (`keyring` — Credential Manager,
//! Keychain, Secret Service). No mobile o `keyring` não tem suporte; os
//! segredos ficam na tabela `secrets` do SQLite privado do app (inacessível
//! a outros apps no sandbox do Android/iOS).

use crate::error::AppResult;

/// Interface de persistência de segredos chave→valor. Operações são síncronas
/// (adequadas para `spawn_blocking`); implementações devem ser `Send + Sync`.
pub trait SecretStore: Send + Sync {
    fn set(&self, key: &str, value: &str) -> AppResult<()>;
    fn get(&self, key: &str) -> AppResult<Option<String>>;
    fn delete(&self, key: &str) -> AppResult<()>;
}

// --- Desktop: keyring do SO ---

#[cfg(desktop)]
pub struct KeyringStore;

#[cfg(desktop)]
impl SecretStore for KeyringStore {
    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        keyring::Entry::new(crate::constants::KEYRING_SERVICE, key)?.set_password(value)?;
        Ok(())
    }

    fn get(&self, key: &str) -> AppResult<Option<String>> {
        match keyring::Entry::new(crate::constants::KEYRING_SERVICE, key)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        match keyring::Entry::new(crate::constants::KEYRING_SERVICE, key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

// --- Testes: HashMap em memória ---

/// `SecretStore` em memória para testes: guarda refresh token e device_id num
/// mapa, sem keyring nem SQLite. Compartilhado pelos testes de `auth`,
/// `device` e pelos cenários do `SyncEngine`.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemSecrets(std::sync::Mutex<std::collections::HashMap<String, String>>);

#[cfg(test)]
impl SecretStore for MemSecrets {
    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }

    fn get(&self, key: &str) -> AppResult<Option<String>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

// --- Mobile: tabela `secrets` no SQLite privado do app ---

/// Seals values with a key kept outside the app's data (Android Keystore).
/// `decrypt` fails when the key is gone, as after a restore on another device.
#[cfg(any(mobile, test))]
pub trait SecretCipher: Send + Sync {
    fn encrypt(&self, plain: &str) -> AppResult<String>;
    fn decrypt(&self, sealed: &str) -> AppResult<String>;
}

#[cfg(any(mobile, test))]
const SEALED_PREFIX: &str = "v1:";

#[cfg(any(mobile, test))]
pub struct SqliteSecretStore {
    db: crate::storage::db::Db,
    cipher: std::sync::Arc<dyn SecretCipher>,
}

#[cfg(any(mobile, test))]
impl SqliteSecretStore {
    pub fn new(db: crate::storage::db::Db, cipher: std::sync::Arc<dyn SecretCipher>) -> Self {
        Self { db, cipher }
    }

    fn read_raw(&self, key: &str) -> AppResult<Option<String>> {
        self.db.with_conn_blocking(|conn| {
            match conn.query_row(
                "SELECT value FROM secrets WHERE key = ?1",
                rusqlite::params![key],
                |row| row.get(0),
            ) {
                Ok(v) => Ok(Some(v)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.into()),
            }
        })
    }

    fn write_raw(&self, key: &str, value: &str) -> AppResult<()> {
        self.db.with_conn_blocking(|conn| {
            conn.execute(
                "INSERT OR REPLACE INTO secrets (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, value],
            )?;
            Ok(())
        })
    }
}

#[cfg(any(mobile, test))]
impl SecretStore for SqliteSecretStore {
    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        let sealed = self.cipher.encrypt(value)?;
        self.write_raw(key, &format!("{SEALED_PREFIX}{sealed}"))
    }

    fn get(&self, key: &str) -> AppResult<Option<String>> {
        let Some(stored) = self.read_raw(key)? else {
            return Ok(None);
        };
        let Some(sealed) = stored.strip_prefix(SEALED_PREFIX) else {
            // Written before encryption existed: keep it usable and seal it now.
            if let Err(err) = self.set(key, &stored) {
                tracing::warn!(key, error = %err, "could not encrypt a legacy secret");
            }
            return Ok(Some(stored));
        };
        match self.cipher.decrypt(sealed) {
            Ok(plain) => Ok(Some(plain)),
            Err(err) => {
                // Unreadable for good (key lost on restore, or corrupted): drop it so
                // the user signs in again and the device id is regenerated.
                tracing::warn!(key, error = %err, "discarding a secret that cannot be decrypted");
                if let Err(err) = self.delete(key) {
                    tracing::warn!(key, error = %err, "could not delete the unreadable secret");
                }
                Ok(None)
            }
        }
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        self.db.with_conn_blocking(|conn| {
            conn.execute("DELETE FROM secrets WHERE key = ?1", rusqlite::params![key])?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::auth::{StoredAuth, TokenStore};
    use crate::constants::{KEYRING_DEVICE_ID_KEY, KEYRING_GOOGLE_REFRESH_TOKEN_KEY};
    use crate::storage::db::Db;

    /// Reversible stand-in for the Keystore cipher; a different `key` cannot
    /// decrypt, like a Keystore key that did not survive a restore.
    struct FakeCipher {
        key: u8,
    }

    impl SecretCipher for FakeCipher {
        fn encrypt(&self, plain: &str) -> AppResult<String> {
            let body: String = plain
                .bytes()
                .map(|b| format!("{:02x}", b ^ self.key))
                .collect();
            Ok(format!("{:02x}{body}", self.key))
        }

        fn decrypt(&self, sealed: &str) -> AppResult<String> {
            let bytes = (0..sealed.len())
                .step_by(2)
                .map(|i| {
                    sealed
                        .get(i..i + 2)
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                })
                .collect::<Option<Vec<u8>>>()
                .filter(|b| !b.is_empty())
                .ok_or_else(|| crate::error::AppError::Other("corrupted".into()))?;
            if bytes[0] != self.key {
                return Err(crate::error::AppError::Other("wrong key".into()));
            }
            String::from_utf8(bytes[1..].iter().map(|b| b ^ self.key).collect())
                .map_err(|_| crate::error::AppError::Other("corrupted".into()))
        }
    }

    fn store(db: &Db, key: u8) -> SqliteSecretStore {
        SqliteSecretStore::new(db.clone(), Arc::new(FakeCipher { key }))
    }

    fn raw(db: &Db, key: &str) -> Option<String> {
        store(db, 0).read_raw(key).unwrap()
    }

    #[test]
    fn set_stores_a_sealed_value_and_get_returns_the_plain_one() {
        let db = Db::open_in_memory().unwrap();
        let s = store(&db, 7);

        s.set("k", "refresh-token-123").unwrap();

        let stored = raw(&db, "k").unwrap();
        assert!(stored.starts_with(SEALED_PREFIX), "{stored}");
        assert!(!stored.contains("refresh-token-123"));
        assert_eq!(s.get("k").unwrap().as_deref(), Some("refresh-token-123"));
    }

    #[test]
    fn legacy_plain_value_is_returned_and_sealed_in_place() {
        let db = Db::open_in_memory().unwrap();
        let s = store(&db, 7);
        s.write_raw("k", "legacy-plain").unwrap();

        assert_eq!(s.get("k").unwrap().as_deref(), Some("legacy-plain"));

        let stored = raw(&db, "k").unwrap();
        assert!(stored.starts_with(SEALED_PREFIX), "{stored}");
        assert_eq!(s.get("k").unwrap().as_deref(), Some("legacy-plain"));
    }

    #[test]
    fn value_sealed_with_a_lost_key_reads_as_none_and_is_removed() {
        let db = Db::open_in_memory().unwrap();
        store(&db, 7).set("k", "secret").unwrap();

        assert_eq!(store(&db, 9).get("k").unwrap(), None);
        assert_eq!(raw(&db, "k"), None);
    }

    #[test]
    fn corrupted_sealed_value_reads_as_none_and_is_removed() {
        let db = Db::open_in_memory().unwrap();
        let s = store(&db, 7);
        s.write_raw("k", "v1:not-hex").unwrap();

        assert_eq!(s.get("k").unwrap(), None);
        assert_eq!(raw(&db, "k"), None);
    }

    #[test]
    fn device_id_is_regenerated_when_its_key_is_lost() {
        let db = Db::open_in_memory().unwrap();
        let original = crate::device::get_or_create(&store(&db, 7)).unwrap();

        let restored = crate::device::get_or_create(&store(&db, 9)).unwrap();

        assert_ne!(restored, original);
        assert_eq!(
            store(&db, 9).get(KEYRING_DEVICE_ID_KEY).unwrap().as_deref(),
            Some(restored.as_str())
        );
    }

    #[test]
    fn refresh_token_is_dropped_when_its_key_is_lost() {
        let db = Db::open_in_memory().unwrap();
        let auth = StoredAuth {
            refresh_token: "rt".into(),
            email: Some("user@example.com".into()),
        };
        TokenStore::save(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, &auth, &store(&db, 7)).unwrap();

        let loaded = TokenStore::load(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, &store(&db, 9)).unwrap();

        assert!(loaded.is_none());
    }
}
