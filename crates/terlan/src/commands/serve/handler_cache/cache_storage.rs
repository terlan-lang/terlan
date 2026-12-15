use super::*;

/// Invalidates admitted source generations after the watcher observes change.
#[cfg(test)]
pub(in super::super) fn invalidate_vm_handler_cache() {
    if let Some(cache) = HANDLER_CACHE.get() {
        if let Ok(mut cache) = cache.write() {
            cache.clear();
        }
    }
    advance_cache_epoch();
}

pub(super) fn cache() -> Result<&'static RwLock<HashMap<PathBuf, HandlerCacheEntry>>, String> {
    Ok(HANDLER_CACHE.get_or_init(|| RwLock::new(HashMap::new())))
}

/// Release the foreground server's ownership after joining the protocol owners.
/// Drop outside the cache lock. In-flight invocations keep their generation alive.
pub(in crate::commands::serve) fn retire_web_root(root: &Path) {
    let Some(cache) = HANDLER_CACHE.get() else {
        return;
    };
    let retired: Vec<_> = {
        let mut entries = cache.write().unwrap_or_else(|error| error.into_inner());
        entries
            .extract_if(|_, entry| entry.web_root == root)
            .collect()
    };
    if !retired.is_empty() {
        advance_cache_epoch();
    }
    drop(retired);
}
