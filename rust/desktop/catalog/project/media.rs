use std::{
    cell::RefCell,
    collections::HashMap,
    io::{Cursor, Read},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{App, Asset, ImageCacheError, ImageSource, RenderImage, SharedString, Window};
use reqwest::{Url, blocking::Client, header::LOCATION, redirect::Policy};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_EDGE: u32 = 4096;
/// Decoded pictures kept in memory. GPUI itself never lets go of a loaded asset.
const MAX_CACHED_BYTES: usize = 192 * 1024 * 1024;
/// A picture nobody asked for in this long is off screen: it may be dropped, and one
/// that failed (offline, for example) is tried again when it is shown next.
const IDLE: Duration = Duration::from_secs(30);

struct Cached {
    used: Instant,
    /// Zero while the picture is loading or when it failed.
    bytes: usize,
    failed: bool,
}

#[derive(Default)]
struct ImageCache(HashMap<SharedString, Cached>);

thread_local! {
    static IMAGES: RefCell<ImageCache> = RefCell::default();
}

impl ImageCache {
    fn should_retry(&self, url: &SharedString, now: Instant) -> bool {
        self.0
            .get(url)
            .is_some_and(|image| image.failed && now.duration_since(image.used) > IDLE)
    }

    /// Notes a use and returns whether the cache just grew past its limit.
    fn used(&mut self, url: &SharedString, bytes: usize, failed: bool, now: Instant) -> bool {
        let previous = self.0.insert(
            url.clone(),
            Cached {
                used: now,
                bytes,
                failed,
            },
        );
        previous.map_or(0, |image| image.bytes) != bytes && self.bytes() > MAX_CACHED_BYTES
    }

    fn bytes(&self) -> usize {
        self.0.values().map(|image| image.bytes).sum()
    }

    /// Forgets the longest unused pictures until the rest fits, and returns them.
    fn evict(&mut self, now: Instant) -> Vec<SharedString> {
        let mut idle: Vec<_> = self
            .0
            .iter()
            .filter(|(_, image)| image.bytes > 0 && now.duration_since(image.used) > IDLE)
            .map(|(url, image)| (image.used, image.bytes, url.clone()))
            .collect();
        idle.sort_unstable_by_key(|(used, ..)| *used);
        let mut total = self.bytes();
        let mut evicted = Vec::new();
        for (_, bytes, url) in idle {
            if total <= MAX_CACHED_BYTES {
                break;
            }
            total -= bytes;
            self.0.remove(&url);
            evicted.push(url);
        }
        evicted
    }
}

fn cached_image(
    url: &SharedString,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let now = Instant::now();
    if IMAGES.with_borrow(|images| images.should_retry(url, now)) {
        cx.remove_asset::<RemoteImage>(url);
    }
    let result = window.use_asset::<RemoteImage>(url, cx);
    let bytes = match &result {
        Some(Ok(image)) => image.as_bytes(0).map_or(0, <[u8]>::len),
        _ => 0,
    };
    let failed = matches!(result, Some(Err(_)));
    if IMAGES.with_borrow_mut(|images| images.used(url, bytes, failed, now)) {
        // After this frame, so every picture on the page has been noted as used.
        cx.defer(|cx| {
            for url in IMAGES.with_borrow_mut(|images| images.evict(Instant::now())) {
                if let Some(Ok(image)) = cx.fetch_asset::<RemoteImage>(&url) {
                    cx.drop_image(image, None);
                }
                cx.remove_asset::<RemoteImage>(&url);
            }
        });
    }
    result
}

pub(super) fn safe_https(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let domain = url.domain()?.trim_end_matches('.');
    if !domain.contains('.')
        || [".localhost", ".local", ".internal", ".home.arpa"]
            .iter()
            .any(|suffix| domain.ends_with(suffix))
    {
        return None;
    }
    Some(url)
}

pub(super) fn image_source(url: SharedString) -> ImageSource {
    ImageSource::from(move |window: &mut Window, cx: &mut App| cached_image(&url, window, cx))
}

/// The pixel size of a gallery image once it has loaded, so the enlarged view can
/// hug the picture instead of letterboxing it.
pub(super) fn loaded_size(
    url: &SharedString,
    window: &mut Window,
    cx: &mut App,
) -> Option<(f32, f32)> {
    let image = cached_image(url, window, cx)?.ok()?;
    let size = image.size(0);
    let (width, height) = (size.width.0 as f32, size.height.0 as f32);
    (width > 0. && height > 0.).then_some((width, height))
}

struct RemoteImage;

impl Asset for RemoteImage {
    type Source = SharedString;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    #[expect(
        clippy::manual_async_fn,
        reason = "The future runs off-thread and must not capture the UI context"
    )]
    fn load(
        source: Self::Source,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        async move { load_image(source.as_str()).map_err(|error| ImageCacheError::Asset(error.into())) }
    }
}

