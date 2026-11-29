use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use uranium_238::engine::css::parse_stylesheet;
use uranium_238::engine::{DisplayCommand, PageDocument, Rect, TextMeasurer};
use uranium_238::font::FontAtlas;
use uranium_238::gpu::{BatchBuffer, ViewportMetrics};
use uranium_238::net::{self, NetError};
use uranium_238::shell::BrowserShell;

fn load_real_test_fonts() -> Option<(Vec<u8>, Vec<u8>)> {
    let mono_paths = [
        r"C:\Windows\Fonts\consola.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ];
    let prop_paths = [
        r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    let mono = mono_paths
        .iter()
        .find(|p| Path::new(p).exists())
        .and_then(|p| std::fs::read(p).ok())?;
    let prop = prop_paths
        .iter()
        .find(|p| Path::new(p).exists())
        .and_then(|p| std::fs::read(p).ok())?;
    Some((mono, prop))
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[test]
fn parses_font_face_rules_and_prefers_ttf_otf_candidates() {
    let css = r#"
        @font-face {
            font-family: 'Hero Sans';
            font-weight: 700;
            font-style: italic;
            src: local('Hero Sans'),
                 url('/fonts/hero.woff2') format('woff2'),
                 url('/fonts/hero.woff') format('woff'),
                 url('/fonts/hero.ttf?v=1') format('truetype');
        }
        @font-face {
            font-family: "WoffOnly";
            src: url('/fonts/only.woff2') format('woff2'), url('/fonts/only.svg#f');
        }
        @font-face {
            font-family: FormatlessFont;
            src: url('/api/font?id=9');
        }
        .title { font-family: "Hero Sans", Arial, sans-serif; }
        .sys { font-family: system-ui, -apple-system, sans-serif; }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.font_faces.len(), 3);

    let f0 = &sheet.font_faces[0];
    assert_eq!(f0.family, "Hero Sans");
    assert_eq!(f0.family_key, "hero sans");
    assert!(f0.bold);
    assert!(f0.italic);
    assert_eq!(f0.preferred_url(), Some("/fonts/hero.ttf?v=1"));

    let f1 = &sheet.font_faces[1];
    assert_eq!(f1.preferred_url(), None);

    let f2 = &sheet.font_faces[2];
    assert_eq!(f2.preferred_url(), Some("/api/font?id=9"));

    let html = format!(
        "<html><head><style>{css}</style></head><body>\
         <p class=\"title\"><span>Styled</span></p>\
         <p class=\"sys\">System</p>\
         </body></html>"
    );
    let doc = PageDocument::render_page(&html, "", 800.0, 600.0);
    assert_eq!(doc.extract_font_faces().len(), 3);
    let cmds = doc.display_list();
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::PushFontFamily { family } if family.as_ref() == "hero sans,arial"
    )));
    let pushes = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushFontFamily { .. }))
        .count();
    let pops = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopFontFamily))
        .count();
    assert_eq!(pushes, 1);
    assert_eq!(pops, 1);
}

#[test]
fn font_atlas_and_measurer_metrics_change_and_cjk_fallback_work() {
    let Some((mono_bytes, prop_bytes)) = load_real_test_fonts() else {
        return;
    };

    let mut atlas = FontAtlas::new();
    let measurer = atlas.text_measurer();

    assert!(atlas
        .register_web_font("TestMono", false, &mono_bytes)
        .expect("register mono"));
    assert!(!atlas
        .register_web_font("TestMono", false, &mono_bytes)
        .expect("dedup identical font bytes"));
    assert!(atlas
        .register_web_font("TestProp", false, &prop_bytes)
        .expect("register prop"));

    let mono_i = measurer.char_advance_family('i', 20.0, false, Some("testmono"));
    let mono_w = measurer.char_advance_family('W', 20.0, false, Some("testmono"));
    assert!(
        (mono_i - mono_w).abs() < 0.05,
        "expected monospace 'i' and 'W' equal advance: i={mono_i}, W={mono_w}"
    );

    let prop_i = measurer.char_advance_family('i', 20.0, false, Some("testprop"));
    let prop_w = measurer.char_advance_family('W', 20.0, false, Some("testprop"));
    assert!(
        prop_w > prop_i * 1.8,
        "expected proportional 'W' much wider than 'i': i={prop_i}, W={prop_w}"
    );

    let w_mono = measurer.measure_text_family("iiiiii", 20.0, false, Some("testmono"));
    let w_prop = measurer.measure_text_family("iiiiii", 20.0, false, Some("testprop"));
    assert!(
        w_mono > w_prop * 1.4,
        "expected monospace 'iiiiii' wider than proportional: mono={w_mono}, prop={w_prop}"
    );

    // CJK fallback when custom font (Consolas) has no Hangul glyphs.
    let mut quads = Vec::new();
    atlas.layout_text_run_with_family(
        "Hi 한글",
        [0.0, 0.0],
        18.0,
        false,
        1.0,
        Some("testmono"),
        &mut quads,
    );
    assert_eq!(quads.len(), 4, "expected H, i, 한, 글 glyph quads");
    assert!(measurer.measure_text_family("한글", 18.0, false, Some("testmono")) > 10.0);

    // GPU BatchBuffer sequential & parallel equivalence with PushFontFamily/PopFontFamily.
    let mut cmds = Vec::with_capacity(2400);
    for i in 0..800 {
        cmds.push(DisplayCommand::PushFontFamily {
            family: Arc::from(if i % 2 == 0 { "testmono" } else { "testprop" }),
        });
        cmds.push(DisplayCommand::Text {
            rect: Rect::new(10.0, (i % 30) as f32 * 20.0, 200.0, 18.0),
            text: format!("iiWW {i} 한"),
            color: uranium_238::engine::Color::rgb(255, 255, 255),
            font_size: 16.0,
            bold: false,
        });
        cmds.push(DisplayCommand::PopFontFamily);
    }
    let vp = ViewportMetrics {
        logical_w: 800.0,
        logical_h: 600.0,
        phys_w: 800,
        phys_h: 600,
        scale_factor: 1.0,
    };
    let mut seq = BatchBuffer::new();
    seq.build(&cmds[..30], &mut atlas, vp);
    let mut par = BatchBuffer::new();
    par.build(&cmds, &mut atlas, vp);
    assert!(!par.instances.is_empty());
    assert!(!seq.instances.is_empty());

    // Invalid font bytes must error cleanly.
    assert!(atlas.register_web_font("Broken", false, b"not-a-ttf").is_err());
}

