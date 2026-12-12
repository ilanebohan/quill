//! Historique local des pages visitées, rangé dans une base `SQLite`.
//!
//! Rien ne quitte la machine : la base est un fichier du dossier de données de l'utilisateur
//! (choisi par `src-tauri`). Ce module ne connaît ni Tauri ni l'horloge réelle : l'heure est
//! toujours passée en paramètre, et les tests utilisent une base en mémoire.
//!
//! Règles de sécurité :
//! - toutes les requêtes ont des **paramètres liés** (`?1`, `?2`...) : une URL ou un titre hostile
//!   est stocké comme du texte, il ne peut pas devenir du SQL ;
//! - `secure_delete` est activé : une entrée effacée est écrasée dans le fichier, pas seulement
//!   marquée libre ;
//! - le journal reste celui par défaut de `SQLite` (pas de WAL, dont le fichier annexe garde des
//!   copies des pages effacées sur la durée). Limite connue : pendant une écriture, le fichier
//!   `-journal` contient brièvement les anciennes pages ; il est ensuite supprimé, pas écrasé,
//!   donc leur contenu peut rester dans l'espace libre du disque.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::tabs::{MAX_TITLE_CHARS, MAX_URL_CHARS, truncate_chars};

/// Nombre maximal d'entrées renvoyées par [`History::list`] (une « page » du panneau).
pub const PAGE_SIZE: usize = 50;

/// Longueur maximale gardée pour le texte recherché, en caractères.
pub const MAX_QUERY_CHARS: usize = 200;

/// Durée de conservation : les entrées plus vieilles sont purgées au démarrage.
pub const RETENTION: Duration = Duration::from_hours(90 * 24);

/// Version du schéma de la base, rangée dans `PRAGMA user_version`. Une future migration lira
/// cette valeur pour savoir quoi transformer.
pub const SCHEMA_VERSION: i32 = 1;

/// Création du schéma (version 1). `IF NOT EXISTS` : sans effet si la table existe déjà.
const SCHEMA_SQL: &str = "
    CREATE TABLE IF NOT EXISTS history_entries (
        id         INTEGER PRIMARY KEY,
        url        TEXT    NOT NULL,
        title      TEXT    NOT NULL DEFAULT '',
        visited_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS history_by_date ON history_entries (visited_at DESC, id DESC);
";

/// Une page de résultats, de la plus récente à la plus ancienne.
///
/// Le filtre texte est optionnel (`?1 IS NULL`) ; le curseur aussi (`?2 IS NULL`). `ESCAPE '\'` :
/// dans le motif, `\%` et `\_` sont des caractères ordinaires (voir [`like_pattern`]).
const LIST_SQL: &str = "
    SELECT id, url, title, visited_at
    FROM history_entries
    WHERE (?1 IS NULL OR url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\')
      AND (?2 IS NULL OR visited_at < ?2 OR (visited_at = ?2 AND id < ?3))
    ORDER BY visited_at DESC, id DESC
    LIMIT ?4
";

/// Instant exprimé en millisecondes depuis le 1er janvier 1970 (UTC), comme dans la base.
///
/// Un newtype : impossible de confondre un instant avec un id ou une durée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(i64);

impl Timestamp {
    /// L'instant `millis` millisecondes après le 1er janvier 1970.
    #[must_use]
    pub const fn from_millis(millis: i64) -> Self {
        Self(millis)
    }

    /// Le nombre de millisecondes depuis le 1er janvier 1970.
    #[must_use]
    pub const fn as_millis(self) -> i64 {
        self.0
    }

    /// Convertit une heure système. Une horloge réglée avant 1970 donne 0 ; une date trop
    /// lointaine pour un `i64` donne la plus grande valeur possible (pas de panique).
    #[must_use]
    pub fn from_system_time(time: SystemTime) -> Self {
        let millis = time
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis());
        Self(i64::try_from(millis).unwrap_or(i64::MAX))
    }

    /// L'instant `duration` plus tôt (borné au minimum possible, sans débordement).
    #[must_use]
    pub fn saturating_sub(self, duration: Duration) -> Self {
        let millis = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        Self(self.0.saturating_sub(millis))
    }
}

/// Limite de la purge : les entrées visitées avant cet instant sont trop vieilles
/// ([`RETENTION`]).
#[must_use]
pub fn retention_cutoff(now: Timestamp) -> Timestamp {
    now.saturating_sub(RETENTION)
}

/// Identifiant d'une entrée de l'historique (la clé `id` de la base).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryId(i64);

impl EntryId {
    /// Le nombre derrière l'id.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

impl From<i64> for EntryId {
    /// Un id reçu de l'interface. S'il n'existe pas, les opérations ne font rien.
    fn from(raw: i64) -> Self {
        Self(raw)
    }
}

/// URL prête à entrer dans l'historique : `http` ou `https`, sans identifiants
/// (`utilisateur:motdepasse@`), au plus [`MAX_URL_CHARS`] caractères.
///
/// Le seul moyen d'en obtenir une est [`sanitize_url`] : [`History::record`] ne peut donc pas
/// recevoir une URL non nettoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisitUrl(String);

impl VisitUrl {
    /// L'URL nettoyée.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Nettoie l'URL d'une page chargée avant de l'enregistrer.
///
/// Renvoie `None` pour tout ce qui n'est pas `http`/`https` (`about:blank`, `data:`...) ou
/// n'est pas une URL. Le chemin, les paramètres et l'ancre sont gardés.
#[must_use]
pub fn sanitize_url(raw: &str) -> Option<VisitUrl> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    // Les deux appels échouent seulement pour les URL sans hôte, impossibles en http(s) :
    // le résultat est ignoré sans risque.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(VisitUrl(
        truncate_chars(url.as_str(), MAX_URL_CHARS).to_owned(),
    ))
}

