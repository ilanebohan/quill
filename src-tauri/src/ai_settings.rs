//! Branchement des réglages IA (`quill_core::ai_settings`) dans l'application : fichier
//! `settings.json` et trousseau du système.
//!
//! - Les réglages sont gardés en mémoire dans un `Mutex<Option<AiSettings>>` (`None` tant que
//!   le fichier n'a pas été lu) et écrits dans `<données de l'application>/settings.json`.
//!   **Jamais de clé dans ce fichier.**
//! - Les clés vont dans le trousseau du système (Gestionnaire d'identification sous Windows),
//!   via [`KeyringStore`].
//!
//! Règle : disque et trousseau sont des appels bloquants. Ils se font toujours dans une tâche
//! `tauri::async_runtime::spawn_blocking`, jamais sur le thread principal.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use quill_core::ai_settings::{
    AiSettings, ApiKey, KEYRING_SERVICE, Provider, SecretStore, SecretStoreError,
};
use tauri::{AppHandle, Manager, Runtime};

/// Nom du fichier des réglages, dans le dossier de données de l'application.
const SETTINGS_FILE: &str = "settings.json";
/// Fichier temporaire de l'écriture atomique (renommé en [`SETTINGS_FILE`] une fois complet).
const SETTINGS_TMP_FILE: &str = "settings.json.tmp";
/// Taille maximale lue : un `settings.json` normal fait moins de 100 octets. Au-delà, le
/// fichier est traité comme invalide (pas de lecture d'un fichier énorme en mémoire).
const MAX_SETTINGS_BYTES: u64 = 16 * 1024;

/// Les réglages partagés (voir l'en-tête du module).
type SharedSettings = Mutex<Option<AiSettings>>;

/// Échec d'un accès aux réglages.
#[derive(Debug, thiserror::Error)]
pub enum SettingsAccessError {
    /// Le dossier de données est introuvable ou les réglages ne sont pas dans l'état.
    #[error("dossier de données introuvable")]
    DataDir,
    /// L'écriture de `settings.json` a échoué.
    #[error("réglages non enregistrés : {0:?}")]
    Write(io::ErrorKind),
}

/// Range des réglages vides dans l'état de l'application, puis lit `settings.json` dans une
/// tâche à part (le démarrage n'attend pas le disque).
pub fn load_in_background<R: Runtime>(app: &AppHandle<R>) {
    app.manage(SharedSettings::default());
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Le résultat n'est pas utile ici : seul le chargement compte.
        let _settings = current(&app);
    });
}

/// Les réglages actuels, lus sur le disque au premier appel.
///
/// Bloquant (I/O disque au premier appel) : à n'appeler que depuis une tâche `spawn_blocking`.
pub fn current<R: Runtime>(app: &AppHandle<R>) -> AiSettings {
    let Some(state) = app.try_state::<SharedSettings>() else {
        return AiSettings::default();
    };
    // Verrou tenu pendant la lecture : un second appel attend le premier au lieu de relire.
    let mut slot = state.lock().unwrap_or_else(PoisonError::into_inner);
    // `get_or_insert_with` : lit le fichier seulement si `slot` est encore vide.
    slot.get_or_insert_with(|| load(app)).clone()
}

/// Lit `settings.json` (valeurs par défaut si le dossier de données est introuvable).
fn load<R: Runtime>(app: &AppHandle<R>) -> AiSettings {
    if let Some(dir) = settings_dir(app) {
        read_settings(&dir.join(SETTINGS_FILE))
    } else {
        tracing::warn!("dossier de données introuvable : réglages IA par défaut");
        AiSettings::default()
    }
}

