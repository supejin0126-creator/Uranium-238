use std::collections::VecDeque;
use std::sync::{
    mpsc::{self, Receiver, Sender},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};

use crate::engine::PageDocument;

use super::builtin::render_error_page;
use super::fetch::{fetch_external_stylesheets, fetch_image_for_page, fetch_url, post_form_url};
use super::url::normalize_url;
use super::DecodedImage;

/// Background request submitted to `NetWorkerPool`.
enum NetJob {
    LoadPage {
        tab_id: u64,
        generation: u64,
        url: String,
        push_history: bool,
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
        let count = num_threads.clamp(1, 8);
        let queue = Arc::new((
            Mutex::new(SharedQueue {
                jobs: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(count);

        for i in 0..count {
            let q = Arc::clone(&queue);
            let sender = tx.clone();
            let wake = wake_cb.clone();
            let handle = thread::Builder::new()
                .name(format!("twfwb-net-{i}"))
                .spawn(move || worker_loop(q, sender, wake))
                .expect("failed spawning net worker thread");
            workers.push(handle);
        }

        Self { queue, rx, workers }
    }

    pub fn submit_page_load(
        &self,
        tab_id: u64,
        generation: u64,
        url: String,
        push_history: bool,
    ) {
        self.enqueue(NetJob::LoadPage {
            tab_id,
            generation,
            url,
            push_history,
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
        self.enqueue(NetJob::PostForm {
            tab_id,
            generation,
            url,
            params,
            push_history,
        });
    }

    pub fn submit_image_load(
        &self,
        tab_id: u64,
        generation: u64,
        page_url: String,
        src: String,
        resolved_url: String,
    ) {
        self.enqueue(NetJob::LoadImage {
            tab_id,
            generation,
            page_url,
            src,
            resolved_url,
        });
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

        let event = match job {
            NetJob::LoadPage {
                tab_id,
                generation,
                url,
                push_history,
            } => {
                let normalized = normalize_url(&url);
                match fetch_url(&normalized) {
                    Ok(res) => {
                        let css_hrefs = PageDocument::extract_external_stylesheets(&res.html);
                        let extra_css = fetch_external_stylesheets(&res.url, &css_hrefs);
                        NetEvent::PageLoaded {
                            tab_id,
                            generation,
                            requested_url: normalized,
                            final_url: res.url,
                            html: res.html,
                            extra_css,
                            fetch_us: res.fetch_us,
                            status: res.status,
                            push_history,
                        }
                    }
                    Err(err) => NetEvent::PageLoaded {
                        tab_id,
                        generation,
                        requested_url: normalized.clone(),
                        final_url: normalized.clone(),
                        html: render_error_page(&normalized, &err.to_string()),
                        extra_css: String::new(),
                        fetch_us: 0,
                        status: 500,
                        push_history,
                    },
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
                match post_form_url(&normalized, &params) {
                    Ok(res) => {
                        let css_hrefs = PageDocument::extract_external_stylesheets(&res.html);
                        let extra_css = fetch_external_stylesheets(&res.url, &css_hrefs);
                        NetEvent::PageLoaded {
                            tab_id,
                            generation,
                            requested_url: normalized,
                            final_url: res.url,
                            html: res.html,
                            extra_css,
                            fetch_us: res.fetch_us,
                            status: res.status,
                            push_history,
                        }
                    }
                    Err(err) => NetEvent::PageLoaded {
                        tab_id,
                        generation,
                        requested_url: normalized.clone(),
                        final_url: normalized.clone(),
                        html: render_error_page(&normalized, &err.to_string()),
                        extra_css: String::new(),
                        fetch_us: 0,
                        status: 500,
                        push_history,
                    },
                }
            }
            NetJob::LoadImage {
                tab_id,
                generation,
                page_url,
                src,
                resolved_url,
            } => {
                let result = fetch_image_for_page(&page_url, &src)
                    .map(|(_, img, _)| img)
                    .map_err(|e| e.to_string());
                NetEvent::ImageLoaded {
                    tab_id,
                    generation,
                    src,
                    resolved_url,
                    result,
                }
            }
        };

        if tx.send(event).is_err() {
            return;
        }
        if let Some(cb) = &wake {
            cb();
        }
    }
}
