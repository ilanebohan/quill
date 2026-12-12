//! Réglages du module IA : activé ou non, fournisseur, modèle, et clés API.
//!
//! Le module IA est **désactivé par défaut**. Cette crate ne fait aucun appel réseau et ne
//! connaît ni le disque ni le trousseau du système :
//! - les réglages ([`AiSettings`]) sont de simples données (sérialisables) ; `src-tauri` les
//!   écrit dans `settings.json` ;
//! - les clés passent par le trait [`SecretStore`], implémenté par le vrai trousseau dans
//!   `src-tauri` et par une fausse version en mémoire dans les tests.
//!
//! Règle de sécurité : une clé ([`ApiKey`]) ne se sérialise pas et ne s'affiche pas. Aucune
//! fonction de ce module ne renvoie une clé lue dans le trousseau.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Longueur maximale d'un nom de modèle, en caractères.
pub const MAX_MODEL_CHARS: usize = 100;

/// Longueur minimale d'une clé API, en caractères.
pub const MIN_KEY_CHARS: usize = 8;

/// Longueur maximale d'une clé API, en caractères.
pub const MAX_KEY_CHARS: usize = 512;

/// Nom de service des clés dans le trousseau du système (le compte est le fournisseur).
pub const KEYRING_SERVICE: &str = "quill";

/// Fournisseur d'IA. Sérialisé en minuscules : `"openai"`, `"anthropic"`, `"gemini"`,
/// `"ollama"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    /// `OpenAI` (API GPT).
    #[default]
    OpenAi,
    /// Anthropic (API Claude).
    Anthropic,
    /// Google (API Gemini).
    Gemini,
    /// Ollama : un modèle qui tourne sur la machine, sans clé.
    Ollama,
}

impl Provider {
    /// Tous les fournisseurs, dans l'ordre d'affichage.
    pub const ALL: [Self; 4] = [Self::OpenAi, Self::Anthropic, Self::Gemini, Self::Ollama];

    /// Nom stable du fournisseur (`"openai"`...) : compte dans le trousseau, valeur JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
        }
    }

    /// Vrai si le fournisseur demande une clé API (tous sauf Ollama, qui tourne en local).
    #[must_use]
    pub const fn needs_key(self) -> bool {
        !matches!(self, Self::Ollama)
    }

    /// Nom du modèle proposé par défaut. Simple suggestion : l'utilisateur peut le changer.
    ///
    /// Les noms changent souvent ; vérifiés le 2026-12-12 sur la doc de chaque fournisseur :
    /// - `OpenAI` : <https://developers.openai.com/api/docs/models> (« balance intelligence and
    ///   cost ») ;
    /// - Anthropic : <https://platform.claude.com/docs/en/about-claude/models/overview>
    ///   (« best combination of speed and intelligence ») ;
    /// - Gemini : <https://ai.google.dev/gemini-api/docs/models> (Flash, marqué « Stable ») ;
    /// - Ollama : <https://ollama.com/library/llama3.2> (3B par défaut, léger en local).
    #[must_use]
    pub const fn default_model_name(self) -> &'static str {
        match self {
            Self::OpenAi => "gpt-6.2-sol",
            Self::Anthropic => "claude-sonnet-5-5",
            Self::Gemini => "gemini-3.8-flash",
            Self::Ollama => "llama3.2",
        }
    }

    /// Le modèle proposé par défaut (voir [`Provider::default_model_name`]).
    #[must_use]
    pub fn default_model(self) -> Model {
        // Les constantes ci-dessus sont valides (vérifié par un test) : pas de validation ici.
        Model(self.default_model_name().to_owned())
    }
}

