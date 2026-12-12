//! Logique pure de Quill.
//!
//! Cette crate ne dépend ni de Tauri ni d'une webview : tout ce qu'elle contient se teste avec
//! un simple `cargo test`. Les commandes Tauri (dans `src-tauri`) ne font qu'appeler ce code.

pub mod address;
pub mod ai_settings;
pub mod history;
pub mod tabs;

/// Nom du navigateur, tel qu'affiché à l'utilisateur.
pub const APP_NAME: &str = "Quill";

#[cfg(test)]
mod tests {
    use super::APP_NAME;

    #[test]
    fn app_name_is_quill() {
        assert_eq!(APP_NAME, "Quill");
    }
}
