use ikore_text_policy::secret_redactor::SANITIZATION_POLICY_VERSION;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::database::{connect, index_unavailable, project_id, require_generation};
use super::embeddings::{
    BACKGROUND_BATCH_LIMIT, EMBEDDING_KEEP_ALIVE, bisect_document_chunk,
    build_document_embedding_input, is_valid_cached_vector, projection, split_document_chunks,
    validate_embedding_batch,
};
use super::{
    BinaryVector, EmbeddingModelPin, EmbeddingProvider, GenerationIdentity, IndexError,
    IndexErrorCode, SkyIndexHandle, encode_and_validate_vector, verify_model_digest,
};

/// Counts the content tokens for the exact tokenizer tied to the supplied model pin.
pub trait DocumentTokenCounter {
    fn count_content_tokens(
        &mut self,
        pin: &EmbeddingModelPin,
        content: &str,
    ) -> Result<usize, IndexError>;
}

#[derive(Clone, Copy)]
enum Entity {
    Constellation,
    Star,
}

impl Entity {
    fn table(self) -> &'static str {
        match self {
            Self::Constellation => "constellation_embeddings",
            Self::Star => "star_embeddings",
        }
    }

    fn documents(self) -> &'static str {
        match self {
            Self::Constellation => "constellations",
            Self::Star => "stars",
        }
    }
}

struct PendingDocument {
    entity: Entity,
    id: String,
    content: String,
    cache_key: String,
}

/// Repairs the generation's embedding cache in background batches before publishing it atomically.
pub fn reconcile_pending_embeddings(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
    pin: &EmbeddingModelPin,
    token_counter: &mut dyn DocumentTokenCounter,
    provider: &mut dyn EmbeddingProvider,
) -> Result<usize, IndexError> {
    let project = project_id(handle)?;
    let mut documents = Vec::new();
    {
        let mut connection = connect(handle, false)?;
        let transaction = connection.transaction()?;
        require_generation(&transaction, project, generation)?;
        for entity in [Entity::Constellation, Entity::Star] {
            collect_pending_documents(&transaction, entity, generation, pin, &mut documents)?;
        }
    }
    if documents.is_empty() {
        return Ok(0);
    }

    verify_model_digest(pin, &provider.check_model_digest()?)?;
    let blocks = documents
        .iter()
        .enumerate()
        .map(|(index, document)| {
            let chunks = split_document_chunks(&document.content, pin)?;
            Ok(chunks.into_iter().map(move |chunk| (index, chunk)))
        })
        .collect::<Result<Vec<_>, IndexError>>()?;
    let blocks: Vec<_> = blocks.into_iter().flatten().collect();
    let mut vectors = vec![Vec::new(); documents.len()];
    for batch in blocks.chunks(BACKGROUND_BATCH_LIMIT) {
        embed_with_context_retry(batch, pin, token_counter, provider, &mut vectors)?;
    }
    let vectors = vectors
        .iter()
        .map(|chunks| encode_and_validate_vector(chunks, pin.dimension))
        .collect::<Result<Vec<_>, _>>()?;

    let mut connection = connect(handle, true)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    require_generation(&transaction, project, generation)?;
    for entity in [Entity::Constellation, Entity::Star] {
        invalidate_other_models(&transaction, entity, pin)?;
    }
    for (document, vector) in documents.iter().zip(&vectors) {
        store_embedding(&transaction, document, vector, pin)?;
    }
    transaction.commit()?;
    Ok(documents.len())
}

fn invalidate_other_models(
    connection: &Connection,
    entity: Entity,
    pin: &EmbeddingModelPin,
) -> Result<(), IndexError> {
    connection.execute(
        &format!(
            "DELETE FROM {} WHERE model <> ?1 OR model_digest <> ?2",
            entity.table()
        ),
        params![pin.tag, pin.manifest_sha256],
    )?;
    Ok(())
}

