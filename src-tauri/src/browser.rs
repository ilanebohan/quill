//! Fenêtre de Quill : une barre d'adresse (webview `ui`) au-dessus de la page web (webview
//! `tab-1`).
//!
//! C'est le seul module qui utilise les API `unstable` de Tauri (`Window::add_child`) : si elles
//! changent, il n'y a qu'ici à modifier.

use serde::Serialize;
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, PageLoadPayload};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, Rect, Runtime, Url, Webview, WebviewBuilder,
    WebviewUrl, Window, WindowEvent,
};

/// Label de la fenêtre principale.
const WINDOW_LABEL: &str = "main";
/// Label du webview de la barre d'adresse. La capability `ui.json` ne vise que lui.
const UI_LABEL: &str = "ui";
/// Label du webview de la page. Aucune capability : la page n'a aucun accès à l'IPC.
const TAB_LABEL: &str = "tab-1";

/// Hauteur fixe de la barre, en pixels logiques.
const BAR_HEIGHT: f64 = 44.0;
/// Taille initiale de la fenêtre, en pixels logiques.
const INITIAL_WIDTH: f64 = 1280.0;
const INITIAL_HEIGHT: f64 = 800.0;

/// Longueur maximale du titre de page affiché (fenêtre et barre), en caractères.
///
/// Le titre vient de la page visitée : sans plafond, une page hostile pourrait envoyer des
/// titres de plusieurs Mo en boucle, recopiés à chaque fois vers la fenêtre et la barre.
const MAX_TITLE_CHARS: usize = 512;
/// Longueur maximale de l'URL envoyée à la barre, en caractères (même raison que le titre).
const MAX_URL_CHARS: usize = 2048;

/// Erreur d'une opération sur la fenêtre ou la page.
#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    /// Le webview de la page n'existe pas (fenêtre fermée).
    #[error("l'onglet est introuvable")]
    TabNotFound,
    /// Tauri a refusé l'opération.
    #[error("opération refusée par la webview : {0}")]
    Tauri(#[from] tauri::Error),
    /// L'URL de départ n'a pas pu être construite.
    #[error("URL de départ invalide")]
    StartUrl,
}

/// Crée la fenêtre principale et ses deux webviews.
///
/// # Errors
///
/// Renvoie une erreur si Tauri ne peut pas créer la fenêtre ou un webview.
pub fn open_main_window<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    let window = WindowBuilder::new(app, WINDOW_LABEL)
        .title(quill_core::APP_NAME)
        .inner_size(INITIAL_WIDTH, INITIAL_HEIGHT)
        .build()?;

    let (ui_bounds, tab_bounds) = layout(LogicalSize::new(INITIAL_WIDTH, INITIAL_HEIGHT));

    let ui = window.add_child(ui_builder(app), ui_bounds.position, ui_bounds.size)?;

    // `about:blank` : aucun appel réseau au lancement.
    let start_url = Url::parse("about:blank").map_err(|_| BrowserError::StartUrl)?;
    window.add_child(
        tab_builder(WebviewUrl::External(start_url)),
        tab_bounds.position,
        tab_bounds.size,
    )?;

    // `window` est un handle peu coûteux à cloner (compteur de références interne).
    let resized_window = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Resized(size) = event {
            relayout(&resized_window, *size);
        }
    });

    // Au lancement, le curseur est dans la barre d'adresse.
    ui.set_focus()?;
    Ok(())
}

/// Configure le webview de la barre : il ne peut afficher que l'interface locale de Quill.
///
/// L'IPC est déjà refusé à toute autre origine, mais sans ce filtre une page distante pourrait
/// prendre la place de la barre et afficher une fausse adresse.
fn ui_builder<R: Runtime>(app: &AppHandle<R>) -> WebviewBuilder<R> {
    // En développement, la CLI de Tauri sert `ui/` sur un serveur local (`devUrl`).
    let dev_url = if cfg!(debug_assertions) {
        app.config().build.dev_url.clone()
    } else {
        None
    };
    WebviewBuilder::new(UI_LABEL, WebviewUrl::App("index.html".into())).on_navigation(move |url| {
        let allowed = is_ui_navigation_allowed(url, dev_url.as_ref());
        if !allowed {
            tracing::debug!(domain = url.host_str(), "navigation de la barre bloquée");
        }
        allowed
    })
}

