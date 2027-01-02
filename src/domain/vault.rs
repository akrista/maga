//! Secrets kept in the OS keyring (Windows Credential Manager, macOS Keychain, Secret Service).
//! A `.env.local` line `VAR="keyring:"` says the value lives there, so the names stay listable
//! and the value is not on disk in that file.

use crate::domain::model::parse_dotenv_str;
use crate::domain::storage::{StoragePaths, upsert_dotenv};
use std::collections::BTreeMap;

pub const MARKER: &str = "keyring:";
const SERVICE: &str = "maga";

fn entry(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, name).map_err(|e| format!("keyring unavailable: {e}"))
}

pub fn get(name: &str) -> Option<String> {
    entry(name).ok()?.get_password().ok()
}

/// Replaces every [`MARKER`] value with what `lookup` returns. A variable it cannot return is
/// dropped, so it is reported as missing and the marker is never delivered as a value.
pub fn expand(env: &mut BTreeMap<String, String>, lookup: impl Fn(&str) -> Option<String>) {
    env.retain(|name, value| {
        if value != MARKER {
            return true;
        }
        match lookup(name) {
            Some(secret) => {
                *value = secret;
                true
            }
            None => false,
        }
    });
}

fn check_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(format!("`{name}` is not a valid variable name"))
    }
}

/// Stores `value` in the keyring, reads it back, and only then replaces the dotenv line.
pub fn set(paths: &StoragePaths, name: &str, value: &str) -> Result<(), String> {
    check_name(name)?;
    if value.is_empty() || value == MARKER {
        return Err("no value given".into());
    }
    entry(name)?
        .set_password(value)
        .map_err(|e| format!("cannot store {name} in the keyring: {e}"))?;
    if get(name).as_deref() != Some(value) {
        return Err(format!(
            "the keyring did not return {name} back; nothing changed"
        ));
    }
    let marker = BTreeMap::from([(name.to_string(), MARKER.to_string())]);
    upsert_dotenv(&paths.maga_dotenv_path(), &marker)
}

/// Moves the plaintext value of `name` from maga's `.env.local` into the keyring.
pub fn import(paths: &StoragePaths, name: &str) -> Result<(), String> {
    let path = paths.maga_dotenv_path();
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    match parse_dotenv_str(&text).get(name) {
        Some(value) if value == MARKER => Err(format!("{name} is already in the keyring")),
        Some(value) => set(paths, name, value),
        None => Err(format!("{name} is not defined in {}", path.display())),
    }
}

/// Deletes `name` from the keyring and its marker line from maga's `.env.local`.
pub fn remove(paths: &StoragePaths, name: &str) -> Result<(), String> {
    check_name(name)?;
    let path = paths.maga_dotenv_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    if parse_dotenv_str(&text).get(name).map(String::as_str) != Some(MARKER) {
        return Err(format!("{name} is not a keyring variable"));
    }
    match entry(name)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(e) => return Err(format!("cannot delete {name} from the keyring: {e}")),
    }
    let kept: String = text
        .lines()
        .filter(|line| !parse_dotenv_str(line).contains_key(name))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&path, kept).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_resolves_markers_and_drops_unresolved_ones() {
        let mut env = BTreeMap::from(
            [("A", "plain"), ("B", MARKER), ("C", MARKER)]
                .map(|(k, v)| (k.to_string(), v.to_string())),
        );
        expand(&mut env, |name| (name == "B").then(|| "secret".to_string()));
        assert_eq!(env.get("A").map(String::as_str), Some("plain"));
        assert_eq!(env.get("B").map(String::as_str), Some("secret"));
        assert!(!env.contains_key("C"));
    }

    #[test]
    fn rejects_bad_names_and_unknown_variables_without_touching_the_keyring() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = StoragePaths::in_dir(dir.path());
        std::fs::write(paths.maga_dotenv_path(), "A=1\n").expect("write");
        assert!(set(&paths, "bad name", "x").is_err());
        assert!(import(&paths, "MISSING").is_err());
        assert!(remove(&paths, "A").is_err());
        assert_eq!(
            std::fs::read_to_string(paths.maga_dotenv_path()).unwrap(),
            "A=1\n"
        );
    }
}
