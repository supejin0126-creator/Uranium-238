use std::collections::HashMap;

use crate::engine::{DisplayCommand, JsFetchResponse, PageDocument};

#[test]
fn promises_then_catch_finally_all_race_and_microtask_order() {
    let html = r#"<html><body><div id="out"></div><script>
        const order = [];
        order.push("sync1");
        queueMicrotask(() => order.push("micro1"));

        const p = new Promise((resolve) => {
            order.push("exec");
            resolve(10);
        });
        p.then(v => {
            order.push("then1:" + v);
            return Promise.resolve(v + 5);
        }).then(v => {
            order.push("then2:" + v);
            throw "boom";
        }).catch(err => {
            order.push("catch:" + err);
            return "recovered";
        }).finally(() => {
            order.push("finally");
            return new Promise(r => queueMicrotask(() => r("fin")));
        }).then(v => {
            order.push("afterFin:" + v);
        });

        Promise.reject("r1").catch(e => {
            order.push("rej:" + e);
        });

        Promise.all([Promise.resolve("A"), "B", new Promise(r => r("C"))]).then(arr => {
            order.push("all:" + arr.join("+"));
        });
        Promise.all([Promise.resolve(1), Promise.reject("failAll")]).catch(e => {
            order.push("allErr:" + e);
        });
        Promise.race([new Promise(() => {}), Promise.resolve("fast")]).then(v => {
            order.push("race:" + v);
        });
        order.push("sync2");
    </script></body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let summary = doc.eval_js("order.join(',')").unwrap();
    assert_eq!(&summary[..17], "sync1,exec,sync2,");
    assert!(summary.contains("micro1"));
    assert!(summary.contains("then1:10"));
    assert!(summary.contains("then2:15"));
    assert!(summary.contains("catch:boom"));
    assert!(summary.contains("finally"));
    assert!(summary.contains("afterFin:recovered"));
    assert!(summary.contains("rej:r1"));
    assert!(summary.contains("all:A+B+C"));
    assert!(summary.contains("allErr:failAll"));
    assert!(summary.contains("race:fast"));
    assert!(doc.console_logs().is_empty(), "{:?}", doc.console_logs());
}

#[test]
fn async_await_with_try_catch_finally_loops_and_compound_exprs() {
    let html = r#"<html><body><div id="res"></div><script>
        const log = [];
        async function stepVal(x) {
            return await Promise.resolve(x * 2);
        }
        const arrowAsync = async x => await stepVal(x) + 1;
        const obj = {
            async run() {
                return await arrowAsync(5);
            }
        };

        async function main() {
            const [a, b] = await Promise.all([stepVal(3), obj.run()]);
            log.push(`pair:${a}:${b}`);

            const wrapped = await (await Promise.resolve({
                json: () => Promise.resolve({ score: 99 })
            })).json();
            log.push("compound:" + wrapped.score);

            try {
                await Promise.reject("errInside");
                log.push("unreachable");
            } catch (e) {
                log.push("caught:" + e);
                const rec = await Promise.resolve("ok");
                log.push("afterCatch:" + rec);
            } finally {
                const fin = await Promise.resolve("cleaned");
                log.push("fin:" + fin);
            }

            async function retAwaitFail() {
                try {
                    return await Promise.reject("retErr");
                } catch (e) {
                    return "caughtRet:" + e;
                }
            }
            log.push(await retAwaitFail());

            let i = 0;
            while (await Promise.resolve(i < 2)) {
                log.push("w:" + i);
                i++;
            }
            const timerOut = [];
            for (let k = 0; k < 3; k++) {
                const v = await Promise.resolve(k);
                setTimeout(() => timerOut.push(k + "=" + v), 10);
            }
            for (const ch of ["X", "Y"]) {
                log.push("of:" + await Promise.resolve(ch));
            }
            window.__timerOut = timerOut;
            document.getElementById("res").textContent = log.join("|");
        }
        main();
    </script></body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    doc.tick_js_advance(20);
    let log_str = doc.eval_js("log.join('|')").unwrap();
    assert_eq!(
        log_str,
        "pair:6:11|compound:99|caught:errInside|afterCatch:ok|fin:cleaned|caughtRet:retErr|w:0|w:1|of:X|of:Y"
    );
    assert_eq!(doc.eval_js("__timerOut.join(',')").unwrap(), "0=0,1=1,2=2");
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if *text == log_str
    )));

    // Infinite await microtask loop stops cleanly within cap without hanging
    doc.eval_js("async function spin() { while (true) { await 1; } } spin();")
        .unwrap();
    assert!(doc
        .console_logs()
        .iter()
        .any(|e| e.message.contains("Microtask queue limit")));
}

