//! SQLite persistence for DNS benchmark candidate shortlists.
//!
//! Only the *identities* of the resolvers that passed a measured run are
//! stored (plus when and under which catalog revision they were saved).
//! Latency numbers are never persisted as if they were live data: a quick
//! retest always re-measures, and a shortlist saved under an older catalog
//! revision (or older than [`crate::dns_benchmark::SHORTLIST_MAX_AGE_SECS`])
//! is refused by `select_quick_retest` in favour of a full scan.
//!
//! The database lives next to `settings.toml`
//! (`%APPDATA%\TITAN Control\titan-control.db` on Windows) and is only
//! written after a benchmark completes, keeping steady-state disk writes
//! at zero.

use crate::config::AppConfig;
use crate::dns_benchmark::{CandidateShortlist, FilterClass};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Schema supplied with the DNS benchmark core (owner-provided SQL).
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS dns_candidate_shortlists (
    benchmark_profile_id TEXT NOT NULL,
    filter_class         TEXT NOT NULL,
    catalog_revision     TEXT NOT NULL,
    saved_at_unix_secs   INTEGER NOT NULL,
    rank                 INTEGER NOT NULL,
    endpoint_id          TEXT NOT NULL,
    PRIMARY KEY (benchmark_profile_id, filter_class, rank),
    UNIQUE (benchmark_profile_id, filter_class, endpoint_id)
);
";

pub fn database_path() -> Result<PathBuf> {
    Ok(AppConfig::default_directory()?.join("titan-control.db"))
}

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create database directory {}", parent.display()))?;
    }
    let conn = Connection::open(path)
        .with_context(|| format!("could not open DNS database at {}", path.display()))?;
    init(&conn)?;
    Ok(conn)
}

fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)
        .context("could not create DNS shortlist schema")?;
    Ok(())
}

fn filter_class_name(filter_class: FilterClass) -> &'static str {
    match filter_class {
        FilterClass::Standard => "standard",
        FilterClass::Security => "security",
        FilterClass::Family => "family",
        FilterClass::AdsAndTrackers => "ads_and_trackers",
        FilterClass::Configurable => "configurable",
        FilterClass::Unknown => "unknown",
    }
}

fn filter_class_from_name(name: &str) -> FilterClass {
    match name {
        "standard" => FilterClass::Standard,
        "security" => FilterClass::Security,
        "family" => FilterClass::Family,
        "ads_and_trackers" => FilterClass::AdsAndTrackers,
        "configurable" => FilterClass::Configurable,
        _ => FilterClass::Unknown,
    }
}

/// Replaces the stored shortlist for each (profile, filter class) pair with
/// the freshly measured one. Returns how many shortlists were saved.
pub fn save_shortlists(conn: &mut Connection, shortlists: &[CandidateShortlist]) -> Result<usize> {
    let tx = conn
        .transaction()
        .context("could not start DNS shortlist transaction")?;

    for shortlist in shortlists {
        let class_name = filter_class_name(shortlist.filter_class);
        tx.execute(
            "DELETE FROM dns_candidate_shortlists \
             WHERE benchmark_profile_id = ?1 AND filter_class = ?2",
            params![shortlist.benchmark_profile_id, class_name],
        )
        .context("could not clear previous DNS shortlist")?;

        for (rank, endpoint_id) in shortlist.endpoint_ids.iter().enumerate() {
            tx.execute(
                "INSERT INTO dns_candidate_shortlists \
                 (benchmark_profile_id, filter_class, catalog_revision, saved_at_unix_secs, rank, endpoint_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    shortlist.benchmark_profile_id,
                    class_name,
                    shortlist.catalog_revision,
                    shortlist.saved_at_unix_secs as i64,
                    rank as i64,
                    endpoint_id,
                ],
            )
            .context("could not save DNS shortlist row")?;
        }
    }

    tx.commit()
        .context("could not commit DNS shortlist transaction")?;
    Ok(shortlists.len())
}

type ShortlistKey = (String, String, String, i64);

