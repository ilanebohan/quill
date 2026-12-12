//! Analyse du texte tapé dans la barre d'adresse.
//!
//! [`resolve`] transforme ce texte en une URL à ouvrir : soit une adresse (`exemple.fr`,
//! `https://exemple.fr/chemin`, `localhost:3000`), soit une recherche sur le moteur choisi.
//! Les schémas dangereux (`javascript:`, `file:`, `data:`...) sont refusés.

use std::net::{Ipv4Addr, Ipv6Addr};

use serde::Serialize;
use url::Url;

/// Longueur maximale acceptée pour le texte tapé, en caractères.
pub const MAX_INPUT_CHARS: usize = 2048;

/// Schémas reconnus même sans `//` (`javascript:alert(1)`, `data:text/html,...`).
///
/// Sans cette liste, `javascript:alert(1)` ne contient pas `://` et partirait en recherche ;
/// ici il est reconnu puis refusé. `http` et `https` y figurent pour accepter `https:exemple.fr`.
const KNOWN_SCHEMES: &[&str] = &[
    "http",
    "https",
    "javascript",
    "vbscript",
    "file",
    "data",
    "blob",
    "about",
    "view-source",
    "ftp",
    "ws",
    "wss",
    "mailto",
    "tel",
    "chrome",
    "edge",
];

/// Moteur de recherche utilisé quand le texte tapé n'est pas une adresse.
///
/// Une seule valeur pour l'instant : l'enum prépare le futur réglage du moteur.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchEngine {
    /// `https://duckduckgo.com/?q=...`
    #[default]
    DuckDuckGo,
}

impl SearchEngine {
    /// Construit l'URL de recherche pour `query` (le texte est encodé, `&` et `#` compris).
    fn search_url(self, query: &str) -> Result<Url, AddressError> {
        let base = match self {
            Self::DuckDuckGo => "https://duckduckgo.com/",
        };
        // `parse_with_params` encode la requête : impossible d'y injecter un autre paramètre.
        Url::parse_with_params(base, &[("q", query)]).map_err(|_| AddressError::Invalid)
    }
}

/// Raison pour laquelle un texte tapé ne peut pas être ouvert.
///
/// Sérialisé vers l'interface (`"empty"`, `"too_long"`...) : ne contient ni l'URL ni le texte,
/// pour ne rien faire fuir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressError {
    /// Le texte est vide (ou ne contient que des espaces).
    #[error("l'adresse est vide")]
    Empty,
    /// Le texte dépasse [`MAX_INPUT_CHARS`] caractères.
    #[error("l'adresse est trop longue")]
    TooLong,
    /// Le schéma n'est ni `http` ni `https` (`javascript:`, `file:`...).
    #[error("ce type d'adresse n'est pas autorisé")]
    SchemeNotAllowed,
    /// Le texte ressemble à une adresse mais n'en est pas une valide.
    #[error("l'adresse est invalide")]
    Invalid,
}

/// Transforme le texte tapé dans la barre d'adresse en URL à ouvrir.
///
/// Règles, dans l'ordre :
/// 1. le texte est nettoyé (`trim`) ; vide ou plus de [`MAX_INPUT_CHARS`] caractères : erreur ;
/// 2. s'il commence par `<schéma>://` ou par un schéma connu (`javascript:`...), il n'est accepté
///    qu'en `http`/`https` ;
/// 3. sans espace et en forme d'hôte (`localhost[:port]`, IPv4, IPv6, `nom.tld`) : `https://`,
///    sauf `localhost` et `127.0.0.1` en `http://` (serveurs de dev sans TLS) ;
/// 4. sinon : recherche sur `engine`.
///
/// # Errors
///
/// Voir [`AddressError`].
pub fn resolve(input: &str, engine: SearchEngine) -> Result<Url, AddressError> {
    let text = input.trim();
    if text.is_empty() {
        return Err(AddressError::Empty);
    }
    if text.chars().count() > MAX_INPUT_CHARS {
        return Err(AddressError::TooLong);
    }

    if has_explicit_scheme(text) {
        return parse_explicit_url(text);
    }

    // « let chain » (Rust 2024) : chaque `let` ne réussit que si le précédent a réussi, et ses
    // variables (`kind`, `url`) sont utilisables dans la suite de la condition et dans le bloc.
    if !text.contains(char::is_whitespace)
        && let Some(kind) = host_kind(text)
        // Si l'analyse complète échoue (caractère interdit dans le chemin...), on cherche.
        && let Ok(url) = Url::parse(&format!("{}://{text}", kind.scheme()))
    {
        return Ok(url);
    }

    engine.search_url(text)
}

/// Vrai si le texte commence par un schéma (`https://`, `javascript:`...).
///
/// Seul le début du texte compte : `chat https://x` (recherche) ou `exemple.fr/?u=https://a.fr`
/// (adresse) ne commencent pas par un schéma.
fn has_explicit_scheme(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    if !is_scheme_syntax(scheme) {
        return false;
    }
    rest.starts_with("//")
        || KNOWN_SCHEMES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(scheme))
}

