use std::collections::HashMap;

use super::{DisplayCommand, PageDocument};

fn collected_text(doc: &PageDocument) -> String {
    let mut out = String::new();
    for cmd in doc.display_list() {
        if let DisplayCommand::Text { text, .. } = cmd {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(text);
        }
    }
    out
}

#[test]
fn overflow_body_height_100_still_scrolls() {
    let html = r#"<!doctype html><html><head><style>
        html, body { margin: 0; height: 100%; }
        .tall { height: 2400px; background: #eee; }
    </style></head><body><div class="tall">Tall Content</div></body></html>"#;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    assert!(
        doc.content_height() >= 2399.0,
        "expected content_height >= 2400, got {}",
        doc.content_height()
    );
}

#[test]
fn layer_and_supports_rules_apply() {
    let html = r#"<!doctype html><html><head><style>
        @layer reset, theme;
        @layer theme {
            #box { width: 250px; height: 60px; }
        }
        @supports (display: grid) {
            #box { height: 120px; }
        }
        @supports not (display: grid) {
            #box { height: 999px; }
        }
        @supports (display: flex) and (position: sticky) {
            #box { width: 320px; background: #123456; }
        }
    </style></head><body style="margin:0"><div id="box">ok</div></body></html>"#;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let box_rect = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::SolidRect { rect, color, .. } if color.r == 0x12 && color.g == 0x34 => {
            Some(*rect)
        }
        _ => None,
    });
    let r = box_rect.expect("expected styled #box");
    assert!((r.width - 320.0).abs() < 1.5, "w={}", r.width);
    assert!((r.height - 120.0).abs() < 1.5, "h={}", r.height);
}

#[test]
fn where_is_not_selectors_and_specificity() {
    let html = r#"<!doctype html><html><head><style>
        :where(#hero) { height: 400px; }
        .card { height: 90px; }
        :is(.a, #hero) { width: 200px; background: #223344; }
        div:not(.keep) { display: none; }
    </style></head><body style="margin:0">
        <div id="hero" class="card keep">Visible</div>
        <div class="drop">Hidden</div>
    </body></html>"#;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let text = collected_text(&doc);
    assert!(text.contains("Visible"), "text={text}");
    assert!(!text.contains("Hidden"), "text={text}");
    assert!(
        (doc.content_height() - 600.0).abs() < 2.0,
        "viewport height=600 when hero is 90px; got {}",
        doc.content_height()
    );
    let hero_h = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::SolidRect { rect, color, .. } if color.r == 0x22 && color.g == 0x33 => {
            Some(rect.height)
        }
        _ => None,
    });
    assert!(
        hero_h.is_some_and(|h| (h - 90.0).abs() < 2.0),
        ":where(#hero) should have 0 specificity, got {hero_h:?}"
    );
}

#[test]
fn clamp_min_max_and_nested_var_fallbacks() {
    let html = r#"<!doctype html><html><head><style>
        :root { --fallback-h: 110px; }
        body { margin: 0; }
        #box {
            width: clamp(200px, 50%, 350px);
            height: var(--missing, var(--fallback-h, 50px));
            background: #224466;
        }
        #box2 {
            width: min(100%, 400px);
            height: max(40px, 20px);
            background: #336699;
        }
    </style></head><body><div id="box"></div><div id="box2"></div></body></html>"#;
    let doc = PageDocument::render_page(html, "", 1000.0, 600.0);
    let mut rects = Vec::new();
    for cmd in doc.display_list() {
        if let DisplayCommand::SolidRect { rect, color, .. } = cmd {
            if color.r == 0x22 && color.g == 0x44 {
                rects.push(("box", rect.width, rect.height));
            } else if color.r == 0x33 && color.g == 0x66 {
                rects.push(("box2", rect.width, rect.height));
            }
        }
    }
    assert_eq!(rects.len(), 2, "rects={rects:?}");
    assert!((rects[0].1 - 350.0).abs() < 1.5, "clamp width={}", rects[0].1);
    assert!((rects[0].2 - 110.0).abs() < 1.5, "nested var height={}", rects[0].2);
    assert!((rects[1].1 - 400.0).abs() < 1.5, "min width={}", rects[1].1);
    assert!((rects[1].2 - 40.0).abs() < 1.5, "max height={}", rects[1].2);
}