fn load_image(source: &str) -> Result<Arc<RenderImage>, String> {
    let mut url = safe_https(source).ok_or("Image URL is not allowed")?;
    for hop in 0..=3 {
        // Resolve once per hop and pin the approved addresses to the request. Redirects
        // must pass the same checks; the HTTP client must not resolve the host again.
        let host = url.domain().ok_or("Missing image host")?;
        let port = url.port_or_known_default().ok_or("Missing image port")?;
        if port != 443 {
            return Err("Image port is not allowed".into());
        }
        let addresses: Vec<SocketAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|err| err.to_string())?
            .filter(|address| is_public(address.ip()))
            .collect();
        if addresses.is_empty() {
            return Err("Image address is not public".into());
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|err| err.to_string())?;
        let response = client
            .get(url.clone())
            .send()
            .map_err(|err| err.to_string())?;
        if response.status().is_redirection() {
            if hop == 3 {
                return Err("Too many image redirects".into());
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or("Invalid image redirect")?;
            let next = url.join(location).map_err(|err| err.to_string())?;
            url = safe_https(next.as_str()).ok_or("Image redirect is not allowed")?;
            continue;
        }
        let response = response.error_for_status().map_err(|err| err.to_string())?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_BYTES)
        {
            return Err("Image is too large".into());
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| err.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Image is too large".into());
        }
        let mut image = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|err| err.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_EDGE);
        limits.max_image_height = Some(MAX_EDGE);
        limits.max_alloc = Some(64 * 1024 * 1024);
        image.limits(limits);
        let mut rgba = image.decode().map_err(|err| err.to_string())?.into_rgba8();
        // GPUI's RenderImage stores BGRA pixels.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        return Ok(Arc::new(RenderImage::new([image::Frame::new(rgba)])));
    }
    unreachable!("at least one image request is attempted")
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            matches!(a, 0x2000..=0x3fff)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x01ff | 0x0db8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IDLE, ImageCache, MAX_CACHED_BYTES, is_public, safe_https};
    use std::time::{Duration, Instant};

    #[test]
    fn image_cache_drops_only_idle_pictures_and_retries_failures_later() {
        let start = Instant::now();
        let later = start + IDLE + Duration::from_secs(1);
        let half = MAX_CACHED_BYTES / 2;
        let mut images = ImageCache::default();
        assert!(!images.used(&"old".into(), half, false, start));
        assert!(!images.used(&"visible".into(), half, false, later));
        assert!(images.used(&"new".into(), half, false, later));
        assert_eq!(images.evict(later), ["old"]);
        // Everything left is on screen, so nothing more may go.
        assert!(images.used(&"newer".into(), half, false, later));
        assert!(images.evict(later).is_empty());

        images.used(&"offline".into(), 0, true, start);
        assert!(!images.should_retry(&"offline".into(), start + Duration::from_secs(1)));
        assert!(images.should_retry(&"offline".into(), later));
    }

    #[test]
    fn remote_images_cannot_resolve_to_local_or_transition_addresses() {
        for host in [
            "127.0.0.1",
            "169.254.169.254",
            "10.1.2.3",
            "100.64.0.1",
            "::ffff:127.0.0.1",
            "fd00::1",
            "2002:7f00:1::1",
        ] {
            assert!(!is_public(host.parse().unwrap()), "{host}");
        }
        assert!(is_public("1.1.1.1".parse().unwrap()));
        assert!(is_public("2606:4700:4700::1111".parse().unwrap()));
    }

    #[test]
    fn readme_and_gallery_urls_reject_privileged_schemes_and_local_hosts() {
        for url in [
            "file:///C:/test.png",
            "javascript:alert(1)",
            "data:image/png;base64,AAA",
            "https://127.0.0.1/a",
            "https://host.local/a",
            "https://person@example.com/a",
        ] {
            assert!(safe_https(url).is_none(), "{url}");
        }
        assert!(safe_https("https://cdn.modrinth.com/test.png").is_some());
    }
}