/// Vrai si `text` a la forme d'un schéma d'URL : une lettre, puis lettres, chiffres, `+`, `-`
/// ou `.` (RFC 3986). `localhost` en a la forme, mais n'est jamais suivi de `//` quand on le tape.
fn is_scheme_syntax(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Analyse un texte qui porte un schéma : seuls `http` et `https` sont acceptés.
fn parse_explicit_url(text: &str) -> Result<Url, AddressError> {
    let url = Url::parse(text).map_err(|_| AddressError::Invalid)?;
    // `Url` met le schéma en minuscules : `HTTPS://` donne bien `https`.
    match url.scheme() {
        "http" | "https" => Ok(url),
        _ => Err(AddressError::SchemeNotAllowed),
    }
}

/// Forme d'hôte reconnue dans un texte tapé sans schéma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostKind {
    /// `localhost` ou `127.0.0.1` : ouvert en `http`.
    Loopback,
    /// Nom de domaine ou adresse IP : ouvert en `https`.
    Remote,
}

impl HostKind {
    fn scheme(self) -> &'static str {
        match self {
            Self::Loopback => "http",
            Self::Remote => "https",
        }
    }
}

/// Dit si le texte (sans espace ni schéma) commence par un hôte, et lequel.
///
/// L'hôte est lu à la main plutôt que par `Url` : `Url` accepte `1.5` comme adresse IPv4
/// (`1.0.0.5`), alors qu'ici `1.5` doit partir en recherche.
fn host_kind(text: &str) -> Option<HostKind> {
    // La partie hôte[:port] s'arrête au premier `/`, `?` ou `#`.
    let authority = text.split(['/', '?', '#']).next().unwrap_or_default();
    // `user@hôte` : refusé comme adresse (sert surtout à déguiser un domaine).
    if authority.contains('@') {
        return None;
    }

    if let Some(rest) = authority.strip_prefix('[') {
        // IPv6 entre crochets : `[::1]` ou `[::1]:8080`.
        let (ip, after) = rest.split_once(']')?;
        ip.parse::<Ipv6Addr>().ok()?;
        let port_ok = after.is_empty() || after.strip_prefix(':').is_some_and(is_port);
        return port_ok.then_some(HostKind::Remote);
    }

    let host = match authority.split_once(':') {
        Some((host, port)) if is_port(port) => host,
        // Un `:` suivi d'autre chose qu'un port : pas une adresse (`note:pain`).
        Some(_) => return None,
        None => authority,
    };

    if host.eq_ignore_ascii_case("localhost") {
        return Some(HostKind::Loopback);
    }
    // `Ipv4Addr::from_str` exige exactement 4 nombres décimaux : `1.5` est refusé.
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(if ip == Ipv4Addr::LOCALHOST {
            HostKind::Loopback
        } else {
            HostKind::Remote
        });
    }
    if is_domain_name(host) {
        return Some(HostKind::Remote);
    }
    None
}

/// Vrai pour un numéro de port : uniquement des chiffres, au plus 65 535.
fn is_port(text: &str) -> bool {
    // `u16::from_str` accepterait un `+` en tête : on exige des chiffres seuls.
    text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u16>().is_ok()
}

/// Vrai pour un nom avec au moins un point dont le dernier morceau est alphabétique
/// (`exemple.fr`, pas `1.5` ni `exemple.`).
fn is_domain_name(host: &str) -> bool {
    let Some((name, tld)) = host.rsplit_once('.') else {
        return false;
    };
    !name.is_empty() && !tld.is_empty() && tld.chars().all(char::is_alphabetic)
}

#[cfg(test)]
mod tests {
    use super::{AddressError, MAX_INPUT_CHARS, SearchEngine, resolve};

    /// Raccourci : résout avec le moteur par défaut et renvoie l'URL en texte.
    fn ok(input: &str) -> String {
        resolve(input, SearchEngine::DuckDuckGo)
            .unwrap()
            .to_string()
    }

    fn err(input: &str) -> AddressError {
        resolve(input, SearchEngine::DuckDuckGo).unwrap_err()
    }

    #[test]
    fn bare_domain_gets_https() {
        assert_eq!(ok("exemple.fr"), "https://exemple.fr/");
    }

    #[test]
    fn full_https_url_is_kept() {
        assert_eq!(ok("https://exemple.fr/chemin"), "https://exemple.fr/chemin");
    }

    #[test]
    fn http_url_is_kept() {
        assert_eq!(ok("http://exemple.fr/"), "http://exemple.fr/");
    }

    #[test]
    fn domain_with_path_and_query() {
        assert_eq!(ok("exemple.fr/a?b=1#c"), "https://exemple.fr/a?b=1#c");
    }

    #[test]
    fn localhost_with_port_uses_http() {
        assert_eq!(ok("localhost:3000"), "http://localhost:3000/");
    }

    #[test]
    fn localhost_alone_uses_http() {
        assert_eq!(ok("localhost"), "http://localhost/");
    }