#[test]
fn timers_intervals_self_clear_and_raf_next_frame_contract() {
    let html = r#"<html><body><div id="box">init</div><script>
        const events = [];
        const t0 = performance.now();
        const d0 = Date.now();
        const cancelMe = setTimeout(() => events.push("bad"), 15);
        clearTimeout(cancelMe);
        setTimeout((a, b) => {
            events.push(`to:${a}:${b}`);
        }, 50, "hello", 7);

        let ivCount = 0;
        const ivId = setInterval(() => {
            ivCount++;
            events.push("iv:" + ivCount);
            if (ivCount >= 3) {
                clearInterval(ivId);
            }
        }, 0); // clamped >= 4ms

        const rafLog = [];
        const cancelRaf = requestAnimationFrame(() => rafLog.push("nope"));
        cancelAnimationFrame(cancelRaf);

        function onFrame(ts) {
            rafLog.push(ts);
            if (rafLog.length < 3) {
                requestAnimationFrame(onFrame);
            } else {
                document.getElementById("box").textContent = "frames:" + rafLog.join(",");
            }
        }
        requestAnimationFrame(onFrame);
    </script></body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(doc.has_pending_js_work());
    assert_eq!(doc.next_js_wakeup_ms(), Some(4));

    // Advance 3ms -> 4ms clamped interval does NOT fire yet
    doc.tick_js_advance(3);
    assert_eq!(doc.eval_js("ivCount").unwrap(), "0");
    assert_eq!(doc.next_js_wakeup_ms(), Some(1));

    // Advance +13ms (total 16ms): interval fires 3 times and self-clears; rAF frame 1 runs
    doc.tick_js_advance(13);
    assert_eq!(doc.eval_js("ivCount").unwrap(), "3");
    assert_eq!(doc.eval_js("rafLog.length").unwrap(), "1");
    assert_eq!(doc.eval_js("rafLog[0]").unwrap(), "16");

    // Advance +16ms (total 32ms): rAF frame 2 runs (next frame only!)
    doc.tick_js_advance(16);
    assert_eq!(doc.eval_js("rafLog.length").unwrap(), "2");

    // Advance +18ms (total 50ms): 50ms timeout & rAF frame 3 run
    assert!(doc.tick_js_advance(18));
    assert_eq!(doc.eval_js("rafLog.join(',')").unwrap(), "16,32,50");
    assert_eq!(doc.eval_js("performance.now() - t0").unwrap(), "50");
    assert!(doc.eval_js("Date.now() - d0 >= 50").unwrap() == "true");
    assert!(!doc.has_pending_js_work());
    assert_eq!(doc.next_js_wakeup_ms(), None);

    let ev_str = doc.eval_js("events.join(',')").unwrap();
    assert_eq!(ev_str, "iv:1,iv:2,iv:3,to:hello:7");
}