fn collect_pending_documents(
    connection: &Connection,
    entity: Entity,
    generation: &GenerationIdentity,
    pin: &EmbeddingModelPin,
    work: &mut Vec<PendingDocument>,
) -> Result<(), IndexError> {
    let mut cached = connection.prepare(&format!(
        "SELECT vector FROM {} WHERE id = ?1 AND cache_key_sha256 = ?2
           AND model = ?3 AND model_digest = ?4",
        entity.table(),
    ))?;
    let state = match entity {
        Entity::Constellation => "",
        Entity::Star => " AND state IN ('verified','unverified','pending','stale')",
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id, embedding_text FROM {}
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
           AND embedding_text IS NOT NULL{state} ORDER BY id",
        entity.documents(),
    ))?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, content) = row?;
        if content.is_empty() {
            continue;
        }
        let prepared = projection(
            content,
            &generation.project_id,
            pin,
            SANITIZATION_POLICY_VERSION,
        )?;
        let cache_key = prepared.cache_key_sha256;
        let valid = cached
            .query_row(
                params![id, cache_key, pin.tag, pin.manifest_sha256],
                |row| {
                    Ok(match row.get_ref(0)? {
                        ValueRef::Blob(bytes) => is_valid_cached_vector(bytes, pin.dimension),
                        _ => false,
                    })
                },
            )
            .optional()?
            .unwrap_or(false);
        if !valid {
            work.push(PendingDocument {
                entity,
                id,
                content: prepared.normalized_text,
                cache_key,
            });
        }
    }
    Ok(())
}

type ChunkVectors = Vec<(usize, Vec<f32>)>;

fn embed_with_context_retry(
    blocks: &[(usize, &str)],
    pin: &EmbeddingModelPin,
    token_counter: &mut dyn DocumentTokenCounter,
    provider: &mut dyn EmbeddingProvider,
    output: &mut [ChunkVectors],
) -> Result<(), IndexError> {
    let inputs: Vec<_> = blocks
        .iter()
        .map(|(_, text)| build_document_embedding_input(text))
        .collect();
    match provider.embed_batch(&inputs, EMBEDDING_KEEP_ALIVE) {
        Ok(vectors) => {
            validate_embedding_batch(&vectors, blocks.len(), Some(pin.dimension))?;
            for (&(document, content), vector) in blocks.iter().zip(vectors) {
                let count = token_counter.count_content_tokens(pin, content)?;
                output
                    .get_mut(document)
                    .ok_or_else(index_unavailable)?
                    .push((count, vector));
            }
            Ok(())
        }
        Err(error) if error.code == IndexErrorCode::ContextLimitExceeded => {
            if let [(document, content)] = blocks {
                let (left, right) = bisect_document_chunk(content)?;
                embed_with_context_retry(
                    &[(*document, left)],
                    pin,
                    token_counter,
                    provider,
                    output,
                )?;
                embed_with_context_retry(
                    &[(*document, right)],
                    pin,
                    token_counter,
                    provider,
                    output,
                )
            } else {
                let (left, right) = blocks.split_at(blocks.len() / 2);
                embed_with_context_retry(left, pin, token_counter, provider, output)?;
                embed_with_context_retry(right, pin, token_counter, provider, output)
            }
        }
        Err(error) => Err(error),
    }
}

fn store_embedding(
    connection: &Connection,
    document: &PendingDocument,
    vector: &BinaryVector,
    pin: &EmbeddingModelPin,
) -> Result<(), IndexError> {
    connection.execute(
        &format!(
            "INSERT INTO {}(id, model, model_digest, cache_key_sha256, vector)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id, cache_key_sha256) DO UPDATE SET vector = excluded.vector",
            document.entity.table(),
        ),
        params![
            document.id,
            pin.tag,
            pin.manifest_sha256,
            document.cache_key,
            vector.bytes_le
        ],
    )?;
    Ok(())
}
