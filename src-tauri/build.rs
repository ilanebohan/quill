//! Script de build : prépare la configuration Tauri (contexte, icônes, ressources Windows) et
//! le manifeste ACL de l'application.

use std::error::Error;

/// Commandes Tauri de Quill. Chaque commande listée ici reçoit des permissions
/// `allow-<commande>` / `deny-<commande>` générées : elle n'est alors appelable que depuis une
/// webview dont une capability (`capabilities/`) l'autorise explicitement.
///
/// Une commande ajoutée au code DOIT être ajoutée ici, sinon Tauri la laisserait appelable sans
/// passer par les capabilities.
const APP_COMMANDS: &[&str] = &[
    "navigate",
    "go_back",
    "go_forward",
    "reload",
    "tab_open",
    "tab_close",
    "tab_activate",
    "set_panel",
    "history_list",
    "history_delete",
    "history_clear",
    "ai_settings_get",
    "ai_settings_set",
    "ai_key_set",
    "ai_key_delete",
];

// `main` renvoie un `Result` : en cas d'erreur, cargo affiche le message et le build échoue,
// sans `unwrap` ni `panic!`.
fn main() -> Result<(), Box<dyn Error>> {
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(APP_COMMANDS));
    tauri_build::try_build(attributes)?;
    Ok(())
}