#[test]
fn fetch_response_headers_json_error_and_script_defer_dom_content_loaded() {
    let html = r#"<html><body>
        <div id="status" style="width:120px;height:30px">wait</div>
        <script>const seq = ["inline1"]; document.addEventListener("DOMContentLoaded", () => {
            seq.push("DCL:" + document.getElementById("status").getBoundingClientRect().width);
        });</script>
        <script src="/defer.js" defer></script>
        <script src="/first.js"></script>
        <script type="application/json" src="/data.json"></script>
        <script>
            async function loadAll() {
                try {
                    const res = await fetch("https://example.com/api", {
                        method: "post",
                        headers: { "X-Test": "123" },
                        body: "{}"
                    });
                    const hdr = res.headers.get("content-type");
                    const hasHdr = res.headers.has("X-Custom");
                    const data = await res.json();
                    window.__apiOut = `${res.ok}:${res.status}:${hdr}:${hasHdr}:${data.msg}`;
                } catch (e) {
                    window.__apiOut = "err:" + e;
                }
                try {
                    const bad = await fetch("https://example.com/bad-json");
                    await bad.json();
                } catch (e) {
                    window.__badJson = "caught:" + e;
                }
                try {
                    await fetch("file:///blocked");
                } catch (e) {
                    window.__blockedErr = String(e);
                }
            }
            loadAll();
        </script>
    </body></html>"#;

    let extracted = PageDocument::extract_external_scripts(html);
    assert_eq!(extracted, vec!["/defer.js", "/first.js"]);

    let mut ext = HashMap::new();
    ext.insert("/defer.js".to_owned(), "seq.push('defer');".to_owned());
    ext.insert("/first.js".to_owned(), "seq.push('first');".to_owned());

    let mut doc = PageDocument::render_page_with_resources(
        html,
        "",
        &ext,
        800.0,
        600.0,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    assert_eq!(doc.eval_js("seq.join(',')").unwrap(), "inline1,first,defer,DCL:120");
    assert!(doc.has_pending_js_work());

    let reqs = doc.take_pending_js_fetches();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url, "https://example.com/api");
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].headers, vec![("X-Test".to_owned(), "123".to_owned())]);
    assert_eq!(reqs[0].body.as_deref(), Some("{}"));

    doc.complete_js_fetch(
        reqs[0].request_id,
        JsFetchResponse {
            ok: true,
            status: 200,
            status_text: "OK".to_owned(),
            url: reqs[0].url.clone(),
            headers: vec![
                ("Content-Type".to_owned(), "application/json".to_owned()),
                ("X-Custom".to_owned(), "yes".to_owned()),
            ],
            body: Ok(r#"{"msg":"hello"}"#.to_owned()),
        },
    );
    assert_eq!(
        doc.eval_js("__apiOut").unwrap(),
        "true:200:application/json:true:hello"
    );

    let reqs2 = doc.take_pending_js_fetches();
    assert_eq!(reqs2.len(), 1);
    doc.complete_js_fetch(
        reqs2[0].request_id,
        JsFetchResponse {
            ok: true,
            status: 200,
            status_text: "OK".to_owned(),
            url: reqs2[0].url.clone(),
            headers: Vec::new(),
            body: Ok("{not valid json".to_owned()),
        },
    );
    assert!(doc.eval_js("__badJson").unwrap().starts_with("caught:SyntaxError"));

    let reqs3 = doc.take_pending_js_fetches();
    assert_eq!(reqs3.len(), 1);
    doc.complete_js_fetch(
        reqs3[0].request_id,
        JsFetchResponse {
            ok: false,
            status: 403,
            status_text: "Forbidden".to_owned(),
            url: reqs3[0].url.clone(),
            headers: Vec::new(),
            body: Err("Blocked scheme".to_owned()),
        },
    );
    assert_eq!(doc.eval_js("__blockedErr").unwrap(), "Blocked scheme");
    assert!(!doc.has_pending_js_work());
}