/// Vrai si `url` est l'interface locale de Quill : `http(s)://tauri.localhost` (Windows),
/// `tauri://localhost` (macOS, Linux) ou, en développement, l'origine de `dev_url`.
fn is_ui_navigation_allowed(url: &Url, dev_url: Option<&Url>) -> bool {
    let host = url.host_str();
    match url.scheme() {
        "http" | "https" if host == Some("tauri.localhost") => true,
        "tauri" => host == Some("localhost"),
        _ => dev_url.is_some_and(|dev| dev.origin() == url.origin()),
    }
}

/// Configure le webview de la page : filtre de navigation, popups et téléchargements refusés,
/// et remontée de l'URL et du titre vers la barre.
fn tab_builder<R: Runtime>(url: WebviewUrl) -> WebviewBuilder<R> {
    WebviewBuilder::new(TAB_LABEL, url)
        .on_navigation(|url| {
            let allowed = is_navigation_allowed(url);
            if !allowed {
                tracing::debug!(
                    scheme = url.scheme(),
                    domain = url.host_str(),
                    "navigation bloquée"
                );
            }
            allowed
        })
        .on_page_load(|webview, payload| on_tab_page_load(&webview, &payload))
        .on_document_title_changed(|webview, title| on_tab_title_changed(&webview, &title))
        .on_new_window(|url, _features| {
            // Les popups et `target=_blank` s'ouvriront en onglet dans la branche `tabs`.
            tracing::debug!(domain = url.host_str(), "nouvelle fenêtre refusée");
            NewWindowResponse::Deny
        })
        .on_download(|_webview, event| {
            if let DownloadEvent::Requested { url, .. } = event {
                tracing::debug!(domain = url.host_str(), "téléchargement refusé");
            }
            // `false` annule le téléchargement (hors jalon 1).
            false
        })
}

/// Seules les pages `http`, `https` et `about:blank` peuvent s'ouvrir dans l'onglet.
///
/// Les sous-domaines de `localhost` sont refusés : sous Windows, Tauri y sert l'interface de
/// Quill (`http://tauri.localhost`) et l'IPC (`http://ipc.localhost`). `localhost` lui-même reste
/// permis (serveurs de dev).
fn is_navigation_allowed(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => !url
            .host_str()
            .is_some_and(|host| host.ends_with(".localhost")),
        "about" => url.as_str() == "about:blank",
        _ => false,
    }
}

/// Envoie l'URL de la page à la barre, et l'état « chargement » pendant `Started`.
///
/// `R: Runtime` : le code marche quel que soit le moteur de webview de Tauri (générique). Le
/// `'_` de `PageLoadPayload<'_>` dit que ce payload emprunte des données (l'URL) que Tauri garde
/// le temps de l'appel : on peut la lire ici, pas la conserver après.
fn on_tab_page_load<R: Runtime>(webview: &Webview<R>, payload: &PageLoadPayload<'_>) {
    let loading = matches!(payload.event(), PageLoadEvent::Started);
    send_to_ui(
        webview,
        &UiUpdate {
            url: Some(truncate_chars(payload.url().as_str(), MAX_URL_CHARS)),
            title: None,
            loading: Some(loading),
        },
    );
}

/// Met le titre de la page dans la fenêtre (`<titre> - Quill`) et dans la barre.
fn on_tab_title_changed<R: Runtime>(webview: &Webview<R>, title: &str) {
    let title = truncate_chars(title, MAX_TITLE_CHARS);
    let window_title = window_title(title);
    if let Err(error) = webview.window().set_title(&window_title) {
        tracing::warn!(%error, "titre de fenêtre non modifié");
    }
    send_to_ui(
        webview,
        &UiUpdate {
            url: None,
            title: Some(title),
            loading: None,
        },
    );
}

/// Les `max_chars` premiers caractères de `text` (sans allocation : c'est une sous-tranche).
///
/// La coupe se fait sur une frontière de caractère : couper au milieu d'un caractère UTF-8 sur
/// plusieurs octets ferait paniquer le découpage `&text[..n]`.
fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((byte_index, _)) => &text[..byte_index],
        None => text,
    }
}

/// Titre de la fenêtre pour un titre de page donné.
fn window_title(page_title: &str) -> String {
    let page_title = page_title.trim();
    if page_title.is_empty() {
        quill_core::APP_NAME.to_owned()
    } else {
        format!("{page_title} - {}", quill_core::APP_NAME)
    }
}