/// Enregistre `settings` dans `settings.json`, puis en mémoire si l'écriture a réussi.
///
/// Bloquant (I/O disque) : à n'appeler que depuis une tâche `spawn_blocking`.
///
/// # Errors
///
/// [`SettingsAccessError::DataDir`] si le dossier de données est introuvable,
/// [`SettingsAccessError::Write`] si l'écriture échoue (les réglages en mémoire ne changent
/// pas).
pub fn save<R: Runtime>(
    app: &AppHandle<R>,
    settings: AiSettings,
) -> Result<(), SettingsAccessError> {
    let state = app
        .try_state::<SharedSettings>()
        .ok_or(SettingsAccessError::DataDir)?;
    let dir = settings_dir(app).ok_or(SettingsAccessError::DataDir)?;
    // Verrou tenu pendant l'écriture : deux enregistrements simultanés ne se croisent pas.
    let mut slot = state.lock().unwrap_or_else(PoisonError::into_inner);
    write_settings(&dir, &settings).map_err(|error| SettingsAccessError::Write(error.kind()))?;
    *slot = Some(settings);
    Ok(())
}

/// Dossier de données de l'application, créé s'il n'existe pas.
fn settings_dir<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Lit les réglages de `path`. Fichier absent : valeurs par défaut. Fichier illisible, trop
/// gros ou invalide : valeurs par défaut (module désactivé) et un `warn` sans chemin.
fn read_settings(path: &Path) -> AiSettings {
    match read_limited(path) {
        Ok(Some(text)) => match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(error) => {
                // Seulement la catégorie : le message de serde peut citer le contenu du fichier.
                tracing::warn!(category = ?error.classify(), "settings.json invalide : réglages IA par défaut");
                AiSettings::default()
            }
        },
        Ok(None) => AiSettings::default(),
        Err(error) => {
            tracing::warn!(kind = ?error.kind(), "settings.json illisible : réglages IA par défaut");
            AiSettings::default()
        }
    }
}

/// Contenu de `path`, `None` s'il n'existe pas. Erreur `InvalidData` au-delà de
/// [`MAX_SETTINGS_BYTES`] ou si le texte n'est pas de l'UTF-8.
fn read_limited(path: &Path) -> io::Result<Option<String>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    // `take` : on lit au plus un octet de trop, juste assez pour savoir que c'est trop gros.
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(text))
}

/// Écrit `settings` dans `dir/settings.json` de façon atomique : d'abord un fichier
/// temporaire, vidé sur le disque, puis renommé. Un arrêt brutal laisse l'ancien fichier ou
/// le nouveau, jamais un fichier à moitié écrit.
fn write_settings(dir: &Path, settings: &AiSettings) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(settings).map_err(io::Error::other)?;
    let tmp = dir.join(SETTINGS_TMP_FILE);
    let mut file = File::create(&tmp)?;
    file.write_all(&json)?;
    file.sync_all()?;
    // Le fichier doit être fermé avant le renommage (exigé par Windows).
    drop(file);
    // `rename` remplace le fichier existant, sous Windows comme ailleurs.
    std::fs::rename(&tmp, dir.join(SETTINGS_FILE))
}

/// Le trousseau du système : une entrée par fournisseur, service [`KEYRING_SERVICE`], compte
/// = nom du fournisseur (`openai`...). Sous Windows, la cible affichée par le Gestionnaire
/// d'identification est `openai.quill`.
pub struct KeyringStore;

impl KeyringStore {
    /// L'entrée du trousseau pour `provider`.
    fn entry(provider: Provider) -> Result<keyring::Entry, SecretStoreError> {
        keyring::Entry::new(KEYRING_SERVICE, provider.as_str())
            .map_err(|error| keyring_failed(&error, "trousseau indisponible"))
    }
}

impl SecretStore for KeyringStore {
    fn set(&self, provider: Provider, key: &ApiKey) -> Result<(), SecretStoreError> {
        Self::entry(provider)?
            .set_password(key.expose())
            .map_err(|error| keyring_failed(&error, "clé non enregistrée"))
    }

    fn has(&self, provider: Provider) -> Result<bool, SecretStoreError> {
        // Le trousseau n'a pas de « existe ? » : on lit la clé et on la jette aussitôt (la
        // `String` est libérée à la fin de cette instruction, elle ne sort jamais d'ici).
        match Self::entry(provider)?.get_password() {
            Ok(_) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(keyring_failed(&error, "trousseau illisible")),
        }
    }

