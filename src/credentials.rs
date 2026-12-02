//! Passwords live in the OS credential store; connection files contain opaque IDs.
use anyhow::{Context, Result};
use std::sync::Mutex;

const SERVICE: &str = "com.insya.parcel.connections";
/// Where passwords were kept before the app was renamed; read once, then moved to `SERVICE`.
const LEGACY_SERVICE: &str = "com.stackerconnect.connections";
static ACCESS: Mutex<()> = Mutex::new(());

pub fn store(secret: &str) -> Result<String> {
    let _guard = ACCESS.lock().map_err(|_| anyhow::anyhow!("Credential store is unavailable"))?;
    let id = uuid::Uuid::new_v4().to_string();
    keyring::Entry::new(SERVICE, &id)?.set_password(secret).context("Could not save the password in the system credential store")?;
    Ok(id)
}

pub fn load(id: &str) -> Result<String> {
    let _guard = ACCESS.lock().map_err(|_| anyhow::anyhow!("Credential store is unavailable"))?;
    let entry = keyring::Entry::new(SERVICE, id)?;
    if let Ok(secret) = entry.get_password() { return Ok(secret); }
    if let Ok(legacy) = keyring::Entry::new(LEGACY_SERVICE, id) {
        if let Ok(secret) = legacy.get_password() {
            if entry.set_password(&secret).is_ok() { let _ = legacy.delete_credential(); }
            return Ok(secret);
        }
    }
    // One short sentence: the keychain's own wording repeats itself ("…canceled the operation.: User canceled…").
    match entry.get_password() {
        Ok(secret) => Ok(secret),
        Err(keyring::Error::NoEntry) => anyhow::bail!("The saved password is missing. Enter it again."),
        Err(e) if e.to_string().to_lowercase().contains("cancel") => anyhow::bail!("Keychain access was canceled. Enter the password, or allow access when asked."),
        Err(_) => anyhow::bail!("Could not read the saved password from the keychain. Enter it again."),
    }
}

/// Work on a copy. A keychain failure never removes a legacy password from disk.
pub fn protect(value: &mut serde_json::Value) -> Result<bool> {
    protect_with(value, &mut |secret| store(secret))
}

fn protect_with(value: &mut serde_json::Value, store: &mut impl FnMut(&str) -> Result<String>) -> Result<bool> {
    let mut candidate = value.clone();
    fn visit(value: &mut serde_json::Value, store: &mut impl FnMut(&str) -> Result<String>) -> Result<bool> {
        let mut changed = false;
        match value {
            serde_json::Value::Array(items) => for item in items { changed |= visit(item, store)?; },
            serde_json::Value::Object(map) => {
                for (field, key) in [("password", "passwordKey"), ("passphrase", "passphraseKey")] {
                    if let Some(secret) = map.get(field).and_then(|v| v.as_str()) {
                        let id = if secret.is_empty() { None } else { Some(store(secret)?) };
                        map.remove(field);
                        if let Some(id) = id { map.insert(key.into(), id.into()); }
                        changed = true;
                    }
                }
                if let Some(serde_json::Value::Object(profiles)) = map.get_mut("profiles") {
                    for profile in profiles.values_mut() { changed |= visit(profile, store)?; }
                }
            }
            _ => {}
        }
        Ok(changed)
    }
    let changed = visit(&mut candidate, store)?;
    if changed { *value = candidate; }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_protects_base_and_profile_secrets_and_preserves_other_fields() {
        let mut v = serde_json::json!([{"host":"example", "password":"pw", "profiles":{"prod":{"passphrase":"key-pass"}}}]);
        let mut values = vec![];
        assert!(protect_with(&mut v, &mut |s| { values.push(s.to_owned()); Ok(format!("key-{}", values.len())) }).unwrap());
        assert_eq!(values, ["pw", "key-pass"]);
        assert!(v[0].get("password").is_none()); assert_eq!(v[0]["passwordKey"], "key-1");
        assert_eq!(v[0]["profiles"]["prod"]["passphraseKey"], "key-2");
        assert_eq!(v[0]["host"], "example");
        assert!(!protect_with(&mut v, &mut |_| panic!("Already migrated")).unwrap());
    }
    #[test]
    fn unavailable_keychain_keeps_every_original_secret() {
        let mut v = serde_json::json!([{"password":"one"}, {"password":"two"}]); let original = v.clone(); let mut calls = 0;
        assert!(protect_with(&mut v, &mut |_| { calls += 1; if calls == 2 { anyhow::bail!("locked") } Ok("key".into()) }).is_err());
        assert_eq!(v, original);
    }
}
