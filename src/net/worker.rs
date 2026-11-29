use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};

use crate::engine::{JsFetchRequest, JsFetchResponse, PageDocument};
use crate::storage::{CookieJar, DownloadEntry};

use super::builtin::render_error_page;
use super::download::{
    download_url_to_dir, fetch_navigation_with_cookies, save_download_to_dir, FetchOutcome,
};
use super::fetch::{
    fetch_font_for_page_logged, fetch_image_for_page_logged, fetch_url_with_cookies,
    post_form_url_with_cookies,
};
use super::http_client::{fetch_page_stylesheets_logged, validated_base_href};
use super::js_fetch::execute_js_fetch;
use super::script_fetch::fetch_external_scripts_with_base_logged;
use super::url::normalize_url;
use super::{DecodedImage, FetchResponse, NetError, NetworkLogEntry};

/// Background request submitted to `NetWorkerPool`.
enum NetJob {
    LoadPage {
        tab_id: u64,
        generation: u64,
        url: String,
        push_history: bool,
        downloads_dir: Option<PathBuf>,
        download_id: u64,
    },
    Download {
        download_id: u64,
        tab_id: u64,
        url: String,
        override_filename: Option<String>,
        dest_dir: PathBuf,
    },
    PostForm {
        tab_id: u64,
        generation: u64,
        url: String,
        params: Vec<(String, String)>,
        push_history: bool,
    },
    LoadImage {
        tab_id: u64,
        generation: u64,
        page_url: String,
        src: String,
        resolved_url: String,
    },
    LoadFont {
        tab_id: u64,
        generation: u64,
        page_url: String,
        family: String,
        bold: bool,
        resolved_url: String,
    },
    JsFetch {
        tab_id: u64,
        generation: u64,
        page_url: String,
        request: JsFetchRequest,
    },
}

/// Completed background network event emitted by `NetWorkerPool`.
#[derive(Debug)]
pub enum NetEvent {
    PageLoaded {
        tab_id: u64,
        generation: u64,
        requested_url: String,
        final_url: String,
        html: String,
        extra_css: String,
        external_scripts: HashMap<String, String>,
        fetch_us: u64,
        status: u16,
        push_history: bool,
    },
    ImageLoaded {
        tab_id: u64,
        generation: u64,
        src: String,
        resolved_url: String,
        result: Result<DecodedImage, String>,
    },
    FontLoaded {
        tab_id: u64,
        generation: u64,
        family: String,
        bold: bool,
        resolved_url: String,
        result: Result<Vec<u8>, String>,
    },
    DownloadCompleted {
        tab_id: u64,
        generation: Option<u64>,
        entry: DownloadEntry,
    },
    JsFetchCompleted {
        tab_id: u64,
        generation: u64,
        request_id: u64,
        response: JsFetchResponse,
    },
    NetworkLog(NetworkLogEntry),
}

struct SharedQueue {
    jobs: VecDeque<NetJob>,
    shutdown: bool,
}

/// Non-blocking multi-threaded background network & image-decode pool (`mpsc`).
pub struct NetWorkerPool {
    queue: Arc<(Mutex<SharedQueue>, Condvar)>,
    rx: Receiver<NetEvent>,
    workers: Vec<JoinHandle<()>>,
}

impl NetWorkerPool {
    pub fn new(num_threads: usize, wake_cb: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        Self::with_cookies(num_threads, wake_cb, None)
    }