/// Loads every stored shortlist, grouped by
/// (profile, filter class, catalog revision, saved-at) with rank order kept.
pub fn load_shortlists(conn: &Connection) -> Result<Vec<CandidateShortlist>> {
    let mut stmt = conn
        .prepare(
            "SELECT benchmark_profile_id, filter_class, catalog_revision, saved_at_unix_secs, endpoint_id \
             FROM dns_candidate_shortlists \
             ORDER BY benchmark_profile_id, filter_class, rank",
        )
        .context("could not prepare DNS shortlist query")?;

    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .context("could not query DNS shortlists")?;

    let mut shortlists: Vec<CandidateShortlist> = Vec::new();
    for row in rows {
        let (profile_id, class_name, revision, saved_at, endpoint_id) =
            row.context("could not read DNS shortlist row")?;
        let key: ShortlistKey = (
            profile_id.clone(),
            class_name.clone(),
            revision.clone(),
            saved_at,
        );
        let existing = shortlists.iter_mut().find(|s| {
            (
                s.benchmark_profile_id.clone(),
                filter_class_name(s.filter_class).to_owned(),
                s.catalog_revision.clone(),
                s.saved_at_unix_secs as i64,
            ) == key
        });
        match existing {
            Some(shortlist) => shortlist.endpoint_ids.push(endpoint_id),
            None => shortlists.push(CandidateShortlist {
                schema_version: 1,
                benchmark_profile_id: profile_id,
                filter_class: filter_class_from_name(&class_name),
                catalog_revision: revision,
                saved_at_unix_secs: saved_at.max(0) as u64,
                endpoint_ids: vec![endpoint_id],
            }),
        }
    }
    Ok(shortlists)
}

/// Opens the application database and stores a freshly measured shortlist
/// set. Called from the DNS worker thread after a run completes.
pub fn save_current_shortlists(shortlists: &[CandidateShortlist]) -> Result<usize> {
    let mut conn = open(&database_path()?)?;
    save_shortlists(&mut conn, shortlists)
}

/// Opens the application database and loads the stored shortlists.
/// Called from the DNS worker thread before a quick retest.
pub fn load_current_shortlists() -> Result<Vec<CandidateShortlist>> {
    let conn = open(&database_path()?)?;
    load_shortlists(&conn)
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_connection() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory database opens");
        init(&conn).expect("schema applies");
        conn
    }

    fn shortlist(class: FilterClass, saved_at: u64, ids: &[&str]) -> CandidateShortlist {
        CandidateShortlist {
            schema_version: 1,
            benchmark_profile_id: "global".into(),
            filter_class: class,
            catalog_revision: crate::dns_benchmark::DNS_CATALOG_REVISION.into(),
            saved_at_unix_secs: saved_at,
            endpoint_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    #[test]
    fn shortlists_round_trip_with_rank_order_preserved() {
        let mut conn = memory_connection();
        let saved = vec![
            shortlist(FilterClass::Standard, 100, &["b-second", "a-first"]),
            shortlist(FilterClass::Security, 200, &["only-one"]),
        ];
        assert_eq!(save_shortlists(&mut conn, &saved).expect("save"), 2);

        let loaded = load_shortlists(&conn).expect("load");
        assert_eq!(loaded.len(), 2);
        let standard = loaded
            .iter()
            .find(|s| s.filter_class == FilterClass::Standard)
            .expect("standard shortlist present");
        assert_eq!(standard.endpoint_ids, vec!["b-second", "a-first"]);
        assert_eq!(standard.saved_at_unix_secs, 100);
        let security = loaded
            .iter()
            .find(|s| s.filter_class == FilterClass::Security)
            .expect("security shortlist present");
        assert_eq!(security.endpoint_ids, vec!["only-one"]);
    }

    #[test]
    fn saving_replaces_the_previous_shortlist_for_the_same_class() {
        let mut conn = memory_connection();
        save_shortlists(
            &mut conn,
            &[shortlist(FilterClass::Standard, 100, &["old-1", "old-2"])],
        )
        .expect("first save");
        save_shortlists(
            &mut conn,
            &[shortlist(FilterClass::Standard, 300, &["new-1"])],
        )
        .expect("second save");

        let loaded = load_shortlists(&conn).expect("load");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].endpoint_ids, vec!["new-1"]);
        assert_eq!(loaded[0].saved_at_unix_secs, 300);
    }

    #[test]
    fn empty_database_loads_no_shortlists() {
        let conn = memory_connection();
        assert!(load_shortlists(&conn).expect("load").is_empty());
    }

    #[test]
    fn every_filter_class_name_round_trips() {
        for class in [
            FilterClass::Standard,
            FilterClass::Security,
            FilterClass::Family,
            FilterClass::AdsAndTrackers,
            FilterClass::Configurable,
            FilterClass::Unknown,
        ] {
            assert_eq!(filter_class_from_name(filter_class_name(class)), class);
        }
        assert_eq!(filter_class_from_name("bogus"), FilterClass::Unknown);
    }
}