#[test]
fn sr_only_clip_and_text_transform_and_entities() {
    let html = r#"<!doctype html><html><head><style>
        .sr { position: absolute; width: 1px; height: 1px; clip: rect(0, 0, 0, 0); overflow: hidden; }
        .sr2 { clip-path: inset(50%); }
        .up { text-transform: uppercase; }
        .lo { text-transform: lowercase; }
        .cap { text-transform: capitalize; }
    </style></head><body style="margin:0">
        <a id="under" href="https://real.example" style="display:block;width:200px;height:40px">Click</a>
        <a class="sr" href="https://trap.example" style="left:0;top:0;width:200px;height:40px">ScreenReaderSecret</a>
        <span class="sr2">ClipPathSecret</span>
        <p class="up">hello world</p>
        <p class="lo">HELLO WORLD</p>
        <p class="cap">quick brown fox</p>
        <p>&ldquo;quoted&rdquo;&hellip;&rarr;&laquo;&euro;</p>
        <center><p>Centered</p></center>
    </body></html>"#;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let text = collected_text(&doc);
    assert!(!text.contains("ScreenReaderSecret"), "sr-only leaked: {text}");
    assert!(!text.contains("ClipPathSecret"), "clip-path sr-only leaked: {text}");
    assert!(text.contains("HELLO WORLD"), "uppercase missing: {text}");
    assert!(text.contains("hello world"), "lowercase missing: {text}");
    assert!(text.contains("Quick Brown Fox"), "capitalize missing: {text}");
    assert!(text.contains("\u{201C}quoted\u{201D}\u{2026}\u{2192}\u{00AB}\u{20AC}"), "entities missing: {text}");
    let hit = doc.hit_test_viewport(12.0, 12.0, 0.0).expect("hit underlying link");
    assert_eq!(hit.href.as_deref(), Some("https://real.example"));
}

#[test]
fn template_is_inert_for_render_css_js_links_and_base() {
    let html = r#"<!doctype html><html><head>
        <!-- <base href="https://commented.invalid/"> -->
        <template>
            <base href="https://template.invalid/">
            <link rel="stylesheet" href="/from-template.css">
            <style>body { background: #ff0000; }</style>
            <script>console.log("should-not-run");</script>
            <img src="/template-img.png">
            <p>TemplateHiddenText</p>
        </template>
        <base href="https://real.example/dir/">
        <link rel="stylesheet" href="/real.css">
    </head><body><p>MainText</p></body></html>"#;
    assert_eq!(
        PageDocument::extract_base_href(html).as_deref(),
        Some("https://real.example/dir/")
    );
    assert_eq!(
        PageDocument::extract_external_stylesheets(html),
        vec!["/real.css".to_owned()]
    );
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let text = collected_text(&doc);
    assert!(text.contains("MainText"));
    assert!(!text.contains("TemplateHiddenText"));
    assert!(doc.extract_image_sources().is_empty());
    assert!(doc.console_logs().is_empty());
}

#[test]
fn css_imports_and_picture_srcset_and_lazy_images() {
    let css = r#"
        /* @import "ignored-comment.css"; */
        @import "reset.css";
        @import url('theme/dark.css') screen;
        body { color: black; }
    "#;
    assert_eq!(
        PageDocument::extract_css_imports(css),
        vec!["reset.css".to_owned(), "theme/dark.css".to_owned()]
    );

    let html = r#"<!doctype html><html><body style="margin:0">
        <picture>
            <source srcset="hero-1x.webp 1x, hero-2x.webp 2x">
            <img alt="hero">
        </picture>
        <img data-src="lazy.jpg" alt="lazy">
        <img srcset="pic-400.png 400w, pic-800.png 800w" alt="resp">
    </body></html>"#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let srcs = doc.extract_image_sources();
    assert!(srcs.contains(&"hero-1x.webp".to_owned()), "srcs={srcs:?}");
    assert!(srcs.contains(&"lazy.jpg".to_owned()), "srcs={srcs:?}");
    assert!(srcs.contains(&"pic-400.png".to_owned()), "srcs={srcs:?}");

    let mut sizes = HashMap::new();
    sizes.insert("hero-1x.webp".to_owned(), (200, 100));
    sizes.insert("lazy.jpg".to_owned(), (150, 80));
    sizes.insert("pic-400.png".to_owned(), (120, 60));
    doc.update_image_sizes(&sizes, 800.0, 600.0);
    let painted: Vec<&str> = doc
        .display_list()
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::Image { src, .. } => Some(src.as_str()),
            _ => None,
        })
        .collect();
    assert!(painted.contains(&"hero-1x.webp"), "painted={painted:?}");
    assert!(painted.contains(&"lazy.jpg"), "painted={painted:?}");
    assert!(painted.contains(&"pic-400.png"), "painted={painted:?}");
}