#[test]
fn dom_rect_scroll_focus_and_zero_overhead_without_scripts() {
    let static_doc = PageDocument::render_page("<div>No Scripts Here</div>", "", 800.0, 600.0);
    assert!(!static_doc.has_pending_js_work());
    assert_eq!(static_doc.next_js_wakeup_ms(), None);

    let html = r#"<html><body style="margin:0">
        <div id="pre" style="width:150px;height:40px">Top</div>
        <div id="fix" style="position:fixed;top:10px;left:20px;width:80px;height:25px">Fix</div>
        <div style="height:1000px">Spacer</div>
        <input id="inp" type="text" value="hi" />
        <script>
            window.__preW = document.getElementById("pre").getBoundingClientRect().width;
            window.scrollTo(0, 100);
        </script>
    </body></html>"#;

    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    // Before layout during inline <script>, getBoundingClientRect safely returns zero rect
    assert_eq!(doc.eval_js("__preW").unwrap(), "0");
    assert_eq!(doc.take_pending_scroll_y(), Some(100.0));
    assert_eq!(doc.take_pending_scroll_y(), None);

    // Sync viewport scroll -> flow rect shifts up by scrollY, fixed stays put
    doc.sync_viewport_scroll(30.0, 800.0, 600.0);
    assert_eq!(
        doc.eval_js("const r = document.getElementById('pre').getBoundingClientRect(); `${r.width}:${r.top}:${r.bottom}`").unwrap(),
        "150:-30:10"
    );
    assert_eq!(
        doc.eval_js("document.getElementById('fix').getBoundingClientRect().top").unwrap(),
        "10"
    );
    assert_eq!(doc.eval_js("window.innerWidth + ':' + window.innerHeight + ':' + window.scrollY").unwrap(), "800:600:30");

    // scrollBy & scrollIntoView
    doc.eval_js("window.scrollBy(0, 50)").unwrap();
    assert_eq!(doc.take_pending_scroll_y(), Some(80.0));
    doc.eval_js("document.getElementById('inp').scrollIntoView()").unwrap();
    let into_view = doc.take_pending_scroll_y().unwrap();
    assert!(into_view > 1000.0);

    // focus() / blur() / activeElement
    doc.eval_js("document.getElementById('inp').focus()").unwrap();
    assert_eq!(doc.eval_js("document.activeElement.id").unwrap(), "inp");
    doc.eval_js("document.getElementById('inp').blur()").unwrap();
    assert_ne!(doc.eval_js("document.activeElement.id").unwrap(), "inp");
}

