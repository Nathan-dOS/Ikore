use rusqlite::{Connection, params};

use crate::observatory::StarId;

use super::database::{connect, project_id, require_generation};
use super::{GenerationIdentity, IndexError, LexicalHit, SkyIndexHandle};

pub fn fts5_search_stars(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
    query: &str,
    eligible_stars: Option<&[StarId]>,
) -> Result<Vec<LexicalHit>, IndexError> {
    let mut connection = connect(handle, false)?;
    connection.pragma_update(None, "temp_store", "MEMORY")?;
    let transaction = connection.transaction()?;
    require_generation(&transaction, project_id(handle)?, generation)?;
    if query.is_empty() || eligible_stars.is_some_and(<[StarId]>::is_empty) {
        return Ok(Vec::new());
    }

    // FTS5 BM25 uses table-wide statistics. Populate a connection-local corpus
    // from the pinned SQLite snapshot so all statistics use the same universe.
    transaction.execute_batch(
        "CREATE VIRTUAL TABLE temp.lexical_scope USING fts5(title, heading, text, tokenize = 'unicode61');
         CREATE VIRTUAL TABLE temp.query_terms USING fts5vocab(lexical_scope, 'row');",
    )?;
    let expression = literal_match_expression(&transaction, query)?;
    if expression.is_empty() {
        return Ok(Vec::new());
    }

    let scope_join = if let Some(ids) = eligible_stars {
        transaction.execute_batch(
            "CREATE TEMP TABLE eligible_stars(id TEXT PRIMARY KEY) WITHOUT ROWID;",
        )?;
        let mut insert = transaction.prepare("INSERT OR IGNORE INTO eligible_stars VALUES (?1)")?;
        for id in ids {
            insert.execute([&id.0])?;
        }
        "JOIN eligible_stars ON eligible_stars.id = stars.id"
    } else {
        ""
    };
    transaction.execute(
        &format!(
            "INSERT INTO lexical_scope(rowid, title, heading, text)
             SELECT stars.row_id, stars_fts.title, stars_fts.heading, stars_fts.text
             FROM stars JOIN stars_fts ON stars_fts.rowid = stars.row_id
             {scope_join}
             WHERE stars.branch_ref = ?1 AND stars.from_generation <= ?2
               AND (stars.to_generation IS NULL OR stars.to_generation > ?2)
               AND stars.state IN ('verified','unverified','pending','stale')"
        ),
        params![generation.branch_ref, generation.seq],
    )?;
    let mut statement = transaction.prepare(
        "SELECT stars.id, bm25(lexical_scope, 1.0, 1.0, 1.0)
         FROM lexical_scope JOIN stars ON stars.row_id = lexical_scope.rowid
         WHERE lexical_scope MATCH ?1 ORDER BY 2 ASC, stars.id ASC",
    )?;
    let rows = statement.query_map([expression], |row| {
        Ok(LexicalHit {
            star_id: StarId(row.get(0)?),
            bm25_score: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn literal_match_expression(connection: &Connection, query: &str) -> rusqlite::Result<String> {
    // A vocabulary row is already one distinct token normalized by unicode61.
    connection.execute("INSERT INTO lexical_scope(text) VALUES (?1)", [query])?;
    let terms: Vec<String> = connection
        .prepare("SELECT term FROM query_terms ORDER BY term")?
        .query_map([], |row| {
            let term: String = row.get(0)?;
            Ok(format!("\"{}\"", term.replace('"', "\"\"")))
        })?
        .collect::<Result<_, _>>()?;
    connection.execute("DELETE FROM lexical_scope", [])?;
    Ok(terms.join(" OR "))
}