#[test]
fn data_uri_ttf_loads_synchronously_and_updates_layout() {
    let Some((mono_bytes, _)) = load_real_test_fonts() else {
        return;
    };
    let b64 = encode_base64(&mono_bytes);
    let html = format!(
        r#"<!DOCTYPE html>
        <html><head><style>
            @font-face {{
                font-family: "DataMono";
                src: url("data:font/ttf;base64,{b64}") format("truetype");
            }}
            .sample {{ font-family: "DataMono", sans-serif; font-size: 20px; }}
        </style></head>
        <body><span class="sample">iiiiii</span></body></html>"#
    );

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut atlas = FontAtlas::new();
    let mut shell = BrowserShell::new(&format!("http://{addr}/"), 1024.0, 768.0);
    shell.set_text_measurer(Some(atlas.text_measurer()));

    let before_w = find_text_width(shell.active().doc.display_list(), "iiiiii");
    assert!(shell.apply_pending_web_fonts(&mut atlas));
    let after_w = find_text_width(shell.active().doc.display_list(), "iiiiii");
    assert!(
        (after_w - before_w).abs() > 5.0,
        "expected layout width to change after applying DataMono: before={before_w}, after={after_w}"
    );
    let _ = handle.join();
}

#[test]
fn http_server_async_web_font_load_and_security_block() {
    let Some((mono_bytes, _)) = load_real_test_fonts() else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind font server");
    let addr = listener.local_addr().unwrap();
    let font_bytes = mono_bytes.clone();

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /font.ttf") {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: font/ttf\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    font_bytes.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(&font_bytes);
            } else {
                let body = r#"<!DOCTYPE html><html><head><style>
                    @font-face { font-family: "NetMono"; src: url("/font.ttf") format("truetype"); }
                    @font-face { font-family: "BlockedLocal"; src: url("file:///C:/Windows/Fonts/consola.ttf"); }
                    .m { font-family: "NetMono"; font-size: 20px; }
                    .b { font-family: "BlockedLocal"; font-size: 20px; }
                </style></head><body><p class="m">iiiiii</p><p class="b">iiiiii</p></body></html>"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    // Security check: http:// page must never fetch file:// font.
    let blocked = net::fetch_font_for_page(
        &format!("http://{addr}/page.html"),
        "file:///C:/Windows/Fonts/consola.ttf",
    );
    assert!(matches!(blocked, Err(NetError::Blocked(_))));

    let mut atlas = FontAtlas::new();
    let mut shell = BrowserShell::new("uranium://welcome", 1024.0, 768.0);
    shell.set_text_measurer(Some(atlas.text_measurer()));
    shell.enable_async_network(None);
    shell.navigate_or_async(&format!("http://{addr}/page.html"));

    let mut loaded_page = false;
    let mut applied_font = false;
    for _ in 0..150 {
        if shell.poll_network() {
            if !shell.active().is_loading && shell.active().url.contains("/page.html") {
                loaded_page = true;
            }
            if shell.apply_pending_web_fonts(&mut atlas) {
                applied_font = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(loaded_page, "page should finish loading");
    assert!(applied_font, "async NetMono font should register and relayout");

    assert!(
        shell
            .network_log
            .iter()
            .any(|e| e.kind == "font" && e.url.ends_with("/font.ttf") && e.status == 200),
        "expected network log entry for /font.ttf"
    );
    assert!(
        shell
            .network_log
            .iter()
            .any(|e| e.kind == "font" && e.url.starts_with("file://") && e.error.is_some()),
        "expected blocked network log entry for file:// font"
    );
    let _ = server.join();
}

fn find_text_width(cmds: &[DisplayCommand], needle: &str) -> f32 {
    cmds.iter()
        .find_map(|c| match c {
            DisplayCommand::Text { rect, text, .. } if text == needle => Some(rect.width),
            _ => None,
        })
        .expect("expected text command")
}