/// Un réglage refusé. Sérialisé en `snake_case` (`"model_too_long"`...) pour l'interface : le
/// motif seulement, jamais la valeur refusée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingError {
    /// Nom de modèle vide ou plus long que [`MAX_MODEL_CHARS`].
    #[error("le nom du modèle doit faire de 1 à 100 caractères")]
    ModelLength,
    /// Nom de modèle avec un caractère autre que lettre, chiffre, `.`, `_`, `-`, `:` ou `/`.
    #[error("le nom du modèle contient un caractère interdit")]
    ModelCharacter,
    /// Clé plus courte que [`MIN_KEY_CHARS`] ou plus longue que [`MAX_KEY_CHARS`].
    #[error("la clé doit faire de 8 à 512 caractères")]
    KeyLength,
    /// Clé avec un espace ou un caractère non imprimable.
    #[error("la clé contient un caractère interdit")]
    KeyCharacter,
    /// Le fournisseur (Ollama) ne prend pas de clé.
    #[error("ce fournisseur n'utilise pas de clé")]
    KeyNotNeeded,
}

/// Nom de modèle validé : 1 à [`MAX_MODEL_CHARS`] caractères ASCII parmi lettres, chiffres,
/// `.`, `_`, `-`, `:` et `/` (`gpt-6.2-sol`, `llama3.2:1b`, `org/modele`).
///
/// La désérialisation passe aussi par la validation (`try_from`) : un `settings.json` modifié à
/// la main ne peut pas faire entrer un nom invalide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// `try_from` : lu comme une `String`, puis validé par `Model::new`. Écrit comme une chaîne
// (serde écrit une struct à un champ comme son contenu).
#[serde(try_from = "String")]
pub struct Model(String);

impl Model {
    /// Valide `raw` (espaces autour retirés).
    ///
    /// # Errors
    ///
    /// [`SettingError::ModelLength`] ou [`SettingError::ModelCharacter`].
    pub fn new(raw: &str) -> Result<Self, SettingError> {
        let name = raw.trim();
        if name.is_empty() || name.chars().count() > MAX_MODEL_CHARS {
            return Err(SettingError::ModelLength);
        }
        let allowed =
            |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/');
        if !name.chars().all(allowed) {
            return Err(SettingError::ModelCharacter);
        }
        Ok(Self(name.to_owned()))
    }

    /// Le nom du modèle.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Model {
    type Error = SettingError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::new(&raw)
    }
}

/// Clé API validée : [`MIN_KEY_CHARS`] à [`MAX_KEY_CHARS`] caractères ASCII imprimables, sans
/// espace.
///
/// Volontairement **sans** `Serialize`, `Display` ni `Clone`, et avec un `Debug` masqué
/// (`ApiKey(***)`) : la clé ne peut pas finir par erreur dans un JSON, un log ou un message
/// d'erreur. Seul [`ApiKey::expose`] donne la valeur, pour la ranger dans le trousseau.
pub struct ApiKey(String);

impl ApiKey {
    /// Valide `raw` (espaces autour retirés, ceux d'un copier-coller).
    ///
    /// # Errors
    ///
    /// [`SettingError::KeyLength`] ou [`SettingError::KeyCharacter`].
    pub fn new(raw: &str) -> Result<Self, SettingError> {
        let key = raw.trim();
        let length = key.chars().count();
        if !(MIN_KEY_CHARS..=MAX_KEY_CHARS).contains(&length) {
            return Err(SettingError::KeyLength);
        }
        // `is_ascii_graphic` : caractères visibles, donc ni espace ni caractère de contrôle.
        if !key.chars().all(|c| c.is_ascii_graphic()) {
            return Err(SettingError::KeyCharacter);
        }
        Ok(Self(key.to_owned()))
    }

    /// La valeur de la clé. À ne passer qu'au trousseau ([`SecretStore::set`]).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

// `Debug` écrit à la main au lieu d'être dérivé (`#[derive(Debug)]` afficherait la valeur) :
// `{:?}` sur une clé n'affiche jamais que `ApiKey(***)`.
impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(***)")
    }
}

/// Réglages du module IA, tels qu'écrits dans `settings.json`. **Jamais de clé ici.**
///
/// `Default` : module désactivé, `OpenAI` et son modèle proposé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSettings {
    /// Vrai si l'utilisateur a activé le module IA. Faux par défaut.
    pub enabled: bool,
    /// Fournisseur choisi.
    pub provider: Provider,
    /// Modèle choisi chez ce fournisseur.
    pub model: Model,
}