    pub fn with_cookies(
        num_threads: usize,
        wake_cb: Option<Arc<dyn Fn() + Send + Sync>>,
        cookies: Option<Arc<Mutex<CookieJar>>>,
    ) -> Self {
        let count = num_threads.clamp(1, 8);
        let queue = Arc::new((
            Mutex::new(SharedQueue {
                jobs: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();
        let next_seq = Arc::new(AtomicU64::new(1));
        let mut workers = Vec::with_capacity(count);

        for i in 0..count {
            let q = Arc::clone(&queue);
            let sender = tx.clone();
            let wake = wake_cb.clone();
            let jar = cookies.clone();
            let seq = Arc::clone(&next_seq);
            let handle = thread::Builder::new()
                .name(format!("uranium-net-{i}"))
                .spawn(move || worker_loop(q, sender, wake, jar, seq))
                .expect("failed spawning net worker thread");
            workers.push(handle);
        }

        Self { queue, rx, workers }
    }

    pub fn submit_page_load(&self, tab_id: u64, generation: u64, url: String, push_history: bool) {
        self.enqueue(NetJob::LoadPage {
            tab_id, generation, url, push_history, downloads_dir: None, download_id: 0,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn submit_page_or_download(
        &self,
        tab_id: u64,
        generation: u64,
        url: String,
        push_history: bool,
        downloads_dir: Option<PathBuf>,
        download_id: u64,
    ) {
        self.enqueue(NetJob::LoadPage {
            tab_id, generation, url, push_history, downloads_dir, download_id,
        });
    }

    pub fn submit_download(
        &self,
        download_id: u64,
        tab_id: u64,
        url: String,
        override_filename: Option<String>,
        dest_dir: PathBuf,
    ) {
        self.enqueue(NetJob::Download {
            download_id, tab_id, url, override_filename, dest_dir,
        });
    }

    pub fn submit_form_post(
        &self,
        tab_id: u64,
        generation: u64,
        url: String,
        params: Vec<(String, String)>,
        push_history: bool,
    ) {
        self.enqueue(NetJob::PostForm { tab_id, generation, url, params, push_history });
    }

    pub fn submit_image_load(
        &self,
        tab_id: u64,
        generation: u64,
        page_url: String,
        src: String,
        resolved_url: String,
    ) {
        self.enqueue(NetJob::LoadImage { tab_id, generation, page_url, src, resolved_url });
    }

    pub fn submit_font_load(
        &self,
        tab_id: u64,
        generation: u64,
        page_url: String,
        family: String,
        bold: bool,
        resolved_url: String,
    ) {
        self.enqueue(NetJob::LoadFont { tab_id, generation, page_url, family, bold, resolved_url });
    }

    pub fn submit_js_fetch(
        &self,
        tab_id: u64,
        generation: u64,
        page_url: String,
        request: JsFetchRequest,
    ) {
        self.enqueue(NetJob::JsFetch { tab_id, generation, page_url, request });
    }

    pub fn poll_events(&self) -> Vec<NetEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            events.push(ev);
        }
        events
    }

    fn enqueue(&self, job: NetJob) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.jobs.push_back(job);
            cv.notify_one();
        }
    }
}

impl Drop for NetWorkerPool {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            cv.notify_all();
        }
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
    }
}

fn worker_loop(
    queue: Arc<(Mutex<SharedQueue>, Condvar)>,
    tx: Sender<NetEvent>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    cookies: Option<Arc<Mutex<CookieJar>>>,
    next_seq: Arc<AtomicU64>,
) {
    loop {
        let job = {
            let (lock, cv) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                return;
            };
            while guard.jobs.is_empty() && !guard.shutdown {
                guard = match cv.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if guard.shutdown {
                return;
            }
            guard.jobs.pop_front()
        };

        let Some(job) = job else {
            continue;
        };

        let jar_ref = cookies.as_ref();
        let mut logs: Vec<NetworkLogEntry> = Vec::new();
        let event = match job {
            NetJob::LoadPage {
                tab_id,
                generation,
                url,
                push_history,
                downloads_dir,
                download_id,
            } => {
                let normalized = normalize_url(&url);
                if let Some(dest) = downloads_dir {
                    match fetch_navigation_with_cookies(&normalized, false, None, jar_ref) {
                        Ok(FetchOutcome::Page(res)) => finish_page_event(
                            tab_id,
                            generation,
                            "GET",
                            "document",
                            normalized,
                            Ok(res),
                            push_history,
                            jar_ref,
                            &next_seq,
                            &mut logs,
                        ),
                        Ok(FetchOutcome::Download(dl)) => {
                            logs.push(NetworkLogEntry {
                                seq: next_seq.fetch_add(1, Ordering::Relaxed),
                                tab_id,
                                method: "GET".to_string(),
                                url: dl.url.clone(),
                                kind: "download".to_string(),
                                status: 200,
                                content_type: dl.content_type.clone(),
                                bytes: dl.bytes.len(),
                                fetch_us: dl.fetch_us,
                                error: None,
                            });
                            let entry = save_download_to_dir(&dl, &dest, download_id);
                            NetEvent::DownloadCompleted {
                                tab_id,
                                generation: Some(generation),
                                entry,
                            }
                        }
                        Err(err) => finish_page_event(
                            tab_id,
                            generation,
                            "GET",
                            "document",
                            normalized,
                            Err(err),
                            push_history,
                            jar_ref,
                            &next_seq,
                            &mut logs,
                        ),
                    }
                } else {
                    let res = fetch_url_with_cookies(&normalized, jar_ref);
                    finish_page_event(
                        tab_id,
                        generation,
                        "GET",
                        "document",
                        normalized,
                        res,
                        push_history,
                        jar_ref,
                        &next_seq,
                        &mut logs,
                    )
                }
            }
            NetJob::Download {
                download_id,
                tab_id,
                url,
                override_filename,
                dest_dir,
            } => {
                let normalized = normalize_url(&url);
                let entry = download_url_to_dir(
                    &normalized,
                    &dest_dir,
                    download_id,
                    override_filename.as_deref(),
                    jar_ref,
                );
                logs.push(NetworkLogEntry {
                    seq: next_seq.fetch_add(1, Ordering::Relaxed),
                    tab_id,
                    method: "GET".to_string(),
                    url: entry.url.clone(),
                    kind: "download".to_string(),
                    status: if entry.error.is_none() { 200 } else { 500 },
                    content_type: entry.mime.clone(),
                    bytes: entry.bytes,
                    fetch_us: 0,
                    error: entry.error.clone(),
                });
                NetEvent::DownloadCompleted {
                    tab_id,
                    generation: None,
                    entry,
                }
            }
            NetJob::PostForm {
                tab_id,
                generation,
                url,
                params,
                push_history,
            } => {
                let normalized = normalize_url(&url);
                let res = post_form_url_with_cookies(&normalized, &params, jar_ref);
                finish_page_event(
                    tab_id,
                    generation,
                    "POST",
                    "form",
                    normalized,
                    res,
                    push_history,
                    jar_ref,
                    &next_seq,
                    &mut logs,
                )
            }
            NetJob::LoadImage {
                tab_id,
                generation,
                page_url,
                src,
                resolved_url,
            } => {
                let result = match fetch_image_for_page_logged(tab_id, &page_url, &resolved_url, jar_ref) {
                    Ok((_, img, mut log)) => {
                        log.seq = next_seq.fetch_add(1, Ordering::Relaxed);
                        logs.push(log);
                        Ok(img)
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        logs.push(make_err_log(&next_seq, tab_id, "GET", &resolved_url, "image", &msg));
                        Err(msg)
                    }
                };
                NetEvent::ImageLoaded {
                    tab_id,
                    generation,
                    src,
                    resolved_url,
                    result,
                }
            }
            NetJob::LoadFont {
                tab_id,
                generation,
                page_url,
                family,
                bold,
                resolved_url,
            } => {
                let result = match fetch_font_for_page_logged(tab_id, &page_url, &resolved_url, jar_ref) {
                    Ok((_, bytes, mut log)) => {
                        log.seq = next_seq.fetch_add(1, Ordering::Relaxed);
                        logs.push(log);
                        Ok(bytes)
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        logs.push(make_err_log(&next_seq, tab_id, "GET", &resolved_url, "font", &msg));
                        Err(msg)
                    }
                };
                NetEvent::FontLoaded {
                    tab_id,
                    generation,
                    family,
                    bold,
                    resolved_url,
                    result,
                }
            }
            NetJob::JsFetch {
                tab_id,
                generation,
                page_url,
                request,
            } => {
                let request_id = request.request_id;
                let (response, mut log) = execute_js_fetch(tab_id, &page_url, &request, jar_ref);
                log.seq = next_seq.fetch_add(1, Ordering::Relaxed);
                logs.push(log);
                NetEvent::JsFetchCompleted {
                    tab_id,
                    generation,
                    request_id,
                    response,
                }
            }
        };

        for log in logs {
            if tx.send(NetEvent::NetworkLog(log)).is_err() {
                return;
            }
        }
        if tx.send(event).is_err() {
            return;
        }
        if let Some(cb) = &wake {
            cb();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_page_event(
    tab_id: u64,
    generation: u64,
    method: &str,
    kind: &str,
    normalized: String,
    result: Result<FetchResponse, NetError>,
    push_history: bool,
    jar_ref: Option<&Arc<Mutex<CookieJar>>>,
    next_seq: &AtomicU64,
    logs: &mut Vec<NetworkLogEntry>,
) -> NetEvent {
    match result {
        Ok(res) => {
            logs.push(NetworkLogEntry {
                seq: next_seq.fetch_add(1, Ordering::Relaxed),
                tab_id,
                method: method.to_string(),
                url: res.url.clone(),
                kind: kind.to_string(),
                status: res.status,
                content_type: res.content_type.clone(),
                bytes: res.bytes,
                fetch_us: res.fetch_us,
                error: None,
            });
            let base_href = validated_base_href(&res.url, &res.html);
            let base_ref = base_href.as_deref().unwrap_or(&res.url);
            let (extra_css, mut css_logs) =
                fetch_page_stylesheets_logged(tab_id, &res.url, base_ref, &res.html, jar_ref);
            for log in &mut css_logs {
                log.seq = next_seq.fetch_add(1, Ordering::Relaxed);
            }
            logs.extend(css_logs);
            let script_srcs = PageDocument::extract_external_scripts(&res.html);
            let external_scripts = if script_srcs.is_empty() {
                HashMap::new()
            } else {
                let (scripts, mut script_logs) = fetch_external_scripts_with_base_logged(
                    tab_id,
                    &res.url,
                    base_ref,
                    &script_srcs,
                    jar_ref,
                );
                for log in &mut script_logs {
                    log.seq = next_seq.fetch_add(1, Ordering::Relaxed);
                }
                logs.extend(script_logs);
                scripts
            };
            NetEvent::PageLoaded {
                tab_id,
                generation,
                requested_url: normalized,
                final_url: res.url,
                html: res.html,
                extra_css,
                external_scripts,
                fetch_us: res.fetch_us,
                status: res.status,
                push_history,
            }
        }
        Err(err) => {
            let msg = err.to_string();
            logs.push(make_err_log(next_seq, tab_id, method, &normalized, kind, &msg));
            NetEvent::PageLoaded {
                tab_id,
                generation,
                requested_url: normalized.clone(),
                final_url: normalized.clone(),
                html: render_error_page(&normalized, &msg),
                extra_css: String::new(),
                external_scripts: HashMap::new(),
                fetch_us: 0,
                status: 500,
                push_history,
            }
        }
    }
}

fn make_err_log(
    next_seq: &AtomicU64,
    tab_id: u64,
    method: &str,
    url: &str,
    kind: &str,
    msg: &str,
) -> NetworkLogEntry {
    NetworkLogEntry {
        seq: next_seq.fetch_add(1, Ordering::Relaxed),
        tab_id,
        method: method.to_string(),
        url: url.to_string(),
        kind: kind.to_string(),
        status: 500,
        content_type: String::new(),
        bytes: 0,
        fetch_us: 0,
        error: Some(msg.to_string()),
    }
}
