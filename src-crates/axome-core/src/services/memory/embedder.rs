//! Keep the model identity available for index checks without pinning the weights between searches.
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use axo_memory::{BgeSmall, Embedder, Result};
use parking_lot::Mutex;

const IDLE: Duration = Duration::from_secs(60);

pub(super) struct IdleEmbedder {
    path: PathBuf,
    id: String,
    cached: Mutex<Option<(Arc<BgeSmall>, Instant)>>,
}

impl IdleEmbedder {
    pub(super) fn load(path: PathBuf) -> Result<Arc<Self>> {
        // Validate on install as before, so Settings can report a bad download and offer Retry.
        let model = BgeSmall::load(&path)?;
        let embedder = Arc::new(Self {
            path,
            id: model.id().to_owned(),
            cached: Mutex::new(Some((Arc::new(model), Instant::now()))),
        });
        let weak = Arc::downgrade(&embedder);
        tokio::spawn(async move {
            let mut delay = IDLE;
            loop {
                tokio::time::sleep(delay).await;
                delay = IDLE;
                let Some(embedder) = weak.upgrade() else {
                    break;
                };
                // Never block the runtime on a cold load or evict an in-flight batch.
                let Some(mut cached) = embedder.cached.try_lock() else {
                    continue;
                };
                let Some((model, used)) = cached.as_ref() else {
                    continue;
                };
                if Arc::strong_count(model) > 1 {
                    continue;
                }
                if let Some(remaining) = IDLE.checked_sub(used.elapsed()) {
                    delay = remaining;
                    continue;
                }
                let expired = cached.take();
                tokio::task::spawn_blocking(move || {
                    drop(expired);
                    // glibc holds most freed tensor pages in its arenas. Trim only on eviction.
                    #[cfg(all(target_os = "linux", target_env = "gnu"))]
                    // SAFETY: malloc_trim is thread-safe and takes only a padding size.
                    unsafe {
                        libc::malloc_trim(0);
                    }
                });
            }
        });
        Ok(embedder)
    }

    // Both callers already run on blocking workers. Share one cold load but not an inference lock.
    fn model(&self) -> Result<Arc<BgeSmall>> {
        let mut cached = self.cached.lock();
        if let Some((model, used)) = cached.as_mut() {
            *used = Instant::now();
            return Ok(Arc::clone(model));
        }
        let model = Arc::new(BgeSmall::load(&self.path)?);
        *cached = Some((Arc::clone(&model), Instant::now()));
        Ok(model)
    }
}

impl Embedder for IdleEmbedder {
    fn id(&self) -> &str {
        &self.id
    }

    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.model()?.embed_passages(texts)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.model()?.embed_query(text)
    }
}