impl Default for AiSettings {
    fn default() -> Self {
        let provider = Provider::default();
        Self {
            enabled: false,
            provider,
            model: provider.default_model(),
        }
    }
}

/// Le trousseau n'a pas pu exécuter l'opération (indisponible ou refus). Sans détail : le
/// message du système pourrait contenir des informations internes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("trousseau du système indisponible")]
pub struct SecretStoreError;

/// Rangement des clés API, une par fournisseur.
///
/// *Idiome* : un trait est un contrat. `src-tauri` l'implémente avec le trousseau du système ;
/// les tests avec une fausse version en mémoire, pour ne jamais toucher au vrai trousseau.
///
/// Il n'y a volontairement aucune méthode pour relire une clé : seulement savoir si elle existe.
pub trait SecretStore {
    /// Range `key` pour `provider` (remplace l'ancienne).
    ///
    /// # Errors
    ///
    /// [`SecretStoreError`] si le trousseau refuse.
    fn set(&self, provider: Provider, key: &ApiKey) -> Result<(), SecretStoreError>;

    /// Vrai si une clé est rangée pour `provider`.
    ///
    /// # Errors
    ///
    /// [`SecretStoreError`] si le trousseau ne répond pas.
    fn has(&self, provider: Provider) -> Result<bool, SecretStoreError>;

    /// Supprime la clé de `provider` (sans erreur s'il n'y en a pas).
    ///
    /// # Errors
    ///
    /// [`SecretStoreError`] si le trousseau refuse.
    fn delete(&self, provider: Provider) -> Result<(), SecretStoreError>;
}

/// Erreur d'une opération sur une clé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// La clé ou le fournisseur est refusé.
    #[error(transparent)]
    Invalid(#[from] SettingError),
    /// Le trousseau a échoué.
    #[error(transparent)]
    Store(#[from] SecretStoreError),
}

/// Valide `raw` puis la range pour `provider`.
///
/// # Errors
///
/// [`KeyError::Invalid`] si `provider` ne prend pas de clé ou si la clé est invalide,
/// [`KeyError::Store`] si le trousseau refuse.
pub fn store_key(store: &impl SecretStore, provider: Provider, raw: &str) -> Result<(), KeyError> {
    if !provider.needs_key() {
        return Err(SettingError::KeyNotNeeded.into());
    }
    let key = ApiKey::new(raw)?;
    store.set(provider, &key)?;
    Ok(())
}

/// Présence d'une clé pour un fournisseur, telle qu'envoyée à l'interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KeyStatus {
    /// Le fournisseur.
    pub provider: Provider,
    /// Vrai si le fournisseur demande une clé.
    pub needs_key: bool,
    /// Vrai si une clé est rangée. Toujours faux pour un fournisseur sans clé.
    pub has_key: bool,
}