#[test]
fn flex_margin_auto_pushes_item_to_end() {
    let html = r#"<!doctype html><html><head><style>
        body { margin: 0; }
        .bar { display: flex; width: 600px; height: 50px; }
        .l { width: 100px; height: 40px; background: #112233; }
        .r { width: 100px; height: 40px; margin-left: auto; background: #445566; }
    </style></head><body><div class="bar"><div class="l"></div><div class="r"></div></div></body></html>"#;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let right_x = doc.display_list().iter().find_map(|c| match c {
        DisplayCommand::SolidRect { rect, color, .. } if color.r == 0x44 && color.g == 0x55 => {
            Some(rect.x)
        }
        _ => None,
    });
    assert!(
        right_x.is_some_and(|x| (x - 500.0).abs() < 2.0),
        "expected margin-left:auto item at x=500, got {right_x:?}"
    );
}

#[test]
fn js_switch_dowhile_catch_bitwise_and_regex() {
    let html = r##"<!doctype html><html><body><div id="out"></div><script>
        let acc = "";
        switch (2) {
            case 1: acc += "one"; break;
            case 2: acc += "two";
            case 3: acc += "+three"; break;
            default: acc += "def";
        }
        let n = 0;
        do { n++; } while (n < 1);
        let caught = false;
        try { throw "boom"; } catch { caught = true; }
        let bits = ((0b1010 & 0b1100) | 0b0011) ^ 0b0001;
        let sh = (8 >> 1) + (1 << 2) + (-1 >>> 30);
        let div = 20 / 2 / 2;
        let re = /ab\d+/gi;
        let tested = re.test("xxAB42yy");
        let matched = "a1 b22 c333".match(/[a-z]\d+/g).join(",");
        let rep = "foo 12 bar 34".replace(/\d+/g, "#");
        let parts = "x,  y ,z".split(/\s*,\s*/).join("|");
        document.getElementById("out").textContent =
            acc + "|" + n + "|" + caught + "|" + bits + "|" + sh + "|" + div + "|" +
            tested + "|" + matched + "|" + rep + "|" + parts;
    </script></body></html>"##;
    let doc = PageDocument::render_page(html, "", 800.0, 600.0);
    let text = collected_text(&doc);
    assert!(
        text.contains("two+three|1|true|10|11|5|true|a1,b22,c333|foo # bar #|x|y|z"),
        "got text: {text}"
    );
}