/// Mise à jour envoyée à la barre. Les champs `None` ne sont pas envoyés (inchangés).
#[derive(Debug, Serialize)]
struct UiUpdate<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    loading: Option<bool>,
}

/// Appelle `window.quillUi.update(<json>)` dans la barre.
///
/// Le JSON vient de `serde_json` : l'URL et le titre (contrôlés par la page visitée) y sont
/// échappés, ils ne peuvent pas sortir de la chaîne pour exécuter du code dans la barre.
///
/// `M: Manager<R>` accepte tout ce qui sait retrouver un webview par son label (`AppHandle`,
/// `Window`, `Webview`...) : on peut appeler cette fonction depuis n'importe quel hook.
fn send_to_ui<R: Runtime, M: Manager<R>>(manager: &M, update: &UiUpdate<'_>) {
    let Some(ui) = manager.get_webview(UI_LABEL) else {
        return;
    };
    let json = match serde_json::to_string(update) {
        Ok(json) => json,
        Err(error) => {
            tracing::warn!(%error, "état de la barre non sérialisable");
            return;
        }
    };
    // `?.` : si `app.js` n'est pas encore chargé, l'appel ne fait rien au lieu de lever une erreur.
    if let Err(error) = ui.eval(format!("window.quillUi?.update({json});")) {
        tracing::warn!(%error, "barre non mise à jour");
    }
}

/// Recalcule la place des deux webviews quand la fenêtre change de taille.
fn relayout<R: Runtime>(window: &Window<R>, size: tauri::PhysicalSize<u32>) {
    let scale = match window.scale_factor() {
        Ok(scale) => scale,
        Err(error) => {
            tracing::warn!(%error, "facteur d'échelle inconnu");
            return;
        }
    };
    let (ui_bounds, tab_bounds) = layout(size.to_logical(scale));
    for (label, bounds) in [(UI_LABEL, ui_bounds), (TAB_LABEL, tab_bounds)] {
        let Some(webview) = window.get_webview(label) else {
            continue;
        };
        if let Err(error) = webview.set_bounds(bounds.into()) {
            tracing::warn!(%error, label, "webview non redimensionné");
        }
    }
}

/// Position et taille d'un webview, en pixels logiques.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bounds {
    position: LogicalPosition<f64>,
    size: LogicalSize<f64>,
}

impl From<Bounds> for Rect {
    fn from(bounds: Bounds) -> Self {
        Rect {
            position: bounds.position.into(),
            size: bounds.size.into(),
        }
    }
}

/// Découpe la fenêtre : la barre en haut à hauteur fixe, la page dans tout le reste.
///
/// On ne se sert pas de `auto_resize` de Tauri : il étire les webviews proportionnellement, ce
/// qui changerait la hauteur de la barre.
fn layout(window: LogicalSize<f64>) -> (Bounds, Bounds) {
    let bar_height = BAR_HEIGHT.min(window.height);
    let ui = Bounds {
        position: LogicalPosition::new(0.0, 0.0),
        size: LogicalSize::new(window.width, bar_height),
    };
    let tab = Bounds {
        position: LogicalPosition::new(0.0, bar_height),
        size: LogicalSize::new(window.width, window.height - bar_height),
    };
    (ui, tab)
}

/// Le webview de la page, s'il existe.
fn tab<R: Runtime>(app: &AppHandle<R>) -> Result<Webview<R>, BrowserError> {
    app.get_webview(TAB_LABEL).ok_or(BrowserError::TabNotFound)
}

/// Ouvre `url` dans la page.
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si la webview refuse la navigation.
pub fn navigate<R: Runtime>(app: &AppHandle<R>, url: Url) -> Result<(), BrowserError> {
    tracing::debug!(domain = url.host_str(), "navigation demandée");
    tab(app)?.navigate(url)?;
    Ok(())
}

/// Revient à la page précédente.
///
/// Tauri n'a pas d'API native pour l'historique : on exécute `history.back()` dans la page.
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si le script n'a pas pu être lancé.
pub fn go_back<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    tab(app)?.eval("history.back();")?;
    Ok(())
}

/// Passe à la page suivante (`history.forward()` dans la page).
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si le script n'a pas pu être lancé.
pub fn go_forward<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    tab(app)?.eval("history.forward();")?;
    Ok(())
}

