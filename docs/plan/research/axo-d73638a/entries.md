# Shared journal entries at axo d73638a

Compared with 1d35b49, `crates/axo/src/store/entry.rs` makes `SeqEntry::entry` an `Arc<Entry>`. `Session::attach` (`session/events.rs`), `SessionEvent::Entry`, the appended batch and copy-on-write journal views (`session/journal.rs`) now clone pointers instead of whole entries. Axome's live relay (`services/axo/live.rs`) keeps its own entry list, which therefore shares entries with axo instead of duplicating them. The JSONL and wire formats are unchanged. Host migration: match through the `Arc` (`&*seq.entry`) and build with `Arc::new`.

Still copied per journal commit while a reader holds the previous view: `View.ids` (a string set) and `Projection`; each attach also clones `LiveSnapshot.messages`.