    #[test]
    fn loopback_ipv4_uses_http() {
        assert_eq!(ok("127.0.0.1:8080/api"), "http://127.0.0.1:8080/api");
    }

    #[test]
    fn other_ipv4_uses_https() {
        assert_eq!(ok("192.168.1.1"), "https://192.168.1.1/");
    }

    #[test]
    fn ipv6_with_port() {
        assert_eq!(ok("[::1]:8080"), "https://[::1]:8080/");
    }

    #[test]
    fn words_become_a_search() {
        assert_eq!(ok("chat noir"), "https://duckduckgo.com/?q=chat+noir");
    }

    #[test]
    fn decimal_number_is_a_search_not_an_ip() {
        assert_eq!(ok("1.5"), "https://duckduckgo.com/?q=1.5");
    }

    #[test]
    fn single_word_is_a_search() {
        assert_eq!(ok("quill"), "https://duckduckgo.com/?q=quill");
    }

    #[test]
    fn search_encodes_ampersand_and_hash() {
        assert_eq!(ok("a&b=c #d"), "https://duckduckgo.com/?q=a%26b%3Dc+%23d");
    }

    #[test]
    fn colon_in_words_is_a_search() {
        assert_eq!(ok("note:pain"), "https://duckduckgo.com/?q=note%3Apain");
    }

    #[test]
    fn surrounding_spaces_are_trimmed() {
        assert_eq!(ok("  exemple.fr \n"), "https://exemple.fr/");
    }

    #[test]
    fn uppercase_domain_is_lowercased() {
        assert_eq!(ok("EXEMPLE.FR"), "https://exemple.fr/");
    }

    #[test]
    fn uppercase_scheme_is_accepted() {
        assert_eq!(ok("HTTPS://exemple.fr"), "https://exemple.fr/");
    }

    #[test]
    fn empty_and_blank_are_refused() {
        assert_eq!(err(""), AddressError::Empty);
        assert_eq!(err("   \t"), AddressError::Empty);
    }

    #[test]
    fn too_long_is_refused() {
        let long = "a".repeat(MAX_INPUT_CHARS + 1);
        assert_eq!(err(&long), AddressError::TooLong);
        let limit = "a".repeat(MAX_INPUT_CHARS);
        assert!(resolve(&limit, SearchEngine::DuckDuckGo).is_ok());
    }

    #[test]
    fn javascript_scheme_is_refused() {
        assert_eq!(err("javascript:alert(1)"), AddressError::SchemeNotAllowed);
        assert_eq!(err("JavaScript:alert(1)"), AddressError::SchemeNotAllowed);
    }

    #[test]
    fn file_scheme_is_refused() {
        assert_eq!(err("file:///C:/"), AddressError::SchemeNotAllowed);
    }

    #[test]
    fn data_and_about_schemes_are_refused() {
        assert_eq!(
            err("data:text/html,<script>alert(1)</script>"),
            AddressError::SchemeNotAllowed
        );
        assert_eq!(err("about:config"), AddressError::SchemeNotAllowed);
    }

    #[test]
    fn unknown_scheme_with_slashes_is_refused() {
        assert_eq!(err("ftp://exemple.fr"), AddressError::SchemeNotAllowed);
        assert_eq!(err("tauri://localhost"), AddressError::SchemeNotAllowed);
    }

    #[test]
    fn broken_url_is_invalid() {
        assert_eq!(err("https://"), AddressError::Invalid);
    }

    #[test]
    fn userinfo_is_not_taken_as_an_address() {
        assert_eq!(
            ok("banque.fr@pirate.com"),
            "https://duckduckgo.com/?q=banque.fr%40pirate.com"
        );
    }

    #[test]
    fn scheme_inside_words_is_a_search() {
        assert_eq!(
            ok("comment configurer ssh://git"),
            "https://duckduckgo.com/?q=comment+configurer+ssh%3A%2F%2Fgit"
        );
    }

    #[test]
    fn url_in_query_string_stays_an_address() {
        assert_eq!(
            ok("exemple.fr/?u=https://a.fr"),
            "https://exemple.fr/?u=https://a.fr"
        );
        assert_eq!(
            ok("localhost:3000/?r=http://x"),
            "http://localhost:3000/?r=http://x"
        );
    }

    #[test]
    fn scheme_without_slashes_is_accepted() {
        assert_eq!(ok("https:exemple.fr"), "https://exemple.fr/");
    }

    #[test]
    fn host_edge_cases() {
        assert_eq!(ok("[::1]"), "https://[::1]/");
        assert_eq!(ok("LOCALHOST:8080"), "http://localhost:8080/");
        // Port hors limite : ce n'est pas une adresse.
        assert_eq!(
            ok("exemple.fr:99999"),
            "https://duckduckgo.com/?q=exemple.fr%3A99999"
        );
    }

    #[test]
    fn trailing_dot_or_numeric_tld_is_a_search() {
        assert_eq!(ok("exemple."), "https://duckduckgo.com/?q=exemple.");
        assert_eq!(ok("v1.2"), "https://duckduckgo.com/?q=v1.2");
    }
}
