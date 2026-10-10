use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

pub const MANIFEST_NAME: &str = "manifest.json";
pub const TAIL_BYTES: u64 = 64;
pub const MEMORY_CACHE_BYTES: usize = 256 << 20;
pub const MAX_NAME_CHARS: usize = 128;
pub const LOG_LIMIT: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    pub name: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub build: String,
    pub files: Vec<ManifestFile>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut manifest: Manifest = serde_json::from_str(text).map_err(|e| format!("manifest.json is not readable: {e}"))?;
        manifest.validate()?;
        manifest.files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !safe_name(&self.build) {
            return Err(format!("manifest build name {:?} is not allowed", self.build));
        }
        if self.files.is_empty() {
            return Err("the manifest lists no pak files".into());
        }
        for f in &self.files {
            if !safe_name(&f.name) || !f.name.to_ascii_lowercase().ends_with(".pak") {
                return Err(format!("manifest file name {:?} is not a plain .pak name", f.name));
            }
            if f.size < TAIL_BYTES {
                return Err(format!("{} is listed as {} bytes, too small to be a pak", f.name, f.size));
            }
        }
        Ok(())
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

pub fn safe_name(name: &str) -> bool {
    (1..=MAX_NAME_CHARS).contains(&name.len()) && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn file_url(base: &str, name: &str) -> String {
    let base = base.trim();
    if base.ends_with('/') { format!("{base}{name}") } else { format!("{base}/{name}") }
}

pub fn tail_span(size: u64) -> (u64, u64) {
    let len = TAIL_BYTES.min(size);
    (size - len, len)
}

pub fn clamp_span(start: u64, len: u64, size: u64) -> Option<(u64, u64)> {
    if start >= size || len == 0 {
        return None;
    }
    Some((start, len.min(size - start)))
}

pub fn range_header(start: u64, len: u64) -> String {
    format!("bytes={}-{}", start, start + len.max(1) - 1)
}

pub fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (span, total) = rest.split_once('/')?;
    let (a, b) = span.split_once('-')?;
    let (a, b): (u64, u64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    if b < a {
        return None;
    }
    let total = if total.trim() == "*" { None } else { Some(total.trim().parse().ok()?) };
    Some((a, b, total))
}

pub fn check_partial(status: u16, content_range: Option<&str>, start: u64, len: u64, file_size: u64) -> Result<(), String> {
    match status {
        206 => {}
        200 => {
            return Err(format!(
                "the file server ignored the Range header (HTTP 200 instead of 206) and would have sent the whole {file_size}-byte file; the request was cancelled. Serve the paks from a server with byte-range support (nginx, Caddy, or webport's rangeserve example)"
            ));
        }
        416 => return Err(format!("the file server says bytes {start}+{len} are outside the file (HTTP 416); manifest.json may be out of date")),
        other => return Err(format!("the file server answered HTTP {other} for a byte range")),
    }
    if let Some(value) = content_range {
        let (a, b, total) = parse_content_range(value).ok_or_else(|| format!("unreadable Content-Range {value:?}"))?;
        if a != start || b + 1 != start + len {
            return Err(format!("asked for bytes {start}-{} but the server sent {a}-{b}", start + len - 1));
        }
        if let Some(total) = total {
            if total != file_size {
                return Err(format!("the server says the file is {total} bytes, manifest.json says {file_size}; the manifest is out of date"));
            }
        }
    }
    Ok(())
}

pub fn cache_key(url: &str, start: u64, len: u64, file_size: u64) -> String {
    let joiner = if url.contains('?') { '&' } else { '?' };
    format!("{url}{joiner}retrora-range={start}-{len}-{file_size}")
}

#[derive(Debug, Default)]
pub struct SpanCache {
    budget: usize,
    used: usize,
    order: VecDeque<(usize, u64)>,
    spans: HashMap<(usize, u64), Vec<u8>>,
}

impl SpanCache {
    pub fn new(budget: usize) -> SpanCache {
        SpanCache { budget, ..Default::default() }
    }

    pub fn get(&self, file: usize, start: u64, len: u64) -> Option<Vec<u8>> {
        let data = self.spans.get(&(file, start))?;
        (data.len() as u64 >= len).then(|| data[..len as usize].to_vec())
    }

    pub fn put(&mut self, file: usize, start: u64, data: Vec<u8>) {
        if data.len() > self.budget {
            return;
        }
        if let Some(old) = self.spans.remove(&(file, start)) {
            self.used -= old.len();
            self.order.retain(|k| *k != (file, start));
        }
        while self.used + data.len() > self.budget {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some(old) = self.spans.remove(&oldest) {
                self.used -= old.len();
            }
        }
        self.used += data.len();
        self.order.push_back((file, start));
        self.spans.insert((file, start), data);
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        while self.used > self.budget {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some(old) = self.spans.remove(&oldest) {
                self.used -= old.len();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub requests: u64,
    pub bytes: u64,
    pub memory_hits: u64,
    pub stored_hits: u64,
}

#[cfg(target_arch = "wasm32")]
pub use web::{open_paks, PakSource};
#[cfg(target_arch = "wasm32")]
pub(crate) use web::{cache_used, fetch_request, fetched, set_cache_budget, Shared};

#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;
    use crate::{pak, Library};
    use std::cell::RefCell;
    use std::future::{poll_fn, Future};
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::Poll;
    use wasm_bindgen::prelude::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

    async fn join_all<T>(mut futures: Vec<Pending<'_, T>>) -> Vec<T> {
        let mut results: Vec<Option<T>> = futures.iter().map(|_| None).collect();
        poll_fn(|cx| {
            let mut waiting = false;
            for (future, result) in futures.iter_mut().zip(results.iter_mut()) {
                if result.is_none() {
                    match future.as_mut().poll(cx) {
                        Poll::Ready(value) => *result = Some(value),
                        Poll::Pending => waiting = true,
                    }
                }
            }
            if waiting {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        results.into_iter().flatten().collect()
    }

    pub(crate) struct State {
        base: String,
        manifest: Manifest,
        pak_files: Vec<usize>,
        library: Library,
        cache: SpanCache,
        stats: Stats,
        log: Vec<String>,
        store: Option<web_sys::Cache>,
    }

    fn js(text: impl std::fmt::Display) -> JsValue {
        JsValue::from_str(&text.to_string())
    }

    fn window() -> Result<web_sys::Window, String> {
        web_sys::window().ok_or_else(|| "no window".to_string())
    }

    fn describe(e: JsValue) -> String {
        e.as_string().or_else(|| e.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message()))).unwrap_or_else(|| format!("{e:?}"))
    }

    async fn fetch_text(url: &str) -> Result<String, String> {
        let response: web_sys::Response = JsFuture::from(window()?.fetch_with_str(url)).await.map_err(|e| format!("{url}: {}", describe(e)))?.dyn_into().map_err(describe)?;
        if !response.ok() {
            return Err(format!("{url}: HTTP {}", response.status()));
        }
        let text = JsFuture::from(response.text().map_err(describe)?).await.map_err(describe)?;
        text.as_string().ok_or_else(|| format!("{url}: not text"))
    }

    async fn fetch_range(url: &str, start: u64, len: u64, file_size: u64) -> Result<(u16, Vec<u8>), String> {
        let headers = web_sys::Headers::new().map_err(describe)?;
        headers.set("Range", &range_header(start, len)).map_err(describe)?;
        let controller = web_sys::AbortController::new().map_err(describe)?;
        let init = web_sys::RequestInit::new();
        init.set_method("GET");
        init.set_mode(web_sys::RequestMode::Cors);
        init.set_headers(&headers);
        init.set_signal(Some(&controller.signal()));
        let response: web_sys::Response =
            JsFuture::from(window()?.fetch_with_str_and_init(url, &init)).await.map_err(|e| format!("{url}: {}", describe(e)))?.dyn_into().map_err(describe)?;
        let content_range = response.headers().get("Content-Range").ok().flatten();
        if let Err(e) = check_partial(response.status(), content_range.as_deref(), start, len, file_size) {
            controller.abort();
            return Err(format!("{url}: {e}"));
        }
        let buffer = JsFuture::from(response.array_buffer().map_err(describe)?).await.map_err(describe)?;
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        if bytes.len() as u64 != len {
            return Err(format!("{url}: asked for {len} bytes from {start}, got {}", bytes.len()));
        }
        Ok((response.status(), bytes))
    }

    const FETCH_ATTEMPTS: i32 = 3;

    async fn sleep(ms: i32) {
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            let scheduled = window().ok().and_then(|w| w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms).ok());
            if scheduled.is_none() {
                let _ = resolve.call0(&JsValue::NULL);
            }
        });
        let _ = JsFuture::from(promise).await;
    }

    async fn fetch_range_retrying(url: &str, start: u64, len: u64, file_size: u64) -> Result<(u16, Vec<u8>), String> {
        let mut attempt = 1;
        loop {
            match fetch_range(url, start, len, file_size).await {
                Err(_) if attempt < FETCH_ATTEMPTS => {
                    sleep(500 * attempt).await;
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    async fn stored(store: &web_sys::Cache, key: &str, len: u64) -> Option<Vec<u8>> {
        let found = JsFuture::from(store.match_with_str(key)).await.ok()?;
        let response: web_sys::Response = found.dyn_into().ok()?;
        let buffer = JsFuture::from(response.array_buffer().ok()?).await.ok()?;
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        (bytes.len() as u64 == len).then_some(bytes)
    }

    async fn store_put(store: &web_sys::Cache, key: &str, bytes: &[u8]) {
        let mut copy = bytes.to_vec();
        let Ok(response) = web_sys::Response::new_with_opt_u8_array(Some(&mut copy)) else { return };
        let _ = JsFuture::from(store.put_with_str(key, &response)).await;
    }

    async fn read_span(state: &Rc<RefCell<State>>, file: usize, start: u64, len: u64, what: &str) -> Result<Vec<u8>, String> {
        let (url, size, store) = {
            let s = state.borrow();
            let f = &s.manifest.files[file];
            (file_url(&s.base, &f.name), f.size, s.store.clone())
        };
        let (start, len) = clamp_span(start, len, size).ok_or_else(|| format!("{what}: bytes {start}+{len} are past the end of {url}"))?;
        let hit = state.borrow().cache.get(file, start, len);
        if let Some(hit) = hit {
            state.borrow_mut().stats.memory_hits += 1;
            return Ok(hit);
        }
        let key = cache_key(&url, start, len, size);
        if let Some(store) = &store {
            if let Some(bytes) = stored(store, &key, len).await {
                let mut s = state.borrow_mut();
                s.stats.stored_hits += 1;
                s.cache.put(file, start, bytes.clone());
                return Ok(bytes);
            }
        }
        let (status, bytes) = fetch_range_retrying(&url, start, len, size).await?;
        {
            let mut s = state.borrow_mut();
            s.stats.requests += 1;
            s.stats.bytes += len;
            let name = s.manifest.files[file].name.clone();
            if s.log.len() >= LOG_LIMIT {
                s.log.drain(..LOG_LIMIT / 2);
            }
            s.log.push(format!("{status} {name} {} ({len} bytes) {what}", range_header(start, len)));
            s.cache.put(file, start, bytes.clone());
        }
        if let Some(store) = &store {
            store_put(store, &key, &bytes).await;
        }
        Ok(bytes)
    }

    async fn open_store(build: &str) -> Option<web_sys::Cache> {
        let caches = window().ok()?.caches().ok()?;
        let found = JsFuture::from(caches.open(&format!("retrora-paks-{build}"))).await.ok()?;
        found.dyn_into().ok()
    }

    #[wasm_bindgen]
    pub struct PakSource {
        pub(crate) state: Rc<RefCell<State>>,
    }

    pub(crate) type Shared = Rc<RefCell<State>>;

    pub(crate) fn set_cache_budget(state: &Shared, budget: usize) {
        state.borrow_mut().cache.set_budget(budget);
    }

    pub(crate) fn cache_used(state: &Shared) -> usize {
        state.borrow().cache.used()
    }

    pub(crate) fn fetched(state: &Shared) -> Stats {
        state.borrow().stats
    }

    async fn whole_parts(state: &Shared, path: &str, body: bool, bulk: bool) -> Result<Option<[Vec<u8>; 3]>, String> {
        let parts = {
            let s = state.borrow();
            s.library.package_parts(path, body, bulk).into_iter().map(|(slot, id, version, entry)| (slot, s.pak_files[id], version, entry)).collect::<Vec<_>>()
        };
        if parts.is_empty() {
            return Ok(None);
        }
        let reads: Vec<Pending<'_, Result<(usize, Vec<u8>), String>>> = parts
            .into_iter()
            .map(|(slot, file, version, entry)| -> Pending<'_, _> {
                Box::pin(async move {
                    let (start, len) = pak::span(version, &entry);
                    let raw = read_span(state, file, start, len, &entry.name).await?;
                    let bytes = pak::extract(version, &entry, &raw).ok_or_else(|| format!("could not unpack {}", entry.name))?;
                    Ok((slot, bytes))
                })
            })
            .collect();
        let mut out: [Vec<u8>; 3] = Default::default();
        for read in join_all(reads).await {
            let (slot, bytes) = read?;
            out[slot] = bytes;
        }
        Ok(Some(out))
    }

    async fn level_package(state: &Shared, path: &str) -> Result<Option<crate::package::Package>, String> {
        let Some([header, _, _]) = whole_parts(state, path, false, false).await? else { return Ok(None) };
        let Some(outline) = crate::package::Package::parse(header.clone(), Vec::new(), Vec::new()) else { return Ok(None) };
        let wanted = crate::stream::level_ranges(&outline);
        let found = {
            let s = state.borrow();
            s.library.sparse_parts(path, "uexp", &wanted).map(|(id, size, runs)| (s.pak_files[id], size, runs))
        };
        let Some((file, size, runs)) = found else { return Ok(None) };
        let what = format!("{path} exports");
        let reads: Vec<Pending<'_, Result<Vec<u8>, String>>> = runs.iter().map(|run| -> Pending<'_, _> { Box::pin(read_span(state, file, run.file_start, run.file_len, &what)) }).collect();
        let mut uexp = vec![0u8; size];
        for (run, raw) in runs.iter().zip(join_all(reads).await) {
            pak::fill_run(run, &raw?, &mut uexp).ok_or_else(|| format!("could not unpack the exports of {path}"))?;
        }
        Ok(crate::package::Package::parse(header, uexp, Vec::new()))
    }

    pub(crate) async fn fetch_request(state: &Shared, request: &crate::stream::Request) -> Result<Option<crate::package::Package>, String> {
        use crate::stream::Kind;
        // A level's or a material's small exports only: a material's body is mostly compiled shaders it does not need here.
        if matches!(request.kind, Kind::Level | Kind::Material) {
            return level_package(state, &request.path).await;
        }
        let Some([header, uexp, ubulk]) = whole_parts(state, request.package(), request.kind.needs_body(), request.bulk).await? else { return Ok(None) };
        Ok(crate::package::Package::parse(header, uexp, ubulk))
    }

    async fn read_pak_index(state: &Shared, file: usize) -> Result<Result<(u32, Vec<pak::Entry>), String>, String> {
        let (name, size) = {
            let s = state.borrow();
            (s.manifest.files[file].name.clone(), s.manifest.files[file].size)
        };
        let (tail_start, tail_len) = tail_span(size);
        let tail = read_span(state, file, tail_start, tail_len, "footer").await?;
        let Some((version, offset, index_len)) = pak::footer(&tail) else {
            return Ok(Err(format!("{name}: no pak footer")));
        };
        let index = read_span(state, file, offset, index_len, "index").await?;
        Ok(pak::parse_index(&index, version).map(|(_, entries)| (version, entries)).map_err(|e| format!("{name}: {e}")))
    }

    #[wasm_bindgen]
    pub async fn open_paks(base: String, use_browser_cache: bool) -> Result<PakSource, JsValue> {
        let manifest_url = file_url(&base, MANIFEST_NAME);
        let manifest = Manifest::parse(&fetch_text(&manifest_url).await.map_err(js)?).map_err(js)?;
        let store = if use_browser_cache { open_store(&manifest.build).await } else { None };
        let count = manifest.files.len();
        let state = Rc::new(RefCell::new(State {
            base,
            manifest,
            pak_files: Vec::new(),
            library: Library::default(),
            cache: SpanCache::new(MEMORY_CACHE_BYTES),
            stats: Stats::default(),
            log: Vec::new(),
            store,
        }));
        let indexes: Vec<Pending<'_, Result<Result<(u32, Vec<pak::Entry>), String>, String>>> =
            (0..count).map(|file| -> Pending<'_, _> { Box::pin(read_pak_index(&state, file)) }).collect();
        let mut problems = Vec::new();
        for (file, index) in join_all(indexes).await.into_iter().enumerate() {
            match index.map_err(js)? {
                Ok((version, entries)) => {
                    let mut s = state.borrow_mut();
                    s.library.add_entries(version, entries);
                    s.pak_files.push(file);
                }
                Err(problem) => problems.push(problem),
            }
        }
        if state.borrow().pak_files.is_empty() {
            return Err(js(format!("none of the hosted paks could be read: {}", problems.join("; "))));
        }
        state.borrow_mut().log.extend(problems.into_iter().map(|p| format!("skipped {p}")));
        Ok(PakSource { state })
    }

    async fn package_files(state: Rc<RefCell<State>>, path: String) -> Result<[Vec<u8>; 3], String> {
        Ok(whole_parts(&state, &path, true, true).await?.unwrap_or_default())
    }

    #[wasm_bindgen]
    impl PakSource {
        pub fn build(&self) -> String {
            self.state.borrow().manifest.build.clone()
        }

        pub fn pak_count(&self) -> usize {
            self.state.borrow().pak_files.len()
        }

        pub fn package_count(&self) -> usize {
            self.state.borrow().library.package_count()
        }

        pub fn packages(&self, prefix: &str, limit: usize) -> Vec<String> {
            self.state.borrow().library.packages(prefix, limit)
        }

        pub fn maps(&self, prefix: &str) -> Vec<String> {
            self.state.borrow().library.maps(prefix)
        }

        pub fn total_bytes(&self) -> f64 {
            self.state.borrow().manifest.total_bytes() as f64
        }

        pub fn stats(&self) -> Vec<f64> {
            let s = self.state.borrow().stats;
            vec![s.requests as f64, s.bytes as f64, s.memory_hits as f64, s.stored_hits as f64]
        }

        pub fn take_log(&self) -> Vec<String> {
            std::mem::take(&mut self.state.borrow_mut().log)
        }

        /// One whole file of a package by extension (a font's `otf`, say), as a Uint8Array.
        pub fn file(&self, path: String, ext: String) -> js_sys::Promise {
            let state = self.state.clone();
            wasm_bindgen_futures::future_to_promise(async move {
                let found = {
                    let s = state.borrow();
                    s.library.entry(&path, &ext).map(|(id, version, entry)| (s.pak_files[id], version, entry.clone()))
                };
                let (file, version, entry) = found.ok_or_else(|| js(format!("{path}.{ext} is not in the paks")))?;
                let (start, len) = pak::span(version, &entry);
                let raw = read_span(&state, file, start, len, &format!("{path}.{ext}")).await.map_err(js)?;
                let bytes = pak::extract(version, &entry, &raw).ok_or_else(|| js(format!("could not unpack {path}.{ext}")))?;
                Ok(js_sys::Uint8Array::from(bytes.as_slice()).into())
            })
        }

        /// A SoundWave's audio (`/game/sounds/...`), as Ogg Vorbis bytes for `AudioContext.decodeAudioData`.
        pub fn sound(&self, path: String) -> js_sys::Promise {
            let state = self.state.clone();
            wasm_bindgen_futures::future_to_promise(async move {
                let files = package_files(state, path.clone()).await.map_err(js)?;
                let (uexp, ubulk) = (files.get(1).cloned().unwrap_or_default(), files.get(2).cloned().unwrap_or_default());
                let ogg = crate::sound::ogg_stream(&uexp, &ubulk).ok_or_else(|| js(format!("{path} holds no Ogg audio")))?;
                Ok(js_sys::Uint8Array::from(ogg.as_slice()).into())
            })
        }

        pub fn package(&self, path: String) -> js_sys::Promise {
            let state = self.state.clone();
            wasm_bindgen_futures::future_to_promise(async move {
                let files = package_files(state, path).await.map_err(js)?;
                let out = js_sys::Array::new();
                for bytes in files {
                    out.push(&js_sys::Uint8Array::from(bytes.as_slice()));
                }
                Ok(out.into())
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_json() -> &'static str {
        r#"{"build":"1.8.1","files":[{"name":"pakchunk0_s1-WindowsClient.pak","size":4330304077,"version":3},{"name":"pakchunk0-WindowsClient.pak","size":4663801216}]}"#
    }

    #[test]
    fn a_manifest_is_read_sorted_and_totalled() {
        let m = Manifest::parse(manifest_json()).unwrap();
        assert_eq!(m.build, "1.8.1");
        assert_eq!(m.files[0].name, "pakchunk0-WindowsClient.pak");
        assert_eq!(m.files[1].version, Some(3));
        assert_eq!(m.total_bytes(), 4330304077 + 4663801216);
        assert_eq!(Manifest::parse(&m.to_json()).unwrap(), m);
        assert!(!m.to_json().contains("sha256"));
    }

    #[test]
    fn unsafe_or_empty_manifests_are_refused() {
        assert!(Manifest::parse(r#"{"build":"1.8.1","files":[]}"#).is_err());
        assert!(Manifest::parse(r#"{"build":"1.8.1","files":[{"name":"../secret.pak","size":100}]}"#).is_err());
        assert!(Manifest::parse(r#"{"build":"1.8.1","files":[{"name":"a.sig","size":100}]}"#).is_err());
        assert!(Manifest::parse(r#"{"build":"1.8.1","files":[{"name":"a.pak","size":10}]}"#).is_err());
        assert!(Manifest::parse(r#"{"build":"../x","files":[{"name":"a.pak","size":100}]}"#).is_err());
        assert!(Manifest::parse("not json").is_err());
    }

    #[test]
    fn urls_and_ranges_are_built_exactly() {
        assert_eq!(file_url("https://files.retrora.org/1.8.1/", "a.pak"), "https://files.retrora.org/1.8.1/a.pak");
        assert_eq!(file_url("http://127.0.0.1:8771/1.8.1", "a.pak"), "http://127.0.0.1:8771/1.8.1/a.pak");
        assert_eq!(range_header(100, 64), "bytes=100-163");
        assert_eq!(tail_span(1000), (936, 64));
        assert_eq!(tail_span(64), (0, 64));
        assert_eq!(clamp_span(990, 64, 1000), Some((990, 10)));
        assert_eq!(clamp_span(1000, 1, 1000), None);
        assert_eq!(cache_key("https://f/a.pak", 5, 10, 99), "https://f/a.pak?retrora-range=5-10-99");
        assert_eq!(cache_key("https://f/a.pak?v=2", 5, 10, 99), "https://f/a.pak?v=2&retrora-range=5-10-99");
    }

    #[test]
    fn content_ranges_are_parsed() {
        assert_eq!(parse_content_range("bytes 0-63/4663801216"), Some((0, 63, Some(4663801216))));
        assert_eq!(parse_content_range("bytes 10-19/*"), Some((10, 19, None)));
        assert_eq!(parse_content_range("bytes 19-10/100"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
    }

    #[test]
    fn a_server_that_ignores_range_is_refused_before_the_download() {
        let e = check_partial(200, None, 0, 64, 4663801216).unwrap_err();
        assert!(e.contains("ignored the Range header") && e.contains("4663801216"), "{e}");
        assert!(check_partial(206, Some("bytes 0-63/4663801216"), 0, 64, 4663801216).is_ok());
        assert!(check_partial(206, None, 0, 64, 4663801216).is_ok());
        assert!(check_partial(206, Some("bytes 0-99/4663801216"), 0, 64, 4663801216).is_err());
        assert!(check_partial(206, Some("bytes 0-63/5"), 0, 64, 4663801216).unwrap_err().contains("out of date"));
        assert!(check_partial(416, None, 0, 64, 10).is_err());
        assert!(check_partial(404, None, 0, 64, 10).unwrap_err().contains("404"));
    }

    #[test]
    fn a_library_built_from_entries_finds_packages_with_later_paks_winning() {
        let entry = |name: &str, offset: u64| crate::pak::Entry { name: name.into(), offset, csize: 10, usize: 10, method: 0, blocks: vec![] };
        let mut lib = crate::Library::default();
        lib.add_entries(3, vec![entry("FortniteGame/Content/Athena/HUD/Minimap.uasset", 1), entry("FortniteGame/Content/Athena/HUD/Minimap.uexp", 2)]);
        lib.add_entries(3, vec![entry("FortniteGame/Content/Athena/HUD/Minimap.uexp", 3), entry("Engine/Content/X.uasset", 4)]);
        assert_eq!(lib.package_count(), 1);
        assert_eq!(lib.packages("/game/athena", 10), vec!["/game/athena/hud/minimap".to_string()]);
        let (pak, version, e) = lib.entry("/Game/Athena/HUD/Minimap", "uexp").unwrap();
        assert_eq!((pak, version, e.offset), (1, 3, 3));
        assert_eq!(lib.entry("/game/athena/hud/minimap", "uasset").unwrap().0, 0);
        assert!(lib.entry("/game/athena/hud/minimap", "ubulk").is_none());
    }

    #[test]
    fn the_span_cache_serves_shorter_reads_and_evicts_the_oldest() {
        let mut c = SpanCache::new(10);
        c.put(0, 0, vec![1, 2, 3, 4]);
        assert_eq!(c.get(0, 0, 2), Some(vec![1, 2]));
        assert_eq!(c.get(0, 0, 5), None);
        assert_eq!(c.get(1, 0, 1), None);
        c.put(0, 100, vec![9; 4]);
        c.put(1, 0, vec![7; 4]);
        assert_eq!(c.get(0, 0, 1), None);
        assert_eq!(c.get(1, 0, 4), Some(vec![7; 4]));
        assert_eq!(c.used(), 8);
        c.put(2, 0, vec![0; 11]);
        assert_eq!(c.used(), 8);
        c.put(1, 0, vec![5; 2]);
        assert_eq!((c.used(), c.get(1, 0, 2)), (6, Some(vec![5, 5])));
    }
}