#[test]
fn review_regressions_text_content_focus_queue_caps_for_init_and_real_idle_anchor() {
    // #187 #1: repeated .textContent updates overwrite sole Text node in place (constant dom_node_count)
    let mut tc_html = String::from(r#"<html><body><div id="ctr" style="color:#38bdf8">0</div>"#);
    for i in 0..20 {
        tc_html.push_str(&format!("<div>sibling-{i}</div>"));
    }
    tc_html.push_str("<script>let n = 0; function bump() { n++; document.getElementById('ctr').textContent = 'tick:' + n; }</script></body></html>");
    let mut doc = PageDocument::render_page(&tc_html, "", 800.0, 600.0);
    let initial_nodes = doc.dom_node_count();
    for _ in 0..50 {
        doc.eval_js("bump()").unwrap();
    }
    assert_eq!(doc.dom_node_count(), initial_nodes);
    assert!(doc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, .. } if text == "tick:50"
    )));

    // #187 #2 & #188 #3: Element.focus() marks BOTH previous and new focused elements dirty
    let fhtml = r#"<html><head><style>
        #fa { color: #94a3b8; }
        #fa:focus { color: #22c55e; }
        #fb { color: #94a3b8; }
        #fb:focus { color: #ef4444; }
    </style></head><body><button id="fa">BtnA</button><button id="fb">BtnB</button><script></script></body></html>"#;
    let mut fdoc = PageDocument::render_page(fhtml, "", 800.0, 600.0);
    fdoc.eval_js("document.getElementById('fa').focus()").unwrap();
    assert!(fdoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. } if text == "BtnA" && color.r == 0x22 && color.g == 0xc5
    )));
    fdoc.eval_js("document.getElementById('fb').focus()").unwrap();
    assert!(fdoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. } if text == "BtnA" && color.r == 0x94 && color.g == 0xa3
    )));
    assert!(fdoc.display_list().iter().any(|c| matches!(
        c,
        DisplayCommand::Text { text, color, .. } if text == "BtnB" && color.r == 0xef && color.g == 0x44
    )));

    // #187 #3: MAX_ACTIVE_TIMERS / MAX_RAF_QUEUE cap excess scheduling cleanly
    let mut cdoc = PageDocument::render_page("<html><body><script></script></body></html>", "", 400.0, 200.0);
    cdoc.eval_js("const tIds = []; for (let i = 0; i < 2100; i++) tIds.push(setTimeout(() => {}, 100));")
        .unwrap();
    cdoc.eval_js("for (let i = 0; i < 2050; i++) tIds.push(setTimeout(() => {}, 100));")
        .unwrap();
    assert_eq!(cdoc.eval_js("tIds[0] > 0 && tIds[4149] === 0").unwrap(), "true");
    cdoc.eval_js("for (let i = 0; i < 2100; i++) clearTimeout(tIds[i]); for (let i = 2100; i < tIds.length; i++) clearTimeout(tIds[i]);")
        .unwrap();
    cdoc.eval_js("const rIds = []; for (let i = 0; i < 2100; i++) rIds.push(requestAnimationFrame(() => {}));")
        .unwrap();
    cdoc.eval_js("for (let i = 0; i < 2050; i++) rIds.push(requestAnimationFrame(() => {}));")
        .unwrap();
    assert_eq!(cdoc.eval_js("rIds[0] > 0 && rIds[4149] === 0").unwrap(), "true");
    cdoc.eval_js("for (let i = 0; i < 2100; i++) cancelAnimationFrame(rIds[i]); for (let i = 2100; i < rIds.length; i++) cancelAnimationFrame(rIds[i]);")
        .unwrap();
    assert!(!cdoc.has_pending_js_work());

    // #188 #2: Idle before first real timer does NOT cause premature real-time firing
    let mut idle_doc = PageDocument::render_page(
        "<html><body><script>let hit = false;</script></body></html>",
        "",
        400.0,
        200.0,
    );
    std::thread::sleep(std::time::Duration::from_millis(30));
    idle_doc
        .eval_js("setTimeout(() => { hit = true; }, 250);")
        .unwrap();
    assert!(!idle_doc.tick_js());
    assert_eq!(idle_doc.eval_js("hit").unwrap(), "false");
    assert!(idle_doc.next_js_wakeup_ms().unwrap_or(0) > 100);

    // #188 #1 & Low: async `for` initializer exception unwinds cleanly, and `let i = await ...` keeps closure binding
    let for_html = r#"<html><body><script>
        function badInit() { throw "init-boom"; }
        async function testCatchInit() {
            try {
                for (let x = badInit(); x < 2; x++) {
                    await Promise.resolve(1);
                }
                return "no";
            } catch (e) {
                return "caught:" + e;
            }
        }
        async function testAwaitInitClosure() {
            const out = [];
            for (let i = await Promise.resolve(0); i < 3; i++) {
                setTimeout(() => out.push(i), 5);
            }
            window.__forClosures = out;
        }
        testCatchInit().then(v => { window.__initRes = v; });
        testAwaitInitClosure();
    </script></body></html>"#;
    let mut afdoc = PageDocument::render_page(for_html, "", 400.0, 200.0);
    afdoc.tick_js_advance(10);
    assert_eq!(afdoc.eval_js("__initRes").unwrap(), "caught:init-boom");
    assert_eq!(afdoc.eval_js("__forClosures.join(',')").unwrap(), "0,1,2");
}