#[test]
fn js_web_apis_location_url_params_matchmedia_and_document_url() {
    let html = r#"<!doctype html><html><head><title>API</title></head><body style="margin:0">
        <button id="btn" style="width:120px;height:40px">Go</button>
        <div id="out" style="white-space:nowrap"></div>
        <script>
            document.getElementById("btn").addEventListener("click", () => {
                let u = new URL("../api/items?a=1&b=two", window.location.href);
                u.searchParams.set("c", "hi there");
                let enc = encodeURIComponent("a b+c");
                let dec = decodeURIComponent(enc);
                let mq = window.matchMedia("(min-width: 600px)").matches;
                let mq2 = window.matchMedia("(max-width: 500px)").matches;
                let ev = new CustomEvent("ping", { detail: { ok: 42 } });
                window.history.pushState({}, "", "/next");
                document.getElementById("out").textContent = [
                    window.location.hostname,
                    window.location.port,
                    window.location.pathname,
                    window.location.hash,
                    document.URL,
                    document.readyState,
                    document.head ? "hasHead" : "noHead",
                    u.pathname,
                    u.searchParams.get("b"),
                    u.searchParams.get("c"),
                    dec,
                    mq,
                    mq2,
                    ev.type + ":" + ev.detail.ok,
                    window.navigator.userAgent.indexOf("Uranium-238") >= 0
                ].join("|");
            });
        </script>
    </body></html>"#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    doc.set_document_url("https://docs.example.org:8443/guide/intro.html?lang=ko#top");
    let hit = doc.hit_test_viewport(20.0, 20.0, 0.0).expect("hit button");
    let _ = doc.dispatch_js_event(hit.node_id, "click");
    let text = collected_text(&doc);
    assert!(
        text.contains("docs.example.org|8443|/guide/intro.html|#top|https://docs.example.org:8443/guide/intro.html?lang=ko#top|complete|hasHead|/api/items|two|hi there|a b+c|true|false|ping:42|true"),
        "got text: {text}"
    );
}

#[test]
fn js_async_dowhile_and_switch() {
    let html = r#"<!doctype html><html><body><div id="out"></div><script>
        async function run() {
            let i = 0;
            let sum = 0;
            do {
                let v = await Promise.resolve(i + 1);
                sum += v;
                i++;
            } while (i < 3);
            let label = "";
            switch (sum) {
                case 6:
                    label = await Promise.resolve("six");
                    break;
                default:
                    label = "other";
            }
            document.getElementById("out").textContent = sum + ":" + label;
        }
        run();
    </script></body></html>"#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    doc.tick_js_advance(50);
    let text = collected_text(&doc);
    assert!(text.contains("6:six"), "got text: {text}");
}

#[test]
fn render_with_resources_for_url_exposes_location_during_initial_script() {
    let html = r#"<!doctype html><html><body><div id="u"></div><script>
        document.getElementById("u").textContent = window.location.origin + "|" + window.location.pathname;
    </script></body></html>"#;
    let doc = PageDocument::render_page_with_resources_for_url(
        html,
        "",
        "https://news.ycombinator.com/newest",
        &HashMap::new(),
        800.0,
        600.0,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    let text = collected_text(&doc);
    assert!(text.contains("https://news.ycombinator.com|/newest"), "got text: {text}");
}

#[test]
fn deeply_nested_regex_fails_safely_within_depth_cap() {
    let deep = format!("{}a{}", "(".repeat(200), ")".repeat(200));
    assert!(super::js::regex_lit::find_match(&deep, false, false, "a", 0).is_none());
}

#[test]
fn regex_lookaheads_and_css_selector_depth_and_async_dowhile_continue() {
    let html = r#"<!doctype html><html><head><style>
        #t { width: 100px; }
    </style></head><body><div id="out"></div><script>
        let posHit = /foo(?=bar)/.test("foobar");
        let posMiss = /foo(?=bar)/.test("foobaz");
        let posNonConsume = "foobar".replace(/foo(?=bar)/, "X");
        let negMiss = /foo(?!bar)/.test("foobar");
        let negHit = /foo(?!bar)/.test("foobaz");
        async function loopTest() {
            let i = 0;
            let kept = 0;
            do {
                i++;
                if (i === 2) continue;
                kept += i;
            } while (await Promise.resolve(i < 4));
            document.getElementById("out").textContent =
                [posHit, posMiss, posNonConsume, negMiss, negHit, kept].join("|");
        }
        loopTest();
    </script></body></html>"#;
    let mut doc = PageDocument::render_page(html, "", 800.0, 600.0);
    doc.tick_js_advance(50);
    let text = collected_text(&doc);
    assert!(text.contains("true|false|Xbar|false|true|8"), "got text: {text}");

    let deep_css = format!("{}.x{} {{ display: none; }}", ":is(".repeat(30), ")".repeat(30));
    let sheet = super::css::parse_stylesheet(&deep_css);
    let doc2 = PageDocument::render_page("<div class=\"x\">Survives</div>", &deep_css, 800.0, 600.0);
    assert!(collected_text(&doc2).contains("Survives"));
    let _ = sheet;
}