/// Recharge la page.
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si la webview refuse le rechargement.
pub fn reload<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    tab(app)?.reload()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        BAR_HEIGHT, UiUpdate, is_navigation_allowed, is_ui_navigation_allowed, layout,
        truncate_chars, window_title,
    };
    use tauri::{LogicalSize, Url};

    fn allowed(url: &str) -> bool {
        is_navigation_allowed(&Url::parse(url).unwrap())
    }

    #[test]
    fn web_pages_are_allowed() {
        assert!(allowed("https://exemple.fr/"));
        assert!(allowed("http://localhost:3000/"));
        assert!(allowed("about:blank"));
    }

    #[test]
    fn quill_origin_and_ipc_are_blocked() {
        assert!(!allowed("http://tauri.localhost/index.html"));
        assert!(!allowed("https://tauri.localhost/"));
        assert!(!allowed("http://ipc.localhost/navigate"));
        assert!(!allowed("tauri://localhost/"));
    }

    #[test]
    fn other_schemes_are_blocked() {
        assert!(!allowed("file:///C:/"));
        assert!(!allowed("javascript:alert(1)"));
        assert!(!allowed("data:text/html,x"));
        assert!(!allowed("about:config"));
    }

    fn ui_allowed(url: &str, dev_url: Option<&str>) -> bool {
        let dev_url = dev_url.map(|dev| Url::parse(dev).unwrap());
        is_ui_navigation_allowed(&Url::parse(url).unwrap(), dev_url.as_ref())
    }

    #[test]
    fn ui_stays_on_quill_origin() {
        assert!(ui_allowed("http://tauri.localhost/index.html", None));
        assert!(ui_allowed("https://tauri.localhost/", None));
        assert!(ui_allowed("tauri://localhost/index.html", None));
        assert!(ui_allowed(
            "http://127.0.0.1:1430/index.html",
            Some("http://127.0.0.1:1430/")
        ));
    }

    #[test]
    fn ui_refuses_any_other_page() {
        assert!(!ui_allowed("https://exemple.fr/", None));
        assert!(!ui_allowed("http://127.0.0.1:1430/", None));
        assert!(!ui_allowed(
            "http://127.0.0.1:9999/",
            Some("http://127.0.0.1:1430/")
        ));
        assert!(!ui_allowed("http://tauri.localhost.exemple.fr/", None));
        assert!(!ui_allowed("about:blank", None));
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate_chars("abc", 5), "abc");
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("", 3), "");
    }

    #[test]
    fn truncate_cuts_on_char_boundary() {
        // `é` et l'emoji font plusieurs octets : la coupe compte des caractères.
        assert_eq!(truncate_chars("ééé", 2), "éé");
        assert_eq!(truncate_chars("a🪶b", 2), "a🪶");
        let long = "x".repeat(10_000);
        assert_eq!(truncate_chars(&long, 512).chars().count(), 512);
    }

    #[test]
    fn layout_keeps_bar_height_fixed() {
        let (ui, tab) = layout(LogicalSize::new(1000.0, 600.0));
        assert!((ui.size.height - BAR_HEIGHT).abs() < f64::EPSILON);
        assert!((ui.size.width - 1000.0).abs() < f64::EPSILON);
        assert!((tab.position.y - BAR_HEIGHT).abs() < f64::EPSILON);
        assert!((tab.size.height - (600.0 - BAR_HEIGHT)).abs() < f64::EPSILON);
    }

    #[test]
    fn layout_never_gives_a_negative_height() {
        let (ui, tab) = layout(LogicalSize::new(300.0, 10.0));
        assert!((ui.size.height - 10.0).abs() < f64::EPSILON);
        assert!(tab.size.height.abs() < f64::EPSILON);
    }

    #[test]
    fn window_title_appends_app_name() {
        assert_eq!(window_title("Exemple"), "Exemple - Quill");
        assert_eq!(window_title("  "), "Quill");
    }

    #[test]
    fn ui_update_escapes_hostile_title() {
        let update = UiUpdate {
            url: None,
            title: Some("\"});alert(1);//"),
            loading: None,
        };
        let json = serde_json::to_string(&update).unwrap();
        assert_eq!(json, r#"{"title":"\"});alert(1);//"}"#);
    }
}