/// Une entrée de l'historique, telle qu'envoyée au panneau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Identifiant (pour la supprimer).
    pub id: EntryId,
    /// URL nettoyée de la page.
    pub url: String,
    /// Titre de la page (vide s'il n'est pas connu).
    pub title: String,
    /// Date de la visite.
    pub visited_at: Timestamp,
}

impl Entry {
    /// Lit une ligne de [`LIST_SQL`] (colonnes `id, url, title, visited_at`).
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: EntryId(row.get(0)?),
            url: row.get(1)?,
            title: row.get(2)?,
            visited_at: Timestamp(row.get(3)?),
        })
    }

    /// Le curseur qui désigne cette entrée.
    fn cursor(&self) -> Cursor {
        Cursor {
            visited_at: self.visited_at,
            id: self.id,
        }
    }
}

/// Position dans la liste : la page suivante commence juste après cette entrée.
///
/// Pagination « par curseur » plutôt que par `OFFSET` : la base saute directement à la bonne
/// place grâce à l'index, au lieu de relire et jeter toutes les entrées précédentes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// Date de la dernière entrée vue.
    pub visited_at: Timestamp,
    /// Id de la dernière entrée vue (départage deux visites à la même milliseconde).
    pub id: EntryId,
}

/// Une page de résultats de [`History::list`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Page {
    /// Les entrées, de la plus récente à la plus ancienne.
    pub entries: Vec<Entry>,
    /// Curseur à renvoyer pour la page suivante, `None` s'il n'y en a pas.
    pub next: Option<Cursor>,
}

/// Erreur de l'historique.
///
/// Les messages ne contiennent ni chemin, ni URL, ni détail de la base : le détail utile au
/// diagnostic est le code `SQLite` ([`HistoryError::sqlite_code`]).
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    /// `SQLite` a refusé l'opération (fichier illisible, disque plein, base corrompue...).
    #[error("la base de l'historique a refusé l'opération")]
    Database(#[source] rusqlite::Error),
    /// La base a été créée par une version plus récente de Quill.
    #[error("la base de l'historique vient d'une version plus récente de Quill")]
    UnsupportedVersion,
}

impl From<rusqlite::Error> for HistoryError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

