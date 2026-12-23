//! Bounds for paginated views.

/// Returns the `(start, end)` range to iterate for a paginated view, or
/// `None` when the page would be empty.
///
/// `limit` is clamped to `max` first. `start + clamped_limit` is computed
/// with saturating arithmetic to avoid overflow, then clamped to `total`, so
/// callers never read past the end of the index.
///
/// Every paginated view in the protocol calls this once and iterates
/// `start..end`, which keeps the clamping and overflow logic in one place.
/// `max` is the per-view constant (e.g. `MAX_PROVIDERS_PAGE`).
pub fn page_bounds(start: u32, limit: u32, total: u32, max: u32) -> Option<(u32, u32)> {
    if start >= total {
        return None;
    }
    let clamped = limit.min(max);
    if clamped == 0 {
        return None;
    }
    let end = start.saturating_add(clamped).min(total);
    Some((start, end))
}
