//! Background image asset queue and decoded-image cache for the built-in
//! browser. The network stack fetches `<img src>` resources one at a time
//! through the same single HTTP/TLS session used for the page, then keeps the
//! decoded RGBA images here for the layout engine.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::image::{self, Image, ImageMap};

/// Maximum images fetched for one page load.
pub const MAX_IMAGES_PER_PAGE: usize = 16;
/// Maximum decoded images kept in the cache (across pages).
pub const MAX_IMAGE_CACHE: usize = 24;
/// Decoded RGBA budget for the cache (the kernel heap is 64 MiB).
pub const MAX_IMAGE_CACHE_BYTES: usize = 8 * 1024 * 1024;

pub struct AssetLoader {
    queue: VecDeque<String>,
    /// Canonical key of the network asset currently loaded into `NetStack::http`.
    pub in_flight: Option<String>,
    cache: ImageMap,
    /// Insertion order (oldest first) for FIFO eviction.
    order: Vec<String>,
    cache_bytes: usize,
    revision: u64,
    asset_generation: u64,
}

impl AssetLoader {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            in_flight: None,
            cache: ImageMap::new(),
            order: Vec::new(),
            cache_bytes: 0,
            revision: 0,
            asset_generation: 0,
        }
    }

    /// Bumped every time a decoded image is inserted or evicted, so the browser
    /// knows when to rebuild its cached layout.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn cache(&self) -> &ImageMap {
        &self.cache
    }

    pub fn pending(&self) -> usize {
        self.queue.len() + usize::from(self.in_flight.is_some())
    }

    pub fn contains(&self, key: &str) -> bool {
        self.cache.contains_key(key)
    }

    /// Drop the pending queue and forget any in-flight asset.
    pub fn abort(&mut self) {
        self.queue.clear();
        self.in_flight = None;
    }

    /// Build the asset queue for a freshly loaded page. Duplicate, cached and
    /// unresolvable sources are skipped; only the first [`MAX_IMAGES_PER_PAGE`]
    /// images are fetched.
    pub fn plan_page(&mut self, html: &str, page_url: &str) {
        self.queue.clear();
        self.in_flight = None;
        for src in extract_image_srcs(html) {
            if self.queue.len() >= MAX_IMAGES_PER_PAGE {
                break;
            }
            let Some(key) = image::resolve_image_key(page_url, &src) else {
                continue;
            };
            if self.cache.contains_key(&key) || self.queue.iter().any(|k| k == &key) {
                continue;
            }
            self.queue.push_back(key);
        }
    }

    pub fn pop_next(&mut self) -> Option<String> {
        self.queue.pop_front()
    }

    /// Fresh session generation for an asset fetch. The low 14 bits stay
    /// distinct from the page's generation so each request uses its own
    /// ephemeral TCP port (including after redirects).
    pub fn next_generation(&mut self, page_generation: u64) -> u64 {
        self.asset_generation = self.asset_generation.wrapping_add(1);
        let low = ((self.asset_generation & 0x3ff) << 6) | (page_generation & 0x3f);
        0x4000_0000u64 | low
    }

    /// Insert a decoded image into the cache, evicting the oldest entries to
    /// respect the entry-count and byte budgets, and bump the revision.
    pub fn store(&mut self, key: String, image: Image) {
        let bytes = image.pixels.len();
        if let Some(old) = self.cache.remove(&key) {
            self.cache_bytes = self.cache_bytes.saturating_sub(old.pixels.len());
            self.order.retain(|k| k != &key);
        }
        while !self.order.is_empty()
            && (self.cache.len() >= MAX_IMAGE_CACHE
                || self.cache_bytes + bytes > MAX_IMAGE_CACHE_BYTES)
        {
            let oldest = self.order.remove(0);
            if let Some(old) = self.cache.remove(&oldest) {
                self.cache_bytes = self.cache_bytes.saturating_sub(old.pixels.len());
            }
        }
        self.cache_bytes = self.cache_bytes.saturating_add(bytes);
        self.order.push(key.clone());
        self.cache.insert(key, Rc::new(image));
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Default for AssetLoader {
    fn default() -> Self {
        Self::new()
    }
}

/// Short human-readable label for a log line: the file name for URLs, or the
/// beginning of a `data:` URI.
pub fn asset_label(key: &str) -> String {
    if image::starts_with_data_scheme(key) {
        let head: String = key.chars().take(28).collect();
        return format!("{}…", head);
    }
    let without_scheme = key.split("://").nth(1).unwrap_or(key);
    let without_query = without_scheme
        .split(|c| c == '?' || c == '#')
        .next()
        .unwrap_or(without_scheme);
    let tail = without_query.rsplit('/').next().unwrap_or(without_query);
    let shown = if tail.is_empty() { without_query } else { tail };
    shown.chars().take(40).collect()
}

/// Collect the `src` attributes of all `<img>` elements, in document order.
pub fn extract_image_srcs(html: &str) -> Vec<String> {
    let dom = crate::web::dom::parse_html(html);
    let mut out = Vec::new();
    for node in &dom.nodes {
        if node.tag() == Some("img") {
            if let Some(src) = node.attr("src") {
                let s = src.trim();
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn tiny(w: u32, h: u32) -> Image {
        Image::new(w, h, vec![255u8; (w * h * 4) as usize]).unwrap()
    }

    #[test]
    fn extracts_img_sources_in_order_and_skips_empty() {
        let html = "<html><body><img src=\"/a.png\" alt=\"A\"><p><img data-x=\"1\" src='b.jpg'> <img src=\"\"> <img src=\"/a.png\"></p></body></html>";
        let srcs = extract_image_srcs(html);
        assert_eq!(srcs, vec!["/a.png".to_string(), "b.jpg".to_string(), "/a.png".to_string()]);
    }

    #[test]
    fn plans_page_queue_with_canonical_keys_dedup_and_cap() {
        let mut loader = AssetLoader::new();
        // Pre-cache one image so planning skips it.
        loader.store("http://example.test/cached.png".to_string(), tiny(2, 2));
        assert_eq!(loader.revision(), 1);
        let html = "<html><body><img src=\"/cached.png\"><img src=\"img/a.png\"><img src=\"img/a.png\"><img src=\"data:image/png;base64,AAAA\"><img src=\"javascript:x\"><img src=\"https://other.test/b.png\"></body></html>";
        loader.plan_page(html, "http://example.test/dir/page.html");
        assert_eq!(loader.pending(), 3);
        assert_eq!(
            loader.pop_next().as_deref(),
            Some("http://example.test/dir/img/a.png")
        );
        assert_eq!(
            loader.pop_next().as_deref(),
            Some("data:image/png;base64,AAAA")
        );
        assert_eq!(loader.pop_next().as_deref(), Some("https://other.test/b.png"));
        assert_eq!(loader.pop_next(), None);

        // Queue cap.
        let mut many = String::from("<html><body>");
        for i in 0..20 {
            many.push_str(&alloc::format!("<img src=\"i{}.png\">", i));
        }
        many.push_str("</body></html>");
        loader.plan_page(&many, "http://example.test/");
        assert_eq!(loader.pending(), MAX_IMAGES_PER_PAGE);
    }

    #[test]
    fn extracts_gallery_sources_from_demo_page() {
        let html = include_str!("../../examples/nettest/index.html");
        let srcs = extract_image_srcs(html);
        assert_eq!(srcs.len(), 8, "srcs={:?}", srcs);
        assert!(srcs.iter().any(|s| s == "assets/logo.png"));
        assert!(srcs.iter().any(|s| s == "assets/badge.mdi"));
        assert!(srcs.iter().any(|s| s == "assets/missing.png"));
        assert!(srcs.iter().any(|s| image::starts_with_data_scheme(s)));
    }

    #[test]
    fn cache_evicts_oldest_entries_and_respects_budgets() {
        let mut loader = AssetLoader::new();
        for i in 0..MAX_IMAGE_CACHE + 2 {
            loader.store(alloc::format!("k{i}"), tiny(4, 4));
        }
        assert_eq!(loader.cache().len(), MAX_IMAGE_CACHE);
        assert!(!loader.contains("k0"));
        assert!(!loader.contains("k1"));
        assert!(loader.contains("k2"));
        assert_eq!(loader.revision() as usize, MAX_IMAGE_CACHE + 2);

        // Replacing an existing key does not grow the entry count.
        let count = loader.cache().len();
        loader.store("k5".to_string(), tiny(3, 3));
        assert_eq!(loader.cache().len(), count);
        assert_eq!(loader.cache().get("k5").unwrap().width, 3);

        // Byte budget evicts older entries: each 700x700 image is ~2 MB, so at
        // most four fit in the 8 MiB budget.
        let mut loader = AssetLoader::new();
        for i in 0..6 {
            loader.store(alloc::format!("big{i}"), tiny(700, 700));
        }
        assert!(loader.cache().len() <= 4, "len={}", loader.cache().len());
        assert!(loader.contains("big5"));
        assert!(!loader.contains("big0"));
    }

    #[test]
    fn asset_generations_stay_outside_page_ports() {
        let mut loader = AssetLoader::new();
        let g1 = loader.next_generation(1);
        let g2 = loader.next_generation(1);
        assert_ne!(g1, g2);
        let port = |g: u64| 49152u16.wrapping_add((g as u16).wrapping_mul(37) & 0x3fff);
        assert_ne!(port(g1), port(1));
        assert_ne!(port(g2), port(1));
        assert_ne!(port(g1), port(g2));
    }

    #[test]
    fn abort_clears_queue_and_in_flight_but_keeps_cache() {
        let mut loader = AssetLoader::new();
        loader.store("x".to_string(), tiny(2, 2));
        loader.plan_page("<img src=\"y.png\">", "http://example.test/");
        loader.in_flight = loader.pop_next();
        assert_eq!(loader.pending(), 1);
        loader.abort();
        assert_eq!(loader.pending(), 0);
        assert!(loader.in_flight.is_none());
        assert!(loader.contains("x"));
    }
}