impl HistoryError {
    /// Le code d'erreur `SQLite` (`CannotOpen`, `DiskFull`...), à journaliser à la place du
    /// message complet, qui peut contenir un chemin.
    #[must_use]
    pub fn sqlite_code(&self) -> Option<rusqlite::ErrorCode> {
        match self {
            Self::Database(error) => error.sqlite_error_code(),
            Self::UnsupportedVersion => None,
        }
    }
}

/// L'historique : une connexion ouverte à la base.
///
/// `rusqlite::Connection` peut changer de thread mais pas être partagée entre threads en même
/// temps : `src-tauri` la range derrière un `Mutex`.
#[derive(Debug)]
pub struct History {
    connection: Connection,
}

impl History {
    /// Ouvre (ou crée) la base du fichier `path`.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si le fichier ne peut pas être ouvert ou n'est pas une base
    /// `SQLite`, [`HistoryError::UnsupportedVersion`] si son schéma est plus récent.
    pub fn open(path: &Path) -> Result<Self, HistoryError> {
        Self::init(Connection::open(path)?)
    }

    /// Ouvre une base vide en mémoire (pour les tests).
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si `SQLite` n'a pas pu créer la base.
    pub fn open_in_memory() -> Result<Self, HistoryError> {
        Self::init(Connection::open_in_memory()?)
    }

    /// Active `secure_delete`, crée le schéma s'il manque et vérifie sa version.
    fn init(connection: Connection) -> Result<Self, HistoryError> {
        connection.pragma_update(None, "secure_delete", "ON")?;
        let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 => {
                // Base neuve : schéma et version écrits ensemble ou pas du tout.
                connection.execute_batch(&format!(
                    "BEGIN; {SCHEMA_SQL} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
                ))?;
            }
            SCHEMA_VERSION => {}
            _ => return Err(HistoryError::UnsupportedVersion),
        }
        // Une base corrompue s'ouvre souvent sans erreur : on lit la table tout de suite pour
        // le savoir au démarrage plutôt qu'à la première visite.
        connection.query_row("SELECT count(*) FROM history_entries", [], |row| {
            row.get::<_, i64>(0)
        })?;
        Ok(Self { connection })
    }

    /// Ajoute une visite de `url` à l'instant `now`, avec le titre déjà connu (coupé à
    /// [`MAX_TITLE_CHARS`] caractères).
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si l'écriture échoue.
    pub fn record(
        &self,
        url: &VisitUrl,
        title: &str,
        now: Timestamp,
    ) -> Result<EntryId, HistoryError> {
        self.connection.execute(
            "INSERT INTO history_entries (url, title, visited_at) VALUES (?1, ?2, ?3)",
            params![url.as_str(), truncate_chars(title, MAX_TITLE_CHARS), now.0],
        )?;
        Ok(EntryId(self.connection.last_insert_rowid()))
    }

    /// Remplace le titre de l'entrée `id` (coupé à [`MAX_TITLE_CHARS`] caractères). Sans effet
    /// si l'entrée n'existe plus.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si l'écriture échoue.
    pub fn set_title(&self, id: EntryId, title: &str) -> Result<(), HistoryError> {
        self.connection.execute(
            "UPDATE history_entries SET title = ?1 WHERE id = ?2",
            params![truncate_chars(title, MAX_TITLE_CHARS), id.0],
        )?;
        Ok(())
    }

    /// Une page d'au plus `limit` entrées (et jamais plus de [`PAGE_SIZE`]), de la plus récente
    /// à la plus ancienne, après le curseur `before` s'il est donné.
    ///
    /// `query` filtre sur l'URL et le titre : sans tenir compte de la casse des lettres
    /// ASCII, et `%` / `_` y sont du texte ordinaire. Vide ou blanc : pas de filtre.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si la lecture échoue.
    pub fn list(
        &self,
        query: Option<&str>,
        before: Option<Cursor>,
        limit: usize,
    ) -> Result<Page, HistoryError> {
        let limit = limit.min(PAGE_SIZE);
        let pattern = query
            .map(|text| truncate_chars(text.trim(), MAX_QUERY_CHARS))
            .filter(|text| !text.is_empty())
            .map(like_pattern);
        // Une entrée de plus que demandé : si elle existe, il y a une page suivante.
        let fetch = i64::try_from(limit + 1).unwrap_or(i64::MAX);
        let mut statement = self.connection.prepare_cached(LIST_SQL)?;
        let rows = statement.query_map(
            params![
                pattern,
                before.map(|cursor| cursor.visited_at.0),
                before.map(|cursor| cursor.id.0),
                fetch,
            ],
            Entry::from_row,
        )?;
        // `collect` sur des `Result` : s'arrête à la première erreur et la renvoie.
        let mut entries = rows.collect::<Result<Vec<_>, _>>()?;
        let next = if entries.len() > limit {
            entries.truncate(limit);
            entries.last().map(Entry::cursor)
        } else {
            None
        };
        Ok(Page { entries, next })
    }

    /// Supprime l'entrée `id`. Renvoie `false` si elle n'existait pas.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si l'écriture échoue.
    pub fn delete(&self, id: EntryId) -> Result<bool, HistoryError> {
        let deleted = self
            .connection
            .execute("DELETE FROM history_entries WHERE id = ?1", params![id.0])?;
        Ok(deleted > 0)
    }

    /// Vide l'historique. Renvoie le nombre d'entrées supprimées.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si l'écriture échoue.
    pub fn clear(&self) -> Result<usize, HistoryError> {
        Ok(self.connection.execute("DELETE FROM history_entries", [])?)
    }

    /// Supprime les visites antérieures à `cutoff`. Renvoie le nombre d'entrées supprimées.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si l'écriture échoue.
    pub fn purge_older_than(&self, cutoff: Timestamp) -> Result<usize, HistoryError> {
        Ok(self.connection.execute(
            "DELETE FROM history_entries WHERE visited_at < ?1",
            params![cutoff.0],
        )?)
    }

    /// Lit une entrée par son id (pour les tests et les vérifications).
    ///
    /// # Errors
    ///
    /// [`HistoryError::Database`] si la lecture échoue.
    pub fn get(&self, id: EntryId) -> Result<Option<Entry>, HistoryError> {
        Ok(self
            .connection
            .query_row(
                "SELECT id, url, title, visited_at FROM history_entries WHERE id = ?1",
                params![id.0],
                Entry::from_row,
            )
            .optional()?)
    }
}

