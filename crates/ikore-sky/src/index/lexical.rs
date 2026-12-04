use std::collections::{BTreeSet, HashSet};

use rusqlite::params;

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
    let transaction = connection.transaction()?;
    require_generation(&transaction, project_id(handle)?, generation)?;
    let expression = literal_match_expression(query);
    if expression.is_empty() || eligible_stars.is_some_and(<[StarId]>::is_empty) {
        return Ok(Vec::new());
    }
    let eligible = eligible_stars.map(|ids| ids.iter().collect::<HashSet<_>>());
    let mut statement = transaction.prepare(
        "SELECT stars.id, bm25(stars_fts, 1.0, 1.0, 1.0)
         FROM stars_fts JOIN stars ON stars.row_id = stars_fts.rowid
         WHERE stars_fts MATCH ?1 AND stars.branch_ref = ?2
           AND stars.from_generation <= ?3
           AND (stars.to_generation IS NULL OR stars.to_generation > ?3)
           AND stars.state IN ('verified','unverified','pending','stale')
         ORDER BY 2 ASC, stars.id ASC",
    )?;
    let rows = statement.query_map(
        params![expression, generation.branch_ref, generation.seq],
        |row| {
            Ok(LexicalHit {
                star_id: StarId(row.get(0)?),
                bm25_score: row.get(1)?,
            })
        },
    )?;
    let mut hits = Vec::new();
    for row in rows {
        let hit = row?;
        if eligible
            .as_ref()
            .is_none_or(|ids| ids.contains(&hit.star_id))
        {
            hits.push(hit);
        }
    }
    Ok(hits)
}

fn literal_match_expression(query: &str) -> String {
    query
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .filter(|term| term.chars().any(char::is_alphanumeric))
        .map(str::to_lowercase)
        .collect::<BTreeSet<_>>()
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ")
}
