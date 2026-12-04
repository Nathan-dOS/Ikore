# Sky assets

## `nomic-embed-text-v1.5.vocab.txt`

The WordPiece vocabulary of the pinned embedding model, used to count the content tokens of
each block exactly (`4-Q38`, `4-Q58`).

- **Model:** `nomic-embed-text:137m-v1.5-fp16`, Ollama manifest
  `sha256:0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f`.
- **Source:** the `tokenizer.ggml.tokens` array of the model layer
  `sha256:970aa74c0a90ef7482477cf803618e776e173c007bf957f635f1015bfcfef0e6` (GGUF v3,
  `tokenizer.ggml.model = bert`, 30,522 tokens). llama.cpp marks word-initial tokens with
  `U+2581` and drops the `##` of continuations; the extraction restores the `vocab.txt`
  spelling (word-initial tokens as is, continuations with `##`, bracketed special tokens as is).
- **File SHA-256:** `07eced375cec144d27c900241f3e339478dec958f92fddbc551f295c992038a3`
  (231,508 bytes, LF line ends), the same bytes as the `vocab.txt` of `bert-base-uncased`.
- **License:** Apache License 2.0 (the model card of `nomic-ai/nomic-embed-text-v1.5` and the
  BERT vocabulary it inherits).

The file is stored byte for byte (`-text` in `.gitattributes`); a test checks its hash.