/// Motif `LIKE` qui cherche `text` n'importe où : `%text%`, avec `\`, `%` et `_` échappés pour
/// que `100%` cherche bien « 100% » et pas « 100 suivi de n'importe quoi ».
fn like_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for character in text.chars() {
        if matches!(character, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

#[cfg(test)]
mod tests {
    use super::{
        EntryId, History, HistoryError, PAGE_SIZE, RETENTION, SCHEMA_VERSION, Timestamp,
        like_pattern, retention_cutoff, sanitize_url,
    };
    use crate::tabs::{MAX_TITLE_CHARS, MAX_URL_CHARS};
    use std::time::{Duration, UNIX_EPOCH};

    /// Liste vide, pour comparer avec `assert_eq!` (qui affiche la valeur en cas d'échec).
    const NO_URLS: [&str; 0] = [];

    fn history() -> History {
        History::open_in_memory().unwrap()
    }

    fn at(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    /// Enregistre `url` (qui doit être valide) à l'instant `millis`.
    fn visit(history: &History, url: &str, title: &str, millis: i64) -> EntryId {
        history
            .record(&sanitize_url(url).unwrap(), title, at(millis))
            .unwrap()
    }

    /// URL de toutes les entrées d'une page.
    fn urls(history: &History, query: Option<&str>) -> Vec<String> {
        history
            .list(query, None, PAGE_SIZE)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.url)
            .collect()
    }

    #[test]
    fn records_are_listed_newest_first() {
        let history = history();
        visit(&history, "https://a.fr/", "A", 1_000);
        visit(&history, "https://c.fr/", "C", 3_000);
        visit(&history, "https://b.fr/", "B", 2_000);
        assert_eq!(
            urls(&history, None),
            ["https://c.fr/", "https://b.fr/", "https://a.fr/"]
        );
    }

    #[test]
    fn recorded_entry_keeps_its_fields() {
        let history = history();
        let id = visit(&history, "https://exemple.fr/page?q=1#haut", "Exemple", 42);
        let entry = history.get(id).unwrap().unwrap();
        assert_eq!(entry.url, "https://exemple.fr/page?q=1#haut");
        assert_eq!(entry.title, "Exemple");
        assert_eq!(entry.visited_at, at(42));
    }

    #[test]
    fn title_is_completed_later() {
        let history = history();
        let id = visit(&history, "https://exemple.fr/", "", 1);
        history.set_title(id, "Titre arrivé après").unwrap();
        assert_eq!(
            history.get(id).unwrap().unwrap().title,
            "Titre arrivé après"
        );
        // Une entrée supprimée entre-temps : pas d'erreur.
        history.delete(id).unwrap();
        history.set_title(id, "Trop tard").unwrap();
        assert!(history.get(id).unwrap().is_none());
    }

    #[test]
    fn long_title_is_capped() {
        let history = history();
        let id = visit(&history, "https://exemple.fr/", &"é".repeat(5_000), 1);
        let title = history.get(id).unwrap().unwrap().title;
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
        history.set_title(id, &"x".repeat(5_000)).unwrap();
        let title = history.get(id).unwrap().unwrap().title;
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn pagination_has_no_duplicate_nor_gap() {
        let history = history();
        // 120 visites, dont des paires à la même milliseconde (départagées par l'id).
        for index in 0..120 {
            visit(&history, &format!("https://site{index}.fr/"), "", index / 2);
        }
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = history.list(None, before, PAGE_SIZE).unwrap();
            assert!(page.entries.len() <= PAGE_SIZE);
            seen.extend(page.entries.iter().map(|entry| entry.id));
            match page.next {
                Some(cursor) => before = Some(cursor),
                None => break,
            }
        }
        assert_eq!(seen.len(), 120);
        let mut unique = seen.clone();
        unique.sort_by_key(|id| id.get());
        unique.dedup();
        assert_eq!(unique.len(), 120);
        // Ordre : dates décroissantes, puis ids décroissants.
        let expected: Vec<i64> = (1..=120).rev().collect();
        let got: Vec<i64> = seen.iter().map(|id| id.get()).collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn last_page_has_no_cursor() {
        let history = history();
        for index in 0..50 {
            visit(&history, "https://exemple.fr/", "", index);
        }
        let page = history.list(None, None, PAGE_SIZE).unwrap();
        assert_eq!(page.entries.len(), 50);
        assert_eq!(page.next, None);
    }

    #[test]
    fn limit_is_capped_to_a_page() {
        let history = history();
        for index in 0..60 {
            visit(&history, "https://exemple.fr/", "", index);
        }
        let page = history.list(None, None, 10_000).unwrap();
        assert_eq!(page.entries.len(), PAGE_SIZE);
        assert!(page.next.is_some());
        assert_eq!(history.list(None, None, 0).unwrap().entries, []);
    }

    #[test]
    fn search_matches_url_and_title_ignoring_case() {
        let history = history();
        visit(&history, "https://rust-lang.org/", "Rust", 1);
        visit(&history, "https://exemple.fr/", "Le livre de RUST", 2);
        visit(&history, "https://autre.fr/", "Autre", 3);
        assert_eq!(
            urls(&history, Some("rust")),
            ["https://exemple.fr/", "https://rust-lang.org/"]
        );
        assert_eq!(urls(&history, Some("  EXEMPLE ")), ["https://exemple.fr/"]);
        // Requête vide ou blanche : pas de filtre.
        assert_eq!(urls(&history, Some("   ")).len(), 3);
        assert_eq!(urls(&history, Some("introuvable")), NO_URLS);
    }

    #[test]
    fn search_treats_wildcards_as_text() {
        let history = history();
        visit(&history, "https://a.fr/", "100% bio", 1);
        visit(&history, "https://b.fr/", "100 pour cent", 2);
        visit(&history, "https://c.fr/", "mon_fichier", 3);
        visit(&history, "https://d.fr/", "monXfichier", 4);
        visit(&history, "https://e.fr/", r"C:\dossier", 5);
        assert_eq!(urls(&history, Some("100%")), ["https://a.fr/"]);
        assert_eq!(urls(&history, Some("mon_f")), ["https://c.fr/"]);
        assert_eq!(urls(&history, Some(r"C:\d")), ["https://e.fr/"]);
        assert_eq!(urls(&history, Some("%")), ["https://a.fr/"]);
    }

    #[test]
    fn long_query_is_capped() {
        let history = history();
        visit(&history, "https://exemple.fr/", &"a".repeat(300), 1);
        // 1 000 « a » : seuls les 200 premiers comptent, l'entrée est trouvée.
        assert_eq!(urls(&history, Some(&"a".repeat(1_000))).len(), 1);
    }

    #[test]
    fn search_paginates_too() {
        let history = history();
        for index in 0..70 {
            let url = if index % 2 == 0 {
                format!("https://pair{index}.fr/")
            } else {
                format!("https://impair{index}.fr/")
            };
            visit(&history, &url, "", index);
        }
        let first = history.list(Some("pair"), None, PAGE_SIZE).unwrap();
        // « pair » est aussi dans « impair » : les 70 correspondent.
        assert_eq!(first.entries.len(), PAGE_SIZE);
        let second = history.list(Some("pair"), first.next, PAGE_SIZE).unwrap();
        assert_eq!(second.entries.len(), 20);
        assert_eq!(second.next, None);
    }

    #[test]
    fn hostile_text_is_stored_as_is() {
        let history = history();
        let hostile = "'); DROP TABLE history_entries; --";
        let id = visit(&history, "https://exemple.fr/", hostile, 1);
        assert_eq!(history.get(id).unwrap().unwrap().title, hostile);
        assert_eq!(urls(&history, Some(hostile)), ["https://exemple.fr/"]);
        // La table existe toujours.
        visit(&history, "https://b.fr/", "", 2);
        assert_eq!(urls(&history, None).len(), 2);
    }

    #[test]
    fn delete_removes_one_entry() {
        let history = history();
        let first = visit(&history, "https://a.fr/", "", 1);
        visit(&history, "https://b.fr/", "", 2);
        assert!(history.delete(first).unwrap());
        assert!(!history.delete(first).unwrap());
        assert!(!history.delete(EntryId::from(9_999)).unwrap());
        assert_eq!(urls(&history, None), ["https://b.fr/"]);
    }

    #[test]
    fn clear_removes_everything() {
        let history = history();
        visit(&history, "https://a.fr/", "", 1);
        visit(&history, "https://b.fr/", "", 2);
        assert_eq!(history.clear().unwrap(), 2);
        assert_eq!(urls(&history, None), NO_URLS);
        assert_eq!(history.clear().unwrap(), 0);
    }

    #[test]
    fn purge_removes_only_old_entries() {
        let history = history();
        let day = 24 * 60 * 60 * 1_000;
        let now = 200 * day;
        visit(&history, "https://vieux.fr/", "", now - 91 * day);
        visit(&history, "https://limite.fr/", "", now - 90 * day);
        visit(&history, "https://recent.fr/", "", now - day);
        let removed = history.purge_older_than(retention_cutoff(at(now))).unwrap();
        assert_eq!(removed, 1);
        assert_eq!(
            urls(&history, None),
            ["https://recent.fr/", "https://limite.fr/"]
        );
    }

    #[test]
    fn retention_is_ninety_days() {
        assert_eq!(RETENTION.as_secs(), 90 * 86_400);
        assert_eq!(
            retention_cutoff(at(90 * 86_400_000 + 5)),
            Timestamp::from_millis(5)
        );
        // Pas de débordement près de la borne basse.
        assert_eq!(
            retention_cutoff(at(i64::MIN + 1)),
            Timestamp::from_millis(i64::MIN)
        );
    }

    #[test]
    fn timestamps_from_system_time() {
        assert_eq!(Timestamp::from_system_time(UNIX_EPOCH), at(0));
        assert_eq!(
            Timestamp::from_system_time(UNIX_EPOCH + Duration::from_millis(1_500)),
            at(1_500)
        );
        // Horloge avant 1970 : 0, pas de panique.
        let before = UNIX_EPOCH.checked_sub(Duration::from_secs(10)).unwrap();
        assert_eq!(Timestamp::from_system_time(before), at(0));
    }

    #[test]
    fn schema_version_and_secure_delete_are_set() {
        let history = history();
        let version: i32 = history
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let secure: i64 = history
            .connection
            .pragma_query_value(None, "secure_delete", |row| row.get(0))
            .unwrap();
        assert_eq!(secure, 1);
    }

    #[test]
    fn file_database_keeps_entries_and_refuses_newer_schema() {
        let path =
            std::env::temp_dir().join(format!("quill-history-test-{}.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let history = History::open(&path).unwrap();
            visit(&history, "https://exemple.fr/", "Exemple", 1);
            let mode: String = history
                .connection
                .pragma_query_value(None, "journal_mode", |row| row.get(0))
                .unwrap();
            // Journal par défaut (pas de WAL).
            assert_eq!(mode, "delete");
        }
        {
            let history = History::open(&path).unwrap();
            assert_eq!(urls(&history, None), ["https://exemple.fr/"]);
            history
                .connection
                .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }
        assert!(matches!(
            History::open(&path),
            Err(HistoryError::UnsupportedVersion)
        ));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn corrupt_file_is_refused_without_panic() {
        let path = std::env::temp_dir().join(format!(
            "quill-history-corrupt-{}.sqlite3",
            std::process::id()
        ));
        std::fs::write(&path, b"ceci n'est pas une base SQLite, juste du texte").unwrap();
        let error = History::open(&path).unwrap_err();
        assert!(matches!(error, HistoryError::Database(_)));
        assert!(error.sqlite_code().is_some());
        // Le message ne contient pas le chemin.
        assert!(!error.to_string().contains("quill-history-corrupt"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn sanitize_keeps_web_urls() {
        assert_eq!(
            sanitize_url("https://exemple.fr/a?b=c#d").unwrap().as_str(),
            "https://exemple.fr/a?b=c#d"
        );
        assert_eq!(
            sanitize_url("http://localhost:3000/").unwrap().as_str(),
            "http://localhost:3000/"
        );
    }

    #[test]
    fn sanitize_removes_credentials() {
        assert_eq!(
            sanitize_url("https://moi:secret@exemple.fr/")
                .unwrap()
                .as_str(),
            "https://exemple.fr/"
        );
        assert_eq!(
            sanitize_url("https://moi@exemple.fr/").unwrap().as_str(),
            "https://exemple.fr/"
        );
    }

    #[test]
    fn sanitize_refuses_other_schemes() {
        assert!(sanitize_url("about:blank").is_none());
        assert!(sanitize_url("file:///C:/").is_none());
        assert!(sanitize_url("data:text/html,x").is_none());
        assert!(sanitize_url("javascript:alert(1)").is_none());
        assert!(sanitize_url("pas une url").is_none());
        assert!(sanitize_url("").is_none());
    }

    #[test]
    fn sanitize_caps_length() {
        let long = format!("https://exemple.fr/{}", "a".repeat(5_000));
        let url = sanitize_url(&long).unwrap();
        assert_eq!(url.as_str().chars().count(), MAX_URL_CHARS);
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("abc"), "%abc%");
        assert_eq!(like_pattern("100%"), r"%100\%%");
        assert_eq!(like_pattern("a_b"), r"%a\_b%");
        assert_eq!(like_pattern(r"a\b"), r"%a\\b%");
    }
}
