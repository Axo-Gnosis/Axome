# Model catalog memory at axo 1d35b49

Compared with 5448bd7, `crates/axo-ai/src/models/catalog.rs:21–30,228–242` borrows the JSON for providers and rows from the models.dev feed. `rules.rs:38–70` decodes one row at a time, so mapping the catalog no longer requires a second, fully expanded copy of the feed. Both the disk cache and refresh use that path. The public API, feed format and Axo-Extras are unchanged.