    fn delete(&self, provider: Provider) -> Result<(), SecretStoreError> {
        match Self::entry(provider)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_failed(&error, "clé non supprimée")),
        }
    }
}

/// Journalise un échec du trousseau avec seulement le type d'erreur, puis le transforme en
/// [`SecretStoreError`] (sans détail).
///
/// On n'affiche pas l'erreur elle-même : certaines variantes de `keyring::Error` transportent
/// les octets lus dans le trousseau (`BadEncoding`), donc potentiellement une clé.
fn keyring_failed(error: &keyring::Error, message: &str) -> SecretStoreError {
    let kind = match error {
        keyring::Error::PlatformFailure(_) => "platform_failure",
        keyring::Error::NoStorageAccess(_) => "no_storage_access",
        keyring::Error::NoEntry => "no_entry",
        keyring::Error::BadEncoding(_) | keyring::Error::BadDataFormat(..) => "bad_data",
        keyring::Error::TooLong(..) => "too_long",
        keyring::Error::Invalid(..) => "invalid",
        keyring::Error::NoDefaultStore => "no_default_store",
        // `keyring::Error` est `#[non_exhaustive]` : une variante future tombe ici.
        _ => "other",
    };
    tracing::warn!(kind, "{message}");
    SecretStoreError
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use quill_core::ai_settings::{AiSettings, Model, Provider};

    use super::{
        MAX_SETTINGS_BYTES, SETTINGS_FILE, SETTINGS_TMP_FILE, read_settings, write_settings,
    };

    /// Dossier temporaire propre à un test (supprimé par `Drop`).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("quill-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> AiSettings {
        AiSettings {
            enabled: true,
            provider: Provider::Anthropic,
            model: Model::new("claude-sonnet-5-5").unwrap(),
        }
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new("missing");
        assert_eq!(
            read_settings(&dir.0.join(SETTINGS_FILE)),
            AiSettings::default()
        );
    }

    #[test]
    fn written_settings_are_read_back() {
        let dir = TempDir::new("round-trip");
        write_settings(&dir.0, &sample()).unwrap();
        assert_eq!(read_settings(&dir.0.join(SETTINGS_FILE)), sample());
        // Le fichier temporaire a été renommé.
        assert!(!dir.0.join(SETTINGS_TMP_FILE).exists());
        // Une seconde écriture remplace la première.
        write_settings(&dir.0, &AiSettings::default()).unwrap();
        assert_eq!(
            read_settings(&dir.0.join(SETTINGS_FILE)),
            AiSettings::default()
        );
    }

    #[test]
    fn invalid_file_never_enables_the_module() {
        let dir = TempDir::new("invalid");
        let path = dir.0.join(SETTINGS_FILE);
        for text in [
            "pas du json",
            r#"{"enabled":true,"provider":"openai","model":"<script>"}"#,
            r#"{"enabled":true,"provider":"inconnu","model":"x"}"#,
            r#"{"enabled":true}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            let settings = read_settings(&path);
            assert!(!settings.enabled, "{text}");
            assert_eq!(settings, AiSettings::default());
        }
    }

    #[test]
    fn oversized_file_gives_defaults() {
        let dir = TempDir::new("oversized");
        let path = dir.0.join(SETTINGS_FILE);
        let padding = " ".repeat(usize::try_from(MAX_SETTINGS_BYTES).unwrap());
        let text = format!(r#"{{"enabled":true,"provider":"openai","model":"x"}}{padding}"#);
        std::fs::write(&path, text).unwrap();
        assert_eq!(read_settings(&path), AiSettings::default());
    }

    #[test]
    fn written_file_has_no_key_field() {
        let dir = TempDir::new("no-key");
        write_settings(&dir.0, &sample()).unwrap();
        let text = std::fs::read_to_string(dir.0.join(SETTINGS_FILE)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut fields: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        fields.sort();
        assert_eq!(fields, ["enabled", "model", "provider"]);
    }
}