/// Pour chaque fournisseur, s'il a une clé. Ollama n'est pas demandé au trousseau.
///
/// # Errors
///
/// [`SecretStoreError`] si le trousseau ne répond pas.
pub fn key_statuses(store: &impl SecretStore) -> Result<Vec<KeyStatus>, SecretStoreError> {
    Provider::ALL
        .iter()
        .map(|&provider| {
            let has_key = provider.needs_key() && store.has(provider)?;
            Ok(KeyStatus {
                provider,
                needs_key: provider.needs_key(),
                has_key,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::{
        AiSettings, ApiKey, KeyError, MAX_KEY_CHARS, MAX_MODEL_CHARS, Model, Provider, SecretStore,
        SecretStoreError, SettingError, key_statuses, store_key,
    };

    /// Faux trousseau en mémoire. `RefCell` : modifiable derrière `&self`, comme le vrai.
    #[derive(Default)]
    struct MemoryStore {
        keys: RefCell<HashMap<Provider, String>>,
        broken: bool,
    }

    impl SecretStore for MemoryStore {
        fn set(&self, provider: Provider, key: &ApiKey) -> Result<(), SecretStoreError> {
            if self.broken {
                return Err(SecretStoreError);
            }
            self.keys
                .borrow_mut()
                .insert(provider, key.expose().to_owned());
            Ok(())
        }

        fn has(&self, provider: Provider) -> Result<bool, SecretStoreError> {
            if self.broken {
                return Err(SecretStoreError);
            }
            Ok(self.keys.borrow().contains_key(&provider))
        }

        fn delete(&self, provider: Provider) -> Result<(), SecretStoreError> {
            if self.broken {
                return Err(SecretStoreError);
            }
            self.keys.borrow_mut().remove(&provider);
            Ok(())
        }
    }

    const FAKE_KEY: &str = "sk-test-quill-0000000000";

    #[test]
    fn module_is_disabled_by_default() {
        let settings = AiSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.provider, Provider::OpenAi);
        assert_eq!(settings.model.as_str(), "gpt-6.2-sol");
    }

    #[test]
    fn default_models_are_valid() {
        for provider in Provider::ALL {
            let name = provider.default_model_name();
            assert_eq!(Model::new(name).unwrap().as_str(), name);
        }
    }

    #[test]
    fn providers_serialize_in_lowercase() {
        for provider in Provider::ALL {
            let json = serde_json::to_string(&provider).unwrap();
            assert_eq!(json, format!("\"{}\"", provider.as_str()));
        }
        assert!(serde_json::from_str::<Provider>("\"mistral\"").is_err());
    }

    #[test]
    fn only_ollama_has_no_key() {
        assert!(Provider::OpenAi.needs_key());
        assert!(Provider::Anthropic.needs_key());
        assert!(Provider::Gemini.needs_key());
        assert!(!Provider::Ollama.needs_key());
    }

    #[test]
    fn model_accepts_usual_names() {
        assert_eq!(
            Model::new("  llama3.2:1b ").unwrap().as_str(),
            "llama3.2:1b"
        );
        assert!(Model::new("org/modele_v2-x").is_ok());
        assert!(Model::new(&"a".repeat(MAX_MODEL_CHARS)).is_ok());
    }

    #[test]
    fn model_rejects_bad_names() {
        assert_eq!(Model::new(""), Err(SettingError::ModelLength));
        assert_eq!(Model::new("   "), Err(SettingError::ModelLength));
        assert_eq!(
            Model::new(&"a".repeat(MAX_MODEL_CHARS + 1)),
            Err(SettingError::ModelLength)
        );
        assert_eq!(Model::new("gpt 5"), Err(SettingError::ModelCharacter));
        assert_eq!(Model::new("<script>"), Err(SettingError::ModelCharacter));
        assert_eq!(Model::new("modèle"), Err(SettingError::ModelCharacter));
    }

    #[test]
    fn key_validation() {
        assert_eq!(
            ApiKey::new(&format!(" {FAKE_KEY}\n")).unwrap().expose(),
            FAKE_KEY
        );
        assert!(ApiKey::new(&"k".repeat(MAX_KEY_CHARS)).is_ok());
        assert_eq!(ApiKey::new("court").unwrap_err(), SettingError::KeyLength);
        assert_eq!(
            ApiKey::new(&"k".repeat(MAX_KEY_CHARS + 1)).unwrap_err(),
            SettingError::KeyLength
        );
        assert_eq!(
            ApiKey::new("sk-test avec espace").unwrap_err(),
            SettingError::KeyCharacter
        );
        assert_eq!(
            ApiKey::new("sk-test-\u{7f}quill").unwrap_err(),
            SettingError::KeyCharacter
        );
        assert_eq!(
            ApiKey::new("sk-test-clé-quill").unwrap_err(),
            SettingError::KeyCharacter
        );
    }

    #[test]
    fn key_debug_is_masked() {
        let key = ApiKey::new(FAKE_KEY).unwrap();
        assert_eq!(format!("{key:?}"), "ApiKey(***)");
        let wrapped = Some(key);
        assert!(!format!("{wrapped:?}").contains(FAKE_KEY));
    }

    #[test]
    fn errors_never_contain_the_key() {
        let error = KeyError::from(ApiKey::new("sk-test avec espace").unwrap_err());
        assert!(!format!("{error} {error:?}").contains("sk-test"));
        let json = serde_json::to_string(&SettingError::KeyCharacter).unwrap();
        assert_eq!(json, "\"key_character\"");
    }

    #[test]
    fn settings_round_trip_through_json() {
        let settings = AiSettings {
            enabled: true,
            provider: Provider::Ollama,
            model: Model::new("llama3.2").unwrap(),
        };
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            json,
            r#"{"enabled":true,"provider":"ollama","model":"llama3.2"}"#
        );
        assert_eq!(serde_json::from_str::<AiSettings>(&json).unwrap(), settings);
    }

    #[test]
    fn invalid_json_is_rejected() {
        for json in [
            "",
            "{",
            r#"{"enabled":true}"#,
            r#"{"enabled":true,"provider":"autre","model":"x"}"#,
            r#"{"enabled":true,"provider":"openai","model":"pas valide"}"#,
            r#"{"enabled":"oui","provider":"openai","model":"x"}"#,
        ] {
            assert!(serde_json::from_str::<AiSettings>(json).is_err(), "{json}");
        }
    }

    #[test]
    fn serialized_settings_never_contain_the_key() {
        let store = MemoryStore::default();
        store_key(&store, Provider::OpenAi, FAKE_KEY).unwrap();
        let settings = AiSettings {
            enabled: true,
            ..AiSettings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        assert!(!json.contains(FAKE_KEY));
        let statuses = serde_json::to_string(&key_statuses(&store).unwrap()).unwrap();
        assert!(!statuses.contains(FAKE_KEY));
    }

    #[test]
    fn store_set_has_delete() {
        let store = MemoryStore::default();
        assert!(!store.has(Provider::Anthropic).unwrap());
        store_key(&store, Provider::Anthropic, FAKE_KEY).unwrap();
        assert!(store.has(Provider::Anthropic).unwrap());
        assert!(!store.has(Provider::OpenAi).unwrap());
        store.delete(Provider::Anthropic).unwrap();
        assert!(!store.has(Provider::Anthropic).unwrap());
        // Supprimer une clé absente n'est pas une erreur.
        store.delete(Provider::Anthropic).unwrap();
    }

    #[test]
    fn ollama_refuses_a_key() {
        let store = MemoryStore::default();
        assert_eq!(
            store_key(&store, Provider::Ollama, FAKE_KEY),
            Err(KeyError::Invalid(SettingError::KeyNotNeeded))
        );
        assert!(store.keys.borrow().is_empty());
    }

    #[test]
    fn invalid_key_is_not_stored() {
        let store = MemoryStore::default();
        assert_eq!(
            store_key(&store, Provider::Gemini, "court"),
            Err(KeyError::Invalid(SettingError::KeyLength))
        );
        assert!(store.keys.borrow().is_empty());
    }

    #[test]
    fn statuses_list_every_provider() {
        let store = MemoryStore::default();
        store_key(&store, Provider::Gemini, FAKE_KEY).unwrap();
        let statuses = key_statuses(&store).unwrap();
        let has: Vec<_> = statuses
            .iter()
            .map(|status| (status.provider, status.needs_key, status.has_key))
            .collect();
        assert_eq!(
            has,
            [
                (Provider::OpenAi, true, false),
                (Provider::Anthropic, true, false),
                (Provider::Gemini, true, true),
                (Provider::Ollama, false, false),
            ]
        );
    }

    #[test]
    fn broken_store_reports_an_error() {
        let store = MemoryStore {
            broken: true,
            ..MemoryStore::default()
        };
        assert_eq!(
            store_key(&store, Provider::OpenAi, FAKE_KEY),
            Err(KeyError::Store(SecretStoreError))
        );
        assert_eq!(key_statuses(&store), Err(SecretStoreError));
    }
}
